// cognicode-go-scalar-frontend (AFV-12, CGH-370): Go source -> the
// existing scalar IR (manifest vocabulary consumed by
// cognicode-core's AFV-01 backend).
//
// The frontend is go/types (type identity, widths via types.Sizes for
// the requested GOOS/GOARCH) + go/ssa (typed SSA form). It lowers ONE
// free function of ONE package into the shared IR or refuses with a
// gap: anything outside the declared go-scalar-v1 fragment (goroutines,
// channels, maps/slices, calls, loops, floats, division, functions with
// non-nil multi-results, ...) is an `unsupported` gap naming the
// construct — never a guess, never a partial body. No analyzed code is
// executed here; loading only type-checks and builds SSA.
//
// Arithmetic note (honest subset semantics): Go integer arithmetic wraps
// modulo 2^n. The shared IR carries checked operations whose overflow
// guards exclude overflowing inputs from the modelled paths. A Go `+`
// therefore lowers to the same checked op with the operand width: the
// model is exact on the non-overflowing subset and says so in the
// report coverage; wrapping executions are outside the modelled paths.
// Narrowing conversions use the same guard encoding (value-preserving
// subset only). Widening conversions that provably preserve range are
// the identity.
package main

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"flag"
	"fmt"
	"go/ast"
	"go/constant"
	"go/token"
	"go/types"
	"math/big"
	"os"
	"path/filepath"
	"runtime"
	"runtime/debug"
	"strings"

	"golang.org/x/tools/go/packages"
	"golang.org/x/tools/go/ssa"
	"golang.org/x/tools/go/ssa/ssautil"
)

const profileID = "go-scalar-v1"

// ---------- JSON output (manifest vocabulary of AFV-03) ----------

type SourceSpan struct {
	File      string `json:"file"`
	StartLine int    `json:"start_line"`
	StartCol  int    `json:"start_column"`
	EndLine   int    `json:"end_line"`
	EndCol    int    `json:"end_column"`
}

type JParam struct {
	Name string     `json:"name"`
	Ty   string     `json:"ty"`
	Span SourceSpan `json:"span"`
}

type JExpr struct {
	Kind  string  `json:"kind"`
	Value any     `json:"value,omitempty"`
	Name  string  `json:"name,omitempty"`
	Op    string  `json:"op,omitempty"`
	Lhs   *JExpr  `json:"lhs,omitempty"`
	Rhs   *JExpr  `json:"rhs,omitempty"`
	Width *string `json:"width"`
	Inner *JExpr  `json:"inner,omitempty"`
	Cond  *JExpr  `json:"cond,omitempty"`
	Then  *JExpr  `json:"then,omitempty"`
	Else  *JExpr  `json:"else_,omitempty"`
}

type JStmt struct {
	Kind string  `json:"kind"`
	Name string  `json:"name,omitempty"`
	Expr *JExpr  `json:"expr,omitempty"`
	Cond *JExpr  `json:"cond,omitempty"`
	Then []JStmt `json:"then,omitempty"`
	Else []JStmt `json:"else_,omitempty"`
}

type JFile struct {
	Path   string `json:"path"`
	Sha256 string `json:"sha256"`
}

type JError struct {
	Kind    string `json:"kind"` // not_found | ambiguous | parse | unsupported
	Message string `json:"message"`
	File    string `json:"file,omitempty"`
	Line    int    `json:"line,omitempty"`
	Column  int    `json:"column,omitempty"`
}

type JOut struct {
	Kind               string      `json:"kind"` // ok | error
	Symbol             string      `json:"symbol,omitempty"`
	Package            string      `json:"package,omitempty"`
	Function           string      `json:"function,omitempty"`
	Profile            string      `json:"profile,omitempty"`
	Language           string      `json:"language,omitempty"`
	GoVersion          string      `json:"go_version,omitempty"`
	XToolsVersion      string      `json:"x_tools_version,omitempty"`
	GOOS               string      `json:"goos,omitempty"`
	GOARCH             string      `json:"goarch,omitempty"`
	BuildTags          []string    `json:"build_tags,omitempty"`
	Files              []JFile     `json:"files,omitempty"`
	File               string      `json:"file,omitempty"`
	Span               *SourceSpan `json:"span,omitempty"`
	BodyDigest         string      `json:"body_digest,omitempty"`
	Params             []JParam    `json:"params,omitempty"`
	ReturnType         string      `json:"return_type,omitempty"`
	DroppedNilError    bool        `json:"dropped_nil_error"`
	GuardedConversions int         `json:"guarded_conversions"`
	Body               []JStmt     `json:"body,omitempty"`
	Error              *JError     `json:"error,omitempty"`
}

func intValue(v *big.Int) any {
	if v.IsInt64() {
		return v.Int64()
	}
	if v.IsUint64() {
		return v.Uint64()
	}
	return v.String()
}

func varExpr(name string) *JExpr { return &JExpr{Kind: "var", Name: name} }
func intExpr(v *big.Int) *JExpr  { return &JExpr{Kind: "int", Value: intValue(v)} }
func boolExpr(b bool) *JExpr     { return &JExpr{Kind: "bool", Value: b} }
func binExpr(op string, l, r *JExpr, width *string) *JExpr {
	return &JExpr{Kind: "bin", Op: op, Lhs: l, Rhs: r, Width: width}
}
func strPtr(s string) *string { return &s }

// ---------- scalar type mapping ----------

func is64BitArch(goarch string) bool {
	switch goarch {
	case "amd64", "arm64", "ppc64", "ppc64le", "mips64", "mips64le", "riscv64", "s390x", "loong64":
		return true
	}
	return false
}

// scalarName maps a go/types type whose underlying type is a scalar
// basic type to the IR ScalarType serde name. Named scalar types
// (type Celsius int32) are accepted through their underlying type.
func scalarName(t types.Type, goarch string) (string, bool) {
	basic, ok := t.Underlying().(*types.Basic)
	if !ok {
		return "", false
	}
	switch basic.Kind() {
	case types.Bool:
		return "bool", true
	case types.Int8:
		return "i8", true
	case types.Int16:
		return "i16", true
	case types.Int32:
		return "i32", true
	case types.Int64:
		return "i64", true
	case types.Int:
		if is64BitArch(goarch) {
			return "i64", true
		}
		return "i32", true
	case types.Uint8:
		return "u8", true
	case types.Uint16:
		return "u16", true
	case types.Uint32:
		return "u32", true
	case types.Uint64:
		return "u64", true
	case types.Uint, types.Uintptr:
		if is64BitArch(goarch) {
			return "u64", true
		}
		return "u32", true
	}
	return "", false
}

func typeRange(name string) (*big.Int, *big.Int) {
	bits := map[string]int{
		"i8": 8, "i16": 16, "i32": 32, "i64": 64,
		"u8": 8, "u16": 16, "u32": 32, "u64": 64,
	}
	n, ok := bits[name]
	if !ok { // bool
		return big.NewInt(0), big.NewInt(1)
	}
	mod := new(big.Int).Lsh(big.NewInt(1), uint(n))
	if strings.HasPrefix(name, "i") {
		half := new(big.Int).Rsh(mod, 1)
		return new(big.Int).Neg(half), new(big.Int).Sub(half, big.NewInt(1))
	}
	return big.NewInt(0), new(big.Int).Sub(mod, big.NewInt(1))
}

func rangeSubset(src, dst string) bool {
	smin, smax := typeRange(src)
	dmin, dmax := typeRange(dst)
	return smin.Cmp(dmin) >= 0 && smax.Cmp(dmax) <= 0
}

// ---------- lowering ----------

type gapError struct {
	message string
	pos     token.Pos
}

func (e *gapError) Error() string { return e.message }

type lowerer struct {
	fset               *token.FileSet
	goarch             string
	budget             int
	guardedConversions int
}

func (l *lowerer) spend() *gapError {
	l.budget++
	if l.budget > 8192 {
		return &gapError{message: "lowered expression budget exceeded (function too large for go-scalar-v1); treated as outside the profile"}
	}
	return nil
}

func cloneEnv(env map[ssa.Value]*JExpr) map[ssa.Value]*JExpr {
	out := make(map[ssa.Value]*JExpr, len(env))
	for k, v := range env {
		out[k] = v
	}
	return out
}

func (l *lowerer) constExpr(c *ssa.Const) (*JExpr, *gapError) {
	if c.Value == nil {
		return nil, &gapError{message: "nil constant outside a modelled position", pos: c.Pos()}
	}
	switch c.Value.Kind() {
	case constant.Bool:
		return boolExpr(constant.BoolVal(c.Value)), nil
	case constant.Int:
		s := c.Value.ExactString()
		v, ok := new(big.Int).SetString(s, 10)
		if !ok {
			return nil, &gapError{message: fmt.Sprintf("integer constant `%s` is not decimal-exact", s), pos: c.Pos()}
		}
		return intExpr(v), nil
	default:
		return nil, &gapError{message: fmt.Sprintf("constant of kind %s outside go-scalar-v1 (only bool/integer constants are modelled)", c.Value.Kind()), pos: c.Pos()}
	}
}

func (l *lowerer) resolve(v ssa.Value, env map[ssa.Value]*JExpr) (*JExpr, *gapError) {
	if e, ok := env[v]; ok {
		return e, nil
	}
	switch val := v.(type) {
	case *ssa.Const:
		e, g := l.constExpr(val)
		if g != nil {
			return nil, g
		}
		env[v] = e
		return e, nil
	case *ssa.Parameter:
		return varExpr(val.Name()), nil
	default:
		return nil, &gapError{message: fmt.Sprintf("unresolved SSA value of type %T (call result, global or cross-block value outside go-scalar-v1)", v), pos: v.Pos()}
	}
}

func (l *lowerer) binOpInstr(v *ssa.BinOp, env map[ssa.Value]*JExpr) (*JExpr, *gapError) {
	if g := l.spend(); g != nil {
		return nil, g
	}
	lhs, g := l.resolve(v.X, env)
	if g != nil {
		return nil, g
	}
	rhs, g := l.resolve(v.Y, env)
	if g != nil {
		return nil, g
	}
	widthOf := func() (*string, *gapError) {
		name, ok := scalarName(v.X.Type(), l.goarch)
		if !ok {
			return nil, &gapError{message: fmt.Sprintf("binary operand type %s is not a scalar integer/bool type", v.X.Type()), pos: v.Pos()}
		}
		return strPtr(name), nil
	}
	switch v.Op {
	case token.ADD, token.SUB, token.MUL:
		op := map[token.Token]string{token.ADD: "add", token.SUB: "sub", token.MUL: "mul"}[v.Op]
		w, g := widthOf()
		if g != nil {
			return nil, g
		}
		if *w == "bool" {
			return nil, &gapError{message: "arithmetic on bool", pos: v.Pos()}
		}
		return binExpr(op, lhs, rhs, w), nil
	case token.EQL, token.NEQ, token.LSS, token.LEQ, token.GTR, token.GEQ:
		op := map[token.Token]string{
			token.EQL: "eq", token.NEQ: "ne", token.LSS: "lt",
			token.LEQ: "le", token.GTR: "gt", token.GEQ: "ge",
		}[v.Op]
		return binExpr(op, lhs, rhs, nil), nil
	case token.LAND, token.LOR:
		op := "and"
		if v.Op == token.LOR {
			op = "or"
		}
		return binExpr(op, lhs, rhs, nil), nil
	case token.AND, token.OR, token.XOR:
		if _, ok := scalarName(v.X.Type(), l.goarch); ok && v.X.Type().Underlying() != nil {
			if b, isBasic := v.X.Type().Underlying().(*types.Basic); isBasic && b.Kind() == types.Bool {
				op := map[token.Token]string{token.AND: "and", token.OR: "or", token.XOR: "ne"}[v.Op]
				return binExpr(op, lhs, rhs, nil), nil
			}
		}
		return nil, &gapError{message: fmt.Sprintf("bitwise operator `%s` on integers outside go-scalar-v1", v.Op), pos: v.Pos()}
	default:
		return nil, &gapError{message: fmt.Sprintf("operator `%s` outside go-scalar-v1 (no division, remainder, shift or bitwise-not operations are modelled)", v.Op), pos: v.Pos()}
	}
}

func instrGap(v ssa.Instruction) *gapError {
	var msg string
	switch v.(type) {
	case *ssa.Go:
		msg = "goroutine creation (`go` statement) outside go-scalar-v1: no goroutines or unmodelled effects are published"
	case *ssa.Call:
		msg = "function call outside go-scalar-v1: calls are not modelled in this fragment (no summaries yet)"
	case *ssa.Send:
		msg = "channel send outside go-scalar-v1"
	case *ssa.Defer:
		msg = "`defer` outside go-scalar-v1"
	default:
		msg = fmt.Sprintf("SSA instruction %T outside go-scalar-v1", v)
	}
	return &gapError{message: msg, pos: v.Pos()}
}

func blockPos(b *ssa.BasicBlock) token.Pos {
	if len(b.Instrs) > 0 {
		return b.Instrs[0].Pos()
	}
	return token.NoPos
}

func isNilValue(v ssa.Value) bool {
	if c, ok := v.(*ssa.Const); ok {
		return c.IsNil()
	}
	return false
}

// emitBlock lowers one SSA block (entered from pred) to IR statements
// ending in a Return. env holds eager expressions for SSA values
// defined on this path. stack guards against back edges (loops).
func (l *lowerer) emitBlock(
	b *ssa.BasicBlock, pred *ssa.BasicBlock, env map[ssa.Value]*JExpr,
	stack map[*ssa.BasicBlock]bool, droppedNilError bool,
) ([]JStmt, *gapError) {
	if stack[b] {
		return nil, &gapError{message: "loop in SSA control flow (back edge) outside go-scalar-v1: loops are not modelled in this fragment", pos: blockPos(b)}
	}
	stack[b] = true
	defer delete(stack, b)

	for _, instr := range b.Instrs {
		switch v := instr.(type) {
		case *ssa.Phi:
			if pred == nil {
				return nil, &gapError{message: "phi node in entry block", pos: v.Pos()}
			}
			idx := -1
			for i, p := range b.Preds {
				if p == pred {
					idx = i
					break
				}
			}
			if idx < 0 || idx >= len(v.Edges) {
				return nil, &gapError{message: "phi predecessor not found", pos: v.Pos()}
			}
			e, g := l.resolve(v.Edges[idx], env)
			if g != nil {
				return nil, g
			}
			env[v] = e
		case *ssa.BinOp:
			e, g := l.binOpInstr(v, env)
			if g != nil {
				return nil, g
			}
			env[v] = e
		case *ssa.UnOp:
			x, g := l.resolve(v.X, env)
			if g != nil {
				return nil, g
			}
			switch v.Op {
			case token.SUB:
				if g := l.spend(); g != nil {
					return nil, g
				}
				env[v] = &JExpr{Kind: "neg", Inner: x}
			case token.NOT:
				env[v] = &JExpr{Kind: "not", Inner: x}
			case token.XOR:
				if b, isBasic := v.X.Type().Underlying().(*types.Basic); isBasic && b.Kind() == types.Bool {
					env[v] = &JExpr{Kind: "not", Inner: x}
				} else {
					return nil, &gapError{message: "bitwise complement (`^x`) on integers outside go-scalar-v1", pos: v.Pos()}
				}
			case token.ARROW:
				return nil, &gapError{message: "channel receive outside go-scalar-v1", pos: v.Pos()}
			default:
				return nil, &gapError{message: fmt.Sprintf("unary operator `%s` (load/address) outside go-scalar-v1", v.Op), pos: v.Pos()}
			}
		case *ssa.Convert:
			x, g := l.resolve(v.X, env)
			if g != nil {
				return nil, g
			}
			src, ok1 := scalarName(v.X.Type(), l.goarch)
			dst, ok2 := scalarName(v.Type(), l.goarch)
			if !ok1 || !ok2 {
				return nil, &gapError{message: fmt.Sprintf("conversion between non-scalar types (%s -> %s) outside go-scalar-v1", v.X.Type(), v.Type()), pos: v.Pos()}
			}
			if rangeSubset(src, dst) {
				env[v] = x
			} else {
				l.guardedConversions++
				env[v] = binExpr("add", x, intExpr(big.NewInt(0)), strPtr(dst))
			}
		case *ssa.ChangeType:
			x, g := l.resolve(v.X, env)
			if g != nil {
				return nil, g
			}
			src, ok1 := scalarName(v.X.Type(), l.goarch)
			dst, ok2 := scalarName(v.Type(), l.goarch)
			if !ok1 || !ok2 || src != dst {
				return nil, &gapError{message: fmt.Sprintf("type change (%s -> %s) outside go-scalar-v1", v.X.Type(), v.Type()), pos: v.Pos()}
			}
			env[v] = x
		case *ssa.DebugRef:
			// Debug metadata: no semantic effect.
			continue
		case *ssa.Jump:
			if len(b.Succs) != 1 {
				return nil, &gapError{message: "jump with != 1 successor", pos: v.Pos()}
			}
			return l.emitBlock(b.Succs[0], b, env, stack, droppedNilError)
		case *ssa.If:
			cond, g := l.resolve(v.Cond, env)
			if g != nil {
				return nil, g
			}
			thenStmts, g := l.emitBlock(b.Succs[0], b, cloneEnv(env), stack, droppedNilError)
			if g != nil {
				return nil, g
			}
			elseStmts, g := l.emitBlock(b.Succs[1], b, cloneEnv(env), stack, droppedNilError)
			if g != nil {
				return nil, g
			}
			return []JStmt{{Kind: "if", Cond: cond, Then: thenStmts, Else: elseStmts}}, nil
		case *ssa.Return:
			if droppedNilError {
				if len(v.Results) != 2 {
					return nil, &gapError{message: "return arity changed under (scalar, error) lowering", pos: v.Pos()}
				}
				if !isNilValue(v.Results[1]) {
					return nil, &gapError{message: "non-nil `error` result on some path: (scalar, error) is modelled only when the error is nil on every return", pos: v.Pos()}
				}
			}
			if len(v.Results) == 0 {
				return nil, &gapError{message: "void return outside go-scalar-v1", pos: v.Pos()}
			}
			e, g := l.resolve(v.Results[0], env)
			if g != nil {
				return nil, g
			}
			return []JStmt{{Kind: "return", Expr: e}}, nil
		default:
			return nil, instrGap(v)
		}
	}
	return nil, &gapError{message: "SSA block without terminator reached", pos: blockPos(b)}
}

// ---------- positions, digests ----------

func (l *lowerer) span(dir string, from, to token.Pos) SourceSpan {
	if from == token.NoPos {
		return SourceSpan{}
	}
	p1 := l.fset.Position(from)
	p2 := l.fset.Position(to)
	file := p1.Filename
	if rel, err := filepath.Rel(dir, file); err == nil && !strings.HasPrefix(rel, "..") {
		file = rel
	} else {
		file = filepath.Base(file)
	}
	return SourceSpan{
		File:      filepath.ToSlash(file),
		StartLine: p1.Line, StartCol: p1.Column,
		EndLine: p2.Line, EndCol: p2.Column,
	}
}

func sha256File(path string) string {
	data, err := os.ReadFile(path)
	if err != nil {
		return ""
	}
	sum := sha256.Sum256(data)
	return hex.EncodeToString(sum[:])
}

func funcBounds(fn *ssa.Function, obj *types.Func) (token.Pos, token.Pos) {
	end := obj.Pos()
	if decl, ok := fn.Syntax().(*ast.FuncDecl); ok && decl != nil {
		end = decl.End()
	}
	return obj.Pos(), end
}

func funcSourceDigest(fset *token.FileSet, fn *ssa.Function, obj *types.Func) string {
	b1, b2 := funcBounds(fn, obj)
	p1 := fset.Position(b1)
	p2 := fset.Position(b2)
	data, err := os.ReadFile(p1.Filename)
	if err != nil || p1.Offset < 0 || p2.Offset > len(data) || p2.Offset < p1.Offset {
		return ""
	}
	sum := sha256.Sum256(data[p1.Offset:p2.Offset])
	return hex.EncodeToString(sum[:])
}

func xToolsVersion() string {
	info, ok := debug.ReadBuildInfo()
	if !ok {
		return ""
	}
	for _, dep := range info.Deps {
		if dep.Path == "golang.org/x/tools" {
			return dep.Version
		}
	}
	return ""
}

// ---------- main ----------

func emit(out JOut) {
	enc := json.NewEncoder(os.Stdout)
	enc.SetEscapeHTML(false)
	_ = enc.Encode(out)
}

func fail(kind, msg string) {
	emit(JOut{Kind: "error", Error: &JError{Kind: kind, Message: msg}})
}

func main() {
	defer func() {
		if r := recover(); r != nil {
			fail("unsupported", fmt.Sprintf("go/types+go/ssa frontend failure (recovered): %v", r))
		}
	}()

	dir := flag.String("dir", ".", "snapshot directory (module root)")
	pkgPath := flag.String("pkg", "", "package import path")
	funcName := flag.String("func", "", "function name")
	goos := flag.String("goos", runtime.GOOS, "target GOOS (recorded; packages.Load honours GOOS env)")
	goarch := flag.String("goarch", runtime.GOARCH, "target GOARCH")
	tags := flag.String("tags", "", "comma-separated build tags")
	flag.Parse()

	if *pkgPath == "" || *funcName == "" {
		fail("parse", "both -pkg (import path) and -func (function name) are required")
		return
	}

	env := os.Environ()
	setEnv := func(k, v string) {
		found := false
		for i, e := range env {
			if strings.HasPrefix(e, k+"=") {
				env[i] = k + "=" + v
				found = true
			}
		}
		if !found {
			env = append(env, k+"="+v)
		}
	}
	setEnv("GOOS", *goos)
	setEnv("GOARCH", *goarch)
	setEnv("CGO_ENABLED", "0")

	cfg := &packages.Config{
		Mode: packages.NeedName | packages.NeedFiles | packages.NeedCompiledGoFiles |
			packages.NeedImports | packages.NeedTypes | packages.NeedSyntax |
			packages.NeedTypesInfo | packages.NeedDeps | packages.NeedModule,
		Dir:   *dir,
		Env:   env,
		Tests: false,
	}
	var buildTags []string
	if *tags != "" {
		buildTags = strings.Split(*tags, ",")
		cfg.BuildFlags = []string{"-tags=" + *tags}
	}

	pkgs, err := packages.Load(cfg, *pkgPath)
	if err != nil {
		fail("parse", fmt.Sprintf("packages.Load: %v", err))
		return
	}
	var pkg *packages.Package
	matches := 0
	for _, p := range pkgs {
		if p.PkgPath == *pkgPath {
			pkg = p
			matches++
		}
	}
	if matches > 1 {
		fail("ambiguous", fmt.Sprintf("import path `%s` matched %d packages in snapshot", *pkgPath, matches))
		return
	}
	if pkg == nil {
		fail("not_found", fmt.Sprintf("package `%s` not found in snapshot at %s", *pkgPath, *dir))
		return
	}
	if len(pkg.Errors) > 0 {
		// An import path the snapshot module does not provide is an
		// identity miss (not_found), not a parse failure of the
		// requested package.
		if strings.Contains(pkg.Errors[0].Error(), "no required module provides package") {
			fail("not_found", fmt.Sprintf("package `%s` not found in snapshot at %s", *pkgPath, *dir))
			return
		}
		fail("parse", pkg.Errors[0].Error())
		return
	}

	obj := pkg.Types.Scope().Lookup(*funcName)
	if obj == nil {
		fail("not_found", fmt.Sprintf("function `%s` not found in package `%s`", *funcName, *pkgPath))
		return
	}
	fnObj, ok := obj.(*types.Func)
	if !ok {
		fail("unsupported", fmt.Sprintf("symbol `%s.%s` is not a function (%T)", *pkgPath, *funcName, obj))
		return
	}
	sig, ok := fnObj.Type().(*types.Signature)
	if !ok {
		fail("unsupported", "function type is not a signature")
		return
	}
	if sig.Recv() != nil {
		fail("unsupported", "methods are outside go-scalar-v1 (free functions only)")
		return
	}
	if sig.Variadic() {
		fail("unsupported", "variadic functions are outside go-scalar-v1")
		return
	}
	if sig.TypeParams() != nil && sig.TypeParams().Len() > 0 {
		fail("unsupported", "generic functions are outside go-scalar-v1")
		return
	}

	l := &lowerer{fset: pkg.Fset, goarch: *goarch}

	// Parameters.
	params := sig.Params()
	var jparams []JParam
	paramValues := make([]*types.Var, 0, params.Len())
	for i := 0; i < params.Len(); i++ {
		v := params.At(i)
		name, ok := scalarName(v.Type(), *goarch)
		if !ok {
			fail("unsupported", fmt.Sprintf("parameter `%s` has non-scalar type %s: outside go-scalar-v1 (only bool/integer scalars are modelled)", v.Name(), v.Type()))
			return
		}
		_ = name
		pname := v.Name()
		if pname == "" {
			pname = fmt.Sprintf("p%d", i)
		}
		paramValues = append(paramValues, v)
		jparams = append(jparams, JParam{Name: pname, Ty: name, Span: l.span(*dir, v.Pos(), v.Pos())})
	}

	// Results classification.
	results := sig.Results()
	droppedNilError := false
	var returnType string
	errorType := types.Universe.Lookup("error").Type()
	switch results.Len() {
	case 1:
		rt, ok := scalarName(results.At(0).Type(), *goarch)
		if !ok {
			fail("unsupported", fmt.Sprintf("result type %s is not a scalar bool/integer: outside go-scalar-v1", results.At(0).Type()))
			return
		}
		returnType = rt
	case 2:
		rt, ok := scalarName(results.At(0).Type(), *goarch)
		if !ok || !types.Identical(results.At(1).Type(), errorType) {
			fail("unsupported", fmt.Sprintf("multiple results (%s, %s) outside go-scalar-v1: only a single scalar result, or (scalar, error) with a nil error on every return, is modelled", results.At(0).Type(), results.At(1).Type()))
			return
		}
		returnType = rt
		droppedNilError = true
	default:
		fail("unsupported", fmt.Sprintf("%d results outside go-scalar-v1 (exactly one scalar result, or (scalar, error) with nil error, is modelled)", results.Len()))
		return
	}

	// SSA.
	prog, _ := ssautil.Packages([]*packages.Package{pkg}, ssa.InstantiateGenerics)
	prog.Build()
	spkg := prog.Package(pkg.Types)
	if spkg == nil {
		fail("unsupported", "ssa: package not in program")
		return
	}
	member, ok := spkg.Members[*funcName]
	if !ok {
		fail("not_found", fmt.Sprintf("function `%s` has no SSA member in package `%s`", *funcName, *pkgPath))
		return
	}
	fn, ok := member.(*ssa.Function)
	if !ok {
		fail("unsupported", "SSA member is not a function")
		return
	}
	if len(fn.Blocks) == 0 {
		fail("unsupported", "function has no SSA body (external or fully inlined declaration)")
		return
	}
	if len(fn.FreeVars) > 0 {
		fail("unsupported", "closure with free variables outside go-scalar-v1")
		return
	}

	env0 := make(map[ssa.Value]*JExpr)
	for i, p := range fn.Params {
		if i >= len(jparams) {
			break
		}
		env0[p] = varExpr(jparams[i].Name)
	}

	body, g := l.emitBlock(fn.Blocks[0], nil, env0, map[*ssa.BasicBlock]bool{}, droppedNilError)
	if g != nil {
		fe := &JError{Kind: "unsupported", Message: g.message}
		if g.pos != token.NoPos {
			sp := l.span(*dir, g.pos, g.pos)
			fe.File = sp.File
			fe.Line = sp.StartLine
			fe.Column = sp.StartCol
		}
		emit(JOut{Kind: "error", Error: fe})
		return
	}

	var files []JFile
	for _, f := range pkg.CompiledGoFiles {
		rel := filepath.ToSlash(filepath.Base(f))
		if r, err := filepath.Rel(*dir, f); err == nil && !strings.HasPrefix(r, "..") {
			rel = filepath.ToSlash(r)
		}
		files = append(files, JFile{Path: rel, Sha256: sha256File(f)})
	}
	fb1, fb2 := funcBounds(fn, fnObj)
	span := l.span(*dir, fb1, fb2)

	emit(JOut{
		Kind:               "ok",
		Symbol:             *pkgPath + "." + *funcName,
		Package:            *pkgPath,
		Function:           *funcName,
		Profile:            profileID,
		Language:           "go",
		GoVersion:          runtime.Version(),
		XToolsVersion:      xToolsVersion(),
		GOOS:               *goos,
		GOARCH:             *goarch,
		BuildTags:          buildTags,
		Files:              files,
		File:               span.File,
		Span:               &span,
		BodyDigest:         funcSourceDigest(pkg.Fset, fn, fnObj),
		Params:             jparams,
		ReturnType:         returnType,
		DroppedNilError:    droppedNilError,
		GuardedConversions: l.guardedConversions,
		Body:               body,
	})
}
