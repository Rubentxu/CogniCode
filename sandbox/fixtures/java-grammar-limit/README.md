# java-grammar-limit

A valid Java file the bundled grammar cannot read.

`NulByte.java` holds a string literal with a raw NUL byte in it, the shape a
fuzzed payload leaves behind. The bundled grammar (`tree-sitter-java` 0.23.5)
faults on the literal and recovers around the fault.

The Java compiler (`javac` 21.0.13) compiles the file with no error, so the
file is valid code and the fault belongs to the grammar. The independent reader
of the product — the compiler of the language — is what decides it: the file is
reported as a `GrammarLimit` gap, never as a syntax error.

The same literal written with the `\0` escape is read by the grammar: the limit
is the raw byte, not the character.
