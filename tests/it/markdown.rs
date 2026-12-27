//! Exercise the default format through the CLI. The record goldens opt in
//! to JSON Lines separately.

use std::fs;

use pulldown_cmark::{Event, Parser, Tag, TagEnd};

use crate::config::{MEMBERS, garden};
use crate::support::{
    fixture_names, fixtures, input_of, lines, run, scratch, vibelight_default, write_crate,
};

fn check_ranges(text: &str) {
    let lines: Vec<_> = text.lines().collect();
    let guide = lines
        .iter()
        .find(|line| line.starts_with("Caller view:"))
        .expect("outline table guide");
    let caller_end: usize = guide
        .strip_prefix("Caller view: lines 1 to ")
        .and_then(|s| s.split_once('.'))
        .expect("caller range starting at the timestamp")
        .0
        .parse()
        .expect("last caller line");
    assert_ne!(lines[caller_end - 1], "");
    assert!(caller_end == lines.len() || lines[caller_end].is_empty());
    assert!(!lines[..caller_end].iter().any(|l| matches!(
        *l,
        "## Internal declarations" | "## Implementation and uses" | "## Automated leads"
    )));
    for section in guide.split(" · ").skip(1) {
        let (caption, anchor) = section
            .strip_prefix('[')
            .expect("opening link bracket")
            .strip_suffix(')')
            .expect("closing link parenthesis")
            .split_once("](#")
            .expect("section link");
        let (title, range) = caption.rsplit_once(' ').expect("section label and range");
        let (first, last) = range.split_once('–').expect("inclusive section range");
        let from = first.parse::<usize>().expect("first section line");
        let to = last.parse::<usize>().expect("last section line");
        assert!(from > caller_end);
        assert_eq!(lines[from - 1], format!("## {title}"));
        assert_eq!(anchor, title.to_ascii_lowercase().replace(' ', "-"));
        assert!(lines[to - 1].starts_with("```"));
        assert!(to == lines.len() || lines[to + 1].starts_with("## "));
    }
    let mut checked = 0;
    for row in lines.iter().filter(|line| line.starts_with("| `")) {
        let cells: Vec<_> = row.trim_matches('|').split('|').map(str::trim).collect();
        assert_eq!(cells.len(), 5, "{row}");
        for span in &cells[2..] {
            if *span == "—" {
                continue;
            }
            let (range, destination) = span
                .strip_prefix('[')
                .and_then(|link| link.strip_suffix(')'))
                .and_then(|link| link.split_once("](#"))
                .expect("range link");
            let (a, b) = range.split_once('–').expect("inclusive range");
            let from: usize = a.parse().expect("first line");
            let to: usize = b.parse().expect("last line");
            if destination.starts_with("api-") {
                assert!(to <= caller_end, "{row}");
            } else {
                assert!(from > caller_end, "{row}");
            }
            assert_eq!(
                lines[from - 1],
                format!("### {} <a id=\"{destination}\"></a>", cells[0])
            );
            assert!(from < to && !lines[to - 1].is_empty());
            assert!(to == lines.len() || lines[to].is_empty());
            checked += 1;
        }
    }
    assert!(checked > 0, "{text}");
}

#[test]
fn default_run_starts_with_the_review_then_the_contract_and_verification() {
    let (_tmp, repo) = garden(MEMBERS);
    let result = vibelight_default().current_dir(&repo).output().unwrap();
    assert!(result.status.success(), "{:?}", lines(&result.stderr));
    let out = repo.join(".vibelight");
    let md = out.join("md");
    let prompt = include_str!("../../src/md/review.md").trim();
    for name in ["alpha", "beta", "facade"] {
        let text = fs::read_to_string(md.join(format!("{name}.md"))).unwrap();
        assert!(text.starts_with(&format!(
            "*Updated 2026-01-01T00:00:00Z*\n<!-- vibelight-outline -->\n\n{prompt}\n\n"
        )));
        assert!(!text.contains("```jsonl"));
        assert!(text.contains(&format!("`../../crates/{name}`")));
        let (_, api) = text.split_once("## Public paths\n").unwrap();
        let (paths, rest) = api.split_once("## Public API\n").unwrap();
        let (declarations, _) = rest.split_once("## Implementation and uses\n").unwrap();
        if name == "alpha" {
            let (_, body) = text.split_once(prompt).unwrap();
            assert_eq!(body.trim_start(), include_str!("markdown-expected.md"));
            assert!(paths.contains("`Meter`"));
            assert!(declarations.contains("> A meter that reads a gauge of beta."));
            assert!(declarations.contains("pub struct Meter"));
            assert!(text.contains("## External references\n"));
        } else if name == "facade" {
            assert!(paths.contains("[`alpha::Meter`](alpha.md#api-0) · `src/lib.rs:6`"));
            assert!(paths.contains("A meter that reads a gauge of beta."));
            assert!(paths.contains("[`beta::parts::Gauge`](beta.md#api-1)"));
        }
        check_ranges(&text);
    }
    let html = fs::read(out.join("index.html")).unwrap();
    let result = vibelight_default()
        .current_dir(&repo)
        .args(["--markdown-format", "jsonl"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{:?}", lines(&result.stderr));
    let records = fs::read_to_string(md.join("alpha.md")).unwrap();
    assert!(records.contains("```jsonl\n{\"k\":\"vibelight-outline\",\"schema\":2,"));
    assert_eq!(html, fs::read(out.join("index.html")).unwrap());
}

#[test]
fn each_job_links_to_its_literal_filename_in_both_formats() {
    let tmp = scratch("markdown-job-links");
    let dir = tmp.path();
    let out = dir.join("out");
    for (stem, url) in [
        (
            "a #1 (test) [x] 20%",
            "a%20%231%20%28test%29%20%5Bx%5D%2020%25.md",
        ),
        (
            "café&copy;](extra) ![x](y) `z`",
            "caf%C3%A9%26copy%3B%5D%28extra%29%20%21%5Bx%5D%28y%29%20%60z%60.md",
        ),
    ] {
        let input = dir.join(format!("{stem}.rs"));
        fs::write(&input, "pub struct Item;").unwrap();
        let file = format!("{stem}.md");
        let outline = out.join("md").join(&file);
        for format in ["markdown", "jsonl"] {
            let result = vibelight_default()
                .arg(&input)
                .args(["--markdown-format", format, "-o"])
                .arg(&out)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            assert!(outline.is_file());
            assert!(lines(&result.stdout).contains(&outline.display().to_string()));
            let text = fs::read_to_string(out.join("md/index.md")).unwrap();
            let mut links = Vec::new();
            let mut label = String::new();
            let mut in_link = false;
            for event in Parser::new(&text) {
                match event {
                    Event::Start(Tag::Link { dest_url, .. }) => {
                        links.push(dest_url.into_string());
                        in_link = true;
                    }
                    Event::Text(s) if in_link => label.push_str(&s),
                    Event::End(TagEnd::Link) => in_link = false,
                    Event::Start(Tag::Image { .. }) => panic!("unexpected image in {text}"),
                    _ => {}
                }
            }
            assert_eq!(links, [url], "{text}");
            assert_eq!(label, file, "{text}");
        }
    }
}

#[test]
fn reexports_link_to_the_defining_outline_even_for_the_reserved_index_name() {
    let tmp = scratch("markdown-reexport-links");
    let dir = tmp.path();
    write_crate(
        &dir.join("index"),
        "index",
        "",
        &[("src/lib.rs", "pub struct Item;")],
    );
    write_crate(
        &dir.join("facade"),
        "facade",
        "[dependencies]\nindex = { path = \"../index\" }\n",
        &[("src/lib.rs", "pub use index::Item;")],
    );
    let result = vibelight_default()
        .current_dir(dir)
        .args(["facade", "index", "-o", "out"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let md = dir.join("out/md");
    let facade = fs::read_to_string(md.join("facade.md")).unwrap();
    let owner = fs::read_to_string(md.join("index.lib.md")).unwrap();
    assert!(
        facade.contains("[`index.lib::Item`](index.lib.md#api-0)"),
        "{facade}"
    );
    assert!(owner.contains("<a id=\"api-0\"></a>"));
}

#[test]
fn format_is_documented_and_invalid_values_are_usage_errors() {
    let help = vibelight_default().arg("--help").output().unwrap();
    let text = String::from_utf8(help.stdout).unwrap();
    assert!(text.contains("--markdown-format") && text.contains("[default: markdown]"));
    for args in [
        vec!["--markdown-format"],
        vec!["--markdown-format", "unknown"],
    ] {
        let result = vibelight_default().args(args).output().unwrap();
        assert_eq!(result.status.code(), Some(2));
    }
}

#[test]
fn both_formats_cover_every_fixture_and_produce_the_same_html() {
    let mut names = fixture_names();
    names.push("links".to_owned());
    for (i, name) in names.iter().enumerate() {
        let input = input_of(&fixtures().join(name));
        let prefix = format!(
            "both_formats_cover_every_fixture-{}-{i}-",
            std::process::id()
        );
        let tmp = tempfile::Builder::new().prefix(&prefix).tempdir().unwrap();
        let out = tmp.path();
        let records = run(&input, out);
        assert!(
            records.status.success(),
            "{name}: {:?}",
            lines(&records.stderr)
        );
        let html = fs::read(out.join("index.html")).unwrap();
        let default = vibelight_default()
            .arg(&input)
            .arg("-o")
            .arg(out)
            .output()
            .unwrap();
        assert!(
            default.status.success(),
            "{name}: {:?}",
            lines(&default.stderr)
        );
        assert_eq!(default.stdout, records.stdout, "target list for {name}");
        assert!(
            html == fs::read(out.join("index.html")).unwrap(),
            "HTML changed for {name}"
        );
        let mut targets = 0;
        for file in fs::read_dir(out.join("md")).unwrap() {
            let path = file.unwrap().path();
            if path.file_name().unwrap() == "index.md" {
                continue;
            }
            let text = fs::read_to_string(&path).unwrap();
            assert!(
                text.contains("<!-- vibelight-markdown version=\"1\" glossary=\"2\" -->"),
                "{}",
                path.display()
            );
            assert!(
                text.lines().all(|l| l.chars().count() <= 900),
                "wide line in {name}"
            );
            check_ranges(&text);
            match name.as_str() {
                "reexports" => {
                    assert!(text.contains("pub use inner::Thing as OldThing"));
                    assert!(text.contains("> The thing under its old name."));
                }
                "attributes" => {
                    let row = text
                        .split_once("pub use Record as Row")
                        .expect("Row re-export")
                        .0;
                    assert!(
                        row.lines()
                            .rev()
                            .nth(1)
                            .is_some_and(|l| l.contains("#[doc(hidden)]"))
                    );
                }
                _ => {}
            }
            targets += 1;
        }
        assert!(targets > 0, "no target for {name}");
    }
}
