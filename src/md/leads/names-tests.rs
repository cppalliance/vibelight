//! Tests each detector of names, attributes, placement, and visibility on
//! a small library where it finds its lead, and on a close one where it
//! finds none.

use crate::analysis::tests::MANIFEST;
use crate::md::leads::Mode;
use crate::md::leads::tests::{found, lib, with_leads};
use crate::md::leads::types::tests::{Case, check_cases};

const HIDDEN_SURFACE: &str = "mod inner { pub struct Hidden; }\npub fn make() {}\n";

const CASES: &[Case] = &[
    Case::new(
        "compat-shim",
        "#[deprecated]\npub fn swap() {}\npub struct LegacyConfig;\npub fn parse_v2() {}\n",
        &["LegacyConfig", "parse_v2", "swap"],
        "pub fn bold() {}\npub struct Holder;\npub fn parse_v20() {}\n",
    ),
    Case::new(
        "lint-suppression",
        "#[allow(dead_code, reason = \"kept\")]\nfn unused() {}\n\
         pub struct S { #[expect(dead_code)] x: u8 }\n\
         #[expect(dead_code, reason = \"\")]\nfn empty_reason() {}\n",
        &["empty_reason", "S::x", "unused"],
        "#[deny(missing_docs)]\npub fn kept() {}\n#[warn(unused)]\npub fn used() {}\n\
         #[expect(\n    clippy::must_use_candidate,\n    reason = \"a test may call it only to assert that the source parses\"\n)]\n\
         pub fn parse_ok() {}\npub struct T { #[expect(dead_code, reason = \"kept\")] y: u8 }\n",
    ),
    Case::new(
        "test-knob",
        "pub struct Client { pub mock_server: bool }\npub fn reset_for_test() {}\n",
        &["Client::mock_server", "reset_for_test"],
        "#[cfg(any(test, feature = \"support\"))]\npub fn reset_for_test() {}\n\
         pub mod overrides { pub struct ModelOverride; }\npub fn attest() {}\n",
    ),
    Case::new(
        "prelude-name",
        "pub struct Option;\npub enum Duration { Short }\npub fn drop() {}\n",
        &["drop", "Duration", "Option"],
        "pub type Result<T> = std::result::Result<T, String>;\npub struct Options;\n",
    ),
    Case::new(
        "name-collision",
        "pub mod parse { pub fn inner() {} }\npub fn parse() {}\n\
         pub mod load {}\nmod imp { pub fn load() {} }\npub use imp::load;\n\
         pub struct Kind;\npub mod other { pub enum Kind { A } }\n",
        &["imp::load, load", "Kind, other::Kind", "parse"],
        "pub mod parse { pub fn parse() {} }\npub struct Kind;\npub mod other { pub struct Kind; }\n",
    ),
    Case::new(
        "same-name-many-types",
        "pub struct Span { pub line: u32 }\npub fn goto(line: usize) {}\n",
        &["goto, Span::line"],
        "pub struct Span { pub line: u32, pub name: String }\n\
         pub fn goto(line: &u32, name: &str) {}\n\
         pub fn first(value: u8) {}\npub fn second(value: String) {}\n",
    ),
    Case::new(
        "same-type-many-role-names",
        "pub struct Span { pub start_line: u32, pub end_line: u32 }\npub fn goto(line: u32) {}\n",
        &["goto, Span::end_line, Span::start_line"],
        "pub struct Span { pub start: u32, pub end: u32 }\npub fn goto(line: u32) {}\n",
    ),
    Case::new(
        "synonym-mix",
        "pub struct NodeId;\npub struct Edge { pub key: NodeId }\npub fn find(key: NodeId) {}\n\
         pub struct ArgLabel;\npub struct Arg { pub name: ArgLabel }\n",
        &["Arg::name", "Edge::key, find"],
        "pub enum ArgType { Text }\npub struct Arg { pub ty: ArgType }\n\
         pub struct BodyText;\npub struct Section { pub text: BodyText }\n",
    ),
    Case::negative(
        "synonym-mix-keyword-standin",
        "synonym-mix",
        "#[derive(serde::Deserialize)]\n#[serde(rename_all = \"lowercase\")]\n\
         pub enum ArgType { Text }\npub struct ArgDecl { kind: ArgType }\n\
         impl ArgDecl { pub fn kind(&self) -> ArgType { ArgType::Text } }\n\
         #[derive(serde::Deserialize)]\nstruct ArgDeclWire { #[serde(rename = \"type\")] kind: ArgType }\n\
         fn default_matches(kind: ArgType) -> bool { true }\n",
    ),
    Case::new(
        "wrapper-name-family",
        "pub fn parse() {}\nfn parse_inner() {}\n\
         pub fn load() {}\nfn load_inner() {}\npub fn do_load() {}\n",
        &["do_load, load, load_inner", "parse, parse_inner"],
        "pub fn parse() {}\nmod other { pub fn parse_inner() {} }\n",
    ),
    Case::labeled(
        "wrapper-name-family-private-half",
        "wrapper-name-family",
        "pub struct Prompt;\nimpl Prompt {\n\
         pub fn parse(input: &str) -> u8 { Self::parse_inner(input) }\n\
         fn parse_inner(input: &str) -> u8 { Self::parse_body(input.len()) }\n\
         fn parse_body(n: usize) -> u8 { 1 }\n\
         }\npub fn other() -> u8 { Prompt::parse_body(2) }\n",
        &["Prompt::parse, Prompt::parse_body"],
        "pub struct Prompt;\nimpl Prompt {\n\
         pub fn parse(input: &str) -> u8 { Self::parse_inner(input) }\n\
         fn parse_inner(input: &str) -> u8 { Self::parse_body(input.len()) }\n\
         fn parse_body(n: usize) -> u8 { 1 }\n\
         }\n",
    ),
    Case::new(
        "getter-style-mix",
        "pub struct A { name: String }\nimpl A { pub fn name(&self) -> &str { &self.name } }\n\
         pub struct B { size: u8 }\nimpl B { pub fn get_size(&self) -> u8 { self.size } }\n",
        &["B::get_size"],
        "pub struct A { name: String }\nimpl A { pub fn name(&self) -> &str { &self.name } }\n\
         pub struct B { size: u8 }\nimpl B { pub fn size(&self) -> u8 { self.size } }\n",
    ),
    Case::new(
        "single-item-module",
        "pub mod helpers { pub fn trim() {} }\n",
        &["helpers"],
        "pub mod helpers { pub fn trim() {} pub fn pad() {} }\n\
         pub mod idle_reader { pub struct IdleReader; }\n",
    ),
    Case::new(
        "pub-off-surface",
        HIDDEN_SURFACE,
        &["inner::Hidden"],
        "mod inner { pub struct Shown; }\npub use inner::Shown;\nmod sealed { pub trait Sealed {} }\n",
    ),
    Case::new(
        "hidden-non-exhaustive",
        "mod inner { #[non_exhaustive] pub struct Hidden { pub x: u8 } }\n",
        &["inner::Hidden"],
        "#[non_exhaustive]\npub struct Shown { pub x: u8 }\n",
    ),
    Case::new(
        "stringly-typed",
        "pub struct Job { pub status: String }\npub fn run(mode: &str) {}\n",
        &["Job::status", "run"],
        "pub enum Status { Done }\npub struct Job { pub status: Status, pub name: String }\n\
         #[derive(serde::Deserialize)]\npub struct Wire { pub status: String }\n",
    ),
    Case::new(
        "pub-mod-surface",
        "pub mod api { pub fn run() {} }\n",
        &["api"],
        "mod api { pub fn run() {} }\npub use api::run;\n",
    ),
    Case::new(
        "visibility-spelling",
        "pub mod a {\n    pub(super) fn f() {}\n    pub(in crate::a) fn own() {}\n\
         pub mod b {\n        pub(in crate::a) fn g() {}\n        pub(in super::super) fn root() {}\n    }\n}\n",
        &["a::b::g", "a::b::root", "a::f", "a::own"],
        "pub mod a {\n    pub(crate) fn f() {}\n    pub(in crate) fn k() {}\n    pub(self) fn s() {}\n\
         pub mod b {\n        pub(super) fn g() {}\n        pub mod c {\n            pub(in crate::a) fn h() {}\n        }\n    }\n}\n",
    ),
    Case::new(
        "module-cycle",
        "mod a { use crate::b::Bee; pub struct Ay; }\nmod b { use crate::a::Ay; pub struct Bee; }\n",
        &["a, b"],
        "mod a { use crate::b::Bee; pub struct Ay; }\nmod b { pub struct Bee; }\n\
         pub mod c { pub struct Sea; pub mod d { use super::Sea; } }\npub use c::d;\n",
    ),
];

#[test]
fn name_detectors_find_leads_and_skip_close_cases() {
    check_cases(CASES);
}

#[test]
fn name_detectors_report_expected_evidence_and_limits() {
    let synonym =
        "pub struct NodeId;\npub struct Edge { pub key: NodeId }\npub fn find(key: NodeId) {}\n";
    with_leads(&[MANIFEST, ("src/lib.rs", synonym)], |_, leads| {
        let lead = leads.iter().find(|l| l.id == "synonym-mix").unwrap();
        assert_eq!(
            (lead.subjects.len(), lead.evidence.as_str()),
            (2, "id and key, synonyms of set v1, in `key: NodeId`")
        );
    });
    with_leads(&[MANIFEST, ("src/lib.rs", HIDDEN_SURFACE)], |_, leads| {
        let lead = leads.iter().find(|l| l.id == "pub-off-surface").unwrap();
        assert_eq!(
            (lead.mode, lead.limits.as_slice()),
            (Mode::Resolved, &["macros"][..])
        );
    });
}

#[test]
fn inherent_impls_in_three_files_are_spread() {
    let files = |modules: &[&str]| {
        let declared: Vec<String> = modules.iter().map(|m| format!("mod {m};")).collect();
        let lib = format!(
            "pub struct Wide;\nimpl Wide {{ pub fn a(&self) {{}} }}\n{}\n",
            declared.join("\n")
        );
        let mut files = Vec::new();
        for m in modules {
            files.push((
                format!("src/{m}.rs"),
                format!("impl crate::Wide {{ pub fn {m}(&self) {{}} }}\n"),
            ));
        }
        let mut all: Vec<(&str, &str)> = vec![MANIFEST, ("src/lib.rs", &lib)];
        all.extend(
            files
                .iter()
                .map(|(path, text)| (path.as_str(), text.as_str())),
        );
        found(&all, "impl-spread")
    };
    assert_eq!(files(&["b", "c"]), ["Wide"]);
    assert_eq!(files(&["b"]), Vec::<String>::new());
}

#[test]
fn a_use_spells_one_visibility_for_all_its_names_and_is_one_lead_at_the_use() {
    let source = "pub mod a {\n    pub mod b {\n        mod c { pub struct X; pub struct Y; pub struct Z; }\n        pub(in crate::a) use c::{X, Y};\n        pub(in crate::a) use c::Z;\n    }\n}\n";
    assert_eq!(
        lib(source, "visibility-spelling"),
        ["a::b::X, a::b::Y", "a::b::Z"]
    );
    with_leads(&[MANIFEST, ("src/lib.rs", source)], |_, leads| {
        let lines: Vec<Vec<u32>> = (leads.iter())
            .filter(|l| l.id == "visibility-spelling")
            .map(|l| l.locs.iter().map(|loc| loc.line).collect())
            .collect();
        assert_eq!(lines, [[4], [5]]);
    });
}
