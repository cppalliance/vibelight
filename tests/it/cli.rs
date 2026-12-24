//! Runs the binary the ways a user does: targets, output folders, line
//! endings, exit codes, and repeat runs.

use std::fs;

use crate::support::{
    copy_dir, fixture_names, fixtures, input_of, lines, markdown, names, outputs, page, read_pages,
    read_run, run, rust_files, scratch, vibelight_default, vibelight_in, write_crate,
};

#[test]
fn sibling_crates_outside_a_workspace_keep_distinct_parse_warnings() {
    let tmp = scratch("sibling-warnings");
    let repo = tmp.path();
    for name in ["a", "b"] {
        write_crate(
            &repo.join(name),
            name,
            "",
            &[("src/lib.rs", "fn unfinished( {\n")],
        );
    }
    let check = |count: usize| {
        let result = vibelight_in(repo, &["a", "b", "-o", "out"]);
        assert!(result.status.success(), "{result:?}");
        let stderr = String::from_utf8(result.stderr).unwrap();
        assert_eq!(
            stderr.matches("cannot parse this file").count(),
            count,
            "{stderr}"
        );
        assert_eq!(stderr.contains("warning: src/lib.rs:1:"), count == 2);
        assert!(stderr.contains("/b/src/lib.rs:1:"), "{stderr}");
    };
    check(2);
    fs::write(repo.join("a/src/lib.rs"), "pub fn ok() {}\n").unwrap();
    check(1);
}

#[test]
fn a_new_config_is_announced_even_when_it_selects_no_crates() {
    let tmp = scratch("creation-note");
    let repo = tmp.path();
    fs::write(
        repo.join("Cargo.toml"),
        "[workspace]\nmembers = ['xtask']\n",
    )
    .unwrap();
    write_crate(
        &repo.join("xtask"),
        "xtask",
        "",
        &[("src/main.rs", "fn main() {}\n")],
    );
    let path = repo.join("vibelight.toml");
    let failed = |first: bool| {
        let result = vibelight_in(repo, &[]);
        assert_eq!(result.status.code(), Some(1));
        let stderr = String::from_utf8(result.stderr).unwrap();
        assert_eq!(
            stderr.starts_with("note: created vibelight.toml"),
            first,
            "{stderr}"
        );
        assert!(stderr.contains("no crate of the run has anything to outline"));
        fs::read(&path).unwrap()
    };
    let config = failed(true);
    assert_eq!(failed(false), config);
    fs::write(&path, "workspace = true\nexclude = []\n").unwrap();
    assert!(vibelight_in(repo, &[]).status.success());
    assert!(repo.join(".vibelight/md/xtask.md").is_file());
}

#[test]
fn a_second_run_gives_identical_bytes() {
    let tmp = tempfile::tempdir().expect("a temporary folder can be made");
    let input = fixtures().join("prompt");
    let first = tmp.path().join("first");
    let second = tmp.path().join("second");
    assert!(run(&input, &first).status.success());
    assert!(run(&input, &second).status.success());
    let one = read_run(&first);
    assert!(
        one.iter()
            .all(|(_, text)| text.contains("\"root\":\"") || text.contains("Source: "))
    );
    assert_eq!(one, read_run(&second));
    assert_eq!(
        fs::read(markdown(&first).join("index.md")).unwrap(),
        fs::read(markdown(&second).join("index.md")).unwrap()
    );
}

#[test]
fn crlf_copies_give_the_same_output() {
    for name in fixture_names() {
        let original = fixtures().join(&name);
        let tmp = tempfile::tempdir().expect("a temporary folder can be made");
        let copy = tmp.path().join(&name);
        copy_dir(&original, &copy);
        for path in rust_files(&copy) {
            let text = fs::read_to_string(&path).expect("a fixture file is readable");
            fs::write(&path, text.replace('\n', "\r\n")).expect("a fixture copy is writable");
        }
        assert_eq!(
            outputs(&input_of(&original)),
            outputs(&input_of(&copy)),
            "{name}"
        );
    }
}

#[test]
fn a_missing_output_folder_is_created_and_files_are_overwritten() {
    let tmp = tempfile::tempdir().expect("a temporary folder can be made");
    let out = tmp.path().join("a").join("b");
    let input = fixtures().join("structs");
    assert!(run(&input, &out).status.success());
    let outline = markdown(&out).join("structs.md");
    fs::write(&outline, "stale").expect("the output is writable");
    assert!(run(&input, &out).status.success());
    let text = fs::read_to_string(&outline).expect("the outline was written");
    assert!(text.starts_with("*Updated 2026-01-01T00:00:00Z*\n"));
    assert!(crate::support::evidence(&text).starts_with(
        "{\"k\":\"vibelight-outline\",\"schema\":2,\"crate\":\"structs\",\"target\":\"lib\",\
         \"root\":\""
    ));
    assert!(
        (read_pages(&out).iter()).any(|(name, _)| name == "structs.html"),
        "the HTML file is in the folder itself"
    );
    assert!(
        !out.join(".gitignore").exists(),
        "a folder -o names is not vibelight's own"
    );
}

#[test]
fn stdout_lists_the_written_paths_sorted() {
    let tmp = tempfile::tempdir().expect("a temporary folder can be made");
    let result = run(&fixtures().join("multi"), &tmp.path().join("out"));
    let stdout = String::from_utf8(result.stdout).expect("stdout is UTF-8");
    let names: Vec<String> = stdout
        .lines()
        .map(|l| {
            let mut parts = l.rsplit(['/', '\\']);
            let name = parts.next().expect("a path has a name");
            let folder = parts.next().expect("a path has a folder");
            format!("{folder}/{name}")
        })
        .collect();
    assert_eq!(
        names,
        [
            "out/index.html",
            "md/index.md",
            "md/multi-cli.md",
            "md/multi.md"
        ],
        "the HTML file is in the folder, and the markdown in its `md` folder"
    );
}

#[test]
fn index_targets_keep_their_own_outlines_and_pages() {
    let tmp = scratch("index-targets");
    let dir = tmp.path();
    write_crate(
        dir,
        "index",
        "",
        &[
            ("src/lib.rs", "pub fn exported() {}"),
            ("src/main.rs", "fn main() {}"),
        ],
    );
    fs::write(dir.join("Index.rs"), "pub fn standalone() {}").unwrap();
    for (input, stem, symbol, format) in [
        (".", "index.lib", "exported", "markdown"),
        (".", "index.bin", "main", "jsonl"),
        ("Index.rs", "Index.file", "standalone", "markdown"),
    ] {
        let out = dir.join(stem);
        let mut command = vibelight_default();
        command
            .arg(dir.join(input))
            .args(["--markdown-format", format, "-o"])
            .arg(&out);
        let result = command.output().unwrap();
        assert!(result.status.success(), "{result:?}");
        let before = read_pages(&out);
        let again = command.output().unwrap();
        assert!(again.status.success(), "{again:?}");
        assert_eq!(result.stdout, again.stdout);
        assert_eq!(before, read_pages(&out));
        let md = markdown(&out);
        let index = fs::read_to_string(md.join("index.md")).unwrap();
        assert!(index.contains(&format!("]({stem}.md)")), "{index}");
        assert!(
            fs::read_to_string(md.join(format!("{stem}.md")))
                .unwrap()
                .contains(symbol)
        );
        assert!(page(&out, "index").contains(&format!("href=\"{stem}.html\"")));
        assert!(page(&out, stem).contains(symbol));
    }
}

#[test]
fn the_markdown_index_reports_each_outline_size_and_the_overview_lists_each_page() {
    let tmp = tempfile::tempdir().expect("a temporary folder can be made");
    let out = tmp.path().join("out");
    assert!(run(&fixtures().join("multi"), &out).status.success());
    let index = fs::read_to_string(markdown(&out).join("index.md")).expect("the index was written");
    let page = page(&out, "index");
    for stem in ["multi", "multi-cli"] {
        let bytes = fs::read(markdown(&out).join(format!("{stem}.md")))
            .expect("the outline was written")
            .len();
        let kb = bytes.div_ceil(1024);
        assert!(
            index.contains(&format!(
                "- [{stem}.md]({stem}.md): `.`, selected, {kb} KB\n"
            )),
            "{index}"
        );
        assert!(page.contains(&format!("href=\"{stem}.html\">")), "{page}");
    }
    assert!(
        page.contains("<span class=\"badge\">bin</span>"),
        "the binary is marked: {page}"
    );
}

#[test]
fn a_custom_lib_path_is_read_from_the_manifest() {
    let tmp = tempfile::tempdir().expect("a temporary folder can be made");
    let dir = tmp.path().join("custom");
    write_crate(
        &dir,
        "custom",
        "[lib]\nname = \"core-x\"\npath = \"lib/top.rs\"\n",
        &[(
            "lib/top.rs",
            "//! Top.\n\n/// A thing.\npub struct Thing;\n",
        )],
    );
    let written = outputs(&dir);
    assert_eq!(names(&written), ["core_x.html", "core_x.md"]);
    assert!(
        written[1]
            .1
            .contains("{\"k\":\"struct\",\"path\":\"Thing\",\"rust\":\"pub struct Thing\",")
    );
}

#[test]
fn unusable_input_exits_with_1() {
    let tmp = tempfile::tempdir().expect("a temporary folder can be made");
    let out = tmp.path().join("out");
    let empty = tmp.path().join("empty");
    fs::create_dir_all(&empty).expect("a folder can be made");
    let result = run(&empty, &out);
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("not a crate"));
    let workspace = tmp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("a folder can be made");
    fs::write(workspace.join("Cargo.toml"), "[workspace]\nmembers = []\n")
        .expect("a manifest can be written");
    let result = run(&workspace, &out);
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("workspace manifest"));
}

#[test]
fn usage_errors_keep_clap_exit_code() {
    let tmp = tempfile::tempdir().expect("a temporary folder can be made");
    let result = vibelight_in(tmp.path(), &[]);
    assert_eq!(result.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("name a crate, or run vibelight inside a Rust repository"),
        "{stderr}"
    );
    for removed in ["--facts", "--workspace", "--check", "--no-source-links"] {
        let result = vibelight_in(tmp.path(), &[".", removed]);
        assert_eq!(result.status.code(), Some(2), "{removed}");
    }
}

#[test]
fn warnings_name_file_and_line_and_end_with_a_count() {
    let tmp = tempfile::tempdir().expect("a temporary folder can be made");
    let result = run(&fixtures().join("unparsable"), tmp.path());
    assert!(result.status.success());
    let stderr = lines(&result.stderr);
    assert!(
        stderr
            .iter()
            .any(|l| l.starts_with("warning: src/broken.rs:1: cannot parse")),
        "{stderr:?}"
    );
    assert!(
        stderr
            .iter()
            .any(|l| l == "warning: src/lib.rs:9: unsupported verbatim impl item"),
        "{stderr:?}"
    );
    assert!(
        stderr
            .iter()
            .any(|l| l == "warning: src/lib.rs:15: unsupported verbatim item"),
        "{stderr:?}"
    );
    assert_eq!(stderr.last().map(String::as_str), Some("3 warnings"));
}

#[test]
fn spellings_add_one_warning_line_only_when_an_item_has_two_spellings() {
    let tmp = tempfile::tempdir().expect("a temporary folder can be made");
    let result = run(&fixtures().join("spellings"), &tmp.path().join("two"));
    assert!(result.status.success());
    assert_eq!(
        lines(&result.stderr),
        [
            "warning: 6 items written more than one way; see spelling records",
            "1 warning"
        ]
    );
    let result = run(&fixtures().join("spellings-none"), &tmp.path().join("one"));
    assert!(result.status.success());
    assert!(
        result.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn changing_a_declaration_changes_the_output() {
    let tmp = tempfile::tempdir().expect("a temporary folder can be made");
    let copy = tmp.path().join("structs");
    copy_dir(&fixtures().join("structs"), &copy);
    let lib = copy.join("src").join("lib.rs");
    let text = fs::read_to_string(&lib).expect("the fixture is readable");
    fs::write(&lib, text.replace("pub x: i32", "pub x: i64")).expect("the copy is writable");
    let before = outputs(&fixtures().join("structs"));
    let after = outputs(&copy);
    assert_ne!(before, after);
}
