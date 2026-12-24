//! The default public report and the separate, complete outline share one file.
use std::fs;
use std::path::Path;

use crate::config::{MEMBERS, garden};
use crate::support::{data_block, unpack, vibelight_in, write_crate};
use serde_json::Value;

fn report(repo: &Path) -> Value {
    let result = vibelight_in(repo, &[]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let file = fs::read_to_string(repo.join(".vibelight/index.html")).expect("the HTML file");
    assert!(file.contains("prefers-color-scheme: dark"));
    assert!(file.contains(r#"<button class="vl-theme" type="button" value="system""#));
    assert!(file.contains("theme.setAttribute('aria-label', theme.title)"));
    data_block(&file)
}

fn public(data: &Value, stem: &str) -> String {
    let page = data["pages"]
        .as_array()
        .expect("the page list")
        .iter()
        .find(|v| v["stem"] == stem)
        .expect("the target page");
    unpack(page["review"].as_str().expect("a packed review"))
}

#[test]
fn the_same_public_review_follows_exports_in_every_library() {
    let (_tmp, repo) = garden(MEMBERS);
    let data = report(&repo);
    let root = public(&data, "index");
    assert!(root.contains("<em>workspace</em>"));
    assert!(root.contains("<th>Uses</th><th>Used by</th>"));
    assert!(!root.contains("Implementation crates"));
    let (first, rest) = root.split_once("</table>").unwrap();
    assert!(first.contains("Facades <small>1</small>"));
    assert!(first.contains("href=\"facade.html\""));
    assert!(rest.contains("Other crates <small>2</small>"));
    assert!(rest.find("href=\"alpha.html\"").unwrap() < rest.find("href=\"beta.html\"").unwrap());
    for name in ["alpha", "facade"] {
        let page = public(&data, name);
        assert!(page.contains("<em>struct</em> Meter"));
        assert!(page.contains(r##"href="#api.Meter""##));
        assert!(page.contains("Public data <small>4</small>"));
        assert!(page.contains("Public methods <small>1</small>"));
    }
    let facade = public(&data, "facade");
    assert!(facade.contains("alpha.html#api.Meter"));
    assert!(facade.contains("href=\"#api.Gauge\""));
    let other = report(&repo);
    assert_eq!(data, other);
}

#[test]
fn configured_facades_change_the_groups_and_empty_groups_are_omitted() {
    for (globs, titles, order) in [
        (
            r#""crates/facade", "crates/beta""#,
            vec!["Facades", "Other crates"],
            ["beta", "facade", "alpha"],
        ),
        (
            r#""crates/*""#,
            vec!["Facades"],
            ["alpha", "beta", "facade"],
        ),
        ("", vec!["Targets"], ["alpha", "beta", "facade"]),
    ] {
        let (_tmp, repo) = garden(&format!("{MEMBERS}facades = [{globs}]\n"));
        let root = public(&report(&repo), "index");
        let groups: Vec<_> = root
            .split("<table><thead><tr><th>")
            .skip(1)
            .map(|s| s.split_once(" <small>").unwrap().0)
            .collect();
        assert_eq!(groups, titles);
        let names: Vec<_> = root
            .split("<tr><th><a href=\"")
            .skip(1)
            .map(|s| s.split_once(".html\"").unwrap().0)
            .collect();
        assert_eq!(names, order);
    }
}

const SAMPLE: &str = include_str!("review-sample.txt");

#[test]
fn private_data_stops_after_one_level_and_only_public_names_are_searchable() {
    let (_tmp, repo) = garden("crates = [\"sample\"]\n");
    write_crate(
        &repo.join("sample"),
        "sample",
        "",
        &[("src/lib.rs", SAMPLE)],
    );
    let data = report(&repo);
    let page = public(&data, "sample");
    assert_eq!(
        page.replace("><", ">\n<").trim(),
        include_str!("review-expected.html").trim()
    );
    assert!(page.contains("Private data"));
    assert!(!page.contains("nested_secret"));
    assert!(!page.contains("private_method"));
    let search = unpack(
        data["reviewSearch"]
            .as_str()
            .expect("a public search index"),
    );
    assert!(search.contains("change"));
    assert!(!search.contains("Hidden"));
    let md = fs::read_to_string(repo.join(".vibelight/md/sample.md")).expect("the machine outline");
    assert!(md.contains("nested_secret") && md.contains("private_method"));
}
