//! Tests the cut of records too wide for one line: a long lead, doc,
//! spelling, enum, function, modules, external, and wire-keys record each
//! split into lines of at most [`LINE_CAP`] characters, whose `more`
//! records join back into the record, and the cuts stay where they are
//! when the source lines move.

use crate::md::slop::check::{join, parse};
use crate::md::slop::split::{LINE_CAP, Node, lines, owner};
use crate::md::slop::{Loc, Obj};

fn loc(n: u32, step: u32) -> Loc {
    Loc {
        stem: (n % 5 == 0).then(|| "other".to_owned()),
        file: format!("src/module_{}/file.rs", n % 7),
        line: n * step + 1,
    }
}

fn paths(prefix: &str, count: usize) -> Vec<String> {
    (0..count)
        .map(|n| format!("{prefix}::Item{n:04}"))
        .collect()
}

fn lead(step: u32) -> Node {
    let locs: Vec<Loc> = (0..120).map(|n| loc(n, step)).collect();
    let mut obj = Obj::new("lead");
    obj.str("id", "same-shape")
        .str("mode", "direct-syntax")
        .strs("subjects", paths("shapes", 60))
        .str("evidence", "the same fields in the same order; ".repeat(40))
        .locs("locs", &locs)
        .strs("limits", ["macros"]);
    obj.build()
}

fn doc() -> Node {
    let mut obj = Obj::new("doc");
    obj.str("path", "a::B").str(
        "text",
        "Some \"quoted\" words, a\\b, \u{fc} \u{2713}\ttabs\nand lines. ".repeat(120),
    );
    obj.build()
}

fn spelling(step: u32) -> Node {
    let spelled = |text: &str, count: u32| {
        let locs: Vec<Loc> = (0..count).map(|n| loc(n, step)).collect();
        let mut item = Obj::empty();
        item.str("text", text)
            .num("count", usize::try_from(count).unwrap())
            .locs("locs", &locs);
        item.build()
    };
    let mut obj = Obj::new("spelling");
    obj.str("path", "std::option::Option")
        .str("preferred", "Option")
        .list(
            "spellings",
            vec![
                spelled("Option", 150),
                spelled("option::Option", 3),
                spelled("std::option::Option", 90),
            ],
        );
    obj.build()
}

fn enumeration() -> Node {
    let variants: Vec<String> = (0..200).map(|n| format!("Variant{n}(u32)")).collect();
    let mut obj = Obj::new("enum");
    obj.str("path", "Big")
        .str(
            "rust",
            format!("pub enum Big {{ {} }}", variants.join(", ")),
        )
        .loc("loc", &loc(1, 1))
        .strs("named_by", paths("users", 60));
    obj.build()
}

fn function(step: u32) -> Node {
    let comment = |n: u32| {
        let mut c = Obj::empty();
        c.str(
            "text",
            format!("// step {n}: {}", "checks the input ".repeat(4)),
        )
        .num("line", n * step + 1);
        c.build()
    };
    let mut obj = Obj::new("fn");
    obj.str("path", "hardening::harden")
        .str("sig", "pub fn harden(lua: &Lua) -> Result<()>")
        .loc("loc", &loc(1, step))
        .strs(
            "ops",
            [
                format!("lua.load(r#\"{}\"#).exec", "local x = 1\n".repeat(120)),
                "lua.set".to_owned(),
            ],
        )
        .list("comments", (0..30).map(comment).collect());
    obj.build()
}

fn modules() -> Node {
    let items = (0..300)
        .map(|n| {
            let mut m = Obj::empty();
            m.str("path", format!("module_{n:03}"))
                .num("from", 10 * n + 4)
                .num("to", 10 * n + 13);
            m.build()
        })
        .collect();
    let mut obj = Obj::new("modules");
    obj.list("items", items);
    obj.build()
}

fn external() -> Node {
    let mut obj = Obj::new("external");
    obj.str("path", "serde_json::Value")
        .num("uses", 120usize)
        .strs("named_by", paths("render", 80))
        .str("summary", "Represents any valid JSON value. ".repeat(40));
    obj.build()
}

fn wire_keys(step: u32) -> Node {
    let keys: Vec<String> = (0..120).map(|n| format!("wire_field_key_{n:03}")).collect();
    let mut obj = Obj::new("wire-keys");
    obj.str("path", "wire::Payload")
        .strs("keys", keys)
        .loc("loc", &loc(1, step));
    obj.build()
}

/// Splits a record, checks that every line fits and every `more` record
/// carries the next part, joins the parts, and returns the lines.
fn split(record: Node, label: &str) -> Vec<String> {
    let whole = serde_json::to_string(&record).unwrap();
    let lines = lines(record).unwrap();
    assert!(lines.len() > 1, "{label}: {whole}");
    let mut joined = parse(&lines[0]).unwrap();
    let (owner_path, owner_id) = owner(&joined);
    let named = (owner_path.to_owned(), owner_id.map(str::to_owned));
    let whole_node = parse(&whole).unwrap();
    assert_eq!(
        (named.0.as_str(), named.1.as_deref()),
        owner(&whole_node),
        "{label}"
    );
    for (n, line) in lines.iter().enumerate() {
        assert!(line.chars().count() <= LINE_CAP, "{label}: {line}");
        let parsed = parse(line).unwrap();
        if parsed.get("k").and_then(Node::text) == Some("more") {
            assert!(n > 0, "{label}: the owner comes first");
            let part = match parsed.get("part") {
                Some(Node::Scalar(v)) => v.as_u64().unwrap(),
                _ => panic!("{label}: missing part in {line}"),
            };
            assert_eq!(part, (n + 1) as u64, "{label}: {line}");
            let path = parsed.get("path").and_then(Node::text).unwrap();
            let id = parsed.get("id").and_then(Node::text);
            assert_eq!(
                (path, id),
                (named.0.as_str(), named.1.as_deref()),
                "{label}: {line}"
            );
            join(&mut joined, &parsed).unwrap();
        } else {
            assert_eq!(n, 0, "{label}: {line}");
        }
    }
    assert_eq!(serde_json::to_string(&joined).unwrap(), whole, "{label}");
    lines
}

fn fields(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .skip(1)
        .map(|line| {
            parse(line)
                .unwrap()
                .get("field")
                .and_then(Node::text)
                .unwrap_or("")
                .to_owned()
        })
        .collect()
}

type SplitRow = (
    &'static str,
    fn() -> Node,
    &'static [&'static str],
    bool,
    Option<(&'static str, &'static str)>,
);

const SPLIT_CASES: &[SplitRow] = &[
    (
        "lead",
        || lead(13),
        &["subjects", "evidence", "locs"],
        true,
        None,
    ),
    ("doc", doc, &["text"], true, None),
    (
        "spelling",
        || spelling(13),
        &["spellings.0.locs", "spellings", "spellings.2.locs"],
        false,
        Some(("spellings.0.locs", "spellings")),
    ),
    ("enum", enumeration, &["rust", "named_by"], false, None),
    ("modules", modules, &["items"], true, None),
    (
        "fn",
        || function(13),
        &["ops.0", "ops", "comments"],
        false,
        Some(("ops.0", "ops")),
    ),
    ("external", external, &["named_by", "summary"], true, None),
    ("wire-keys", || wire_keys(13), &["keys"], true, None),
];

#[test]
fn wide_records_split_into_ordered_more_parts_and_rejoin() {
    for &(label, build, must_have, exact_only, before) in SPLIT_CASES {
        let lines = split(build(), label);
        let got = fields(&lines);
        for &field in must_have {
            assert!(
                got.iter().any(|f| f == field),
                "{label}: no {field} in {got:?}"
            );
        }
        if exact_only {
            assert!(
                got.iter().all(|f| must_have.contains(&f.as_str())),
                "{label}: {got:?}"
            );
        }
        if let Some((first, second)) = before {
            assert!(
                got.iter().position(|f| f == first) < got.iter().position(|f| f == second),
                "{label}: {first} before {second} in {got:?}"
            );
        }
        if label == "doc" {
            let head = parse(&lines[0])
                .unwrap()
                .get("text")
                .and_then(Node::text)
                .unwrap()
                .to_owned();
            assert!(head.ends_with(char::is_whitespace), "{head:?}");
        }
    }
    let lead_lines = split(lead(13), "lead-prefix");
    let open = "{\"k\":\"more\",\"path\":\"shapes::Item0000\",\"id\":\"same-shape\",\"field\":";
    assert!(
        lead_lines[1..].iter().all(|l| l.starts_with(open)),
        "{lead_lines:?}"
    );
    let mod_lines = split(modules(), "modules-prefix");
    assert!(
        mod_lines[1]
            .starts_with("{\"k\":\"more\",\"path\":\"modules\",\"field\":\"items\",\"part\":2,")
    );
}

fn shape(lines: &[String]) -> Vec<(String, String, u64, usize)> {
    lines
        .iter()
        .map(|line| {
            let node = parse(line).unwrap();
            let text = |key: &str| node.get(key).and_then(Node::text).unwrap_or("").to_owned();
            let size = match node.get("items") {
                Some(Node::List(items)) => items.len(),
                _ => text("text").chars().count(),
            };
            let part = match node.get("part") {
                Some(Node::Scalar(v)) => v.as_u64().unwrap_or(1),
                _ => 1,
            };
            (text("k"), text("field"), part, size)
        })
        .collect()
}

#[test]
fn moving_the_source_lines_moves_no_cut() {
    for (label, near, far) in [
        ("lead", lead(1), lead(997)),
        ("spelling", spelling(1), spelling(1999)),
        ("function", function(1), function(9973)),
        ("wire-keys", wire_keys(1), wire_keys(997)),
    ] {
        assert_eq!(
            shape(&split(near, label)),
            shape(&split(far, label)),
            "{label}"
        );
    }
}
