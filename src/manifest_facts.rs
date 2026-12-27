//! Reads what analysis needs from a package manifest beside the path
//! dependencies: the package's name, whether it may be published, its
//! features, every dependency entry, and where its build script, tests,
//! benches, and examples are.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Result, bail};
use toml::{Table, Value};

use crate::manifest::{self, Dep, DepKind, Dependency, Manifests};

/// What analysis reads from one package manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ManifestFacts {
    /// The package name; `None` with no manifest.
    pub(crate) name: Option<String>,
    /// Whether `publish` allows publishing the package. It never shows that
    /// the package is published.
    pub(crate) publish_allowed: bool,
    /// The `[features]` table and the implicit feature of each optional
    /// dependency no `dep:` entry names, sorted by name.
    pub(crate) features: Vec<Feature>,
    /// Every dependency entry, sorted by name, kind, and target table.
    pub(crate) deps: Vec<DepEntry>,
    /// The build script, crate-relative: `package.build`, or `build.rs`.
    pub(crate) build: Option<String>,
    /// The test roots, crate-relative, sorted: each `[[test]]` entry's path
    /// and the default `tests/*.rs` and `tests/*/main.rs`.
    pub(crate) tests: Vec<String>,
    /// The bench roots, found the way the test roots are.
    pub(crate) benches: Vec<String>,
    /// The example roots, found the way the test roots are.
    pub(crate) examples: Vec<String>,
}

/// One feature and what it enables, as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Feature {
    pub(crate) name: String,
    enables: Vec<String>,
    /// True for the feature Cargo makes for an optional dependency.
    pub(crate) implicit: bool,
}

/// One dependency entry, keyed by its name, kind, and target table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DepEntry {
    /// The table key, which the source writes as the crate's name.
    pub(crate) name: String,
    pub(crate) kind: DepKind,
    /// The `[target.'...']` table it is under, as written.
    pub(crate) target: Option<String>,
    optional: bool,
    /// The package `package = "..."` names, here or in the workspace entry.
    pub(crate) package: Option<String>,
    /// Its features with the workspace entry's added, sorted, each once.
    pub(crate) features: Vec<String>,
}

impl DepEntry {
    /// Returns what an entry is keyed by: its name, kind, and target table.
    fn key(&self) -> (&str, DepKind, Option<&str>) {
        (&self.name, self.kind, self.target.as_deref())
    }
}

/// Interpret one set of declarations for both path traversal and analysis.
/// A directory without a manifest contributes neither facts nor paths.
pub(crate) fn package(dir: &Path, manifests: &mut Manifests) -> Result<(ManifestFacts, Vec<Dep>)> {
    let Some(table) = manifests.load(dir)? else {
        return Ok((ManifestFacts::default(), Vec::new()));
    };
    let workspace = manifests.workspace(dir)?;
    let declarations = manifest::dependencies(dir, &table, workspace.as_ref());
    let deps = dep_entries(&declarations);
    let paths = manifest::path_deps(declarations);
    let workspace = workspace.as_ref().map(manifest::Workspace::settings);
    let package = table.get("package").and_then(Value::as_table);
    let name = package
        .and_then(|p| p.get("name"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let flag = |key: &str| {
        package
            .and_then(|p| p.get(key))
            .and_then(Value::as_bool)
            .unwrap_or(true)
    };
    let facts = ManifestFacts {
        publish_allowed: name.is_some() && publish(package, workspace),
        name,
        features: features(&table, &deps),
        deps,
        build: build_script(dir, package),
        tests: roots(dir, &table, "test", "tests", flag("autotests")),
        benches: roots(dir, &table, "bench", "benches", flag("autobenches")),
        examples: roots(dir, &table, "example", "examples", flag("autoexamples")),
    };
    Ok((facts, paths))
}

/// Tells whether `publish` allows publishing: absent, `true`, or a list of
/// registries that is not empty, read from `[workspace.package]` for
/// `publish.workspace = true`.
fn publish(package: Option<&Table>, workspace: Option<&Table>) -> bool {
    let written = package.and_then(|p| p.get("publish"));
    let inherited = written
        .and_then(Value::as_table)
        .and_then(|t| t.get("workspace"))
        .and_then(Value::as_bool)
        == Some(true);
    let value = if inherited {
        workspace
            .and_then(|w| w.get("package"))
            .and_then(Value::as_table)
            .and_then(|p| p.get("publish"))
    } else {
        written
    };
    match value {
        Some(Value::Boolean(allowed)) => *allowed,
        Some(Value::Array(registries)) => !registries.is_empty(),
        _ => true,
    }
}

/// Returns every dependency entry in each kind's table and under each
/// `[target.'...']` table, sorted; the first entry with a key wins.
fn dep_entries(deps: &[Dependency<'_>]) -> Vec<DepEntry> {
    let mut out = BTreeMap::new();
    for dep in deps {
        out.entry((dep.name, dep.kind, dep.target))
            .or_insert_with(|| entry(dep));
    }
    out.into_values().collect()
}

fn entry(dep: &Dependency<'_>) -> DepEntry {
    let get = |key: &str| dep.local.and_then(|t| t.get(key));
    let inherited = dep.inherited;
    let mut features = manifest::strings(get("features"));
    features.extend(manifest::strings(inherited.and_then(|t| t.get("features"))));
    features.sort();
    features.dedup();
    let package = get("package")
        .or_else(|| inherited.and_then(|t| t.get("package")))
        .and_then(Value::as_str)
        .map(str::to_owned);
    DepEntry {
        name: dep.name.to_owned(),
        kind: dep.kind,
        target: dep.target.map(str::to_owned),
        optional: get("optional").and_then(Value::as_bool) == Some(true),
        package,
        features,
    }
}

/// Returns the `[features]` table and the implicit feature of each optional
/// dependency that no feature names with `dep:`, sorted by name.
fn features(table: &Table, deps: &[DepEntry]) -> Vec<Feature> {
    let mut out: BTreeMap<&str, Feature> = BTreeMap::new();
    let declared = table.get("features").and_then(Value::as_table);
    for (name, value) in declared.into_iter().flatten() {
        out.insert(
            name.as_str(),
            Feature {
                name: name.clone(),
                enables: manifest::strings(Some(value)),
                implicit: false,
            },
        );
    }
    let named: BTreeSet<String> = out
        .values()
        .flat_map(|f| &f.enables)
        .filter_map(|e| e.strip_prefix("dep:"))
        .map(str::to_owned)
        .collect();
    for dep in deps.iter().filter(|d| d.optional) {
        if named.contains(&dep.name) {
            continue;
        }
        out.entry(dep.name.as_str()).or_insert_with(|| Feature {
            name: dep.name.clone(),
            enables: vec![format!("dep:{}", dep.name)],
            implicit: true,
        });
    }
    out.into_values().collect()
}

/// Returns the build script: `package.build` when it names a file, or else
/// `build.rs` when it exists and `build` is not `false`.
fn build_script(dir: &Path, package: Option<&Table>) -> Option<String> {
    match package.and_then(|p| p.get("build")) {
        Some(Value::String(path)) => Some(path.replace('\\', "/")),
        Some(Value::Boolean(false)) => None,
        _ => dir
            .join("build.rs")
            .is_file()
            .then(|| "build.rs".to_owned()),
    }
}

/// Returns the roots of one kind of target, crate-relative, sorted, each
/// once: each `[[kind]]` entry's `path`, or its default place, and, with
/// `auto`, each `folder/*.rs` and `folder/*/main.rs`.
fn roots(dir: &Path, table: &Table, kind: &str, folder: &str, auto: bool) -> Vec<String> {
    let mut out = BTreeSet::new();
    let entries = table.get(kind).and_then(Value::as_array);
    for entry in entries.into_iter().flatten().filter_map(Value::as_table) {
        let path = entry
            .get("path")
            .and_then(Value::as_str)
            .map(|path| path.replace('\\', "/"));
        let named = entry
            .get("name")
            .and_then(Value::as_str)
            .map(|name| default_root(dir, folder, name));
        out.extend(path.or(named));
    }
    if auto {
        out.extend(discover(dir, folder));
    }
    out.into_iter().collect()
}

/// Returns where a named target lives by default: `folder/name/main.rs`
/// when that exists, or else `folder/name.rs`.
fn default_root(dir: &Path, folder: &str, name: &str) -> String {
    let nested = format!("{folder}/{name}/main.rs");
    if dir.join(&nested).is_file() {
        nested
    } else {
        format!("{folder}/{name}.rs")
    }
}

/// Finds `folder/*.rs` and `folder/*/main.rs`.
fn discover(dir: &Path, folder: &str) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir.join(folder)) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
            found.push(format!("{folder}/{name}"));
        } else if path.join("main.rs").is_file() {
            found.push(format!("{folder}/{name}/main.rs"));
        }
    }
    found
}

impl ManifestFacts {
    /// Checks the facts' invariants: features and dependency entries sorted
    /// and unique, each implicit feature tied to an optional dependency,
    /// paths with forward slashes, and publishing allowed only for a named
    /// package.
    ///
    /// # Errors
    /// Returns an error naming the first invariant that fails.
    pub(crate) fn validate(&self) -> Result<()> {
        if self.publish_allowed && self.name.is_none() {
            bail!("a package without a name allows publishing");
        }
        if !self.features.windows(2).all(|w| w[0].name < w[1].name) {
            bail!("features are not sorted by name");
        }
        for feature in self.features.iter().filter(|f| f.implicit) {
            let optional = self
                .deps
                .iter()
                .any(|d| d.optional && d.name == feature.name);
            if !optional || feature.enables != [format!("dep:{}", feature.name)] {
                bail!(
                    "implicit feature {} has no optional dependency",
                    feature.name
                );
            }
        }
        let sorted = self.deps.windows(2).all(|w| w[0].key() < w[1].key());
        if !sorted {
            bail!("dependency entries are not sorted, each key once");
        }
        for dep in &self.deps {
            if !dep.features.windows(2).all(|w| w[0] < w[1]) {
                bail!("the features of dependency {} are not sorted", dep.name);
            }
        }
        let lists = [&self.tests, &self.benches, &self.examples];
        let paths = lists.iter().flat_map(|list| list.iter()).chain(&self.build);
        for path in paths {
            if path.contains('\\') {
                bail!("target path {path} has a backslash");
            }
        }
        if lists
            .iter()
            .any(|list| !list.windows(2).all(|w| w[0] < w[1]))
        {
            bail!("target paths are not sorted and unique");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, text: &str) {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(dir: &Path) -> Result<ManifestFacts> {
        package(dir, &mut Manifests::default()).map(|(facts, _)| facts)
    }

    fn owned(items: &[&str]) -> Vec<String> {
        items.iter().map(|i| (*i).to_owned()).collect()
    }

    #[test]
    fn paths_and_facts_share_the_selected_manifest_and_workspace() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = tempfile::Builder::new()
            .prefix(&format!("manifest-snapshot-{}-{id}-", std::process::id()))
            .tempdir()
            .unwrap();
        let root = manifest::normalize(tmp.path()).unwrap();
        write(
            &root,
            "Cargo.toml",
            r#"
[workspace]
members = ["app"]
[workspace.dependencies]
alias = { package = "real", path = "vendor/real", features = ["shared"] }
helper = { path = "tools/helper" }
"#,
        );
        let dir = root.join("app");
        write(
            &dir,
            "Cargo.toml",
            r#"
[package]
name = "app"
[target.'cfg(unix)'.build-dependencies]
alias = { workspace = true, features = ["shared", "more"] }
[target.'cfg(unix)'.build_dependencies]
alias = { version = "1" }
[dev-dependencies]
helper.workspace = true
[dependencies]
registry = "1"
"#,
        );
        let mut manifests = Manifests::default();
        let (facts, paths) = package(&dir, &mut manifests).unwrap();
        assert_eq!(
            paths,
            [Dep {
                key: "alias".to_owned(),
                renamed: true,
                dir: root.join("vendor/real"),
            }]
        );
        assert_eq!(facts.deps.len(), 3);
        let alias = &facts.deps[0];
        assert_eq!(alias.name, paths[0].key);
        assert_eq!(alias.kind, DepKind::Build);
        assert_eq!(alias.target.as_deref(), Some("cfg(unix)"));
        assert_eq!(alias.package.as_deref(), Some("real"));
        assert_eq!(alias.features, ["more", "shared"]);
        assert_eq!(facts.deps[1].kind, DepKind::Dev);
        assert_eq!(facts.deps[2].name, "registry");

        // Discovery and analysis see one snapshot. A new run sees edits.
        write(&dir, "Cargo.toml", "[package]\nname = 'changed'\n");
        write(&root, "Cargo.toml", "[workspace]\n");
        assert_eq!(package(&dir, &mut manifests).unwrap(), (facts, paths));
        let (fresh, paths) = package(&dir, &mut Manifests::default()).unwrap();
        assert_eq!(fresh.name.as_deref(), Some("changed"));
        assert_eq!(paths, []);
    }

    #[test]
    fn facts_read_features_dependencies_and_target_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let root = manifest::normalize(tmp.path()).unwrap();
        write(
            &root,
            "Cargo.toml",
            "[workspace]\nmembers = [\"app\"]\n[workspace.package]\npublish = false\n\
             [workspace.dependencies]\nserde = { version = \"1\", features = [\"derive\"] }\n\
             real = { package = \"real-name\", version = \"1\" }\n",
        );
        write(
            &root,
            "app/Cargo.toml",
            "[package]\nname = \"app\"\npublish.workspace = true\nautobenches = false\n\
             build = \"tools/build.rs\"\n\
             [features]\ndefault = [\"fast\"]\nfast = []\nwire = [\"dep:json\"]\n\
             [dependencies]\nserde = { workspace = true, features = [\"rc\"] }\n\
             json = { version = \"1\", optional = true }\nlog = { version = \"0.4\", optional = true }\n\
             real = { workspace = true }\n\
             [dev-dependencies]\nserde = \"1\"\n\
             [target.'cfg(unix)'.build-dependencies]\ncc = \"1\"\n\
             [[test]]\nname = \"it\"\npath = \"tests/it/main.rs\"\n\
             [[example]]\nname = \"demo\"\n",
        );
        for rel in [
            "tests/smoke.rs",
            "tests/it/main.rs",
            "benches/speed.rs",
            "examples/demo.rs",
            "examples/multi/main.rs",
        ] {
            write(&root.join("app"), rel, "");
        }
        let facts = read(&root.join("app")).unwrap();
        facts.validate().unwrap();
        assert_eq!(facts.name.as_deref(), Some("app"));
        assert!(!facts.publish_allowed, "the workspace forbids it");
        let feature = |name: &str, enables: &[&str], implicit| Feature {
            name: name.to_owned(),
            enables: owned(enables),
            implicit,
        };
        assert_eq!(
            facts.features,
            [
                feature("default", &["fast"], false),
                feature("fast", &[], false),
                feature("log", &["dep:log"], true),
                feature("wire", &["dep:json"], false),
            ]
        );
        let dep = |name: &str, kind| DepEntry {
            name: name.to_owned(),
            kind,
            target: None,
            optional: false,
            package: None,
            features: Vec::new(),
        };
        assert_eq!(
            facts.deps,
            [
                DepEntry {
                    target: Some("cfg(unix)".to_owned()),
                    ..dep("cc", DepKind::Build)
                },
                DepEntry {
                    optional: true,
                    ..dep("json", DepKind::Normal)
                },
                DepEntry {
                    optional: true,
                    ..dep("log", DepKind::Normal)
                },
                DepEntry {
                    package: Some("real-name".to_owned()),
                    ..dep("real", DepKind::Normal)
                },
                DepEntry {
                    features: owned(&["derive", "rc"]),
                    ..dep("serde", DepKind::Normal)
                },
                dep("serde", DepKind::Dev),
            ]
        );
        assert_eq!(facts.build.as_deref(), Some("tools/build.rs"));
        assert_eq!(facts.tests, ["tests/it/main.rs", "tests/smoke.rs"]);
        assert!(facts.benches.is_empty(), "autobenches is off");
        assert_eq!(
            facts.examples,
            ["examples/demo.rs", "examples/multi/main.rs"]
        );
    }

    #[test]
    fn publish_allows_unless_false_or_no_registry_and_defaults_apply() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = manifest::normalize(tmp.path()).unwrap();
        let publish = |text: &str| {
            write(
                &dir,
                "Cargo.toml",
                &format!("[package]\nname = \"p\"\n{text}"),
            );
            read(&dir).unwrap().publish_allowed
        };
        assert!(publish(""));
        assert!(publish("publish = [\"registry\"]\n"));
        assert!(!publish("publish = []\n"));
        assert!(!publish("publish = false\n"));
        write(&dir, "build.rs", "");
        let facts = read(&dir).unwrap();
        assert_eq!(facts.build.as_deref(), Some("build.rs"));
        let none = read(&dir.join("missing")).unwrap();
        assert_eq!(none, ManifestFacts::default());
        none.validate().unwrap();
    }

    #[test]
    fn validate_rejects_broken_facts() {
        let mut facts = ManifestFacts {
            name: None,
            publish_allowed: true,
            ..ManifestFacts::default()
        };
        assert!(facts.validate().is_err());
        facts.publish_allowed = false;
        facts.tests = owned(&["tests\\a.rs"]);
        assert!(facts.validate().is_err());
        facts.tests = owned(&["tests/b.rs", "tests/a.rs"]);
        assert!(facts.validate().is_err());
    }
}
