//! Exercise the default format through the CLI. The record goldens opt in
//! to JSON Lines separately.

use std::fs;

use crate::config::{MEMBERS, garden};
use crate::support::{lines, vibelight_default};

fn check_ranges(text: &str) {
    let lines: Vec<_> = text.lines().collect();
    let mut checked = 0;
    for row in lines.iter().filter(|line| line.starts_with("| `")) {
        let cells: Vec<_> = row.trim_matches('|').split('|').map(str::trim).collect();
        assert_eq!(cells.len(), 5, "{row}");
        for span in &cells[2..] {
            if *span == "—" {
                continue;
            }
            let (a, b) = span.split_once('–').expect("inclusive range");
            let from: usize = a.parse().expect("first line");
            let to: usize = b.parse().expect("last line");
            assert_eq!(lines[from - 1], format!("### {}", cells[0]));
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
            assert!(paths.contains("`Meter`"));
            assert!(declarations.contains("/// A meter that reads a gauge of beta."));
            assert!(declarations.contains("pub struct Meter"));
            assert!(text.contains("## External references\n"));
        } else if name == "facade" {
            assert!(paths.contains("[`alpha::Meter`](alpha.md) · `src/lib.rs:6`"));
            assert!(paths.contains("A meter that reads a gauge of beta."));
            assert!(paths.contains("[`beta::parts::Gauge`](beta.md)"));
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
