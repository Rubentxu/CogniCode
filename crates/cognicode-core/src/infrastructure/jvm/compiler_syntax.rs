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
//! reader: the file is then unconfirmed, and stays a syntax error. So the
//! binary is probed when the reader is built, inside the very confinement a
//! compilation runs in: a launcher shim that resolves the real binary through
//! the caller's `HOME` (the shims of a version manager) is found on `PATH`
//! but cannot run there, and the reader reports it as unavailable with the
//! reason. The same holds for the run itself: a compiler that never started
//! says nothing about the file, and its silence never confirms one.
//!
//! The reader is asked only about the files the bundled grammar could not
//! read, so its cost is paid only there.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::application::ingest::independent_syntax::IndependentSyntaxReader;
use crate::domain::value_objects::Language;

/// How long one compilation may take before it is abandoned.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

/// How long the probe of a compiler may take before it is abandoned.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// How much of the output of one compilation is read.
const MAX_OUTPUT_BYTES: u64 = 32 * 1024 * 1024;

/// The exit code a shell reports for a program it found but could not execute.
const EXIT_CANNOT_EXECUTE: i32 = 126;

/// The exit code a shell reports for a program it could not find.
const EXIT_NOT_FOUND: i32 = 127;

/// Reads Java and Kotlin with the compiler of the language.
///
/// The reader confirms a file only when the compiler of its language parsed
/// it. A language whose compiler is not installed, or cannot run in the
/// confinement of the reader, is never confirmed.
#[derive(Debug, Clone)]
pub struct CompilerSyntaxReader {
    /// The `javac` that answered the probe, or why there is none.
    javac: Result<PathBuf, String>,
    /// The `kotlinc` that answered the probe, or why there is none.
    kotlinc: Result<PathBuf, String>,
    timeout: Duration,
}

impl Default for CompilerSyntaxReader {
    /// A reader with no compiler at all: it confirms nothing.
    fn default() -> Self {
        Self {
            javac: Err("no `javac` was configured".to_string()),
            kotlinc: Err("no `kotlinc` was configured".to_string()),
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

impl CompilerSyntaxReader {
    /// Use the `javac` and `kotlinc` binaries on `PATH`.
    ///
    /// Each binary is probed inside the confinement a compilation runs in, so
    /// the reader knows which of them can really answer here.
    pub fn from_path() -> Self {
        Self::from_search_path(std::env::var_os("PATH"))
    }

    /// Use the binaries of a search path, probing each of them.
    fn from_search_path(search_path: Option<OsString>) -> Self {
        Self {
            javac: resolve("javac", find_on_path("javac", search_path.clone())),
            kotlinc: resolve("kotlinc", find_on_path("kotlinc", search_path)),
            timeout: DEFAULT_TIMEOUT,
        }
    }

    /// Use a specific `javac`, for a build whose Java is not on `PATH`.
    ///
    /// The binary is probed like one found on `PATH`: one that cannot run in
    /// the confinement of the reader is reported as unavailable with the
    /// reason.
    pub fn with_javac(mut self, javac: PathBuf) -> Self {
        self.javac = resolve("javac", Some(javac));
        self
    }

    /// Use a specific `kotlinc`, for a build whose Kotlin is not on `PATH`.
    ///
    /// The binary is probed like one found on `PATH`: one that cannot run in
    /// the confinement of the reader is reported as unavailable with the
    /// reason.
    pub fn with_kotlinc(mut self, kotlinc: PathBuf) -> Self {
        self.kotlinc = resolve("kotlinc", Some(kotlinc));
        self
    }

    /// Bound the time one compilation may take.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Whether the reader has a compiler for `language` that can answer.
    ///
    /// A language without one is never confirmed, so a caller that wants to
    /// say so can ask before it asks the reader.
    pub fn reads(&self, language: Language) -> bool {
        match language {
            Language::Java => self.javac.is_ok(),
            Language::Kotlin => self.kotlinc.is_ok(),
            _ => false,
        }
    }

    /// Why the compiler of `language` cannot be used, or `None` when it can.
    pub fn unavailable_reason(&self, language: Language) -> Option<&str> {
        match language {
            Language::Java => self.javac.as_ref().err().map(String::as_str),
            Language::Kotlin => self.kotlinc.as_ref().err().map(String::as_str),
            _ => Some("the language has no compiler reader"),
        }
    }
}

impl IndependentSyntaxReader for CompilerSyntaxReader {
    fn accepts(&self, language: Language, path: &str, source: &str) -> bool {
        match language {
            Language::Java => self
                .javac
                .as_deref()
                .is_ok_and(|javac| java_accepts(javac, path, source, self.timeout)),
            Language::Kotlin => self
                .kotlinc
                .as_deref()
                .is_ok_and(|kotlinc| kotlin_accepts(kotlinc, path, source, self.timeout)),
            _ => false,
        }
    }
}

/// The binary of a language, when it can answer in the confinement.
///
/// A binary that is there but cannot run there is not a binary of the
/// language: the reason it gives is the one the reader reports.
fn resolve(name: &str, binary: Option<PathBuf>) -> Result<PathBuf, String> {
    let Some(binary) = binary else {
        return Err(format!("`{name}` binary not found on PATH"));
    };
    match probe(&binary) {
        Ok(()) => Ok(binary),
        Err(reason) => Err(format!(
            "`{}` cannot run in the confined environment ({reason}); \
             it must be a real binary, not a launcher that needs the caller's PATH or HOME",
            binary.display()
        )),
    }
}

/// Ask the binary for its version inside the confinement a compilation runs in.
fn probe(binary: &Path) -> Result<(), String> {
    let scratch = tempfile::tempdir()
        .map_err(|error| format!("cannot create the scratch directory: {error}"))?;
    let mut command = Command::new(binary);
    command.arg("-version");
    match run_bounded(command, scratch.path(), PROBE_TIMEOUT) {
        Some(run) if run.succeeded() => Ok(()),
        Some(run) if !run.executed() => {
            Err(format!("it could not be executed ({})", run.outcome()))
        }
        Some(run) => Err(format!("it answered with {}", run.outcome())),
        None => Err("it did not answer".to_string()),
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
    match run_bounded(command, scratch.path(), timeout) {
        // A compiler that never ran says nothing about the file.
        Some(run) if !run.executed() => false,
        Some(run) => run.succeeded(),
        None => false,
    }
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
    if !run.executed() {
        return false;
    }
    !run.lines().any(|line| line.contains("error: [SYNTAX]"))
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
    /// The exit code of the process, when it exited on its own.
    code: Option<i32>,
    /// What it wrote to its error stream.
    stderr: String,
    /// What it wrote to its output stream.
    stdout: String,
}

impl Run {
    /// Whether the process finished successfully.
    fn succeeded(&self) -> bool {
        self.code == Some(0)
    }

    /// Whether the program actually ran.
    ///
    /// A shell reports `126` for a program it found but could not execute,
    /// and `127` for one it could not find: neither ran, and neither says
    /// anything about the file.
    fn executed(&self) -> bool {
        !matches!(self.code, Some(EXIT_CANNOT_EXECUTE) | Some(EXIT_NOT_FOUND))
    }

    /// Every line the compiler wrote, on either stream.
    fn lines(&self) -> impl Iterator<Item = &str> {
        self.stderr.lines().chain(self.stdout.lines())
    }

    /// How the run ended, in words.
    fn outcome(&self) -> String {
        match self.code {
            Some(code) => format!("exit code {code}"),
            None => "a signal".to_string(),
        }
    }
}

/// Runs `command` in `scratch`, and gives up on it after `timeout`.
///
/// The environment is kept, because the compiler of a JVM language needs the
/// `PATH` that holds its own runtime, but `HOME` points at the scratch
/// directory and the working directory is the scratch directory too, so no
/// configuration of the host is read.
///
/// `None` means the compiler did not answer: it could not be started, it did
/// not finish in time, or it could not be executed. A compiler that did not
/// answer says nothing about the file, so the caller must not read its
/// silence as a verdict.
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
    Some(Run {
        code: status.code(),
        stderr: stderr.join().unwrap_or_default(),
        stdout: stdout.join().unwrap_or_default(),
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
        assert!(!reader.reads(Language::Java));
        assert!(!reader.reads(Language::Kotlin));
    }

    #[test]
    fn a_language_without_a_compiler_is_never_confirmed() {
        let reader =
            CompilerSyntaxReader::default().with_javac(PathBuf::from("/nonexistent/javac"));
        assert!(!reader.accepts(Language::Kotlin, "Demo.kt", "class Demo\n"));
        assert!(!reader.reads(Language::Java));
    }

    #[test]
    fn the_decision_is_the_readers_own() {
        let reader = ScriptedReader(true);
        assert!(reader.accepts(Language::Java, "Demo.java", "class Demo {}\n"));
    }

    /// Writes an executable script in `dir` and returns its path.
    #[cfg(unix)]
    fn executable(dir: &Path, name: &str, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// A launcher like the one a version manager puts on `PATH`: it resolves
    /// the real binary through the caller's `HOME`, which the confinement
    /// does not carry.
    #[cfg(unix)]
    fn launcher_that_needs_the_caller_home(dir: &Path) -> PathBuf {
        executable(
            dir,
            "launcher",
            "#!/bin/sh\n[ -f \"$HOME/.tool-versions\" ] || { echo 'No version is set' >&2; exit 126; }\necho 'real compiler 1.0'\n",
        )
    }

    /// A compiler that answers the probe and then reads the file it is given.
    #[cfg(unix)]
    fn compiler(dir: &Path, name: &str, diagnostic: &str) -> PathBuf {
        executable(
            dir,
            name,
            &format!(
                "#!/bin/sh\n[ \"$1\" = \"-version\" ] && exit 0\nfor last do :; done\ncase \"$last\" in\n*Broken*) echo \"$last:1:1: {diagnostic}\" >&2; exit 1;;\nesac\nexit 0\n"
            ),
        )
    }

    #[cfg(unix)]
    #[test]
    fn a_launcher_that_cannot_run_in_the_confinement_is_unavailable_with_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = launcher_that_needs_the_caller_home(dir.path());
        let reader = CompilerSyntaxReader::default().with_kotlinc(launcher.clone());

        assert!(!reader.reads(Language::Kotlin));
        let reason = reader.unavailable_reason(Language::Kotlin).unwrap();
        assert!(reason.contains(&launcher.display().to_string()), "{reason}");
        assert!(reason.contains("confined environment"), "{reason}");
    }

    #[cfg(unix)]
    #[test]
    fn a_launcher_found_on_the_search_path_is_unavailable_not_a_reader() {
        let dir = tempfile::tempdir().unwrap();
        launcher_that_needs_the_caller_home(dir.path());
        let reader =
            CompilerSyntaxReader::from_search_path(Some(dir.path().as_os_str().to_owned()));

        assert!(!reader.reads(Language::Kotlin));
        assert!(reader.unavailable_reason(Language::Kotlin).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn a_compiler_that_answers_decides_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let kotlinc = compiler(
            dir.path(),
            "kotlinc",
            "error: [SYNTAX] expecting a declaration",
        );
        let reader = CompilerSyntaxReader::default().with_kotlinc(kotlinc);

        assert!(reader.reads(Language::Kotlin));
        assert!(reader.accepts(Language::Kotlin, "Demo.kt", "class Demo\n"));
        assert!(!reader.accepts(Language::Kotlin, "Broken.kt", "class Broken {\n"));
    }

    #[cfg(unix)]
    #[test]
    fn a_compiler_that_never_started_confirms_nothing() {
        let dir = tempfile::tempdir().unwrap();
        // It answers the probe and then cannot be executed: the silence of a
        // compiler that never ran is not a verdict.
        let kotlinc = executable(
            dir.path(),
            "kotlinc",
            "#!/bin/sh\n[ \"$1\" = \"-version\" ] && exit 0\nexit 126\n",
        );
        let reader = CompilerSyntaxReader::default().with_kotlinc(kotlinc);

        assert!(reader.reads(Language::Kotlin));
        assert!(!reader.accepts(Language::Kotlin, "Demo.kt", "class Demo\n"));
    }
}
