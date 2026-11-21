//! A reader of `package.json`: the DECLARED layer of an npm workspace.
//!
//! Reading a manifest is a pure function of its bytes. It resolves nothing
//! and asks npm nothing: a spec it does not understand is kept as it was
//! written, and the reconciler decides what it means.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

/// Why a manifest could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NpmManifestError {
    /// The bytes are not UTF-8 JSON.
    #[error("package.json is not valid JSON: {0}")]
    Json(String),
}

/// A manifest of an npm package: `package.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NpmManifest {
    /// The package name, when the manifest states one.
    pub name: Option<String>,
    /// The package version, when the manifest states one.
    pub version: Option<String>,
    /// The workspace globs, when the manifest is the root of a workspace.
    pub workspaces: Vec<String>,
    /// The dependencies the manifest declares, sorted by name.
    pub dependencies: Vec<NpmDeclaration>,
}

/// One dependency declaration of an npm manifest, as the manifest writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NpmDeclaration {
    /// The name the dependent's code requires.
    pub name: String,
    /// The spec: a version range, a `file:` path, a git URL, a tag or an
    /// alias.
    pub spec: String,
    /// Whether the declaration is a development-only one.
    pub development: bool,
    /// Whether the declaration is optional.
    pub optional: bool,
}

impl NpmManifest {
    /// Reads a manifest from its bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self, NpmManifestError> {
        let text = std::str::from_utf8(bytes)
            .map_err(|error| NpmManifestError::Json(error.to_string()))?;
        let document: Value = serde_json::from_str(text)
            .map_err(|error| NpmManifestError::Json(error.to_string()))?;
        Ok(Self {
            name: string_of(&document, "name"),
            version: string_of(&document, "version"),
            workspaces: workspaces_of(&document),
            dependencies: declarations_of(&document),
        })
    }

    /// Whether the manifest names a package: a member of the workspace.
    pub fn is_package(&self) -> bool {
        self.name.is_some() && self.version.is_some()
    }
}

fn string_of(document: &Value, key: &str) -> Option<String> {
    document
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The workspace globs of a manifest, in the form npm accepts them: an array
/// of globs or the `packages` array of the object form.
fn workspaces_of(document: &Value) -> Vec<String> {
    match document.get("workspaces") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        Some(Value::Object(object)) => object
            .get("packages")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The declarations of a manifest.
///
/// npm gives the production dependencies the precedence over the optional
/// ones and the development ones: a name in `dependencies` is a production
/// dependency even when it is also listed as optional, and a name only in
/// `devDependencies` is a development dependency.
fn declarations_of(document: &Value) -> Vec<NpmDeclaration> {
    let production = table_of(document, "dependencies");
    let development = table_of(document, "devDependencies");
    let optional = table_of(document, "optionalDependencies");
    let mut names: BTreeSet<&String> = BTreeSet::new();
    names.extend(production.keys());
    names.extend(development.keys());
    names.extend(optional.keys());
    names
        .into_iter()
        .map(|name| {
            let spec = production
                .get(name)
                .or_else(|| optional.get(name))
                .or_else(|| development.get(name))
                .cloned()
                .unwrap_or_default();
            let is_optional = optional.contains_key(name);
            let is_development = !production.contains_key(name)
                && !optional.contains_key(name)
                && development.contains_key(name);
            NpmDeclaration {
                name: name.clone(),
                spec,
                development: is_development,
                optional: is_optional,
            }
        })
        .collect()
}

/// One table of the manifest: a name and the spec it declares.
fn table_of(document: &Value, key: &str) -> BTreeMap<String, String> {
    let Some(Value::Object(table)) = document.get(key) else {
        return BTreeMap::new();
    };
    table
        .iter()
        .filter_map(|(name, spec)| {
            let spec = spec.as_str()?;
            Some((name.clone(), spec.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"{
        "name": "@fixture/a",
        "version": "1.0.0",
        "workspaces": ["packages/*"],
        "dependencies": { "@fixture/b": "^1.2.0", "is-number": "^7.0.0" },
        "devDependencies": { "is-odd": "^3.0.1" },
        "optionalDependencies": { "fsevents": "^2.3.0" }
    }"#;

    #[test]
    fn a_manifest_states_its_name_version_and_workspaces() {
        let manifest = NpmManifest::parse(MANIFEST.as_bytes()).expect("a valid manifest");

        assert_eq!(manifest.name.as_deref(), Some("@fixture/a"));
        assert_eq!(manifest.version.as_deref(), Some("1.0.0"));
        assert_eq!(manifest.workspaces, vec!["packages/*"]);
        assert!(manifest.is_package());
    }

    #[test]
    fn every_table_of_declarations_is_read_with_its_kind() {
        let manifest = NpmManifest::parse(MANIFEST.as_bytes()).expect("a valid manifest");

        let names: Vec<&str> = manifest
            .dependencies
            .iter()
            .map(|declaration| declaration.name.as_str())
            .collect();
        assert_eq!(names, vec!["@fixture/b", "fsevents", "is-number", "is-odd"]);
        let by_name = |name: &str| {
            manifest
                .dependencies
                .iter()
                .find(|declaration| declaration.name == name)
                .expect("the declaration")
        };
        assert!(!by_name("is-number").development);
        assert!(by_name("is-odd").development);
        assert!(by_name("fsevents").optional);
        assert_eq!(by_name("@fixture/b").spec, "^1.2.0");
    }

    #[test]
    fn a_production_dependency_wins_over_a_development_one_of_the_same_name() {
        let manifest = NpmManifest::parse(
            br#"{"name":"a","version":"1.0.0","dependencies":{"x":"1"},"devDependencies":{"x":"2"}}"#,
        )
        .expect("a valid manifest");

        let declaration = &manifest.dependencies[0];
        assert_eq!(declaration.spec, "1");
        assert!(!declaration.development);
    }

    #[test]
    fn a_manifest_that_is_not_json_is_an_error_not_an_empty_one() {
        assert!(matches!(
            NpmManifest::parse(b"{ not json"),
            Err(NpmManifestError::Json(_))
        ));
    }

    #[test]
    fn a_manifest_without_a_name_is_not_a_package() {
        let manifest = NpmManifest::parse(br#"{"private":true}"#).expect("a valid manifest");
        assert!(!manifest.is_package());
    }
}
