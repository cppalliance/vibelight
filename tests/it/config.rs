//! Runs with `vibelight.toml`: the config chooses the crates and the
//! folder, crate arguments replace only its crates, its follow and exclude
//! globs apply either way, and config errors name the key.

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use crate::support::{
    file_text, fixtures, goldens_of, has_ext, html_pages, lines, locations, markdown, names,
    read_plain, read_run, root_of, split_location, vibelight_in, workspace_copy,
};

/// A copy of the garden workspace, with `config` as its `vibelight.toml`
/// when it is not empty.
pub(crate) fn garden(config: &str) -> (TempDir, PathBuf) {
    workspace_copy("garden", config)
}

/// The config that outlines the garden's members into `.vibelight`.
pub(crate) const MEMBERS: &str = "workspace = true\n";

pub(crate) const NOTE: &str = "note: skipped testonly: it has only tests, examples, or benches";

#[test]
fn with_no_arguments_the_config_runs_from_a_subfolder_into_its_own_folders() {
    let (_tmp, repo) = garden(MEMBERS);
    let result = vibelight_in(&repo.join("crates").join("beta"), &[]);
    assert!(result.status.success(), "{:?}", lines(&result.stderr));
    let stderr = lines(&result.stderr);
    assert_eq!(stderr[0], NOTE);
    assert!(
        stderr[1].starts_with("note: created ") && stderr[1].ends_with(".gitignore"),
        "{stderr:?}"
    );
    assert_eq!(stderr.len(), 2, "{stderr:?}");
    let out = repo.join(".vibelight");
    assert_eq!(
        fs::read_to_string(out.join(".gitignore")).unwrap(),
        "*.md\n*.html\n*.js\n"
    );
    let files = read_run(&out);
    assert_eq!(
        names(&files),
        [
            "alpha.html",
            "alpha.md",
            "beta.html",
            "beta.md",
            "facade.html",
            "facade.md"
        ]
    );
    assert!(
        read_plain(&out) == goldens_of("garden"),
        "the run is the goldens plus links and the markdown's root"
    );
    let alpha_md = &files[1].1;
    let md = markdown(&out);
    assert_eq!(
        root_of(alpha_md),
        "../../crates/alpha",
        "the root leads from the markdown's folder, one below the run's"
    );
    assert!(alpha_md.contains("\"loc\":\"src/lib.rs:6\""));
    for loc in locations(alpha_md) {
        let (stem, file) = split_location(&loc);
        let root = stem.map_or_else(
            || root_of(alpha_md),
            |stem| root_of(&fs::read_to_string(md.join(format!("{stem}.md"))).unwrap()),
        );
        assert!(md.join(root).join(file).is_file(), "{loc}");
    }
    let alpha_page = &files[0].1;
    assert!(
        alpha_page.contains("href=\"../crates/alpha/src/lib.rs#L6\""),
        "a source link leads from the run's folder, which holds the HTML file"
    );
    assert!(alpha_page.contains("href=\"../crates/alpha/src/lib.rs#L18\""));
    assert!(
        files[4]
            .1
            .contains("<a class=\"cross\" href=\"alpha.html#type.alpha.Meter\">")
    );
    let index = fs::read_to_string(md.join("index.md")).unwrap();
    assert!(
        index.contains("- [alpha.md](alpha.md): `crates/alpha`, selected, "),
        "{index}"
    );
    let again = vibelight_in(&repo, &[]);
    assert_eq!(lines(&again.stderr), [NOTE], "the .gitignore is made once");
}

#[test]
fn quiet_entries_drop_leads_count_them_in_each_header_and_note_an_unused_entry() {
    let (_tmp, repo) = garden(&format!(
        "{MEMBERS}quiet = [\"one-observed-trait-impl\", \"no-observed-name-use:Meter::*\", \
         \"papercut\"]\nboilerplate = [\"A meter that reads\"]\n"
    ));
    let result = vibelight_in(&repo, &["-o", "out"]);
    assert!(result.status.success(), "{:?}", lines(&result.stderr));
    assert_eq!(
        lines(&result.stderr),
        [NOTE, "note: quiet entry papercut matches no lead"]
    );
    let files = read_plain(&repo.join("out"));
    let header = |name: &str| file_text(&files, name).lines().nth(1).unwrap();
    assert!(
        header("alpha.md").ends_with(",\"quieted\":5}"),
        "{}",
        header("alpha.md")
    );
    assert!(header("facade.md").ends_with(",\"quieted\":1}"));
    assert!(!header("beta.md").contains("quieted"));
    let alpha = file_text(&files, "alpha.md");
    assert!(!alpha.contains("\"id\":\"one-observed-trait-impl\""));
    assert!(!alpha.contains("\"subjects\":[\"Meter::gauge\"],\"evidence\":\"no hit"));
    assert!(alpha.contains("\"id\":\"no-observed-field-read\""));
    let plain = goldens_of("garden");
    assert!(
        html_pages(&files) == html_pages(&plain),
        "the HTML ignores both keys"
    );
}

#[test]
fn a_repository_without_a_config_gets_one_that_chooses_its_crates() {
    let (_tmp, repo) = garden("");
    let result = vibelight_in(&repo.join("crates").join("alpha"), &[]);
    assert!(result.status.success(), "{:?}", lines(&result.stderr));
    let config = fs::read_to_string(repo.join("vibelight.toml")).unwrap();
    assert_eq!(
        config,
        "# Written by vibelight. It chooses the crates a plain `vibelight` outlines:\n\
         # edit `exclude` to change which of them are analyzed.\n\
         workspace = true\nfollow = [\"**\"]\nexclude = []\nout = \".vibelight\"\n"
    );
    let stderr = lines(&result.stderr);
    assert!(
        stderr[0].starts_with("note: created ")
            && stderr[0].ends_with("vibelight.toml; edit it to choose the crates"),
        "{stderr:?}"
    );
    let out = repo.join(".vibelight");
    let outlines: Vec<(String, String)> = read_run(&out)
        .into_iter()
        .filter(|(name, _)| has_ext(name, "md"))
        .collect();
    assert_eq!(
        names(&outlines),
        ["alpha.md", "beta.md", "delta.md", "facade.md", "gamma.md"]
    );
    let index = fs::read_to_string(markdown(&out).join("index.md")).unwrap();
    for (stem, dir, how) in [
        ("alpha", "crates/alpha", "selected"),
        ("delta", "crates/delta", "followed"),
        ("gamma", "vendor/gamma", "followed"),
    ] {
        assert!(
            index.contains(&format!("- [{stem}.md]({stem}.md): `{dir}`, {how}, ")),
            "{index}"
        );
    }
    let (uses, architecture) = index.split_once("\n## Architecture\n").unwrap();
    assert!(
        architecture.contains("`beta::parts::Gauge` (`src/lib.rs:7`) used by `alpha`, `facade`")
    );
    assert!(
        uses.ends_with(
            "re-exports the item by name, else for the crate that declares it.\n\n\
             - `alpha` uses `beta` (2 items), `delta` (1 item), `gamma` (1 item); \
             used by `facade` (2 items); instability 0.75\n\
             - `beta` used by `alpha` (2 items), `facade` (1 item); instability 0.00\n\
             - `delta` used by `alpha` (1 item); instability 0.00\n\
             - `facade` uses `alpha` (2 items), `beta` (1 item); instability 1.00\n\
             - `gamma` used by `alpha` (1 item); instability 0.00\n"
        ),
        "the followed crates join the uses between outlines:\n{index}"
    );
    let second = vibelight_in(&repo, &[]);
    assert_eq!(lines(&second.stderr), [NOTE], "the config is written once");
    assert_eq!(
        fs::read_to_string(repo.join("vibelight.toml")).unwrap(),
        config
    );
}

#[test]
fn removed_keys_are_unknown_keys_that_exit_with_1() {
    for (text, key) in [
        ("kill_list = \"off\"\n", "kill_list"),
        ("profile = \"analysis\"\n", "profile"),
        ("[markdown]\nout = \"x\"\n", "markdown"),
    ] {
        let (_tmp, repo) = garden(&format!("{MEMBERS}{text}"));
        let result = vibelight_in(&repo, &[]);
        assert_eq!(result.status.code(), Some(1));
        let stderr = lines(&result.stderr);
        assert_eq!(stderr.len(), 1, "{stderr:?}");
        assert!(stderr[0].starts_with("error: "), "{stderr:?}");
        assert!(
            stderr[0].ends_with(&format!("vibelight.toml: unknown key `{key}`")),
            "{stderr:?}"
        );
        assert!(!repo.join(".vibelight").exists());
    }
}

#[test]
fn crate_arguments_choose_the_crates_and_the_config_still_places_the_files() {
    let (tmp, repo) = garden("workspace = true\nout = \"docs\"\n");
    let result = vibelight_in(&repo, &["crates/beta"]);
    assert!(result.status.success(), "{:?}", lines(&result.stderr));
    let stdout = lines(&result.stdout);
    assert_eq!(stdout.len(), 3, "{stdout:?}");
    assert!(
        Path::new(&stdout[0]).ends_with("docs/index.html"),
        "{stdout:?}"
    );
    assert!(Path::new(&stdout[1]).ends_with("docs/md/beta.md"));
    assert!(Path::new(&stdout[2]).ends_with("docs/md/index.md"));
    assert!(repo.join("docs").join(".gitignore").is_file());
    let alone = tmp.path().join("alone");
    let result = vibelight_in(&repo, &["crates/beta", "-o", alone.to_str().unwrap()]);
    assert!(result.status.success());
    assert!(
        read_plain(&repo.join("docs")) == read_plain(&alone),
        "the folder changed what the run writes"
    );
    assert!(!alone.join(".gitignore").exists());
}

#[test]
fn crate_arguments_keep_the_follow_and_exclude_globs_of_the_config() {
    let (_tmp, repo) = garden(
        "workspace = true\nfollow = [\"crates/d*\", \"vendor/*\"]\n\
         exclude = [\"vendor/gamma\", \"crates/zeta\"]\n",
    );
    let result = vibelight_in(&repo, &["crates/alpha", "-o", "out"]);
    assert!(result.status.success(), "{:?}", lines(&result.stderr));
    assert!(
        result.stderr.is_empty(),
        "a named run reports no unmatched glob: {:?}",
        lines(&result.stderr)
    );
    assert_eq!(
        names(&read_run(&repo.join("out"))),
        ["alpha.html", "alpha.md", "delta.html", "delta.md"]
    );
}

#[test]
fn a_crate_named_on_the_command_line_is_outlined_even_when_excluded() {
    let (_tmp, repo) = garden("workspace = true\nexclude = [\"crates/beta\"]\n");
    let result = vibelight_in(&repo, &["crates/beta", "-o", "out"]);
    assert!(result.status.success(), "{:?}", lines(&result.stderr));
    assert!(result.stderr.is_empty(), "{:?}", lines(&result.stderr));
    assert_eq!(
        names(&read_run(&repo.join("out"))),
        ["beta.html", "beta.md"]
    );
}

#[test]
fn a_single_file_ignores_the_follow_and_exclude_globs_of_the_config() {
    let (tmp, repo) = garden("workspace = true\nfollow = [\"**\"]\nexclude = [\"x\"]\n");
    let file = fixtures().join("single").join("tool.rs");
    let out = tmp.path().join("out");
    let result = vibelight_in(
        &repo,
        &[file.to_str().unwrap(), "-o", out.to_str().unwrap()],
    );
    assert!(result.status.success(), "{:?}", lines(&result.stderr));
    assert_eq!(names(&read_run(&out)), ["tool.html", "tool.md"]);
}

#[test]
fn a_listed_file_is_standalone_even_beside_a_manifest() {
    let (_tmp, repo) = garden("crates = ['crates/alpha/tool.rs']\nfollow = ['**']\n");
    let file = "crates/alpha/tool.rs";
    fs::write(repo.join(file), "pub fn standalone() {}").unwrap();
    let listed = vibelight_in(&repo, &["-o", "out"]);
    assert!(listed.status.success(), "{listed:?}");
    let before = read_run(&repo.join("out"));
    assert_eq!(names(&before), ["tool.html", "tool.md"]);
    let named = vibelight_in(&repo, &[file, "-o", "out"]);
    assert!(named.status.success(), "{named:?}");
    assert_eq!(before, read_run(&repo.join("out")));
    assert!(named.stderr.is_empty(), "{named:?}");
    fs::write(repo.join("crates/alpha/other.rs"), "").unwrap();
    for extra in ["crates/alpha/other.rs", "crates/beta", "crates/*"] {
        fs::write(
            repo.join("vibelight.toml"),
            format!("crates = ['{file}', '{extra}']\n"),
        )
        .unwrap();
        let mixed = vibelight_in(&repo, &["-o", "mixed"]);
        assert_eq!(mixed.status.code(), Some(1), "{mixed:?}");
        assert!(String::from_utf8_lossy(&mixed.stderr).contains("is a single file"));
        assert!(!repo.join("mixed").exists());
    }
}

#[test]
fn with_no_crate_named_anywhere_the_run_is_a_usage_error() {
    let tmp = tempfile::tempdir().expect("a temporary folder can be made");
    let result = vibelight_in(tmp.path(), &[]);
    assert_eq!(result.status.code(), Some(2));
    let stderr = String::from_utf8(result.stderr).unwrap();
    assert!(
        stderr.contains("name a crate, or run vibelight inside a Rust repository"),
        "{stderr}"
    );
    assert!(!tmp.path().join("vibelight.toml").exists());
    let (_tmp, repo) = garden("out = \"x\"\n");
    let result = vibelight_in(&repo, &[]);
    assert_eq!(result.status.code(), Some(2));
    let stderr = String::from_utf8(result.stderr).unwrap();
    assert!(
        stderr.contains("name a crate, or set `workspace` or `crates` in vibelight.toml"),
        "{stderr}"
    );
}
