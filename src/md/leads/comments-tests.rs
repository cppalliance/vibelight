//! Tests each detector of body comments on a small library where it finds
//! its lead, and on a close one where it finds none.

use super::{
    REASONS_V1, STOPWORDS_V1, Written, content, holds, looks_like_code, named, prose_line,
    prose_words, stem, without_code,
};
use crate::analysis::tests::MANIFEST;
use crate::md::leads::Mode;
use crate::md::leads::tests::{shows, with_leads};
use crate::md::leads::types::tests::{Case, check_cases};

const NARRATING: &str = "pub fn run(input: &str) -> Vec<String> {\n\
    // Parse the args.\n\
    let args = parse_args(input);\n    args\n}\n\
    fn parse_args(text: &str) -> Vec<String> { vec![text.to_owned()] }\n";

const ABSENT_NAME: &str =
    "pub fn run(items: &mut Vec<u8>) {\n    // Rebuild `index` first.\n    items.push(1);\n}\n";

const CLAIMED: &str = "pub fn run(keys: &mut Vec<u8>) {\n\
    // keys stay sorted, so lookups are O(log n)\n    keys.push(1);\n}\n";

const INFALLIBLE: &str = "pub fn parse(n: u8) -> Result<u8, String> {\n\
    // cannot happen: the caller checks n first\n\
    if n == 0 { return Err(String::new()); }\n    Ok(n)\n}\n\
    pub fn read(r: Result<u8, String>) -> u8 {\n    match r {\n        Ok(n) => n,\n\
    // unreachable, since the file was checked\n        Err(_) => 0,\n    }\n}\n";

const CASES: &[Case] = &[
    Case::new(
        "comment-statement-overlap",
        NARRATING,
        &["run"],
        "pub fn run(input: &str) -> Vec<String> {\n\
         // Parse the args\n    // because the input may be long.\n\
         let args = parse_args(input);\n    args\n}\n\
         fn parse_args(text: &str) -> Vec<String> { vec![text.to_owned()] }\n\
         pub fn idle(input: &str) -> usize {\n    // count the raw request headers\n    input.len()\n}\n",
    ),
    Case::labeled(
        "comment-statement-overlap-block-comment",
        "comment-statement-overlap",
        "pub fn run(input: &str) -> Vec<String> {\n    /* Parse the args. */\n\
         let args = parse_args(input);\n    args\n}\n\
         fn parse_args(text: &str) -> Vec<String> { vec![text.to_owned()] }\n",
        &["run"],
        "pub fn run(input: &str) -> Vec<String> {\n    /* Parse the args because input varies. */\n\
         let args = parse_args(input);\n    args\n}\n\
         fn parse_args(text: &str) -> Vec<String> { vec![text.to_owned()] }\n",
    ),
    Case::new(
        "comment-name-absent-next-statement",
        ABSENT_NAME,
        &["run"],
        "pub fn run(items: &mut Vec<u8>) {\n    // Grow `items` by one.\n    items.push(1);\n\
         items.push(2); // then `index`\n    // and items_len, the HashMap free\n    items.len();\n\
         // `index` must wait, so skip it\n    items.clear();\n\
         // read the chat_template key\n    let _ = \"chat_template\";\n}\n",
    ),
    Case::new(
        "sync-comment",
        "pub fn run() -> u8 {\n    // Keep in sync with `render::TABLE`.\n    3\n}\n",
        &["run"],
        "pub fn run() -> u8 {\n    // The async queue must be matched later.\n    3\n}\n",
    ),
    Case::new(
        "claim-comment",
        CLAIMED,
        &["run"],
        "pub fn run(keys: &mut Vec<u8>) {\n    // keep the keys sorted\n    keys.sort();\n\
         // unsorted is fine for a LOG(1) call\n    keys.push(1);\n\
         // stays within O(n log n + k log k) steps\n    keys.push(2);\n}\n",
    ),
    Case::new(
        "infallible-comment-in-fallible-body",
        INFALLIBLE,
        &["parse", "read"],
        "pub fn parse(n: u8) -> u8 {\n    // cannot happen: the caller checks n first\n    n\n}\n\
         pub fn read(r: Result<u8, String>) -> u8 {\n    match r {\n        Ok(n) => n,\n\
         // `unreachable!` would panic here; unreachable!() is worse\n        Err(_) => 0,\n    }\n}\n\
         pub fn open(n: u8) -> Result<u8, String> {\n    // the cache is warm by now\n\
         if n == 0 { return Err(String::new()); }\n    Ok(n)\n}\n\
         pub fn serve(n: u8) -> Result<u8, String> {\n    // a fallback that never fails boot on its own\n\
         if n == 0 { return Err(String::new()); }\n    Ok(n)\n}\n",
    ),
    Case::labeled(
        "papercut-body-and-doc",
        "papercut",
        "pub fn run() -> u8 {\n    // TODO: handle errors\n    3\n}\n\
         /// Reads the whole file, for now.\npub fn read() {}\n\
         pub mod checks {\n    const _: () = {\n        // FIXME: a real check\n        ()\n    };\n}\n",
        &["checks", "read", "run"],
        "pub fn run() -> u8 {\n    // the hacker news feed\n    3\n}\n\
         /// Panics with `todo!()` when the `HACK` flag is unset.\npub fn read() {}\n",
    ),
    Case::labeled(
        "papercut-crate-root-doc",
        "papercut",
        "//! A parser, with a TODO for later.\npub fn run() {}\n",
        &["crate"],
        "//! A parser, with `todo!()` left out.\npub fn run() {}\n",
    ),
];

const STEMS: &[(&str, &str)] = &[
    ("parse", "pars"),
    ("parses", "pars"),
    ("parsed", "pars"),
    ("parsing", "pars"),
    ("entries", "entry"),
    ("entry", "entry"),
    ("lines", "line"),
    ("line", "line"),
    ("args", "arg"),
    ("class", "class"),
    ("classes", "class"),
    ("string", "string"),
    ("strings", "string"),
];

#[test]
fn comment_detectors_find_leads_and_skip_close_cases() {
    check_cases(CASES);
}

#[test]
fn comment_detectors_report_expected_modes_and_evidence() {
    shows(
        NARRATING,
        "comment-statement-overlap",
        Mode::Lexical,
        &[],
        "2 of 2 words of \"// Parse the args.\" are in its statement: parse, args",
    );
    with_leads(&[MANIFEST, ("src/lib.rs", ABSENT_NAME)], |_, leads| {
        let lead = leads
            .iter()
            .find(|l| l.id == "comment-name-absent-next-statement")
            .unwrap();
        assert_eq!(lead.mode, Mode::Lexical);
    });
    shows(
        CLAIMED,
        "claim-comment",
        Mode::DirectSyntax,
        &[],
        "\"O(log n)\", \"sorted\" in \"// keys stay sorted, so lookups are O(log n)\"",
    );
    shows(
        INFALLIBLE,
        "infallible-comment-in-fallible-body",
        Mode::Lexical,
        &[],
        "\"cannot happen\" in \"// cannot happen: the caller checks n first\" in a body that builds or matches `Err`",
    );
}

fn owned(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| (*w).to_owned()).collect()
}

#[test]
fn the_word_lists_are_sorted_and_apart() {
    assert!(STOPWORDS_V1.windows(2).all(|w| w[0] < w[1]), "stopwords");
    assert!(REASONS_V1.windows(2).all(|w| w[0] < w[1]), "reasons");
    assert!(REASONS_V1.iter().all(|w| !STOPWORDS_V1.contains(w)));
}

#[test]
fn comment_markers_go_and_prose_splits_into_lowercase_words() {
    assert_eq!(prose_line("  // Parse the args"), "Parse the args");
    assert_eq!(prose_line("//! inner"), "inner");
    assert_eq!(prose_line("/* one */"), "one");
    assert_eq!(prose_line(" * two"), "two");
    assert_eq!(prose_line("*/"), "");
    assert_eq!(
        prose_words("Don't read Foo's `parse_args`, 'quoted'."),
        owned(&["don't", "read", "foo", "parse_args", "quoted"])
    );
    assert_eq!(without_code("a `b` c `d"), "a   c  d");
    assert!(holds(&prose_words("Keep this in sync with"), "in sync"));
    assert!(!holds(&prose_words("async in"), "in sync"));
}

#[test]
fn content_words_drop_stopwords_and_a_reason_drops_the_prose() {
    assert_eq!(
        content("Push the item onto the list, 2 times").unwrap(),
        owned(&["push", "item", "list", "times"])
    );
    assert_eq!(content("Sort first because dedup needs it"), None);
    assert_eq!(content("This isn't the end"), None);
}

#[test]
fn stems_join_plural_and_tense_forms() {
    for &(word, expected) in STEMS {
        assert_eq!(stem(word), expected, "{word}");
    }
}

#[test]
fn a_comment_names_backticked_snake_path_and_camel_words() {
    assert_eq!(
        named("Rebuild `index` with parse_args, then crate::load::Loader and HashMap."),
        owned(&["index", "parse_args", "Loader", "HashMap"])
    );
    assert_eq!(
        named("`self.items.len()` but not `run(\"a b\")`, `[DONE]`, `uses:`, JSON, or `T`"),
        owned(&["items", "len"])
    );
    assert_eq!(named("__bold__ and load::Loader:x"), owned(&["Loader"]));
    assert_eq!(named("Retry `try` and `box` first."), owned(&[]));
    assert!(looks_like_code("let x = run(y);"));
    assert!(looks_like_code("Some(v) => v"));
    assert!(!looks_like_code("Read `x;` first"));
}

#[test]
fn a_fingerprint_writes_names_whole_or_by_their_words() {
    let fingerprint = owned(&[".", "=", "items", "len", "let", "parse_args", "total"]);
    let written = Written::new(&fingerprint);
    assert!(written.names("items_len") && written.names("parse_args"));
    assert!(written.names("ParseArgs") && !written.names("index"));
    assert!(written.says("parsed") && written.says("item") && written.says("total"));
    assert!(!written.says("count"));
}
