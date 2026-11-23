//! The adapters of the languages the JVM compiles.
//!
//! Java and Kotlin have no reader in process: the compiler of each language
//! is the authority on its own syntax, so it is the reader this layer brings.

pub mod compiler_syntax;

pub use compiler_syntax::CompilerSyntaxReader;
