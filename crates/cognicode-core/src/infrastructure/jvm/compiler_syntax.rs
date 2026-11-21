//! The independent reader of Java and Kotlin: the compiler of each language.
//!
//! The bundled grammars read Java and Kotlin with tree-sitter, and some
//! valid code ends in an `ERROR` node. Telling such a file from a broken one
//! needs a reader that is not the grammar, and for these two languages that
//! reader is their compiler: it parses the file, and only the parser's
//! verdict is about the syntax.
//!
//! What the compiler says about *resolution* — an unresolved symbol, a missing
//! dependency, an `expect` whose module has no `actual` — is not a verdict
//! about the syntax, so it does not decide the file. The Java compiler is
//! asked to stop right after it has parsed
//! (`-XDshould-stop.ifNoError=PARSE`); the Kotlin compiler names the family
//! of every diagnostic (`-Xrender-internal-diagnostic-names`), and only a
//! `SYNTAX` one is about the syntax.
//!
//! A compiler that is not installed, cannot run, or does not answer is not a
//! reader: the file is then unconfirmed, and stays a syntax error. The reader
//! is asked only about the files the bundled grammar could not read, so its
//! cost is paid only there.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::application::ingest::independent_syntax::IndependentSyntaxReader;
use crate::domain::value_objects::Language;

/// How long one compilation may take before it is abandoned.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

/// How much of the output of one compilation is read.
const MAX_OUTPUT_BYTES: u64 = 32 * 1024 * 1024;

/// Reads Java and Kotlin with the compiler of the language.
///
/// The reader confirms a file only when the compiler of its language parsed
/// it. A language whose compiler is not installed is never confirmed.
#[derive(Debug, Clone, Default)]
pub struct CompilerSyntaxReader {
    javac: Option<PathBuf>,
    kotlinc: Option<PathBuf>,
    timeout: Duration,
}

impl CompilerSyntaxReader {
    /// Use the `javac` and `kotlinc` binaries on `PATH`.
    ///
    /// Nothing is run here: the compiler of a language is started only when
    /// a file of that language has to be judged.
    pub fn from_path() -> Self {
        Self {
            javac: find_on_path("javac", std::env::var_os("PATH")),
            kotlinc: find_on_path("kotlinc", std::env::var_os("PATH")),
            timeout: DEFAULT_TIMEOUT,
        }
    }

    /// Use a specific `javac`, for a build whose Java is not on `PATH`.
    pub fn with_javac(mut self, javac: PathBuf) -> Self {
        self.javac = Some(javac);
        self
    }

    /// Use a specific `kotlinc`, for a build whose Kotlin is not on `PATH`.
    pub fn with_kotlinc(mut self, kotlinc: PathBuf) -> Self {
        self.kotlinc = Some(kotlinc);
        self
    }

    /// Bound the time one compilation may take.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Whether the reader has a compiler for `language`.
    ///
    /// A language without one is never confirmed, so a caller that wants to
    /// say so can ask before it asks the reader.
    pub fn reads(&self, language: Language) -> bool {
        match language {
            Language::Java => self.javac.is_some(),
            Language::Kotlin => self.kotlinc.is_some(),
            _ => false,
        }
    }
}

impl IndependentSyntaxReader for CompilerSyntaxReader {
    fn accepts(&self, language: Language, path: &str, source: &str) -> bool {
        match language {
            Language::Java => self
                .javac
                .as_deref()
                .is_some_and(|javac| java_accepts(javac, path, source, self.timeout)),
            Language::Kotlin => self
                .kotlinc
                .as_deref()
                .is_some_and(|kotlinc| kotlin_accepts(kotlinc, path, source, self.timeout)),
            _ => false,
        }
    }
}

/// Whether the Java compiler parsed `source`.
///
/// `-XDshould-stop.ifNoError=PARSE` stops the compiler right after it has
/// parsed the file, so what it answers is the parser's: a symbol it cannot
/// resolve or a dependency it cannot find is the resolver's business, not a
/// fault of the syntax.
fn java_accepts(javac: &Path, path: &str, source: &str, timeout: Duration) -> bool {
    let Ok(scratch) = tempfile::tempdir() else {
        return false;
    };
    let Some(file) = materialize(scratch.path(), path, source, "java") else {
        return false;
    };
    let classes = scratch.path().join("classes");
    let _ = std::fs::create_dir_all(&classes);
    let mut command = Command::new(javac);
    command
        .arg("-XDshould-stop.ifNoError=PARSE")
        .arg("-d")
        .arg(&classes)
        .arg(&file);
    run_bounded(command, scratch.path(), timeout).is_some_and(|run| run.success)
}

/// Whether the Kotlin compiler parsed `source`.
///
/// The Kotlin compiler parses every file it is given and then resolves it, so
/// it answers about both. `-Xrender-internal-diagnostic-names` names the
/// family of every diagnostic, and only a `SYNTAX` one is about the syntax:
/// an unresolved reference or an `expect` whose module has no `actual` says
/// nothing about how the file is written.
fn kotlin_accepts(kotlinc: &Path, path: &str, source: &str, timeout: Duration) -> bool {
    let Ok(scratch) = tempfile::tempdir() else {
        return false;
    };
    let Some(file) = materialize(scratch.path(), path, source, "kt") else {
        return false;
    };
    let classes = scratch.path().join("classes");
    let _ = std::fs::create_dir_all(&classes);
    let mut command = Command::new(kotlinc);
    command
        .arg("-Xrender-internal-diagnostic-names")
        .arg("-Xmulti-platform")
        .arg("-d")
        .arg(&classes)
        .arg(&file);
    let Some(run) = run_bounded(command, scratch.path(), timeout) else {
        return false;
    };
    !run.stderr
        .lines()
        .any(|line| line.contains("error: [SYNTAX]"))
}

/// Writes `source` as a file of the language, named after the path it had.
///
/// The name matters: the Java compiler requires the file that declares a
/// public class to be named after it, and a file that cannot be laid out
/// cannot be judged.
fn materialize(dir: &Path, path: &str, source: &str, extension: &str) -> Option<PathBuf> {
    let name = Path::new(path).file_stem()?.to_str()?;
    let file = dir.join(format!("{name}.{extension}"));
    std::fs::write(&file, source).ok()?;
    Some(file)
}

/// What one bounded run of a compiler answered.
struct Run {
    /// Whether the process exited successfully.
    success: bool,
    /// What it wrote to its error stream.
    stderr: String,
}

/// Runs `command` in `scratch`, and gives up on it after `timeout`.
///
/// The environment is kept, because the compiler of a JVM language needs the
/// `PATH` that holds its own runtime, but `HOME` points at the scratch
/// directory, so no configuration of the host is read.
fn run_bounded(mut command: Command, scratch: &Path, timeout: Duration) -> Option<Run> {
    let mut child = command
        .env("HOME", scratch)
        .current_dir(scratch)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return None,
        }
    };
    let _ = stdout.join();
    Some(Run {
        success: status.success(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

/// Reads a stream of a child process, up to its bound.
fn drain<R: Read + Send + 'static>(stream: Option<R>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(stream) = stream {
            let _ = stream.take(MAX_OUTPUT_BYTES).read_to_string(&mut text);
        }
        text
    })
}

/// The first `name` in the search path that is a file.
fn find_on_path(name: &str, search_path: Option<OsString>) -> Option<PathBuf> {
    std::env::split_paths(&search_path?)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader that answers as told, to test the decision without a
    /// toolchain.
    struct ScriptedReader(bool);

    impl IndependentSyntaxReader for ScriptedReader {
        fn accepts(&self, _language: Language, _path: &str, _source: &str) -> bool {
            self.0
        }
    }

    #[test]
    fn a_reader_without_a_compiler_confirms_nothing() {
        let reader = CompilerSyntaxReader::default();
        assert!(!reader.accepts(Language::Java, "Demo.java", "class Demo {}\n"));
        assert!(!reader.accepts(Language::Kotlin, "Demo.kt", "class Demo\n"));
    }

    #[test]
    fn a_language_without_a_compiler_is_never_confirmed() {
        let reader =
            CompilerSyntaxReader::default().with_javac(PathBuf::from("/nonexistent/javac"));
        assert!(!reader.accepts(Language::Kotlin, "Demo.kt", "class Demo\n"));
    }

    #[test]
    fn the_decision_is_the_readers_own() {
        let reader = ScriptedReader(true);
        assert!(reader.accepts(Language::Java, "Demo.java", "class Demo {}\n"));
    }
}
