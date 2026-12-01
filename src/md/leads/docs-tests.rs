//! Tests each detector of doc text on a small library where it finds its
//! lead, and on a close one where it finds none.

use super::{STD_NAMES, STOPWORDS, is_std_name, is_stopword, singular};
use crate::analysis::tests::MANIFEST;
use crate::md::leads::Mode;
use crate::md::leads::tests::{found, lib_with, shows, with_leads};
use crate::md::leads::types::tests::{Case, check_cases};

const REPEATED: &str = "/// A prompt without an args key gets the default declaration of one \
    optional string field named `prose`.\npub struct Prompt;\n\
    /// Yields the default declaration: one optional string field named `prose`.\npub fn args() {}\n";

const CASES: &[Case] = &[
    Case::new(
        "conditional-field",
        "pub struct Run {\npub kind: u8,\n/// `None` unless `kind` is resumed.\n\
         pub resumed: Option<u32>,\n/// Empty for a fresh kind.\npub steps: Vec<u8>,\n}\n\
         pub enum Error { Parse {\nspan: Option<u32>,\n/// The line, when a span is known.\nline: Option<u32>,\n\
         /// The column, when a span is known.\ncolumn: Option<u32>,\n} }\n",
        &[
            "Error::Parse::column, Error::Parse::line",
            "Run::resumed, Run::steps",
        ],
        "pub struct Run {\npub kind: u8,\n/// `None` when the user gave none.\n\
         pub resumed: Option<u32>,\n/// Set only when `kind` is resumed.\npub name: String,\n\
         /// Empty for a run with no steps, whatever its kind may be.\npub steps: Vec<u8>,\n}\n",
    ),
    Case::labeled(
        "partial-doc-list-enum",
        "partial-doc-list",
        "/// A section: either `Lua` or `Prose`.\npub enum Section { Lua, Prose, Yaml }\n",
        &["Section"],
        "/// A section: `Lua`, `Prose`, or `Yaml`.\npub enum Section { Lua, Prose, Yaml }\n\
         /// A kind such as `Fast` or `Slow`.\npub enum Speed { Fast, Slow, Still }\n",
    ),
    Case::labeled(
        "partial-doc-list-field",
        "partial-doc-list",
        "pub enum Mode { Fast, Slow, Still }\n\
         pub struct Car {\n/// Either `Fast` or `Slow` while it moves.\npub mode: Mode,\n}\n",
        &["Car::mode, Mode"],
        "pub enum Mode { Fast, Slow, Still }\n\
         pub struct Car {\n/// `Fast` or `Slow` while it moves.\npub mode: Mode,\n}\n",
    ),
    Case::negative(
        "partial-doc-list-fn-excluded",
        "partial-doc-list",
        "pub enum Mode { Fast, Slow, Still, Gone }\n\
         /// Returns either `Fast` or `Slow`.\npub fn pick() -> Mode { Mode::Fast }\n",
    ),
    Case::new(
        "history-words",
        "//! Formerly the parser crate.\n/// The flag is no longer used.\npub struct Flag;\n",
        &["crate", "Flag"],
        "/// Returns the previously stored value.\npub fn swap() {}\n\
         /// The key used to look up the entry, which no longer exists.\npub struct Key;\n\
         /// The legacy transport of the protocol.\npub struct Sse;\n",
    ),
    Case::new(
        "visibility-excuse",
        "/// Public only so the engine can convert it back.\npub enum Error { A }\n\
         /// Internal use only.\npub(crate) struct Internal;\n",
        &["Error", "Internal"],
        "/// Public only so the engine can convert it back.\nenum Error { A }\n\
         /// Valid only for unit variants.\npub struct Unit;\n",
    ),
    Case::new(
        "doc-echo",
        "pub struct Model {\n/// The default model name.\npub default_model_name: String,\n}\n\
         /// Returns the parsed config file.\npub fn parsed_config(file: &str) -> u8 { 0 }\n",
        &["Model::default_model_name", "parsed_config"],
        "pub struct Model {\n/// The model to fall back on when none matches.\n\
         pub default_model_name: String,\n}\n/// The name.\npub fn name() {}\n\
         /// The `default` model name.\npub fn default_model_name() {}\n",
    ),
    Case::new(
        "repeated-doc-text",
        REPEATED,
        &["args, Prompt"],
        "/// A prompt without an args key gets the default declaration of one \
         optional string field named `prose`.\npub struct Prompt;\n\
         /// Yields the default declaration: one optional text field named `prose`.\npub fn args() {}\n",
    ),
    Case::new(
        "doc-unresolved-link",
        "/// See [`Missing`] and [the walker](crate::walk::Gone).\npub fn run() {}\npub mod walk {}\n",
        &["run"],
        "/// See [`Present`], [`Present::go`], [`std::fmt::Display`], [`Vec`], and [`walk`].\n\
         /// A [default] value, not a link.\npub struct Present;\n\
         impl Present { pub fn go(&self) {} }\npub mod walk {}\n",
    ),
    Case::new(
        "doc-unresolved-backtick",
        "/// Calls `vanished_helper` and `Gone::away` first.\npub fn run() {}\npub struct Gone;\n",
        &["run"],
        "/// Calls `helper` with `T`, `HashMap`, the `max_retries` key, `step_failed`, and \
         `local_copy`, as `displayName`, `RUST_LOG`, `Outside`, and `word` name them.\n\
         ///\n/// ```ignore\n/// let local_copy = 1;\n/// ```\n\
         ///\n/// A stem such as `made_up_stem`, and a getter named `get_x`.\n\
         pub fn run<T>() { helper(\"max_retries\") }\nfn helper(_key: &str) {}\n\
         pub enum Event { StepFailed }\n\
         #[derive(serde::Deserialize)]\npub struct Wire {\n/// The `total_tokens` key.\npub n: u8,\n}\n",
    ),
    Case::new(
        "doc-unknown-param",
        "/// Runs it.\n///\n/// # Arguments\n///\n/// * `count` - how many, such as `Fast`.\n\
         /// * `cap` - the cap.\npub fn run(count: u8, _limit: u8) {}\n",
        &["run"],
        "/// Runs it.\n///\n/// # Arguments\n///\n/// * `count` - how many, such as `Fast`.\n\
         /// * `limit` - the cap.\npub fn run(count: u8, _limit: u8) {}\n",
    ),
    Case::new(
        "doc-signature-mismatch",
        "/// Reads it.\n///\n/// # Errors\n///\n/// Fails when the file is gone.\npub fn read() -> u8 { 0 }\n\
         /// Returns `None` when empty.\npub fn first() -> u8 { 0 }\n\
         /// Greets them; `name` may be `None`.\npub fn greet(name: &str) {}\n",
        &["first", "greet", "read"],
        "pub type Res<T> = Result<T, ()>;\n\
         /// # Errors\n///\n/// Fails.\npub fn read() -> Res<u8> { Ok(0) }\n\
         /// Returns `None` when empty.\npub fn first() -> Option<u8> { None }\n\
         /// Returns `true` if `name` is `None`.\npub fn greet(name: Option<&str>) -> bool { true }\n",
    ),
    Case::new(
        "doc-count-mismatch",
        "/// The three section kinds.\npub enum SectionKind { Lua, Prose, Yaml, Toml }\n\
         /// A point of two fields.\npub struct Point { pub x: u8, pub y: u8, pub z: u8 }\n",
        &["Point", "SectionKind"],
        "/// The four section kinds.\npub enum SectionKind { Lua, Prose, Yaml, Toml }\n\
         /// One of at least two forms.\npub enum Form { A, B, C }\n",
    ),
    Case::new(
        "doc-const-mismatch",
        "/// Retries up to `MAX_RETRIES` (5) times.\npub fn retry() {}\npub const MAX_RETRIES: u32 = 3;\n\
         /// Caps at `FLAGS` (128) entries.\npub fn cap() {}\npub const FLAGS: u32 = 0x1_00;\n",
        &["cap, FLAGS", "MAX_RETRIES, retry"],
        "/// Retries up to `MAX_RETRIES` (3) times.\npub fn retry() {}\npub const MAX_RETRIES: u32 = 3;\n\
         /// Waits `TIMEOUT_MS` (5 seconds).\npub fn wait() {}\npub const TIMEOUT_MS: u64 = 5_000;\n\
         /// Caps at `FLAGS` (256) and `CAP` (1_000).\npub fn cap() {}\n\
         pub const FLAGS: u32 = 0x1_00;\npub const CAP: usize = 1_000_usize;\n",
    ),
    Case::new(
        "container-invariant-claim",
        "pub struct Index {\n/// The names, sorted, each once.\npub names: Vec<String>,\n}\n",
        &["Index::names"],
        "pub struct Index {\n/// The names, sorted, each once.\n\
         pub names: std::collections::BTreeSet<String>,\n/// The names as written.\npub raw: Vec<String>,\n}\n",
    ),
    Case::new(
        "impossible-error",
        "pub enum Error { Internal }\n\
         /// Parses it.\n///\n/// # Errors\n///\n/// None; a failure cannot occur here.\n\
         pub fn parse() -> Result<(), Error> { Ok(()) }\n\
         pub fn load(n: u8) -> Result<u8, Error> {\n    // the lookup cannot fail; this cannot happen\n\
         let x = n.checked_add(1).ok_or(Error::Internal)?;\n    Ok(x)\n}\n",
        &["load", "parse"],
        "pub enum Error {\n/// The file cannot be read.\nRead,\n}\n\
         /// It cannot occur.\npub struct Quiet;\n/// Keeps an invariant.\npub fn parse() {}\n\
         /// Never fails; it cannot occur.\npub fn count() -> u8 { 0 }\n",
    ),
    Case::negative(
        "impossible-error-type-and-invariant-excluded",
        "impossible-error",
        "#[derive(Debug, thiserror::Error)]\npub enum Error {\n\
         /// An internal parser invariant was violated (a state the surrounding code\n\
         /// has already guaranteed cannot occur).\n\
         #[error(\"internal invariant violated: {0}\")]\nInternal(&'static str),\n}\n\
         /// Parses it.\n///\n/// # Errors\n///\n\
         /// `Internal` when the parser fails through no fault of the prompt: one of its own\n\
         /// invariants breaks.\npub fn parse() -> Result<(), Error> { Ok(()) }\n\
         pub fn check(n: u8) -> Result<u8, Error> {\n\
         // cannot happen, the caller checks n\n    if n == 0 { return Err(Error::Internal(\"zero\")); }\n    Ok(n)\n}\n",
    ),
];

#[test]
fn doc_detectors_find_leads_and_skip_close_cases() {
    check_cases(CASES);
}

#[test]
fn doc_detectors_report_expected_evidence_and_limits() {
    shows(
        REPEATED,
        "repeated-doc-text",
        Mode::DirectSyntax,
        &[],
        "\"default declaration of one optional string field named `prose`\" in 2 docs",
    );
    let unresolved = "/// See [`Missing`].\npub fn run() {}\n";
    with_leads(&[MANIFEST, ("src/lib.rs", unresolved)], |_, leads| {
        let lead = leads
            .iter()
            .find(|l| l.id == "doc-unresolved-link")
            .unwrap();
        assert_eq!(
            (lead.mode, lead.limits.as_slice()),
            (Mode::Resolved, &["macros"][..])
        );
    });
    let crate_vis = "/// Internal use only.\npub(crate) struct Internal;\n";
    with_leads(&[MANIFEST, ("src/lib.rs", crate_vis)], |_, leads| {
        let lead = leads.iter().find(|l| l.id == "visibility-excuse").unwrap();
        assert!(
            lead.evidence.ends_with("on a `pub(crate)` node"),
            "{}",
            lead.evidence
        );
    });
}

#[test]
fn a_boilerplate_passage_is_left_unread_by_every_doc_detector() {
    let rule = "`cargo test -p build-xtask` enforces the product and container boundaries.";
    let crate_doc = |name: &str| {
        format!(
            "/// The {name} module reads its own input.\n///\n/// {rule}\npub mod {name} {{\n\
             /// Its input, for now.\npub struct Input;\n}}\n"
        )
    };
    let source = format!(
        "{}{}{}\n/// Reads it, for now.\n///\n/// The lead once\n/// {rule}\npub fn tiny() -> u8 {{ 1 }}\n",
        crate_doc("alpha"),
        crate_doc("beta"),
        crate_doc("gamma")
    );
    let ids = |found: &[(&str, String)], id: &str| -> Vec<String> {
        (found.iter().filter(|(lead, _)| *lead == id))
            .map(|(_, subjects)| subjects.clone())
            .collect()
    };
    let plain = lib_with(&source, &[]);
    assert_eq!(
        ids(&plain, "repeated-doc-text"),
        ["alpha, beta, gamma, tiny"]
    );
    let quiet = lib_with(&source, &["cargo test -p   build-xtask` enforces"]);
    assert_eq!(ids(&quiet, "repeated-doc-text"), Vec::<String>::new());
    assert_eq!(
        ids(&quiet, "papercut"),
        ids(&plain, "papercut"),
        "papercuts outside the passage stay"
    );
    let all = lib_with(&source, &["for now"]);
    assert_eq!(ids(&all, "papercut"), Vec::<String>::new());
}

#[test]
fn doc_leads_print_in_every_target_whose_docs_share_text() {
    let doc = "/// Opens the store, replays every pending write, and checks each index before \
               it serves reads.\n";
    let files = [
        MANIFEST,
        ("src/lib.rs", &*format!("{doc}pub fn open() {{}}\n")),
        (
            "src/main.rs",
            &*format!("{doc}fn open() {{}}\nfn main() {{}}\n"),
        ),
    ];
    assert_eq!(found(&files, "repeated-doc-text"), ["0:open, 1:open"]);
}

#[test]
fn the_stopwords_are_sorted_for_their_binary_search() {
    assert!(STOPWORDS.windows(2).all(|w| w[0] < w[1]));
    assert!(is_stopword("the") && !is_stopword("parser"));
    assert_eq!(singular("args"), "arg");
    assert_eq!(singular("class"), "class");
    assert_eq!(singular("its"), "its");
}

#[test]
fn the_std_names_are_sorted_for_their_binary_search() {
    assert!(STD_NAMES.windows(2).all(|w| w[0] < w[1]));
    assert!(is_std_name("HashMap") && !is_std_name("Parser"));
}
