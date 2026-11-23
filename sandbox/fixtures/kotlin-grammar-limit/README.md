# kotlin-grammar-limit

A valid Kotlin file the bundled grammar cannot read.

`ExpectConstructor.kt` is the shape a Kotlin Multiplatform library writes: an
`expect` class without a body, whose members are declared at class level. The
bundled grammar (`tree-sitter-kotlin-sg` 0.4.1) faults on it, at the
constructor, and recovers around the fault. Six of the 327 Kotlin files of
okio have this shape, and all six fault the same way.

The Kotlin compiler (`kotlinc` 2.5.0-RC) parses the file without a syntax
error. What it reports is the module structure — an `expect` whose module has
no `actual` — and that is the resolver's business, not a fault of the syntax.
The independent reader of the product, the compiler of the language, is what
decides: the file is reported as a `GrammarLimit` gap, never as a syntax error.

The file is valid Kotlin: okio compiles it, with the `actual` that its
multiplatform build supplies.
