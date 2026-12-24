//! Reads what a run needs from Cargo manifests: the members of a workspace
//! and the path dependencies of each crate.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf, absolute};
use std::rc::Rc;

use anyhow::{Context, Result};
use toml::{Table, Value};

use crate::glob;

/// The table a dependency entry is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum DepKind {
    Normal,
    Dev,
    Build,
}

impl DepKind {
    /// Returns the table a manifest writes for the kind: its first spelling
    /// in `DEP_TABLES`, the hyphen one.
    pub(crate) fn table(self) -> &'static str {
        (DEP_TABLES.iter())
            .find_map(|&(name, kind)| (kind == self).then_some(name))
            .unwrap_or_default()
    }
}

/// The dependency tables and the kind each holds: the hyphen name of each
/// kind first, then the underscore spelling Cargo still reads.
const DEP_TABLES: [(&str, DepKind); 5] = [
    ("dependencies", DepKind::Normal),
    ("dev-dependencies", DepKind::Dev),
    ("dev_dependencies", DepKind::Dev),
    ("build-dependencies", DepKind::Build),
    ("build_dependencies", DepKind::Build),
];

/// A path dependency as a crate's manifest writes it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Dep {
    /// The table key, which the source uses as the crate's name when
    /// `package = "..."` renames the dependency.
    pub(crate) key: String,
    /// True when `package = "..."` renames the dependency.
    pub(crate) renamed: bool,
    /// The dependency's directory, absolute and normalized.
    pub(crate) dir: PathBuf,
}

/// The manifests of one selection. Discovery, path traversal and census
/// must all see the same contents, including a workspace shared by members.
/// The parsed tables can be dropped as soon as selection finishes.
#[derive(Default)]
pub(crate) struct Manifests {
    tables: BTreeMap<PathBuf, Rc<Table>>,
}

/// The nearest ancestor with a `[workspace]` table.
pub(crate) struct Workspace {
    pub(crate) root: PathBuf,
    manifest: Rc<Table>,
}

impl Workspace {
    pub(crate) fn settings(&self) -> &Table {
        self.manifest["workspace"]
            .as_table()
            .expect("workspace checked at discovery")
    }
}

impl Manifests {
    pub(crate) fn load(&mut self, dir: &Path) -> Result<Option<Rc<Table>>> {
        let dir = normalize(dir)?;
        if let Some(table) = self.tables.get(&dir) {
            return Ok(Some(Rc::clone(table)));
        }
        let path = dir.join("Cargo.toml");
        if !path.is_file() {
            return Ok(None);
        }
        let table = Rc::new(read(&path)?);
        self.tables.insert(dir, Rc::clone(&table));
        Ok(Some(table))
    }

    /// Ignore unreadable ancestors. An unrelated manifest above a valid
    /// package must never prevent that package from being outlined.
    pub(crate) fn workspace(&mut self, dir: &Path) -> Result<Option<Workspace>> {
        for root in normalize(dir)?.ancestors() {
            let Ok(Some(manifest)) = self.load(root) else {
                continue;
            };
            if manifest.get("workspace").is_some_and(Value::is_table) {
                return Ok(Some(Workspace {
                    root: root.to_path_buf(),
                    manifest,
                }));
            }
        }
        Ok(None)
    }
}

/// Reads and parses one manifest.
pub(crate) fn read(path: &Path) -> Result<Table> {
    let text =
        fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    text.parse()
        .with_context(|| format!("cannot parse {}", path.display()))
}

/// Makes a path absolute and resolves its `.` and `..` segments without
/// asking the file system, so the result has no `\\?\` prefix on Windows.
pub(crate) fn normalize(path: &Path) -> Result<PathBuf> {
    let absolute = absolute(path).with_context(|| format!("cannot resolve {}", path.display()))?;
    Ok(lexical(&absolute))
}

fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Joins a relative path written in a file to that file's directory.
pub(crate) fn join(dir: &Path, rel: &str) -> PathBuf {
    lexical(&dir.join(rel))
}

/// Returns `dir` below `base` with forward slashes, or `None` when it is
/// not below `base`.
pub(crate) fn relative(base: &Path, dir: &Path) -> Option<String> {
    let rest = dir.strip_prefix(base).ok()?;
    let mut out = String::new();
    for (i, component) in rest.components().enumerate() {
        if i > 0 {
            out.push('/');
        }
        out.push_str(&component.as_os_str().to_string_lossy());
    }
    Some(out)
}

/// Returns the crate directories below `dir` that a glob such as
/// `crates/*` matches: the matched folders that hold a `Cargo.toml`, sorted.
pub(crate) fn crate_dirs(dir: &Path, pattern: &str) -> Vec<PathBuf> {
    let parts: Vec<&str> = pattern
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let mut matched = Vec::new();
    expand(dir, &parts, &mut matched);
    let found: BTreeSet<PathBuf> = matched
        .into_iter()
        .filter(|dir| dir.join("Cargo.toml").is_file())
        .collect();
    found.into_iter().collect()
}

pub(crate) fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Returns the member directories, sorted: each member written as a plain
/// path, and each directory a glob member matches that holds a
/// `Cargo.toml`, unless it lies in an excluded directory. The root is a
/// member when it is also a package.
pub(crate) fn members(workspace: &Workspace) -> Vec<PathBuf> {
    let excluded: Vec<PathBuf> = strings(workspace.settings().get("exclude"))
        .iter()
        .map(|e| join(&workspace.root, e))
        .collect();
    let mut found = BTreeSet::new();
    if workspace.manifest.contains_key("package") {
        found.insert(workspace.root.clone());
    }
    for member in &strings(workspace.settings().get("members")) {
        if !glob::is_glob(member) {
            found.insert(join(&workspace.root, member));
            continue;
        }
        found.extend(
            crate_dirs(&workspace.root, member)
                .into_iter()
                .filter(|dir| !excluded.iter().any(|e| dir.starts_with(e))),
        );
    }
    found.into_iter().collect()
}

/// Adds every directory below `dir` that the pattern segments match.
fn expand(dir: &Path, parts: &[&str], found: &mut Vec<PathBuf>) {
    let Some((first, rest)) = parts.split_first() else {
        found.push(dir.to_path_buf());
        return;
    };
    if *first == "**" {
        expand(dir, rest, found);
        for child in subdirs(dir) {
            expand(&child, parts, found);
        }
    } else if glob::is_glob(first) {
        for child in subdirs(dir) {
            let name = child.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if glob::segment(first, name) {
                expand(&child, rest, found);
            }
        }
    } else {
        let child = dir.join(first);
        if child.is_dir() {
            expand(&child, rest, found);
        }
    }
}

fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    dirs
}

/// One declaration as written, with inheritance resolved at its source.
/// A version string has no local table but still belongs in the census.
pub(crate) struct Dependency<'a> {
    pub(crate) name: &'a str,
    pub(crate) kind: DepKind,
    pub(crate) target: Option<&'a str>,
    pub(crate) local: Option<&'a Table>,
    pub(crate) inherited: Option<&'a Table>,
    pub(crate) path: Option<Dep>,
}

/// Visit package dependencies first, then target-specific declarations.
/// Retain both spellings so each consumer can apply its own duplicate rule.
pub(crate) fn dependencies<'a>(
    dir: &Path,
    table: &'a Table,
    workspace: Option<&'a Workspace>,
) -> Vec<Dependency<'a>> {
    let shared = workspace
        .and_then(|w| w.settings().get("dependencies"))
        .and_then(Value::as_table);
    let targets = table
        .get("target")
        .and_then(Value::as_table)
        .into_iter()
        .flatten()
        .filter_map(|(target, value)| Some((Some(target.as_str()), value.as_table()?)));
    let mut found = Vec::new();
    for (target, holder) in std::iter::once((None, table)).chain(targets) {
        for (key, kind) in DEP_TABLES {
            let Some(entries) = holder.get(key).and_then(Value::as_table) else {
                continue;
            };
            for (name, value) in entries {
                let local = value.as_table();
                let inherits = local
                    .and_then(|t| t.get("workspace"))
                    .and_then(Value::as_bool)
                    == Some(true);
                let inherited = shared
                    .filter(|_| inherits)
                    .and_then(|s| s.get(name))
                    .and_then(Value::as_table);
                let from = if inherits {
                    inherited.zip(workspace.map(|w| w.root.as_path()))
                } else {
                    local.map(|t| (t, dir))
                };
                let path = from.and_then(|(entry, base)| {
                    Some(Dep {
                        key: name.clone(),
                        renamed: entry.contains_key("package"),
                        dir: join(base, entry.get("path")?.as_str()?),
                    })
                });
                found.push(Dependency {
                    name,
                    kind,
                    target,
                    local,
                    inherited,
                    path,
                });
            }
        }
    }
    found
}

/// Selection follows normal and build paths once, regardless of target.
pub(crate) fn path_deps(deps: Vec<Dependency<'_>>) -> Vec<Dep> {
    deps.into_iter()
        .filter(|dep| dep.kind != DepKind::Dev)
        .filter_map(|dep| dep.path)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, text: &str) {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn path_dependencies_come_from_every_table_but_dev_dependencies() {
        let tmp = tempfile::tempdir().unwrap();
        let root = normalize(tmp.path()).unwrap();
        write(
            &root,
            "Cargo.toml",
            "[workspace]\nmembers = [\"crates/*\"]\n[workspace.dependencies]\n\
             shared = { path = \"crates/shared\" }\n\
             alias = { package = \"real\", path = \"crates/real\" }\nversioned = \"1\"\n",
        );
        write(
            &root,
            "crates/app/Cargo.toml",
            "[package]\nname = \"app\"\n[dependencies]\nlocal = { path = \"../local\" }\n\
             b = { package = \"beta\", path = \"../beta\" }\nregistry = \"1\"\n\
             shared.workspace = true\nalias = { workspace = true, features = [\"x\"] }\n\
             versioned.workspace = true\n[dev-dependencies]\ntesting = { path = \"../testing\" }\n\
             [build-dependencies]\nbuilder = { path = \"../builder\" }\n\
             [target.'cfg(unix)'.dependencies]\nunix = { path = \"../unix\" }\n",
        );
        let dir = root.join("crates").join("app");
        let table = read(&dir.join("Cargo.toml")).unwrap();
        let workspace = Manifests::default().workspace(&dir).unwrap().unwrap();
        let deps: Vec<(String, bool, PathBuf)> =
            path_deps(dependencies(&dir, &table, Some(&workspace)))
                .into_iter()
                .map(|d| (d.key, d.renamed, d.dir))
                .collect();
        let crates = root.join("crates");
        let expected = [
            ("alias", true, "real"),
            ("b", true, "beta"),
            ("builder", false, "builder"),
            ("local", false, "local"),
            ("shared", false, "shared"),
            ("unix", false, "unix"),
        ]
        .map(|(key, renamed, dir)| (key.to_owned(), renamed, crates.join(dir)));
        assert_eq!(deps, expected);
    }

    #[test]
    fn underscore_dependency_tables_are_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = normalize(tmp.path()).unwrap();
        write(
            &root,
            "app/Cargo.toml",
            "[package]\nname = \"app\"\n\
             [build_dependencies]\nbuilder = { path = \"../builder\" }\n\
             [dev_dependencies]\ntesting = { path = \"../testing\" }\n\
             [target.'cfg(unix)'.build_dependencies]\nunix = { path = \"../unix\" }\n",
        );
        let dir = root.join("app");
        let table = read(&dir.join("Cargo.toml")).unwrap();
        let keys: Vec<String> = path_deps(dependencies(&dir, &table, None))
            .into_iter()
            .map(|d| d.key)
            .collect();
        assert_eq!(keys, ["builder", "unix"], "build counts, dev never does");
    }

    #[test]
    fn every_dependency_kind_names_its_hyphen_table() {
        let tables = [DepKind::Normal, DepKind::Dev, DepKind::Build].map(DepKind::table);
        assert_eq!(
            tables,
            ["dependencies", "dev-dependencies", "build-dependencies"]
        );
    }

    #[test]
    fn members_expand_globs_and_prune_excluded_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let root = normalize(tmp.path()).unwrap();
        write(
            &root,
            "Cargo.toml",
            "[workspace]\nmembers = [\"crates/*\", \"crates/family/kept\", \"tools/**\"]\n\
             exclude = [\"crates/family\", \"crates/skipped\"]\n",
        );
        for dir in [
            "crates/a",
            "crates/skipped",
            "crates/family/kept",
            "crates/family/dropped",
            "tools/x",
            "tools/nested/y",
        ] {
            write(
                &root,
                &format!("{dir}/Cargo.toml"),
                "[package]\nname = \"p\"\n",
            );
        }
        fs::create_dir_all(root.join("crates").join("notes")).unwrap();
        let workspace = Manifests::default()
            .workspace(&root.join("crates").join("a"))
            .unwrap()
            .unwrap();
        assert_eq!(workspace.root, root);
        let found: Vec<String> = members(&workspace)
            .iter()
            .map(|dir| {
                let rel = dir.strip_prefix(&root).unwrap();
                rel.to_string_lossy().replace('\\', "/")
            })
            .collect();
        assert_eq!(
            found,
            [
                "crates/a",
                "crates/family/kept",
                "tools/nested/y",
                "tools/x"
            ]
        );
    }

    #[test]
    fn a_root_manifest_that_is_also_a_package_is_a_member() {
        let tmp = tempfile::tempdir().unwrap();
        let root = normalize(tmp.path()).unwrap();
        write(
            &root,
            "Cargo.toml",
            "[package]\nname = \"top\"\n[workspace]\nmembers = [\"crates/*\"]\n",
        );
        write(&root, "crates/a/Cargo.toml", "[package]\nname = \"a\"\n");
        let workspace = Manifests::default()
            .workspace(&root.join("crates").join("a"))
            .unwrap()
            .unwrap();
        assert!(workspace.manifest.contains_key("package"));
        assert_eq!(
            members(&workspace),
            [root.clone(), root.join("crates").join("a")]
        );
    }
}
