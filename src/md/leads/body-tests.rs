//! Tests each detector of bodies on a small library where it finds its
//! lead, and on a close one where it finds none.

use crate::analysis::tests::MANIFEST;
use crate::md::leads::Mode;
use crate::md::leads::tests::{finds, found, lib, shows};

const NO_ERR_SRC: &str = "pub struct Config { pub port: usize }\n\
    pub fn load(text: &str) -> Result<Config, String> { Ok(Config { port: text.len() }) }\n";

const SHARED_TRAMP_SRC: &str = "pub struct BodyText;\n\
    impl BodyText { pub fn within(body: &str, part: &str) -> usize { body.len() + part.len() } }\n\
    fn body_text(body: &str, part: &str) -> usize { BodyText::within(body, part) + 1 }\n\
    pub fn split_h1(body: &str, n: u8) -> usize { let part = \"h1\"; body_text(body, part) }\n\
    pub fn list_items(body: &str, n: u8) -> usize { let part = \"li\"; body_text(body, part) }\n";

const CONSTANT_ARG_SRC: &str = "fn pad(text: &str, width: usize) -> String { format!(\"{text:>width$}\") }\n\
    pub fn left(a: &str) -> String { pad(a, 8) }\npub fn right(b: &str) -> String { pad(b, 8) }\n";

const BODY_CASES: &[(&str, &str, &str, &[&str], &str)] = &[
    (
        "forwarder-params-and-private-field",
        "forwarder",
        "pub mod store { pub fn save(path: &str, data: &[u8]) -> bool { path.len() > data.len() } }\n\
         pub fn persist(path: &str, data: &[u8]) -> bool { store::save(path, data) }\n\
         pub struct Cache { size: usize }\n\
         impl Cache { fn size(&self) -> usize { self.size } pub fn keep(&self, path: &str, data: &[u8]) -> bool { store::save(path, data) } }\n",
        &["Cache::keep", "Cache::size", "persist"],
        "pub mod store { pub fn save(path: &str, data: &[u8]) -> bool { path.len() > data.len() } }\n\
         pub fn persist(path: &str, data: &[u8]) -> bool { store::save(path, &data[1..]) }\n\
         pub fn twice(path: &str) -> bool { store::save(path, path.as_bytes()) }\n\
         pub fn wrap(path: &str) -> Option<&str> { Some(path) }\n\
         #[cfg(unix)]\npub fn native(path: &str, data: &[u8]) -> bool { store::save(path, data) }\n\
         #[cfg(windows)]\npub fn win_native(path: &str, data: &[u8]) -> bool { store::save(path, data) }\n\
         pub struct Cache { size: usize, pub(crate) limit: usize }\n\
         impl Cache { pub fn size(&self) -> usize { self.size } fn limit(&self) -> usize { self.limit } }\n",
    ),
    (
        "forwarder-seam-strictly-wider",
        "forwarder",
        "pub(crate) fn helper(x: u8) -> u8 { x }\npub fn api(x: u8) -> u8 { helper(x) }\n\
         mod inner { pub fn open(x: u8) -> u8 { super::helper(x) } }\n",
        &["inner::open"],
        "",
    ),
    (
        "body-clone-same-token-shape",
        "body-clone",
        "pub fn total_even(items: &[u32]) -> u32 { let mut sum = 0; for item in items { if item % 2 == 0 { sum += item * 3; } else { sum += 1; } } let half = sum / 2; half + sum }\n\
         pub fn total_odd(values: &[u64]) -> u64 { let mut acc = 7; for value in values { if value % 3 == 1 { acc += value * 5; } else { acc += 2; } } let part = acc / 4; part + acc }\n",
        &["total_even, total_odd"],
        "pub fn total_even(items: &[u32]) -> u32 { let mut sum = 0; for item in items { if item % 2 == 0 { sum += item * 3; } else { sum += 1; } } let half = sum / 2; half + sum }\n\
         pub fn describe(items: &[u32]) -> String { let mut out = String::new(); for item in items { out.push_str(&item.to_string()); out.push(','); } out.trim_end_matches(',').to_owned() }\n",
    ),
    (
        "no-direct-error-path",
        "no-direct-error-path",
        NO_ERR_SRC,
        &["load"],
        "pub struct Config { pub port: usize }\n\
         pub fn load(text: &str) -> Result<Config, String> { if text.is_empty() { return Err(String::new()); } Ok(Config { port: 1 }) }\n\
         pub fn parse(text: &str) -> Result<usize, String> { Ok(text.parse::<usize>().map_err(|e| e.to_string())? + 1) }\n\
         pub fn first(text: &str) -> Result<char, String> { Ok(text.chars().next().ok_or(String::new())?) }\n\
         pub fn reload(text: &str) -> Result<Config, String> { if text.is_empty() { Ok(Config { port: 0 }) } else { load(text) } }\n\
         fn hidden() -> Result<Config, String> { Ok(Config { port: 2 }) }\n",
    ),
    (
        "tramp-param-chain",
        "tramp-param",
        "pub struct Ctx { pub depth: usize }\n\
         pub fn render(ctx: &Ctx, name: &str) -> String { let title = name.to_uppercase(); section(ctx, &title) }\n\
         fn section(ctx: &Ctx, title: &str) -> String { let line = title.repeat(2); leaf(ctx, &line) }\n\
         fn leaf(ctx: &Ctx, line: &str) -> String { format!(\"{}{}\", ctx.depth, line) }\n",
        &["render"],
        "pub struct Ctx { pub depth: usize }\n\
         pub fn render(ctx: &Ctx, name: &str) -> String { let title = name.to_uppercase(); section(ctx, &title) }\n\
         fn section(ctx: &Ctx, title: &str) -> String { let line = title.repeat(ctx.depth); leaf(ctx, &line) }\n\
         fn leaf(ctx: &Ctx, line: &str) -> String { format!(\"{}{}\", ctx.depth, line) }\n\
         pub fn show(ctx: &Ctx, name: &str) -> String { let title = name.to_uppercase(); show_with(ctx, &title) }\n\
         fn show_with(ctx: &Ctx, title: &str) -> String { let line = title.repeat(2); leaf(ctx, &line) }\n",
    ),
    (
        "tramp-param-shared-chain",
        "tramp-param",
        SHARED_TRAMP_SRC,
        &["list_items, split_h1"],
        "",
    ),
    (
        "constant-arg-and-escapes",
        "constant-arg",
        CONSTANT_ARG_SRC,
        &["pad"],
        "fn pad(text: &str, width: usize) -> String { format!(\"{text:>width$}\") }\n\
         pub fn left(a: &str) -> String { pad(a, 8) }\npub fn right(b: &str) -> String { pad(b, 4) }\n\
         fn pad_esc(text: &str, width: usize) -> String { format!(\"{text:>width$}\") }\n\
         pub fn esc_a(a: &str) -> String { pad_esc(a, 8) }\npub fn esc_b(b: &str) -> String { pad_esc(b, 8) }\n\
         pub fn pick() -> fn(&str, usize) -> String { pad_esc }\n\
         fn pad_test(text: &str, width: usize) -> String { format!(\"{text:>width$}\") }\n\
         pub fn test_a(a: &str) -> String { pad_test(a, 8) }\npub fn test_b(b: &str) -> String { pad_test(b, 8) }\n\
         #[cfg(test)]\nmod tests { #[test] fn wide() { super::pad_test(\"x\", 3); } }\n",
    ),
    (
        "repeated-literal-three-bodies",
        "repeated-literal",
        "pub fn a() -> &'static str { \"config.toml\" }\npub fn b() -> String { \"config.toml\".to_owned() }\n\
         pub fn c() -> bool { std::path::Path::new(\"config.toml\").exists() }\n",
        &["a, b, c"],
        "pub fn a() -> &'static str { \"config.toml\" }\npub fn b() -> String { \"config.toml\".to_owned() }\n\
         pub fn c() -> &'static str { \"a.toml\" }\npub fn d() -> &'static str { \"a.toml\" }\npub fn e() -> &'static str { \"a.toml\" }\n",
    ),
    (
        "repeated-number-and-round-exclusions",
        "repeated-number",
        "pub fn a() -> usize { 4096 }\npub fn b(x: usize) -> usize { x * 4096 + 37 }\npub fn c() -> Vec<u8> { vec![37; 4096] }\n",
        &["a, b, c"],
        "pub fn a() -> f64 { 2.0 - 1.0 }\npub fn b(x: i64) -> i64 { x * -1 + 2 }\npub fn c() -> u8 { 2 }\n\
         pub const LIMIT: usize = 4096;\npub fn d() -> usize { 4096 }\npub fn e() -> usize { 4096 }\n\
         pub enum A { X = 37 }\npub enum B { Y = 37 }\npub enum C { Z = 37 }\n\
         pub fn closes(line: &str) -> bool { line.len() == 3 }\npub fn is_lua(line: &str) -> bool { line.len() > 3 }\n\
         pub fn level(n: u8) -> u8 { n.min(3) }\npub fn buffer() -> Vec<u8> { Vec::with_capacity(1024) }\n\
         pub fn chunk(n: usize) -> usize { n / 1024 }\npub fn page() -> usize { 1024 * 64 }\n\
         pub fn neg_a() -> i32 { -1024 }\npub fn neg_b(x: i32) -> i32 { x + -1024 }\npub fn neg_c() -> i32 { -1024 * 2 }\n\
         pub fn percent(n: f64) -> f64 { n * 100.0 }\npub fn whole(n: f64) -> f64 { n / 100.0 }\npub fn share(n: f64) -> f64 { 100.0 - n }\n",
    ),
];

const EVIDENCE_CASES: &[(&str, &str, Mode, &[&str], &str)] = &[
    (
        "no-direct-error-path",
        NO_ERR_SRC,
        Mode::Resolved,
        &["dynamic-dispatch", "macros"],
        "returns `Result<Config,String>` and calls `Ok`, with no `?`, `Err`, or error constructor; a returned callee may still fail",
    ),
    (
        "tramp-param",
        SHARED_TRAMP_SRC,
        Mode::DirectSyntax,
        &[],
        "`body` only goes to `body_text`, which only passes it on to `BodyText::within`",
    ),
    (
        "constant-arg",
        CONSTANT_ARG_SRC,
        Mode::Resolved,
        &["macros"],
        "all 2 observed calls pass `8` as `width`",
    ),
    (
        "repeated-literal",
        "pub fn a(n: u8) -> &'static str { match n { 0 => \"first one\", 1 => \"second one\", _ => \"{n}: {n:?}\" } }\n\
         pub fn b(n: u8) -> &'static str { match n { 0 => \"first one\", 1 => \"second one\", _ => \"{n}: {n:?}\" } }\n\
         pub fn c(n: u8) -> &'static str { match n { 0 => \"first one\", 1 => \"second one\", _ => \"{n}: {n:?}\" } }\n",
        Mode::DirectSyntax,
        &[],
        "2 literals in 3 bodies: \"first one\", \"second one\"",
    ),
    (
        "repeated-number",
        "pub fn a() -> usize { 4096 }\npub fn b(x: usize) -> usize { x * 4096 + 37 }\n\
         pub fn c() -> Vec<u8> { vec![37; 4096] }\npub fn d() -> usize { 37 }\n",
        Mode::DirectSyntax,
        &[],
        "`4096` in 3 bodies",
    ),
];

#[test]
fn body_detectors_match_positive_and_close_negative_cases() {
    for &(label, id, positive, expected, negative) in BODY_CASES {
        assert_eq!(lib(positive, id), expected, "{label} positive");
        if !negative.is_empty() {
            assert_eq!(lib(negative, id), Vec::<String>::new(), "{label} negative");
        }
    }
}

#[test]
fn body_detectors_report_expected_mode_limits_and_evidence() {
    for &(id, source, mode, limits, evidence) in EVIDENCE_CASES {
        shows(source, id, mode, limits, evidence);
    }
}

#[test]
fn repeated_literals_span_targets_and_skip_spelling_tables() {
    let across = [
        MANIFEST,
        (
            "src/lib.rs",
            "pub fn a() -> &'static str { \"config.toml\" }\n",
        ),
        ("src/main.rs", "fn main() { println!(\"config.toml\"); }\n"),
    ];
    assert_eq!(found(&across, "repeated-literal"), ["0:a, 1:main"]);
    let spell = |name: &str| {
        format!(
            "pub fn {name}(k: Keyword) -> &'static str {{ match k {{ Keyword::Creative => \"creative\", Keyword::NoThinking => \"no-thinking\" }} }}\n"
        )
    };
    let table = format!(
        "pub enum Keyword {{ Creative, NoThinking }}\n{}{}{}",
        spell("keyword_name"),
        spell("keyword_wire"),
        spell("keyword_label")
    );
    assert_eq!(
        lib(&table, "spelling-table"),
        ["Keyword, keyword_label, keyword_name, keyword_wire"]
    );
    assert_eq!(lib(&table, "repeated-literal"), Vec::<String>::new());
    let elsewhere = format!("{table}pub fn hint() -> bool {{ \"creative\".is_empty() }}\n");
    assert_eq!(
        lib(&elsewhere, "repeated-literal"),
        ["hint, keyword_label, keyword_name, keyword_wire"],
        "a body outside the table"
    );
}

#[test]
fn a_doc_three_times_longer_than_its_function_body_outweighs_it() {
    let prose = |n: usize| vec!["word"; n].join(" ");
    let doc = |text: &str| format!("/// {text}\npub fn tiny() -> u8 {{ 1 }}\n");
    finds(
        "doc-outweighs-body",
        &doc(&prose(100)),
        &["tiny"],
        &format!(
            "/// {}\n/// ```\n/// {}\n/// ```\npub fn tiny() -> u8 {{ 1 }}\n\
             /// {}\npub const BIG: u8 = 1;\n",
            prose(60),
            prose(60),
            prose(120)
        ),
    );
}
