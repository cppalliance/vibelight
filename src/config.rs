//! Reads `vibelight.toml`, filters excluded crates, and settles what a run
//! covers and where it writes from the command line and config.

use std::fmt::Display;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use toml::{Table, Value};

use crate::glob;
use crate::manifest::{self, relative};

/// The file looked up in the current directory and its parents.
pub(crate) const FILE: &str = "vibelight.toml";

/// The folder a run writes into when nothing names another one, beside the
/// config, or in the current directory without one.
pub(crate) const OUT: &str = ".vibelight";

/// The folder of the markdown outlines and their index, below the base
/// folder.
const MARKDOWN: &str = "md";

/// The crates a run starts from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Selection {
    /// Crate paths from the command line, each of which must be a crate, or
    /// one `.rs` file. No exclude glob leaves one out.
    Named(Vec<PathBuf>),
    /// The config's `crates` selects one standalone `.rs` file or a mix of
    /// explicit crates and glob matches. A glob match with no targets is
    /// skipped with a note.
    Listed {
        paths: Vec<PathBuf>,
        globbed: Vec<PathBuf>,
    },
    /// The members of the workspace that holds this directory.
    Workspace(PathBuf),
}

/// A parsed `vibelight.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Config {
    /// The folder that holds the file.
    dir: PathBuf,
    selection: Option<Selection>,
    pub(crate) follow: Vec<String>,
    pub(crate) exclude: Vec<String>,
    /// The folder to write into, from `out`, or `.vibelight` beside the file.
    out: PathBuf,
    /// The texts whose doc passages the doc detectors leave unread.
    boilerplate: Vec<String>,
    /// The leads to drop: a lead id, or a lead id, `:`, and a glob of a
    /// subject's path.
    quiet: Vec<String>,
    /// The globs of the crate folders that are facades, which replace the
    /// HTML's own choice when set.
    facades: Option<Vec<String>>,
}

/// The keys a config may hold.
const KEYS: &[&str] = &[
    "workspace",
    "crates",
    "follow",
    "exclude",
    "out",
    "boilerplate",
    "quiet",
    "facades",
];

/// Finds and reads the first `vibelight.toml` in `start` or above it.
///
/// # Errors
/// Returns an error when the file cannot be read or holds a key or value
/// it should not.
pub(crate) fn find(start: &Path) -> Result<Option<Config>> {
    let start = manifest::normalize(start)?;
    for dir in start.ancestors() {
        let path = dir.join(FILE);
        if path.is_file() {
            return read(&path).map(Some);
        }
    }
    Ok(None)
}

/// Reads the config file at `path`, an absolute path.
///
/// # Errors
/// Returns an error when the file cannot be read or does not parse.
pub(crate) fn read(path: &Path) -> Result<Config> {
    let text =
        fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    parse(path, &text)
}

/// Parses the text of the config file at `path`, an absolute path.
///
/// # Errors
/// Returns an error naming the key that is unknown or has the wrong type.
fn parse(path: &Path, text: &str) -> Result<Config> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path.display();
    let table: Table = text
        .parse()
        .with_context(|| format!("cannot parse {name}"))?;
    if let Some(key) = table.keys().find(|key| !KEYS.contains(&key.as_str())) {
        bail!("{name}: unknown key `{key}`");
    }
    let selection = match (table.get("workspace"), table.get("crates")) {
        (Some(_), Some(_)) => bail!("{name}: set `workspace` or `crates`, not both"),
        (Some(Value::Boolean(true)), None) => Some(Selection::Workspace(dir.to_path_buf())),
        (Some(Value::Boolean(false)) | None, None) => None,
        (Some(Value::String(start)), None) => {
            Some(Selection::Workspace(manifest::join(dir, start)))
        }
        (Some(_), None) => bail!("{name}: `workspace` is true or a directory"),
        (None, Some(value)) => Some(listed(dir, &strings(&name, "crates", value)?)),
    };
    let list = |key: &str| match table.get(key) {
        Some(value) => strings(&name, key, value),
        None => Ok(Vec::new()),
    };
    let follow = list("follow")?;
    let exclude = list("exclude")?;
    let boilerplate = list("boilerplate")?;
    let quiet = list("quiet")?;
    let facades = (table.get("facades"))
        .map(|value| strings(&name, "facades", value))
        .transpose()?;
    let out = match table.get("out") {
        Some(value) => {
            let out = value
                .as_str()
                .with_context(|| format!("{name}: `out` is a directory"))?;
            manifest::join(dir, out)
        }
        None => dir.join(OUT),
    };
    Ok(Config {
        dir: dir.to_path_buf(),
        selection,
        follow,
        exclude,
        out,
        boilerplate,
        quiet,
        facades,
    })
}

fn strings(name: &impl Display, key: &str, value: &Value) -> Result<Vec<String>> {
    let wrong = || format!("{name}: `{key}` is a list of strings");
    value
        .as_array()
        .with_context(wrong)?
        .iter()
        .map(|item| item.as_str().map(str::to_owned).with_context(wrong))
        .collect()
}

fn listed(dir: &Path, entries: &[String]) -> Selection {
    let mut paths = Vec::new();
    let mut globbed = Vec::new();
    for entry in entries {
        if glob::is_glob(entry) {
            globbed.extend(manifest::crate_dirs(dir, entry));
        } else {
            paths.push(manifest::join(dir, entry));
        }
    }
    Selection::Listed { paths, globbed }
}

/// Crate folders named by patterns relative to a configuration file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FolderGlobs {
    globs: Vec<String>,
    from: PathBuf,
}

impl FolderGlobs {
    fn matching(&self, dir: &Path) -> impl Iterator<Item = usize> {
        let path = relative(&self.from, dir);
        self.globs
            .iter()
            .enumerate()
            .filter_map(move |(i, pattern)| {
                path.as_ref()
                    .is_some_and(|p| glob::matches(pattern, p))
                    .then_some(i)
            })
    }

    pub(crate) fn names(&self, dir: &Path) -> bool {
        self.matching(dir).next().is_some()
    }
}

/// Exclusions also track every matching pattern for the unused-pattern notes.
pub(crate) struct Filter<'a> {
    exclude: &'a FolderGlobs,
    matched: Vec<bool>,
}

impl<'a> Filter<'a> {
    pub(crate) fn new(exclude: &'a FolderGlobs) -> Self {
        Self {
            exclude,
            matched: vec![false; exclude.globs.len()],
        }
    }

    /// Tells whether any glob matches the crate folder `dir`. Every glob
    /// that matches it counts as used, not only the first.
    pub(crate) fn excludes(&mut self, dir: &Path) -> bool {
        let mut found = false;
        for index in self.exclude.matching(dir) {
            self.matched[index] = true;
            found = true;
        }
        found
    }

    /// One note for each glob that matched no crate folder, in the order
    /// the globs were given.
    pub(crate) fn unmatched(&self) -> Vec<String> {
        self.exclude
            .globs
            .iter()
            .zip(&self.matched)
            .filter(|(_, used)| !**used)
            .map(|(glob, _)| format!("exclude pattern {glob} matches no crate"))
            .collect()
    }
}

/// What a run covers and where it writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    /// `None` when neither the command line nor the config names a crate.
    pub(crate) selection: Option<Selection>,
    pub(crate) follow: Vec<String>,
    pub(crate) exclude: FolderGlobs,
    /// The base folder: the HTML file goes in it, and the markdown outlines
    /// and their index go in its `md` folder.
    out: PathBuf,
    /// True when the folder is vibelight's own rather than one `-o` names,
    /// so the run keeps a `.gitignore` in it.
    pub(crate) owned: bool,
    /// The config's `boilerplate` texts, whose doc passages the doc
    /// detectors leave unread.
    pub(crate) boilerplate: Vec<String>,
    /// The config's `quiet` entries, whose leads the markdown leaves out.
    pub(crate) quiet: Vec<String>,
    /// The config's `facades` globs, which choose the HTML's facades when
    /// set.
    pub(crate) facades: Option<FolderGlobs>,
}

impl Plan {
    /// The base folder, which holds the HTML file, the folder of the
    /// markdown, and, when it is vibelight's own, its `.gitignore`.
    pub(crate) fn base(&self) -> &Path {
        &self.out
    }

    /// The folder of the markdown outlines and their index: `md` in the
    /// base folder.
    pub(crate) fn markdown_dir(&self) -> PathBuf {
        self.out.join(MARKDOWN)
    }
}

/// Settles a run. Crate paths replace the config's crate choice, and the
/// config's follow and exclude globs, boilerplate, and quiet entries apply
/// either way. The folder is the one `out` names, then the config's, then
/// `.vibelight` in the current directory.
pub(crate) fn plan(paths: &[PathBuf], out: Option<&Path>, config: Option<Config>) -> Plan {
    let named = (!paths.is_empty()).then(|| Selection::Named(paths.to_vec()));
    let Some(config) = config else {
        return Plan {
            selection: named,
            follow: Vec::new(),
            exclude: FolderGlobs::default(),
            out: out.map_or_else(|| PathBuf::from(OUT), Path::to_path_buf),
            owned: out.is_none(),
            boilerplate: Vec::new(),
            quiet: Vec::new(),
            facades: None,
        };
    };
    let selection = named.or(config.selection);
    let (out, owned) = match out {
        Some(out) => (out.to_path_buf(), false),
        None => (config.out, true),
    };
    let facades = config.facades.map(|globs| FolderGlobs {
        globs,
        from: config.dir.clone(),
    });
    let exclude = FolderGlobs {
        globs: config.exclude,
        from: config.dir,
    };
    Plan {
        selection,
        follow: config.follow,
        exclude,
        out,
        owned,
        boilerplate: config.boilerplate,
        quiet: config.quiet,
        facades,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> (PathBuf, Result<Config>) {
        let dir = manifest::normalize(Path::new("repo")).unwrap();
        let parsed = parse(&dir.join(FILE), text);
        (dir, parsed)
    }

    #[test]
    fn every_key_is_read_and_paths_are_measured_from_the_file() {
        let (dir, parsed) = config(
            "workspace = true\nfollow = [\"vendor/*\"]\n\
             exclude = [\"crates/build-*\", \"crates/harness-internal/test-plugin\"]\n\
             out = \"../outlines\"\nboilerplate = [\"`cargo test -p build-xtask` enforces\"]\n\
             quiet = [\"repeated-number\", \"forwarder:detail::*\"]\n",
        );
        let config = parsed.unwrap();
        assert_eq!(config.selection, Some(Selection::Workspace(dir.clone())));
        assert_eq!(config.follow, ["vendor/*"]);
        assert_eq!(
            config.exclude,
            ["crates/build-*", "crates/harness-internal/test-plugin"]
        );
        assert_eq!(config.out, dir.parent().unwrap().join("outlines"));
        assert_eq!(config.boilerplate, ["`cargo test -p build-xtask` enforces"]);
        assert_eq!(config.quiet, ["repeated-number", "forwarder:detail::*"]);
    }

    #[test]
    fn missing_keys_are_unset_and_the_folder_is_vibelights_own() {
        let (dir, parsed) = config("");
        let config = parsed.unwrap();
        assert_eq!(config.dir, dir);
        assert_eq!(config.selection, None);
        assert_eq!(config.follow, Vec::<String>::new());
        assert_eq!(config.exclude, Vec::<String>::new());
        assert_eq!(config.out, dir.join(".vibelight"));
        assert_eq!(config.boilerplate, Vec::<String>::new());
        assert_eq!(config.quiet, Vec::<String>::new());
    }

    #[test]
    fn workspace_can_name_a_directory_and_crates_can_list_paths() {
        let (dir, parsed) = config("workspace = \"../other\"\n");
        let other = dir.parent().unwrap().join("other");
        assert_eq!(parsed.unwrap().selection, Some(Selection::Workspace(other)));
        let (dir, parsed) = config("crates = [\"crates/a\", \"./b\"]\n");
        assert_eq!(
            parsed.unwrap().selection,
            Some(Selection::Listed {
                paths: vec![dir.join("crates").join("a"), dir.join("b")],
                globbed: Vec::new(),
            })
        );
    }

    #[test]
    fn a_crates_glob_lists_the_crate_folders_it_matches() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = manifest::normalize(tmp.path()).unwrap();
        for name in ["a", "b"] {
            let crate_dir = dir.join("crates").join(name);
            fs::create_dir_all(&crate_dir).unwrap();
            fs::write(crate_dir.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        }
        fs::create_dir_all(dir.join("crates").join("notes")).unwrap();
        let parsed = parse(&dir.join(FILE), "crates = [\"crates/*\"]\n").unwrap();
        assert_eq!(
            parsed.selection,
            Some(Selection::Listed {
                paths: Vec::new(),
                globbed: vec![dir.join("crates").join("a"), dir.join("crates").join("b")],
            })
        );
    }

    #[test]
    fn unknown_keys_and_wrong_types_are_errors_that_name_the_key() {
        let error = |text: &str| config(text).1.unwrap_err().to_string();
        assert!(error("workspac = true\n").contains("unknown key `workspac`"));
        assert!(error("[markdown]\nout = \"x\"\n").contains("unknown key `markdown`"));
        assert!(error("facts = true\n").contains("unknown key `facts`"));
        assert!(error("workspace = 3\n").contains("`workspace` is true or a directory"));
        assert!(error("crates = \"a\"\n").contains("`crates` is a list of strings"));
        assert!(error("exclude = \"crates/*\"\n").contains("`exclude` is a list of strings"));
        assert!(error("exclude = [\"a\", 2]\n").contains("`exclude` is a list of strings"));
        assert!(error("boilerplate = \"x\"\n").contains("`boilerplate` is a list of strings"));
        assert!(error("quiet = [\"forwarder\", 1]\n").contains("`quiet` is a list of strings"));
        assert!(error("[quiet]\nids = []\n").contains("`quiet` is a list of strings"));
        assert!(error("boilerplates = []\n").contains("unknown key `boilerplates`"));
        assert!(error("out = 1\n").contains("`out` is a directory"));
        assert!(error("workspace = true\ncrates = []\n").contains("not both"));
    }

    fn globs(list: &[&str], from: &str) -> FolderGlobs {
        FolderGlobs {
            globs: list.iter().map(|g| (*g).to_owned()).collect(),
            from: PathBuf::from(from),
        }
    }

    #[test]
    fn globs_match_crate_folders_below_the_folder_of_the_config() {
        let exclude = globs(
            &["crates/build-*", "crates/harness-internal/test-plugin"],
            "/repo",
        );
        let mut filter = Filter::new(&exclude);
        assert!(filter.excludes(Path::new("/repo/crates/build-ui")));
        assert!(filter.excludes(Path::new("/repo/crates/harness-internal/test-plugin")));
        assert!(!filter.excludes(Path::new("/repo/crates/harness-internal/runner")));
        assert!(!filter.excludes(Path::new("/repo/crates/build-ui/extra")));
        assert!(!filter.excludes(Path::new("/elsewhere/crates/build-ui")));
        assert_eq!(filter.unmatched(), Vec::<String>::new());
    }

    #[test]
    fn facade_and_exclusion_globs_share_the_config_directory() {
        let (dir, parsed) = config("facades = ['crates/*-api']\nexclude = ['crates/*-api']\n");
        let plan = plan(&[], None, Some(parsed.unwrap()));
        let facades = plan.facades.unwrap();
        let mut filter = Filter::new(&plan.exclude);
        for (path, expected) in [
            (dir.join("crates/server-api"), true),
            (dir.join("crates/server-core"), false),
            (dir.parent().unwrap().join("crates/server-api"), false),
        ] {
            assert_eq!(facades.names(&path), expected);
            assert_eq!(filter.excludes(&path), expected);
        }
    }

    #[test]
    fn a_config_below_the_root_measures_from_its_own_folder() {
        let exclude = globs(&["beta", "crates/beta"], "/repo/crates");
        let mut filter = Filter::new(&exclude);
        assert!(filter.excludes(Path::new("/repo/crates/beta")));
        assert!(!filter.excludes(Path::new("/repo/beta")));
        assert_eq!(
            filter.unmatched(),
            ["exclude pattern crates/beta matches no crate"]
        );
    }

    #[test]
    fn a_crate_that_two_globs_match_counts_for_both() {
        let exclude = globs(&["crates/*", "**/beta", "crates/zeta"], "/repo");
        let mut filter = Filter::new(&exclude);
        assert!(filter.excludes(Path::new("/repo/crates/beta")));
        assert_eq!(
            filter.unmatched(),
            ["exclude pattern crates/zeta matches no crate"]
        );
    }

    #[test]
    fn without_globs_nothing_is_excluded_and_nothing_is_unmatched() {
        let exclude = FolderGlobs::default();
        let mut filter = Filter::new(&exclude);
        assert!(!filter.excludes(Path::new("/repo/crates/beta")));
        assert_eq!(filter.unmatched(), Vec::<String>::new());
    }

    fn sample_config() -> Config {
        Config {
            dir: PathBuf::from("/repo"),
            selection: Some(Selection::Workspace(PathBuf::from("/repo"))),
            follow: vec!["**".to_owned()],
            exclude: vec!["crates/build-*".to_owned()],
            out: PathBuf::from("/repo/.vibelight"),
            boilerplate: vec!["Enforced by xtask.".to_owned()],
            quiet: vec!["forwarder".to_owned()],
            facades: None,
        }
    }

    #[test]
    fn with_nothing_named_there_is_no_selection_and_the_folder_is_vibelights_own() {
        let plan = plan(&[], None, None);
        assert_eq!(plan.selection, None);
        assert_eq!(plan.out, PathBuf::from(".vibelight"));
        assert!(plan.owned);
        assert_eq!(plan.base(), Path::new(".vibelight"));
        assert_eq!(plan.markdown_dir(), Path::new(".vibelight").join("md"));
    }

    #[test]
    fn the_config_chooses_the_crates_the_globs_and_the_folder() {
        let plan = plan(&[], None, Some(sample_config()));
        assert_eq!(
            plan.selection,
            Some(Selection::Workspace(PathBuf::from("/repo")))
        );
        assert_eq!(plan.follow, ["**"]);
        assert_eq!(
            plan.exclude,
            FolderGlobs {
                globs: vec!["crates/build-*".to_owned()],
                from: PathBuf::from("/repo"),
            }
        );
        assert_eq!(plan.out, PathBuf::from("/repo/.vibelight"));
        assert!(plan.owned);
        assert_eq!(plan.boilerplate, ["Enforced by xtask."]);
        assert_eq!(plan.quiet, ["forwarder"]);
    }

    #[test]
    fn crate_paths_replace_only_the_crates_of_the_config() {
        let paths = [PathBuf::from("crates/a")];
        let plan = plan(&paths, None, Some(sample_config()));
        assert_eq!(plan.selection, Some(Selection::Named(paths.to_vec())));
        assert_eq!(plan.follow, ["**"]);
        assert_eq!(plan.exclude.globs, ["crates/build-*"]);
        assert_eq!(plan.out, PathBuf::from("/repo/.vibelight"));
        assert_eq!(plan.quiet, ["forwarder"]);
    }

    #[test]
    fn a_folder_named_on_the_command_line_wins_and_is_not_vibelights_own() {
        let plan = plan(&[], Some(Path::new("elsewhere")), Some(sample_config()));
        assert_eq!(plan.out, PathBuf::from("elsewhere"));
        assert!(!plan.owned);
        assert_eq!(plan.base(), Path::new("elsewhere"));
        assert_eq!(plan.markdown_dir(), Path::new("elsewhere").join("md"));
    }
}
