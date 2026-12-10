//! A reader of `package-lock.json`: the RESOLVED layer of an npm workspace.
//!
//! Reading a lockfile is a pure function of its bytes. It installs nothing,
//! resolves nothing, downloads nothing and shells out to nothing; what it
//! cannot say (the features of a package, the kind of an edge between two
//! packages that are not members) is absent from the model rather than
//! guessed.
//!
//! The lockfile is a map of *paths*: the root project (`""`), the workspace
//! projects (`packages/a`) and the installations under `node_modules`
//! (`node_modules/is-number`, and the nested
//! `node_modules/is-odd/node_modules/is-number`). An installation that is a
//! link points at the project it links to, and this reader takes the name,
//! the version and the dependencies of that project for it.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::domain::dependency_inventory::source::PackageSource;

/// Why a lockfile could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NpmLockError {
    /// The bytes are not UTF-8 JSON.
    #[error("package-lock.json is not valid JSON: {0}")]
    Json(String),
    /// The lockfile has no `packages` table: its format is not one this
    /// reader covers.
    #[error("package-lock.json has no `packages` table")]
    NoPackages,
}

/// A parsed `package-lock.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NpmLock {
    /// The lockfile format version.
    pub format_version: Option<i64>,
    /// The entries of the lockfile, sorted by their path in the tree.
    pub entries: Vec<NpmLockEntry>,
}

/// One entry of the lockfile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NpmLockEntry {
    /// Its path in the tree: `""` for the root project, `node_modules/is-number`
    /// for an installation and `packages/a` for a workspace project.
    pub path: String,
    /// The package name.
    pub name: Option<String>,
    /// The package version.
    pub version: Option<String>,
    /// Where the package comes from.
    pub source: PackageSource,
    /// The integrity string the lockfile records.
    pub integrity: Option<String>,
    /// Whether the lockfile marks the package as a development-only one.
    pub development: bool,
    /// Whether the entry is a link to a workspace project.
    pub link: bool,
    /// The dependencies the entry declares.
    pub dependencies: Vec<NpmLockDependency>,
}

/// One dependency the lockfile records for an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NpmLockDependency {
    /// The name it requires.
    pub name: String,
    /// The range it asks for.
    pub requirement: String,
    /// Whether it is a development-only dependency.
    pub development: bool,
    /// Whether it is optional.
    pub optional: bool,
}

impl NpmLock {
    /// Reads a lockfile from its bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self, NpmLockError> {
        let text =
            std::str::from_utf8(bytes).map_err(|error| NpmLockError::Json(error.to_string()))?;
        let document: Value =
            serde_json::from_str(text).map_err(|error| NpmLockError::Json(error.to_string()))?;
        let format_version = document.get("lockfileVersion").and_then(Value::as_i64);
        let Some(Value::Object(packages)) = document.get("packages") else {
            return Err(NpmLockError::NoPackages);
        };
        let raw: BTreeMap<&str, &Value> = packages
            .iter()
            .map(|(path, value)| (path.as_str(), value))
            .collect();
        let mut entries: Vec<NpmLockEntry> = raw
            .iter()
            .map(|(path, value)| entry_of(path, value, &raw))
            .collect();
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self {
            format_version,
            entries,
        })
    }

    /// The entry of the root project, when the lockfile names one.
    pub fn root(&self) -> Option<&NpmLockEntry> {
        self.entries.iter().find(|entry| entry.path.is_empty())
    }

    /// The installations of the tree: the entries under `node_modules`.
    pub fn installations(&self) -> impl Iterator<Item = &NpmLockEntry> {
        self.entries
            .iter()
            .filter(|entry| entry.path.starts_with("node_modules/"))
    }
}

/// Reads one entry of the lockfile.
///
/// A link entry says where it points and nothing else, so the name, the
/// version and the dependencies of the project it links to are taken for it.
fn entry_of(path: &str, value: &Value, raw: &BTreeMap<&str, &Value>) -> NpmLockEntry {
    let link = value.get("link").and_then(Value::as_bool).unwrap_or(false);
    let resolved = value.get("resolved").and_then(Value::as_str);
    let project = if link {
        resolved.and_then(|target| raw.get(target).copied())
    } else {
        None
    };
    let effective = project.unwrap_or(value);
    let name = if path.is_empty() || path.starts_with("node_modules/") {
        match effective.get("name").and_then(Value::as_str) {
            Some(name) => Some(name.to_string()),
            None if path.starts_with("node_modules/") => Some(installation_name(path)),
            None => None,
        }
    } else {
        effective
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    NpmLockEntry {
        path: path.to_string(),
        name,
        version: effective
            .get("version")
            .and_then(Value::as_str)
            .map(str::to_string),
        source: source_of(resolved, link),
        integrity: effective
            .get("integrity")
            .and_then(Value::as_str)
            .map(str::to_string),
        development: effective
            .get("dev")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        link,
        dependencies: dependencies_of(effective),
    }
}

/// The name of an installation: what follows its last `node_modules`.
fn installation_name(path: &str) -> String {
    match path.rfind("node_modules/") {
        Some(index) => path[index + "node_modules/".len()..].to_string(),
        None => path.to_string(),
    }
}

/// Where an entry comes from, as the lockfile records it.
fn source_of(resolved: Option<&str>, link: bool) -> PackageSource {
    let Some(resolved) = resolved else {
        return PackageSource::Path;
    };
    if link || resolved.starts_with("file:") {
        return PackageSource::Path;
    }
    if let Some(rest) = resolved
        .strip_prefix("git+")
        .or_else(|| resolved.strip_prefix("git:"))
    {
        let (url, commit) = rest.split_once('#').unwrap_or((rest, ""));
        if commit.is_empty() {
            return PackageSource::Unknown {
                raw: resolved.to_string(),
            };
        }
        return PackageSource::Git {
            url: url.to_string(),
            reference: None,
            commit: commit.to_string(),
        };
    }
    PackageSource::Registry {
        url: resolved.to_string(),
    }
}

/// The dependencies an entry declares.
fn dependencies_of(value: &Value) -> Vec<NpmLockDependency> {
    let production = table_of(value, "dependencies");
    let development = table_of(value, "devDependencies");
    let optional = table_of(value, "optionalDependencies");
    let mut names: Vec<&String> = production.keys().collect();
    names.extend(development.keys());
    names.extend(optional.keys());
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|name| NpmLockDependency {
            name: name.clone(),
            requirement: production
                .get(name)
                .or_else(|| optional.get(name))
                .or_else(|| development.get(name))
                .cloned()
                .unwrap_or_default(),
            development: !production.contains_key(name)
                && !optional.contains_key(name)
                && development.contains_key(name),
            optional: optional.contains_key(name),
        })
        .collect()
}

/// One table of the lockfile entry: a name and the range it declares.
fn table_of(value: &Value, key: &str) -> BTreeMap<String, String> {
    let Some(Value::Object(table)) = value.get(key) else {
        return BTreeMap::new();
    };
    table
        .iter()
        .filter_map(|(name, range)| {
            let range = range.as_str()?;
            Some((name.clone(), range.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCK: &str = r#"{
        "name": "npm-workspace",
        "version": "1.0.0",
        "lockfileVersion": 3,
        "requires": true,
        "packages": {
            "": {
                "name": "npm-workspace",
                "version": "1.0.0",
                "dependencies": { "is-number": "^7.0.0" },
                "devDependencies": { "is-odd": "^3.0.1" }
            },
            "node_modules/@fixture/a": { "resolved": "packages/a", "link": true },
            "node_modules/is-number": {
                "version": "7.0.0",
                "resolved": "https://registry.npmjs.org/is-number/-/is-number-7.0.0.tgz",
                "integrity": "sha512-abc"
            },
            "node_modules/is-odd": {
                "version": "3.0.1",
                "resolved": "https://registry.npmjs.org/is-odd/-/is-odd-3.0.1.tgz",
                "integrity": "sha512-def",
                "dev": true,
                "dependencies": { "is-number": "^6.0.0" }
            },
            "node_modules/is-odd/node_modules/is-number": {
                "version": "6.0.0",
                "resolved": "https://registry.npmjs.org/is-number/-/is-number-6.0.0.tgz",
                "integrity": "sha512-ghi",
                "dev": true
            },
            "packages/a": {
                "name": "@fixture/a",
                "version": "1.0.0",
                "dependencies": { "@fixture/b": "^1.2.0" }
            }
        }
    }"#;

    fn lock() -> NpmLock {
        NpmLock::parse(LOCK.as_bytes()).expect("a valid lockfile")
    }

    #[test]
    fn the_entries_carry_the_name_version_source_and_integrity() {
        let lock = lock();

        assert_eq!(lock.format_version, Some(3));
        assert_eq!(lock.entries.len(), 6);
        let is_number = lock
            .installations()
            .find(|entry| entry.name.as_deref() == Some("is-number"))
            .expect("is-number");
        assert_eq!(is_number.version.as_deref(), Some("7.0.0"));
        assert_eq!(
            is_number.source.lock_string().as_deref(),
            Some("https://registry.npmjs.org/is-number/-/is-number-7.0.0.tgz")
        );
        assert_eq!(is_number.integrity.as_deref(), Some("sha512-abc"));
    }

    #[test]
    fn a_link_takes_the_name_version_and_dependencies_of_the_project_it_links_to() {
        let lock = lock();

        let link = lock
            .installations()
            .find(|entry| entry.name.as_deref() == Some("@fixture/a"))
            .expect("the link");
        assert!(link.link);
        assert_eq!(link.version.as_deref(), Some("1.0.0"));
        assert_eq!(link.dependencies.len(), 1);
        assert_eq!(link.dependencies[0].name, "@fixture/b");
        assert_eq!(link.source, PackageSource::Path);
    }

    #[test]
    fn the_root_project_states_its_dependencies_with_their_kind() {
        let lock = lock();

        let root = lock.root().expect("the root project");
        assert_eq!(root.name.as_deref(), Some("npm-workspace"));
        let by_name = |name: &str| {
            root.dependencies
                .iter()
                .find(|dependency| dependency.name == name)
                .expect("the dependency")
        };
        assert!(!by_name("is-number").development);
        assert!(by_name("is-odd").development);
    }

    #[test]
    fn a_lockfile_without_a_packages_table_is_an_error_not_an_empty_one() {
        assert!(matches!(
            NpmLock::parse(br#"{"lockfileVersion":1}"#),
            Err(NpmLockError::NoPackages)
        ));
        assert!(matches!(
            NpmLock::parse(b"{ not json"),
            Err(NpmLockError::Json(_))
        ));
    }
}
