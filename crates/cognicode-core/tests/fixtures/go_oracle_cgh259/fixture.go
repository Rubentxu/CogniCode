package app

// Fixture for CGH-259: two homonym methods (A.RunQuery, B.RunQuery) with the
// same bare name but different receivers, plus a free helper. The Go compiler
// front end (go/types) is the independent resolution oracle: it decides which
// declaration each call site binds to. The Rust producer mirrors these
// statements as observations; only the resolution (contextual identity +
// parameter names) is taken from the oracle.

type DB struct{}

func (db *DB) Query(q string) {}

type Request struct{}

func (r *Request) FormValue(k string) string { return "" }

type A struct{ db *DB }

func (a *A) RunQuery(q string) { a.db.Query("SELECT * FROM t WHERE x=" + q) }

type B struct{ db *DB }

func (b *B) RunQuery(q string) string { return q }

func addPrefix(s string) string { return "p:" + s }

func HandlerA(r *Request, a *A) {
	in := r.FormValue("q")
	q := addPrefix(in)
	a.RunQuery(q)
}

func HandlerB(r *Request, b *B) {
	in := r.FormValue("q")
	q := addPrefix(in)
	_ = b.RunQuery(q)
}
