//! Tests the markdown outline: small crates rendered the way a run renders
//! them, the schema check on outlines that break it, and the schema check
//! on every markdown golden, the inline `ROOTED` golden, and, on request,
//! every outline in a folder.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use syn::{Expr, ExprLit, Item, Lit};

use crate::analysis::tests::{fixture, run};
use crate::md::leads;
use crate::md::slop::check::{Mode, check, check_snapshot};
use crate::md::slop::{AnalysisTarget, RenderInput, render};
use crate::root::TargetKind;

/// Renders the outline of a one-file library, written beside the crate.
fn rendered(lib: &str) -> anyhow::Result<String> {
    let fixture = fixture(&[("src/lib.rs", lib)]);
    let run = run(&fixture);
    let leads = leads::find(&run, &[]).leads;
    let input = RenderInput {
        format: crate::md::Format::Jsonl,
        analysis_target: AnalysisTarget {
            run: &run,
            target: 0,
        },
        leads: &leads,
        quieted: 0,
        stamp: "2026-01-01T00:00:00Z",
        target_kind: TargetKind::Lib,
        shown_dir: ".".to_owned(),
        root: ".".to_owned(),
    };
    render(&input)
}

/// Renders a one-file library's outline, which must meet the schema.
fn outline(lib: &str) -> String {
    let text = rendered(lib).unwrap();
    check(&text, Mode::Raw).unwrap_or_else(|why| panic!("{why}\n{text}"));
    text
}

#[test]
fn a_record_that_no_cut_brings_within_the_cap_fails_the_render() {
    let lib = format!("/// Wide.\npub fn {}() {{}}\n", "a".repeat(950));
    let why = rendered(&lib).unwrap_err().to_string();
    assert!(why.contains("wider than 900 characters"), "{why}");
}

/// Returns the outline's lines of one kind.
fn kind<'t>(text: &'t str, k: &str) -> Vec<&'t str> {
    let open = format!("{{\"k\":\"{k}\",");
    text.lines().filter(|l| l.starts_with(&open)).collect()
}

#[test]
fn a_library_prints_its_header_modules_and_one_record_per_item() {
    let text = outline(
        "//! The crate.\n\n/// A point.\n#[derive(Debug, Clone)]\npub struct Point {\n    \
         /// Across.\n    pub x: i32,\n    y: i32,\n}\n\nimpl Point {\n    /// Makes one.\n    \
         pub fn new(x: i32) -> Self {\n        // keep y at zero\n        Point { x, y: 0 }\n    \
         }\n}\n\nimpl std::fmt::Display for Point {\n    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) \
         -> std::fmt::Result {\n        write!(f, \"secret text\")\n    }\n}\n",
    );
    assert!(text.starts_with("*Updated 2026-01-01T00:00:00Z*\n"));
    let lines: Vec<&str> = text.lines().skip_while(|l| *l != "```jsonl").collect();
    assert!(lines[1].starts_with("{\"k\":\"vibelight-outline\",\"schema\":2,\"crate\":\""));
    assert!(
        lines[1].ends_with("\",\"target\":\"lib\",\"root\":\".\"}"),
        "no folder: {}",
        lines[1]
    );
    assert!(lines[2].starts_with("{\"k\":\"modules\",\"items\":[{\"path\":\"crate\",\"from\":"));
    let structs = kind(&text, "struct");
    assert_eq!(structs.len(), 1);
    assert!(structs[0].contains("\"rust\":\"pub struct Point { pub x: i32, y: i32 }\""));
    assert!(structs[0].contains("\"derives\":[\"Clone\",\"Debug\"]"));
    let fields = kind(&text, "field");
    assert_eq!(fields.len(), 1, "only the commented field has a record");
    assert!(fields[0].contains("\"path\":\"Point::x\""));
    let fns = kind(&text, "fn");
    assert!(
        fns.iter()
            .any(|l| l.contains("\"sig\":\"pub fn new(x: i32) -> Self\""))
    );
    let fmt = fns
        .iter()
        .find(|l| l.contains("\"path\":\"Point::fmt\""))
        .unwrap();
    assert!(
        fmt.contains("\"impl\":\"impl std::fmt::Display for Point\""),
        "{fmt}"
    );
    assert!(text.contains("\"comments\":[{\"text\":\"// keep y at zero\",\"line\":14}]"));
    assert!(!text.contains("secret text"), "no body code prints");
    let docs = kind(&text, "doc");
    assert!(docs.contains(&"{\"k\":\"doc\",\"path\":\"Point\",\"text\":\"A point.\"}"));
    let after = lines
        .iter()
        .position(|l| l.contains("\"text\":\"A point.\""))
        .unwrap();
    assert!(lines[after - 1].starts_with("{\"k\":\"struct\",\"path\":\"Point\","));
    assert_eq!(kind(&text, "impl").len(), 2);
}

#[test]
fn module_ranges_count_the_prompt_and_every_continuation_line() {
    let mut lib = String::new();
    for n in 0..80 {
        writeln!(lib, "pub mod group{n} {{ pub struct Item; }}").unwrap();
    }
    let text = outline(&lib);
    assert!(text.contains(r#""k":"more","path":"modules","field":"items""#));
    let first: Value = serde_json::from_str(kind(&text, "modules")[0]).unwrap();
    let start = first["items"][0]["from"].as_u64().unwrap();
    let line = text
        .lines()
        .nth(usize::try_from(start).unwrap() - 1)
        .unwrap();
    assert!(line.starts_with(r#"{"k":"mod","path":"crate","#));
}

#[test]
fn a_trait_prints_its_header_and_each_item_as_a_record() {
    let text = outline(
        "/// Reads.\npub trait Reads: Clone {\n    /// The item.\n    type Item;\n    \
         const N: usize = 3;\n    fn read(&self) -> Self::Item;\n    fn twice(&self) -> usize { Self::N * 2 }\n}\n",
    );
    let traits = kind(&text, "trait");
    assert_eq!(
        traits,
        [
            "{\"k\":\"trait\",\"path\":\"Reads\",\"rust\":\"pub trait Reads: Clone\",\"loc\":\"src/lib.rs:2\"}"
        ]
    );
    assert!(text.contains("{\"k\":\"alias\",\"path\":\"Reads::Item\",\"rust\":\"type Item\""));
    assert!(text.contains(
        "{\"k\":\"const\",\"path\":\"Reads::N\",\"rust\":\"const N: usize\",\"value\":\"3\""
    ));
    let twice = kind(&text, "fn")
        .into_iter()
        .find(|l| l.contains("twice"))
        .unwrap();
    assert!(twice.contains("\"body\":{\"statements\":1,"), "{twice}");
}

#[test]
fn signatures_and_shapes_stay_on_one_line_with_where_clauses_inline() {
    let text = outline(
        "pub enum Shape<T> where T: Copy {\n    Circle { r: T },\n    Square(T),\n    Dot = 3,\n}\n\n\
         pub fn pick<T>(\n    a: T,\n    b: T,\n) -> T\nwhere\n    T: PartialOrd,\n{\n    a\n}\n",
    );
    assert!(text.contains(
        "\"rust\":\"pub enum Shape<T> where T: Copy { Circle { r: T }, Square(T), Dot = 3 }\""
    ));
    assert!(text.contains("\"sig\":\"pub fn pick<T>(a: T, b: T) -> T where T: PartialOrd\""));
}

#[test]
fn the_outline_shows_the_module_tree_its_dependencies_and_what_reaches_further() {
    let text = outline(
        "mod engine {\n    pub mod parse {\n        pub fn lex() -> u8 { 1 }\n    }\n    \
         pub(crate) mod run {\n        pub(crate) fn start() -> u8 {\n            \
         super::parse::lex() + crate::store::KEEP\n        }\n    }\n}\n\
         mod store {\n    pub(crate) const KEEP: u8 = 2;\n}\n\
         pub use engine::parse::lex;\n\n/// Runs.\npub fn go() -> u8 { engine::run::start() }\n",
    );
    let lines: Vec<&str> = text.lines().skip_while(|l| *l != "```jsonl").collect();
    for item in [
        "{\"path\":\"engine\",\"from\":",
        "{\"path\":\"engine::parse\",\"vis\":\"pub\",\"eff\":\"pub(crate)\",\"from\":",
        "{\"path\":\"engine::run\",\"vis\":\"pub(crate)\",\"from\":",
    ] {
        assert!(lines[2].contains(item), "{item}\n{}", lines[2]);
    }
    let uses = "\"uses\":[{\"path\":\"engine::parse\",\"n\":1},{\"path\":\"store\",\"n\":1}]";
    let deps = format!("{{\"k\":\"deps\",\"path\":\"engine::run\",{uses}}}");
    assert_eq!(kind(&text, "deps"), [deps.as_str()]);
    let fan = |path: &str| {
        let open = format!("{{\"k\":\"mod\",\"path\":\"{path}\",");
        let line = text.lines().find(|l| l.starts_with(&open)).unwrap();
        let record: Value = serde_json::from_str(line).unwrap();
        (record["fan_in"].as_u64(), record["fan_out"].as_u64())
    };
    assert_eq!(fan("engine::run"), (None, Some(2)));
    assert_eq!(fan("engine::parse"), (Some(1), None));
    assert_eq!(fan("store"), (Some(1), None));
    assert_eq!(fan("engine"), (None, None), "no edge rolls up to a parent");
    let root = "\"path\":\"crate\",\"loc\":\"src/lib.rs:1\",\"functions\":1,\"reexports\":1,";
    let root = format!("{root}\"mix\":{{\"pub\":2}}}}");
    let lex = "\"sig\":\"pub fn lex() -> u8\",\"loc\":\"src/lib.rs:3\",\"eff\":\"pub\"";
    let start = "\"sig\":\"pub(crate) fn start() -> u8\",\"loc\":\"src/lib.rs:6\",\"eff\"";
    assert!(text.contains(&root) && text.contains(lex), "{text}");
    assert!(!text.contains(start), "{text}");
    let unsorted = "\"uses\":[{\"path\":\"store\",\"n\":1},{\"path\":\"engine::parse\",\"n\":1}]";
    let why = check(&text.replacen(uses, unsorted, 1), Mode::Raw).unwrap_err();
    assert!(why.contains("`uses` is not sorted"), "{why}");
    let surface = kind(&text, "surface")[0];
    let early = text.replacen(&format!("{surface}\n"), "", 1).replacen(
        &format!("{deps}\n"),
        &format!("{deps}\n{surface}\n"),
        1,
    );
    let why = check(&early, Mode::Raw).unwrap_err();
    assert!(why.contains("out of the kinds' order"), "{why}");
}

/// A small outline that meets the schema, to break line by line.
fn sample() -> String {
    outline("/// A.\npub struct A;\n\n/// Runs.\npub fn run(a: u8, b: u8, c: u8) {}\n")
}

const RAW_REJECT_CASES: &[(&str, &str, &str)] = &[
    (
        "unknown-field",
        "\"rust\":\"pub struct A\"",
        "\"rust\":\"pub struct A\",\"x\":1",
    ),
    ("missing-field", ",\"rust\":\"pub struct A\"", ""),
    ("cr-line-break", "*\n", "*\r\n"),
    ("blank-line", "```jsonl\n", "```jsonl\n\n"),
    ("missing-prompt", super::REVIEW_PROMPT, ""),
    ("open-fence", "\n```\n", "\n"),
    ("wrong-schema", "\"schema\":2", "\"schema\":3"),
    (
        "trailing-space",
        "{\"k\":\"modules\"",
        "{\"k\":\"modules\" ",
    ),
    ("zero-raw-line", "src/lib.rs:2\"", "src/lib.rs:0\""),
    ("missing-root", ",\"root\":\".\"", ""),
    ("backslash-root", "\"root\":\".\"", "\"root\":\".\\\\x\""),
    ("padded-line", "\"src/lib.rs:2\"", "\"src/lib.rs:02\""),
    ("backslash-file", "\"src/lib.rs:2\"", "\"src\\\\lib.rs:2\""),
    ("missing-line", "\"src/lib.rs:2\"", "\"src/lib.rs\""),
    ("empty-stem", "\"src/lib.rs:2\"", "\":src/lib.rs:2\""),
    (
        "location-object",
        "\"src/lib.rs:2\"",
        "{\"file\":\"src/lib.rs\",\"line\":2}",
    ),
    (
        "url-field",
        "\"loc\":\"src/lib.rs:2\"",
        "\"loc\":\"src/lib.rs:2\",\"url\":\"x\"",
    ),
    (
        "repeated-subject",
        "\"subjects\":[\"run\"",
        "\"subjects\":[\"run\",\"run\"",
    ),
    ("shifted-range", "\"from\":", "\"from\":1"),
    (
        "unsorted-limits",
        "\"subjects\"",
        "\"limits\":[\"macros\",\"cfg-selection\"],\"subjects\"",
    ),
];

const GOLDEN_REJECT_CASES: &[(&str, &str, &str)] = &[
    (
        "golden-with-root",
        "\"target\":\"lib\"",
        "\"target\":\"lib\",\"root\":\".\"",
    ),
    (
        "golden-with-url",
        "\"loc\":\"src/lib.rs:0\"",
        "\"loc\":\"src/lib.rs:0\",\"url\":\"x\"",
    ),
    (
        "golden-with-nonzero-line",
        "\"src/lib.rs:0\"",
        "\"src/lib.rs:4\"",
    ),
];

const MORE_REJECT_CASES: &[(&str, &str, &str)] = &[
    ("skipped-part", "\"part\":2", "\"part\":3"),
    (
        "missing-owner-field",
        "\"field\":\"text\",\"part\":2",
        "\"field\":\"rust\",\"part\":2",
    ),
    (
        "wrong-owner-path",
        "\"path\":\"A\",\"field\"",
        "\"path\":\"B\",\"field\"",
    ),
];

#[test]
fn the_check_rejects_every_kind_of_broken_outline() {
    let good = sample();
    check(&good, Mode::Raw).unwrap();
    for &(label, from, to) in RAW_REJECT_CASES {
        assert!(good.contains(from), "{label}: missing `{from}`");
        let text = good.replacen(from, to, 1);
        assert!(check(&text, Mode::Raw).is_err(), "{label} passed:\n{text}");
    }
    let wide = good.replacen(
        "\"text\":\"A.\"",
        &format!("\"text\":\"{}\"", "a".repeat(900)),
        1,
    );
    assert!(check(&wide, Mode::Raw).is_err(), "wide-line passed");
    let lines: Vec<&str> = good.lines().collect();
    let swapped = |a: usize, b: usize| {
        let mut copy = lines.clone();
        copy.swap(a, b);
        format!("{}\n", copy.join("\n"))
    };
    let lead = lines
        .iter()
        .position(|l| l.starts_with("{\"k\":\"lead\""))
        .unwrap();
    let header = lines.iter().position(|l| *l == "```jsonl").unwrap() + 1;
    for (label, text) in [
        ("swapped-header-modules", swapped(header, header + 1)),
        ("late-lead", swapped(lead, lines.len() - 2)),
    ] {
        assert!(check(&text, Mode::Raw).is_err(), "{label} passed:\n{text}");
    }
    assert!(
        check(&good, Mode::NormalizedGolden).is_err(),
        "a raw line passed as golden"
    );
}

/// Returns an outline as its golden holds it: no `root`, and each source
/// line of `src/lib.rs` 0.
fn as_golden(raw: &str) -> String {
    let rootless = raw.replacen(",\"root\":\".\"", "", 1);
    let mut rest = rootless.as_str();
    let mut golden = String::new();
    while let Some(at) = rest.find("src/lib.rs:") {
        let start = at + "src/lib.rs:".len();
        golden.push_str(&rest[..start]);
        golden.push('0');
        rest = rest[start..].trim_start_matches(|c: char| c.is_ascii_digit());
    }
    golden.push_str(rest);
    golden
}

#[test]
fn a_golden_has_no_root_and_only_zero_lines() {
    let golden = as_golden(&sample());
    check(&golden, Mode::NormalizedGolden).unwrap_or_else(|why| panic!("{why}\n{golden}"));
    assert!(check(&golden, Mode::Raw).is_err(), "a golden passed as raw");
    for &(label, from, to) in GOLDEN_REJECT_CASES {
        assert!(golden.contains(from), "{label}: missing `{from}`");
        let text = golden.replacen(from, to, 1);
        assert!(
            check(&text, Mode::NormalizedGolden).is_err(),
            "{label} passed:\n{text}"
        );
    }
}

#[test]
fn a_wide_doc_continues_in_more_records_that_the_check_follows() {
    let words = "Words that run on, \"quoted\" and ü, ".repeat(60);
    let good = outline(&format!("/// {words}\npub struct A;\n"));
    let parts: Vec<&str> = kind(&good, "more");
    assert!(parts.len() > 1, "{good}");
    for (n, part) in parts.iter().enumerate() {
        let open = format!(
            "{{\"k\":\"more\",\"path\":\"A\",\"field\":\"text\",\"part\":{},",
            n + 2
        );
        assert!(part.starts_with(&open), "{part}");
    }
    assert!(good.lines().all(|line| line.chars().count() <= 900));
    check(&as_golden(&good), Mode::NormalizedGolden).unwrap();
    for &(label, from, to) in MORE_REJECT_CASES {
        assert!(good.contains(from), "{label}: missing `{from}`");
        let text = good.replacen(from, to, 1);
        assert!(check(&text, Mode::Raw).is_err(), "{label} passed:\n{text}");
    }
    let first = parts[0];
    let items = "{\"k\":\"more\",\"path\":\"A\",\"field\":\"text\",\"part\":2,\"items\":[\"x\"]}";
    let lines: Vec<&str> = good.lines().collect();
    let owner = lines
        .iter()
        .position(|l| l.starts_with("{\"k\":\"doc\""))
        .unwrap();
    let without_owner: String = lines
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != owner)
        .map(|(_, l)| *l)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    for (label, text) in [
        (
            "repeated-part",
            good.replacen(first, &format!("{first}\n{first}"), 1),
        ),
        ("no-owner", without_owner),
        ("items-for-string", good.replacen(first, items, 1)),
    ] {
        assert!(check(&text, Mode::Raw).is_err(), "{label} passed:\n{text}");
    }
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("md"))
}

/// Returns every markdown golden under the fixtures, each with the mode its
/// check takes: `links` keeps its source lines and links.
fn goldens() -> Vec<(PathBuf, Mode)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures");
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let in_expected = dir.file_name().is_some_and(|n| n == "expected");
            if path.is_dir() {
                stack.push(path);
            } else if is_markdown(&path) && (name.starts_with("expected") || in_expected) {
                let links = dir.file_name().is_some_and(|n| n == "links");
                let mode = if links {
                    Mode::Raw
                } else {
                    Mode::NormalizedGolden
                };
                out.push((path, mode));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[test]
fn every_markdown_golden_meets_the_schema() {
    let found = goldens();
    assert_eq!(
        found.len(),
        62,
        "55 targets, links, and six workspace outlines"
    );
    for (path, mode) in found {
        let text = fs::read_to_string(&path).unwrap();
        check_snapshot(&text, mode).unwrap_or_else(|why| panic!("{}: {why}", path.display()));
    }
}

#[test]
fn the_inline_rooted_golden_meets_the_schema() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("it")
        .join("workspaces.rs");
    let file = syn::parse_file(&fs::read_to_string(path).unwrap()).unwrap();
    let rooted = file
        .items
        .iter()
        .find_map(|item| match item {
            Item::Const(c) if c.ident == "ROOTED" => match &*c.expr {
                Expr::Lit(ExprLit {
                    lit: Lit::Str(s), ..
                }) => Some(s.value()),
                _ => None,
            },
            _ => None,
        })
        .expect("workspaces.rs holds ROOTED");
    check_snapshot(&rooted, Mode::NormalizedGolden).unwrap();
}

/// Checks every outline in the folder `VIBELIGHT_CHECK_DIR` names, as a
/// run wrote them: `cargo test outlines_in_a_folder -- --ignored`.
#[test]
#[ignore = "reads the folder that VIBELIGHT_CHECK_DIR names"]
fn outlines_in_a_folder_meet_the_schema() {
    let dir = PathBuf::from(env::var("VIBELIGHT_CHECK_DIR").unwrap());
    let mut checked = 0;
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if is_markdown(&path) && name != "index.md" {
            let text = fs::read_to_string(&path).unwrap();
            check(&text, Mode::Raw).unwrap_or_else(|why| panic!("{name}: {why}"));
            checked += 1;
        }
    }
    assert!(checked > 0, "the folder holds no outline");
}
