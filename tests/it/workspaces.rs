//! Runs several crates at once: the goldens of every crate, the same files
//! whatever order the crates are named in, follow globs, and links that all
//! resolve, same-page and cross-page.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use crate::config::MEMBERS;
use crate::support::{
    self, file_text, fixtures, goldens_of, has_ext, html_pages, lines, markdown, names,
    read_outputs, read_pages, read_plain, vibelight_in, workspace_copy, write_crate,
};

fn workspaces() -> PathBuf {
    fixtures().join("workspaces")
}

fn text(path: &Path) -> &str {
    path.to_str().expect("a fixture path is UTF-8")
}

/// Runs the binary with `args`, writing into `out`.
fn vibelight(args: &[&str], out: &Path) -> Output {
    support::vibelight()
        .args(args)
        .arg("-o")
        .arg(out)
        .output()
        .expect("the vibelight binary runs")
}

#[test]
fn a_workspace_run_matches_the_goldens_of_every_crate() {
    let (_tmp, repo) = workspace_copy("garden", MEMBERS);
    let result = vibelight_in(&repo, &["-o", "out"]);
    assert!(result.status.success(), "{:?}", lines(&result.stderr));
    assert_eq!(
        lines(&result.stderr),
        ["note: skipped testonly: it has only tests, examples, or benches"]
    );
    let written = read_plain(&repo.join("out"));
    let expected = goldens_of("garden");
    assert_eq!(names(&written), names(&expected));
    for ((file, got), (_, want)) in written.iter().zip(&expected) {
        assert!(
            got == want,
            "{file} differs from its golden\n--- expected\n{want}\n--- actual\n{got}"
        );
    }
}

#[test]
fn a_binary_links_to_the_same_sibling_library_that_the_index_counts() {
    let tmp = support::scratch("binary-sibling-library");
    let repo = tmp.path();
    write_crate(
        repo,
        "gauge",
        "[lib]\nname = \"dial_lib\"\n",
        &[
            ("src/lib.rs", "pub struct Dial;\n"),
            (
                "src/main.rs",
                "pub fn read(_: dial_lib::Dial) {}\nfn main() {}\n",
            ),
        ],
    );
    let result = vibelight_in(repo, &["-o", "out"]);
    assert!(result.status.success(), "{:?}", lines(&result.stderr));
    let out = repo.join("out");
    let index = fs::read_to_string(markdown(&out).join("index.md")).unwrap();
    assert!(
        index.contains("`gauge` uses `dial_lib` (1 item)"),
        "{index}"
    );
    let pages = read_pages(&out);
    let binary = file_text(&pages, "gauge.html");
    assert!(
        binary.contains(
            "<a class=\"cross\" href=\"dial_lib.html#type.dial_lib.Dial\">dial_lib::Dial</a>"
        ),
        "{binary}"
    );
    assert!(ids(file_text(&pages, "dial_lib.html")).contains("type.dial_lib.Dial"));
}

const REVERSE_ORDER_CASES: [(&str, &[&str]); 2] = [
    ("garden", &["alpha", "beta", "facade"]),
    ("values", &["origin", "relay", "front"]),
];

#[test]
fn naming_the_crates_in_reverse_gives_the_same_files() {
    for (workspace, members) in REVERSE_ORDER_CASES {
        let crates = workspaces().join(workspace).join("crates");
        let dirs: Vec<PathBuf> = members.iter().map(|name| crates.join(name)).collect();
        let forward: Vec<&str> = dirs.iter().map(|dir| text(dir)).collect();
        let reversed: Vec<&str> = forward.iter().rev().copied().collect();
        let tmp = tempfile::tempdir().expect("a temporary folder can be made");
        let (first, second) = (tmp.path().join("first"), tmp.path().join("second"));
        assert!(vibelight(&forward, &first).status.success(), "{workspace}");
        assert!(
            vibelight(&reversed, &second).status.success(),
            "{workspace}"
        );
        let files = read_plain(&first);
        assert!(
            files == read_plain(&second),
            "{workspace}: the order changed a file"
        );
        assert!(
            files == goldens_of(workspace),
            "{workspace}: named crates differ from the workspace run"
        );
    }
}

#[test]
fn the_first_named_crate_sets_the_base_outside_a_workspace() {
    let tmp = support::scratch("follow-base");
    let repo = tmp.path();
    fs::write(repo.join("vibelight.toml"), "follow = ['**']\n").unwrap();
    let files = &[("src/lib.rs", "pub fn f() {}")];
    write_crate(
        &repo.join("a"),
        "a",
        "[dependencies]\nchild = { path = 'child' }\n",
        files,
    );
    write_crate(&repo.join("a/child"), "child", "", files);
    write_crate(&repo.join("b"), "b", "", files);
    for (first, second) in [("a", "b"), ("b", "a")] {
        let result = vibelight_in(repo, &[first, second, "-o", "out"]);
        assert!(result.status.success(), "{result:?}");
        let md = markdown(&repo.join("out"));
        let index = fs::read_to_string(md.join("index.md")).unwrap();
        assert!(
            index.contains(&format!("]({first}.md): `.`, selected")),
            "{index}"
        );
        assert_eq!(md.join("child.md").exists(), first == "a", "{index}");
    }
}

#[test]
fn follow_globs_pull_in_only_the_matching_path_dependencies() {
    let (_tmp, repo) = workspace_copy("garden", "follow = [\"crates/b*\"]\n");
    let result = vibelight_in(&repo, &["crates/alpha", "-o", "out"]);
    assert!(result.status.success(), "{:?}", lines(&result.stderr));
    let written = read_plain(&repo.join("out"));
    assert_eq!(
        names(&written),
        ["alpha.html", "alpha.md", "beta.html", "beta.md"]
    );
    let goldens = goldens_of("garden");
    let expected: Vec<(&str, &str)> = html_pages(&goldens)
        .into_iter()
        .filter(|(name, _)| name.starts_with("alpha.") || name.starts_with("beta."))
        .collect();
    assert!(
        html_pages(&written) == expected,
        "alpha and beta only, and the same pages as in the larger run; the markdown is \
         contextual to the run"
    );
}

/// Returns each link target in an HTML page: its `href` values.
fn hrefs(page: &str) -> Vec<String> {
    let open = "href=\"";
    let mut out = Vec::new();
    let mut rest = page;
    while let Some(at) = rest.find(open) {
        let after = &rest[at + open.len()..];
        let end = after.find('"').expect("a link closes");
        out.push(after[..end].replace("&amp;", "&"));
        rest = &after[end..];
    }
    out
}

/// Returns the source file each location of a markdown outline names, as
/// a path from the outline's folder: the `root` of the outline of the
/// target that holds the file, joined with the file.
fn sources(page: &str, pages: &[(String, PathBuf, String)]) -> Vec<PathBuf> {
    let root_of = |stem: Option<&str>| match stem {
        None => support::root_of(page),
        Some(stem) => {
            let file = format!("{stem}.md");
            let (_, _, other) = (pages.iter().find(|(name, _, _)| *name == file))
                .unwrap_or_else(|| panic!("no {file} for a location"));
            support::root_of(other)
        }
    };
    (support::locations(page).iter())
        .map(|loc| {
            let (stem, file) = support::split_location(loc);
            Path::new(&root_of(stem)).join(file)
        })
        .collect()
}

/// Returns every anchor id a page defines.
fn ids(page: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = page;
    while let Some(at) = rest.find(" id=\"") {
        let after = &rest[at + 5..];
        let end = after.find('"').expect("an id closes");
        out.insert(after[..end].to_owned());
        rest = &after[end..];
    }
    out
}

/// How many links of each kind a run's pages hold.
struct Links {
    same: usize,
    cross: usize,
    source: usize,
    /// Cross-page links to a function, constant, or static.
    values: usize,
    /// Links to a page on the web, which no file of the run can answer.
    outside: usize,
}

/// Runs a copy of a workspace fixture and checks that every link of every
/// outline reaches a file and an id that exist, from the folder the outline
/// sits in.
fn every_link_lands(name: &str) -> Links {
    let (_tmp, repo) = workspace_copy(name, MEMBERS);
    let out = repo.join("out");
    assert!(vibelight_in(&repo, &["-o", "out"]).status.success());
    let mut pages: Vec<(String, PathBuf, String)> = Vec::new();
    let md = markdown(&out);
    for (file, page) in read_outputs(&md) {
        if file != "index.md" && has_ext(&file, "md") {
            pages.push((file, md.clone(), page));
        }
    }
    for (file, page) in read_pages(&out) {
        pages.push((file, out.clone(), page));
    }
    let mut counts = Links {
        same: 0,
        cross: 0,
        source: 0,
        values: 0,
        outside: 0,
    };
    for (file, folder, page) in &pages {
        if has_ext(file, "md") {
            for source in sources(page, &pages) {
                assert!(
                    folder.join(&source).is_file(),
                    "{file}: {} names no file",
                    source.display()
                );
                counts.source += 1;
            }
            continue;
        }
        for href in hrefs(page) {
            if href.starts_with("https://") {
                counts.outside += 1;
                continue;
            }
            let (target, fragment) = href.split_once('#').unwrap_or((href.as_str(), ""));
            let value = ["fn.", "const.", "static."]
                .iter()
                .any(|kind| fragment.starts_with(kind));
            if target.is_empty() {
                assert!(
                    ids(page).contains(fragment),
                    "{file}: #{fragment} is missing"
                );
                counts.same += 1;
            } else if let Some((_, _, other)) = pages.iter().find(|(name, _, _)| name == target) {
                // A link with no fragment names a whole page, as the index's
                // link to each outline does.
                assert!(
                    fragment.is_empty() || ids(other).contains(fragment),
                    "{file}: {href} is missing"
                );
                counts.cross += 1;
                counts.values += usize::from(value);
            } else {
                assert!(
                    folder.join(target).is_file(),
                    "{file}: {href} names no file"
                );
                counts.source += 1;
            }
        }
    }
    counts
}

#[test]
fn every_link_of_a_multi_crate_run_reaches_a_file_and_id_that_exist() {
    let found = every_link_lands("garden");
    assert!(
        found.same > 15 && found.cross >= 8 && found.source > 20,
        "same-page, cross-crate, and source links; the facade's page links into the crates \
         that define its API rather than into itself: {} {} {}",
        found.same,
        found.cross,
        found.source
    );
    assert_eq!(found.values, 0, "the garden links no function");
    assert_eq!(
        found.outside, 1,
        "only the overview's link to the page that defines instability leaves the file"
    );
}

#[test]
fn a_function_re_exported_twice_links_to_the_crate_that_defines_it() {
    let (_tmp, repo) = workspace_copy("values", MEMBERS);
    let result = vibelight_in(&repo, &["-o", "out"]);
    assert!(result.status.success(), "{:?}", lines(&result.stderr));
    assert!(
        result.stderr.is_empty(),
        "no name is unresolved or ambiguous"
    );
    let written = read_plain(&repo.join("out"));
    let expected = goldens_of("values");
    assert_eq!(written.len(), 6);
    for ((file, got), (_, want)) in written.iter().zip(&expected) {
        assert!(
            got == want,
            "{file} differs from its golden\n--- expected\n{want}\n--- actual\n{got}"
        );
    }
    let front = file_text(&written, "front.html");
    let link = "<a class=\"cross\" href=\"origin.html#fn.origin.gauge.measure\">";
    assert!(
        front.contains(&format!("Defined in {link}origin::gauge::measure</a>")),
        "the facade's page goes past relay to the crate that defines the function"
    );
    assert!(
        front
            .contains("<code><span class=\"c\"><a href=\"#api.measure\">measure</a></span></code>"),
        "a doc link to a name that front's API shows goes to its heading on front's page"
    );
    let index = fs::read_to_string(markdown(&repo.join("out")).join("index.md")).unwrap();
    let (uses, architecture) = index.split_once("\n## Architecture\n").unwrap();
    assert!(
        !architecture.contains("### Public names defined"),
        "{index}"
    );
    assert!(
        uses.ends_with(
            "- `front` uses `relay` (4 items); instability 1.00\n\
             - `origin` used by `relay` (6 items); instability 0.00\n\
             - `relay` uses `origin` (6 items); used by `front` (4 items); instability 0.50\n"
        ),
        "front depends only on relay, so its uses of origin's three values and of the type \
         `Reading` count for relay, which re-exports those and two more of origin's \
         types:\n{index}"
    );
}

#[test]
fn every_value_link_of_the_values_run_lands_on_an_id_of_the_defining_page() {
    let found = every_link_lands("values");
    assert_eq!(
        found.values, 6,
        "relay and front are facades, and each one's page names where origin defines its three \
         values; a doc link to `measure` stays on the facade's page"
    );
    assert_eq!(
        found.cross, 27,
        "the six value links, the three links from relay's page to the types that origin \
         defines, the three links of front's page for the type it names and does not \
         re-export, which are one from a signature to origin's page and the crate and the \
         item on relay's page, then on the overview the eight links of its tables and the \
         seven names on the three rows of its layers"
    );
    assert_eq!(
        found.outside, 1,
        "only the overview's link to the page that defines instability leaves the file"
    );
}

#[test]
fn a_facade_prints_an_unused_item_dim_in_its_list_by_module_and_in_no_other() {
    let (_tmp, repo) = workspace_copy("values", MEMBERS);
    assert!(vibelight_in(&repo, &["-o", "out"]).status.success());
    let written = read_plain(&repo.join("out"));
    let relay = file_text(&written, "relay.html");
    // Returns the dim links of one list of the sidebar, which ends at the
    // next rule or at the end of the sidebar.
    let dim = |class: &str| -> Vec<&str> {
        let open = format!("<ul class=\"{class}\">");
        let from = relay.find(&open).expect("the sidebar has the list");
        let rest = &relay[from..];
        let end = ["<hr>", "</nav>"]
            .iter()
            .filter_map(|mark| rest.find(mark))
            .min()
            .expect("the list ends");
        rest[..end]
            .lines()
            .filter(|line| line.contains("<a class=\"dim\""))
            .collect()
    };
    assert_eq!(
        dim("modules"),
        [
            "<li><a class=\"dim\" href=\"#fn.relay.read\">read()</a></li>",
            "<li><a class=\"dim\" href=\"#api.taps.Tap\"><b>Tap</b></a></li>"
        ],
        "front, the one user of relay, names `Reading`, so it uses `Scale`, the type of a \
         public field; no code of front leads to `read`, or to `Tap`, which only private \
         data names"
    );
    assert_eq!(
        dim("symbols"),
        Vec::<&str>::new(),
        "the list of every symbol by name is for finding a symbol"
    );
    assert!(
        relay.contains("1 crate here uses relay. 2 of its 7 items are unused."),
        "the page counts the two"
    );
}

#[test]
#[cfg(any(windows, target_os = "macos"))]
fn a_case_only_rename_keeps_the_current_outline_and_simultaneous_names_conflict() {
    let tmp = support::scratch("case-rename");
    let repo = tmp.path();
    for (dir, name) in [("one", "Cat"), ("two", "cat")] {
        write_crate(
            &repo.join(dir),
            name,
            "",
            &[("src/lib.rs", "pub fn f() {}")],
        );
        let result = vibelight_in(repo, &[dir, "-o", "out"]);
        assert!(result.status.success(), "{result:?}");
        assert!(
            markdown(&repo.join("out"))
                .join(format!("{name}.md"))
                .is_file()
        );
    }
    let clash = vibelight_in(repo, &["one", "two", "-o", "both"]);
    assert_eq!(clash.status.code(), Some(1));
    let message = String::from_utf8_lossy(&clash.stderr);
    assert!(
        message.contains("md/Cat.md") && message.contains("md/cat.md"),
        "{message}"
    );
    assert!(!repo.join("both").exists());
}

#[test]
fn two_crates_that_would_write_one_file_name_are_an_error() {
    let (_tmp, repo) = workspace_copy("clash", MEMBERS);
    let result = vibelight_in(&repo, &["-o", "out"]);
    assert_eq!(result.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains(
            "one and two would both write md/same.md and use the same page in index.html"
        ),
        "{stderr}"
    );
    assert!(!repo.join("out").exists());
}

#[test]
fn external_records_show_the_doc_summary_of_an_item_from_another_crate_of_the_run() {
    let (_tmp, repo) = workspace_copy("garden", MEMBERS);
    assert!(vibelight_in(&repo, &["-o", "out"]).status.success());
    let md = markdown(&repo.join("out"));
    let facade = fs::read_to_string(md.join("facade.md")).unwrap();
    assert!(
        facade.contains(
            "{\"k\":\"external\",\"path\":\"alpha::Meter\",\"uses\":1,\"named_by\":[\"Panel\"],\
             \"summary\":\"A meter that reads a gauge of beta.\"}\n\
             {\"k\":\"external\",\"path\":\"alpha::Reads\",\"uses\":2,\
             \"named_by\":[\"crate\",\"Panel\"],\"summary\":\"A trait other crates implement.\"}\n"
        ),
        "{facade}"
    );
    let alpha = fs::read_to_string(md.join("alpha.md")).unwrap();
    assert!(
        alpha.contains(
            "{\"k\":\"external\",\"path\":\"delta::Stray\",\"uses\":1,\"named_by\":[\"Meter\"]}\n"
        ),
        "a crate outside the run has no summary:\n{alpha}"
    );
}

#[test]
fn one_named_crate_with_nothing_to_outline_still_fails() {
    let testonly = workspaces().join("garden").join("crates").join("testonly");
    let tmp = tempfile::tempdir().expect("a temporary folder can be made");
    let result = vibelight(&[text(&testonly)], tmp.path());
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("not a crate"));
}

const ROOTED: &str = r#"*Updated 2026-01-01T00:00:00Z*
{"k":"vibelight-outline","schema":2,"crate":"rooted","target":"lib"}
{"k":"modules","items":[{"path":"crate","from":6,"to":9}]}
{"k":"lead","id":"no-observed-name-use","mode":"lexical","subjects":["Root"],"evidence":"no hit of `Root` in the scanned sources beyond its 1 declaration","locs":["src/lib.rs:0"],"limits":["external-consumers","generated-code","macros"]}
{"k":"surface","path":"Root","kind":"struct"}
{"k":"mod","path":"crate","loc":"src/lib.rs:0","types":1,"mix":{"pub":1}}
{"k":"doc","path":"crate","text":"The root package."}
{"k":"struct","path":"Root","rust":"pub struct Root","loc":"src/lib.rs:0"}
{"k":"doc","path":"Root","text":"A root type."}
"#;

#[test]
fn a_root_manifest_that_is_also_a_package_is_outlined_with_its_members() {
    let tmp = tempfile::tempdir().expect("a temporary folder can be made");
    let root = tmp.path().join("rooted");
    let root_lib = "//! The root package.\n\n/// A root type.\npub struct Root;\n";
    let member_lib = "//! A member.\n\n/// A member type.\npub struct Leaf;\n";
    write_crate(
        &root,
        "rooted",
        "\n[workspace]\nmembers = [\"sub\"]\n",
        &[("src/lib.rs", root_lib)],
    );
    write_crate(&root.join("sub"), "sub", "", &[("src/lib.rs", member_lib)]);
    let result = vibelight_in(&root.join("sub"), &[]);
    assert!(result.status.success(), "{:?}", lines(&result.stderr));
    assert!(
        root.join("vibelight.toml").is_file(),
        "the root got the config"
    );
    let files = read_plain(&root.join(".vibelight"));
    assert_eq!(
        names(&files),
        ["rooted.html", "rooted.md", "sub.html", "sub.md"]
    );
    assert!(files[1].1 == ROOTED, "rooted.md differs:\n{}", files[1].1);
}

#[test]
fn a_function_named_like_its_module_links_through_a_re_export() {
    let tmp = tempfile::tempdir().expect("a temporary folder can be made");
    let repo = tmp.path().join("namesake");
    write_crate(
        &repo.join("inner"),
        "inner",
        "",
        &[
            (
                "src/lib.rs",
                "//! Inner.\nmod display_chain;\n\npub use display_chain::display_chain;\n",
            ),
            (
                "src/display_chain.rs",
                "/// Shows a chain.\npub fn display_chain() -> String {\n    String::new()\n}\n",
            ),
        ],
    );
    write_crate(
        &repo.join("outer"),
        "outer",
        "\n[dependencies]\ninner = { path = \"../inner\" }\n",
        &[(
            "src/lib.rs",
            "//! Outer.\n\npub use inner::display_chain;\n",
        )],
    );
    fs::write(
        repo.join("vibelight.toml"),
        "crates = [\"inner\", \"outer\"]\n",
    )
    .expect("the config can be written");
    let result = vibelight_in(&repo, &["-o", "out"]);
    assert!(result.status.success(), "{:?}", lines(&result.stderr));
    assert!(
        result.stderr.is_empty(),
        "no name is unresolved or ambiguous"
    );
    let written = read_plain(&repo.join("out"));
    let link = "<a class=\"cross\" href=\"inner.html#fn.inner.display_chain.display_chain\">";
    let outer = file_text(&written, "outer.html");
    assert!(
        outer.contains(&format!(
            "Defined in {link}inner::display_chain::display_chain</a>"
        )),
        "the facade's page names the function where its crate defines it:\n{outer}"
    );
    let inner = file_text(&written, "inner.html");
    assert!(
        inner.contains(
            "<span class=\"k\">using</span> \
             <a href=\"#fn.inner.display_chain.display_chain\">display_chain::display_chain</a>"
        ),
        "the crate's own re-export links to the function, not past the module:\n{inner}"
    );
}
