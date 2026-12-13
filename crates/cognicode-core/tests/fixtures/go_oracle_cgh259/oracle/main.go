// Independent resolution oracle for CGH-259 (stdlib only).
//
// Parses the fixture, type-checks it with go/types, and prints one line per
// call site: "<line>: <contextual-id> params=<name,name> results=<n>".
// Contextual id = "<pkgpath>[.<Receiver>].<Name>" — never the bare name, so
// homonyms (A.RunQuery vs B.RunQuery) stay distinct.
package main

import (
	"fmt"
	"go/ast"
	"go/importer"
	"go/parser"
	"go/token"
	"go/types"
	"os"
	"sort"
	"strings"
)

func main() {
	if len(os.Args) != 2 {
		fmt.Fprintln(os.Stderr, "usage: oracle <file.go>")
		os.Exit(2)
	}
	fset := token.NewFileSet()
	file, err := parser.ParseFile(fset, os.Args[1], nil, 0)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	info := &types.Info{
		Uses:       map[*ast.Ident]types.Object{},
		Selections: map[*ast.SelectorExpr]*types.Selection{},
	}
	conf := types.Config{Importer: importer.Default(), FakeImportC: true}
	pkg, err := conf.Check("example.com/app", fset, []*ast.File{file}, info)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}

	type site struct {
		line int
		text string
	}
	var sites []site
	ast.Inspect(file, func(n ast.Node) bool {
		call, ok := n.(*ast.CallExpr)
		if !ok {
			return true
		}
		var fn *types.Func
		switch fun := call.Fun.(type) {
		case *ast.Ident:
			if f, ok := info.Uses[fun].(*types.Func); ok {
				fn = f
			}
		case *ast.SelectorExpr:
			if sel, ok := info.Selections[fun]; ok {
				if f, ok := sel.Obj().(*types.Func); ok {
					fn = f
				}
			}
		}
		if fn == nil || fn.Pkg() == nil || fn.Pkg().Path() != pkg.Path() {
			return true
		}
		id := pkg.Path() + "."
		if sig, ok := fn.Type().(*types.Signature); ok {
			if sig.Recv() != nil {
				recv := sig.Recv().Type()
				if ptr, isPtr := recv.(*types.Pointer); isPtr {
					recv = ptr.Elem()
				}
				if named, isNamed := recv.(*types.Named); isNamed {
					id += named.Obj().Name() + "."
				}
			}
		}
		id += fn.Name()
		sig := fn.Type().(*types.Signature)
		params := make([]string, 0, sig.Params().Len())
		for i := 0; i < sig.Params().Len(); i++ {
			name := sig.Params().At(i).Name()
			if name == "" {
				name = fmt.Sprintf("arg%d", i)
			}
			params = append(params, name)
		}
		line := fset.Position(call.Pos()).Line
		text := fmt.Sprintf("%d: %s params=%s results=%d", line, id, strings.Join(params, ","), sig.Results().Len())
		sites = append(sites, site{line, text})
		return true
	})
	sort.Slice(sites, func(i, j int) bool { return sites[i].line < sites[j].line })
	for _, s := range sites {
		fmt.Println(s.text)
	}
}
