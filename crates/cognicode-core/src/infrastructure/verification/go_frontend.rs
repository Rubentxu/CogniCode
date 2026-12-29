//! Go scalar frontend (AFV-12): `go/types` + `go/ssa` source → typed body.
//!
//! This provider is a thin driver around the Go helper program in
//! `crates/cognicode-core/go-frontend` (built separately with
//! `go build`; point `COGNICODE_GO_FRONTEND_BIN` or
//! [`GoScalarBodyProvider::new`] at the binary). The helper
//! type-checks one package of a snapshot with `go/types`, builds its
//! SSA form with `go/ssa`, and either lowers one free function into
//! the shared scalar IR (manifest vocabulary, converted here through
//! the same `ManifestBody::to_typed_body` path as AFV-03) or refuses
//! with a named gap. Nothing from the analyzed snapshot is executed:
//! loading type-checks and builds SSA only.
//!
//! Identity: the symbol is `<import-path>.<FuncName>` (split at the
//! last dot). The helper resolves it against the package scope of
//! exactly that import path in the snapshot; the returned body
//! carries the same qualified symbol, the function source digest and
//! per-file SHA-256 digests of the snapshot's compiled Go files, so a
//! changed snapshot cannot masquerade as the verified one.
//!
//! Gaps are honest: constructs outside `go-scalar-v1` (goroutines,
//! channels, calls, loops, maps/slices, floats, division, non-nil
//! multi-results, …) come back as [`ProviderError::Unsupported`] and
//! produce no body — hence no report and no coverage elevation.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;

use crate::application::modular_verification::{ManifestBody, ManifestParam};
use crate::domain::verification::port::{ProviderError, SourceFile, TypedBodyProvider};
use crate::domain::verification::profile::{GO_PROFILE_ID, go_target_for_triple};
use crate::domain::verification::types::{ScalarType, SourceSpan, TypedBody};

/// Environment variable naming the built Go frontend helper binary.
pub const GO_FRONTEND_ENV: &str = "COGNICODE_GO_FRONTEND_BIN";

static SNAPSHOT_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Provenance of one Go lowering, beyond what the typed body carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoTranslationMeta {
    /// Qualified symbol (`<import-path>.<FuncName>`).
    pub symbol: String,
    /// Package import path.
    pub package: String,
    /// Function name within the package.
    pub function: String,
    /// Go toolchain version the helper ran under (e.g. `go1.27.5`).
    pub go_version: String,
    /// `golang.org/x/tools` version inside the helper build.
    pub x_tools_version: String,
    /// Target GOOS the widths were modelled for.
    pub goos: String,
    /// Target GOARCH the widths were modelled for.
    pub goarch: String,
    /// Snapshot files (compiled Go files, snapshot-relative) with
    /// their SHA-256 digests — the snapshot identity evidence.
    pub files: Vec<(String, String)>,
    /// True when the function returns `(scalar, error)` and the
    /// error is nil on every return, so only the scalar is modelled.
    pub dropped_nil_error: bool,
    /// Narrowing conversions lowered under the value-preserving
    /// guard encoding (see the profile documentation).
    pub guarded_conversions: usize,
}

/// One file of the helper's snapshot identity list.
#[derive(Debug, Deserialize)]
struct HelperFile {
    path: String,
    sha256: String,
}

/// One parameter as emitted by the helper (`ty` is the IR scalar
/// type name, e.g. `i32`).
#[derive(Debug, Deserialize)]
struct HelperParam {
    name: String,
    ty: String,
    #[serde(default)]
    span: Option<SourceSpan>,
}

/// The helper's machine-readable refusal.
#[derive(Debug, Deserialize)]
struct HelperError {
    kind: String,
    message: String,
    #[serde(default)]
    file: String,
    #[serde(default)]
    line: u32,
    #[serde(default)]
    column: u32,
}

/// The helper's single JSON document.
#[derive(Debug, Deserialize)]
struct HelperOut {
    kind: String,
    #[serde(default)]
    symbol: String,
    #[serde(default)]
    package: String,
    #[serde(default)]
    function: String,
    #[serde(default)]
    go_version: String,
    #[serde(default)]
    x_tools_version: String,
    #[serde(default)]
    goos: String,
    #[serde(default)]
    goarch: String,
    #[serde(default)]
    files: Vec<HelperFile>,
    #[serde(default)]
    file: String,
    #[serde(default)]
    span: Option<SourceSpan>,
    #[serde(default)]
    body_digest: String,
    #[serde(default)]
    params: Vec<HelperParam>,
    #[serde(default)]
    return_type: String,
    #[serde(default)]
    dropped_nil_error: bool,
    #[serde(default)]
    guarded_conversions: usize,
    #[serde(default)]
    body: Vec<crate::application::modular_verification::ManifestStmt>,
    #[serde(default)]
    error: Option<HelperError>,
}

fn unsupported(
    file: &str,
    span: Option<SourceSpan>,
    construct: impl Into<String>,
) -> ProviderError {
    ProviderError::Unsupported {
        file: file.to_string(),
        span,
        construct: construct.into(),
    }
}

/// [`TypedBodyProvider`] for Go sources, driven by the external
/// `go/types`+`go/ssa` helper binary.
#[derive(Debug, Clone)]
pub struct GoScalarBodyProvider {
    helper_bin: PathBuf,
    target_triple: String,
    build_tags: Vec<String>,
}

impl GoScalarBodyProvider {
    /// Provider over the helper binary at `helper_bin`.
    #[must_use]
    pub fn new(helper_bin: impl Into<PathBuf>) -> Self {
        Self {
            helper_bin: helper_bin.into(),
            target_triple: "x86_64-unknown-linux-gnu".to_string(),
            build_tags: Vec::new(),
        }
    }

    /// Builder: Rust-style target triple whose GOOS/GOARCH the Go
    /// widths are modelled for (default `x86_64-unknown-linux-gnu`).
    #[must_use]
    pub fn with_target(mut self, target_triple: impl Into<String>) -> Self {
        self.target_triple = target_triple.into();
        self
    }

    /// Builder: build tags passed to the Go frontend (`go list -tags`).
    #[must_use]
    pub fn with_build_tags(mut self, tags: Vec<String>) -> Self {
        self.build_tags = tags;
        self
    }

    /// Provider locating the helper via [`GO_FRONTEND_ENV`], falling
    /// back to `cognicode-go-frontend` on `PATH`.
    ///
    /// # Errors
    /// [`ProviderError::Unsupported`] when neither names a helper —
    /// a loud gap, never a simulated Go verdict.
    pub fn from_env() -> Result<Self, ProviderError> {
        match std::env::var_os(GO_FRONTEND_ENV) {
            Some(bin) if !bin.is_empty() => Ok(Self::new(PathBuf::from(bin))),
            _ => Ok(Self::new("cognicode-go-frontend")),
        }
    }

    /// Load `symbol` (`<import-path>.<FuncName>`) and also return the
    /// translation provenance (versions, snapshot digests, flags).
    ///
    /// # Errors
    /// [`ProviderError`] when the helper is missing/fails, the symbol
    /// is not in the package, or the function is outside the profile.
    pub fn load_with_meta(
        &self,
        sources: &[SourceFile],
        symbol: &str,
    ) -> Result<(TypedBody, GoTranslationMeta), ProviderError> {
        let (package, function) = split_symbol(symbol)?;
        let dir = materialize_snapshot(sources, &package)?;
        let result = self.run_helper(&dir, &package, &function, symbol);
        let _ = std::fs::remove_dir_all(&dir);
        result
    }

    fn run_helper(
        &self,
        dir: &Path,
        package: &str,
        function: &str,
        symbol: &str,
    ) -> Result<(TypedBody, GoTranslationMeta), ProviderError> {
        let (goos, goarch) = go_target_for_triple(&self.target_triple);
        let mut cmd = Command::new(&self.helper_bin);
        cmd.arg("-dir")
            .arg(dir)
            .arg("-pkg")
            .arg(package)
            .arg("-func")
            .arg(function)
            .arg("-goos")
            .arg(&goos)
            .arg("-goarch")
            .arg(&goarch);
        if !self.build_tags.is_empty() {
            cmd.arg("-tags").arg(self.build_tags.join(","));
        }
        let output = cmd.output().map_err(|e| {
            unsupported(
                package,
                None,
                format!(
                    "go frontend helper `{}` could not run: {e} (build it with \
                     `go build` in crates/cognicode-core/go-frontend and set {GO_FRONTEND_ENV})",
                    self.helper_bin.display()
                ),
            )
        })?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let parsed: HelperOut = serde_json::from_str(&stdout).map_err(|e| {
            unsupported(
                package,
                None,
                format!(
                    "go frontend helper emitted unparseable output ({e}); stderr: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
            )
        })?;
        if parsed.kind == "error" {
            let err = parsed.error.unwrap_or(HelperError {
                kind: "unsupported".to_string(),
                message: "helper reported an error without detail".to_string(),
                file: String::new(),
                line: 0,
                column: 0,
            });
            return Err(map_helper_error(err, symbol));
        }
        if parsed.kind != "ok" {
            return Err(unsupported(
                package,
                None,
                format!("go frontend helper returned unknown kind `{}`", parsed.kind),
            ));
        }
        if parsed.symbol != symbol {
            return Err(unsupported(
                package,
                None,
                format!(
                    "go frontend identity mismatch: requested `{symbol}`, helper lowered `{}`",
                    parsed.symbol
                ),
            ));
        }
        let scalar = |name: &str| -> Result<ScalarType, ProviderError> {
            serde_json::from_value(serde_json::Value::String(name.to_string())).map_err(|e| {
                unsupported(
                    package,
                    None,
                    format!("unknown IR scalar type `{name}`: {e}"),
                )
            })
        };
        let mut params = Vec::with_capacity(parsed.params.len());
        for p in &parsed.params {
            params.push(ManifestParam {
                name: p.name.clone(),
                ty: scalar(&p.ty)?,
            });
        }
        let manifest = ManifestBody {
            symbol: parsed.symbol.clone(),
            file: parsed.file.clone(),
            params,
            self_fields: Vec::new(),
            return_type: scalar(&parsed.return_type)?,
            body: parsed.body.clone(),
        };
        let mut body = manifest.to_typed_body();
        body.profile = GO_PROFILE_ID.to_string();
        if let Some(span) = &parsed.span {
            body.span = span.clone();
            body.file = span.file.clone();
        }
        if !parsed.body_digest.is_empty() {
            body.body_digest = parsed.body_digest.clone();
        }
        for (param, helper_param) in body.params.iter_mut().zip(parsed.params.iter()) {
            if let Some(span) = &helper_param.span {
                param.span = span.clone();
            }
        }
        let meta = GoTranslationMeta {
            symbol: parsed.symbol.clone(),
            package: parsed.package.clone(),
            function: parsed.function.clone(),
            go_version: parsed.go_version.clone(),
            x_tools_version: parsed.x_tools_version.clone(),
            goos: parsed.goos.clone(),
            goarch: parsed.goarch.clone(),
            files: parsed
                .files
                .iter()
                .map(|f| (f.path.clone(), f.sha256.clone()))
                .collect(),
            dropped_nil_error: parsed.dropped_nil_error,
            guarded_conversions: parsed.guarded_conversions,
        };
        Ok((body, meta))
    }
}

impl Default for GoScalarBodyProvider {
    fn default() -> Self {
        Self::new("cognicode-go-frontend")
    }
}

fn split_symbol(symbol: &str) -> Result<(String, String), ProviderError> {
    match symbol.rsplit_once('.') {
        Some((package, function)) if !package.is_empty() && !function.is_empty() => {
            Ok((package.to_string(), function.to_string()))
        }
        _ => Err(ProviderError::NotFound {
            symbol: symbol.to_string(),
        }),
    }
}

fn map_helper_error(err: HelperError, symbol: &str) -> ProviderError {
    match err.kind.as_str() {
        "not_found" => ProviderError::NotFound {
            symbol: symbol.to_string(),
        },
        "ambiguous" => ProviderError::Ambiguous {
            symbol: symbol.to_string(),
            candidates: vec![err.message],
        },
        "parse" => ProviderError::Parse {
            file: if err.file.is_empty() {
                symbol.to_string()
            } else {
                err.file.clone()
            },
            message: err.message,
        },
        _ => {
            let span = if err.line > 0 {
                Some(SourceSpan {
                    file: err.file.clone(),
                    start_line: err.line,
                    start_column: err.column,
                    end_line: err.line,
                    end_column: err.column,
                })
            } else {
                None
            };
            unsupported(
                if err.file.is_empty() {
                    symbol
                } else {
                    &err.file
                },
                span,
                err.message,
            )
        }
    }
}

/// Write the in-memory sources to a fresh snapshot directory the Go
/// toolchain can load. Paths are treated as snapshot-relative;
/// absolute or parent components are dropped to their file name so a
/// hostile path cannot escape the temp dir. A `go.mod` is synthesized
/// for the requested package when the sources carry none.
fn materialize_snapshot(sources: &[SourceFile], package: &str) -> Result<PathBuf, ProviderError> {
    let n = SNAPSHOT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("cognicode-go370-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| {
        unsupported(
            package,
            None,
            format!("cannot create snapshot temp dir: {e}"),
        )
    })?;
    let mut has_go_mod = false;
    for source in sources {
        let rel = sanitize_rel_path(&source.path);
        if rel.file_name().is_some_and(|n| n == "go.mod")
            && rel.parent().is_none_or(|p| p.as_os_str().is_empty())
        {
            has_go_mod = true;
        }
        let dest = dir.join(&rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                unsupported(package, None, format!("cannot create snapshot subdir: {e}"))
            })?;
        }
        std::fs::write(&dest, &source.text).map_err(|e| {
            unsupported(
                package,
                None,
                format!("cannot write snapshot file {}: {e}", rel.display()),
            )
        })?;
    }
    if !has_go_mod {
        let go_mod = dir.join("go.mod");
        std::fs::write(&go_mod, format!("module {package}\n\ngo 1.27\n")).map_err(|e| {
            unsupported(
                package,
                None,
                format!("cannot write synthesized go.mod: {e}"),
            )
        })?;
    }
    Ok(dir)
}

fn sanitize_rel_path(path: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for component in Path::new(path).components() {
        if let std::path::Component::Normal(part) = component {
            out.push(part);
        }
    }
    if out.as_os_str().is_empty() {
        out.push("source.go");
    }
    out
}

impl TypedBodyProvider for GoScalarBodyProvider {
    fn load(&self, sources: &[SourceFile], symbol: &str) -> Result<TypedBody, ProviderError> {
        Ok(self.load_with_meta(sources, symbol)?.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbol_splits_at_last_dot() {
        assert_eq!(
            split_symbol("example.com/corpus.Step").unwrap(),
            ("example.com/corpus".to_string(), "Step".to_string())
        );
        assert!(split_symbol("Step").is_err());
        assert!(split_symbol(".Step").is_err());
        assert!(split_symbol("pkg.").is_err());
    }

    #[test]
    fn missing_helper_is_a_loud_gap() {
        let provider = GoScalarBodyProvider::new("/nonexistent/cognicode-go-frontend-370");
        let err = provider
            .load(
                &[SourceFile {
                    path: "a.go".to_string(),
                    text: "package a\n".to_string(),
                }],
                "example.com/a.F",
            )
            .expect_err("missing helper must refuse");
        match err {
            ProviderError::Unsupported { construct, .. } => {
                assert!(construct.contains("could not run"), "{construct}");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
}
