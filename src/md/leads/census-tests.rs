//! Tests each detector of the source-observed census on a small package
//! where it finds its lead, and on a close one where it finds none, the
//! scope that keeps the census to what the compilers leave quiet, and the
//! cross-package and manifest detectors.

use std::fs;

use crate::analysis::tests::MANIFEST;
use crate::analysis::{AnalysisRun, inputs};
use crate::collect;
use crate::config::{FolderGlobs, Selection};
use crate::inputs::choose;
use crate::md::leads::census::keeps_dead;
use crate::md::leads::tests::{finds, finds_in, found, lib, with_leads};
use crate::md::leads::{self, Mode};
use crate::modtree;
use crate::pipeline;
use crate::resolve;
use crate::test_support;

/// The manifest of a package named `t` that does not allow publishing.
const UNPUBLISHED: (&str, &str) = ("Cargo.toml", "[package]\nname = \"t\"\npublish = false\n");

const KEEPS_DEAD_CASES: &[(&str, &[&str], bool)] = &[
    ("allow-dead-code", &["allow(dead_code)"], true),
    (
        "expect-dead-code",
        &["expect(dead_code, reason = \"kept\")"],
        true,
    ),
    ("allow-unused", &["allow(unused, clippy::all)"], true),
    ("clippy-like", &["allow(clippy::dead_code_like)"], false),
    ("deny-dead-code", &["deny(dead_code)"], false),
    ("warn-unused", &["warn(unused)"], false),
];

const GUARDED_POS: &str = "fn checked(n: u8) -> Result<u8, String> { if n == 0 { return Err(String::new()); } Ok(n) }\n\
    pub fn run(n: u8) -> u8 { if n == 0 { return 0; } checked(n).unwrap_or(0) }\n\
    #[cfg(test)]\nmod tests { #[test] fn zero() { let failed = super::checked(0).is_err(); } }\n";

const CENSUS_CASES: &[(&str, &str, &str, &[&str], &str)] = &[
    (
        "no-observed-name-use",
        "no-observed-name-use",
        "pub fn orphan_entry() {}\n#[allow(dead_code)]\nfn kept_helper() {}\n",
        &["kept_helper", "orphan_entry"],
        "pub fn used_entry() -> Wire { Wire { x: 0 } }\nfn private_dead() {}\n\
         #[cfg(test)]\nmod tests { #[test] fn t() { super::used_entry(); } }\n\
         #[derive(serde::Serialize)]\npub struct Wire { #[serde(skip_serializing_if = \"is_blank\")] pub x: u8 }\n\
         pub fn is_blank(x: &u8) -> bool { *x == 0 }\n",
    ),
    (
        "no-observed-path-use",
        "no-observed-path-use",
        "pub mod a { pub fn run() {} }\npub mod b { pub fn run() {} }\npub fn go() { a::run() }\n",
        &["b::run"],
        "pub mod a { pub fn run() {} }\npub mod b { pub fn run() {} }\npub fn go() { a::run(); b::run() }\n",
    ),
    (
        "test-only-observed-use",
        "test-only-observed-use",
        "pub fn only_tested() -> u8 { 1 }\n\
         #[cfg(test)]\nmod tests { #[test] fn t() { assert_eq!(super::only_tested(), 1); } }\n",
        &["only_tested"],
        "pub fn shipped() -> u8 { 1 }\npub fn caller() -> u8 { shipped() }\npub fn bare() -> u8 { 2 }\n\
         #[cfg(test)]\nmod tests { use super::*; #[test] fn t() { assert_eq!(super::shipped(), bare()); } }\n",
    ),
    (
        "no-observed-construction",
        "no-observed-construction",
        "pub enum Mode { Fast, Slow }\npub fn speed(m: Mode) -> u8 { match m { Mode::Fast => 1, Mode::Slow => 2 } }\n\
         pub fn fast() -> Mode { Mode::Fast }\n",
        &["Mode::Slow"],
        "pub enum Mode { Fast, Slow }\npub fn speed(m: Mode) -> u8 { match m { Mode::Fast => 1, Mode::Slow => 2 } }\n\
         pub fn fast() -> Mode { Mode::Fast }\npub fn slow() -> Mode { Mode::Slow }\n\
         #[derive(serde::Deserialize)]\npub enum Wire { On, Off }\n\
         pub fn on(w: Wire) -> bool { match w { Wire::On => true, Wire::Off => false } }\n",
    ),
    (
        "no-observed-pattern",
        "no-observed-pattern",
        "#[derive(PartialEq)]\npub enum Kind { Leaf, Branch }\npub fn leaf() -> Kind { Kind::Leaf }\npub fn branch() -> Kind { Kind::Branch }\n\
         pub fn is_leaf(k: &Kind) -> bool { match k { Kind::Leaf => true, _ => false } }\n",
        &["Kind::Branch"],
        "#[derive(PartialEq)]\npub enum Kind { Leaf, Branch }\npub fn leaf() -> Kind { Kind::Leaf }\npub fn branch() -> Kind { Kind::Branch }\n\
         pub fn is_leaf(k: &Kind) -> bool { match k { Kind::Leaf => true, _ => false } }\n\
         pub fn is_branch(k: &Kind) -> bool { *k == Kind::Branch }\n",
    ),
    (
        "no-observed-field-read-and-repr",
        "no-observed-field-read",
        "pub struct Config { pub name: String, pub retries: u8 }\n\
         pub fn make() -> Config { Config { name: String::new(), retries: 3 } }\npub fn show(c: &Config) -> &str { &c.name }\n",
        &["Config::retries"],
        "pub struct Config { pub name: String, pub retries: u8 }\n\
         pub fn make() -> Config { Config { name: String::new(), retries: 3 } }\npub fn show(c: &Config) -> &str { &c.name }\n\
         pub fn tries(c: Config) -> u8 { let Config { retries, .. } = c; retries }\n\
         #[repr(C)]\npub struct Raw { pub bits: u8 }\npub fn raw() -> Raw { Raw { bits: 0 } }\n\
         #[repr(transparent)]\npub struct Wrap { pub inner: u8 }\npub fn wrap() -> Wrap { Wrap { inner: 0 } }\n",
    ),
    (
        "defined-away-from-observed-users",
        "defined-away-from-observed-users",
        "mod util { pub(crate) const LIMIT: u32 = 8; pub(crate) fn clamp(v: u32) -> u32 { v.min(100) } }\n\
         mod parse { use crate::util::LIMIT; pub(crate) fn limited(v: u32) -> bool { v < LIMIT } }\n\
         mod render { pub(crate) fn shown(v: u32) -> u32 { crate::util::clamp(v) } }\n\
         pub fn run(v: u32) -> (bool, u32) { (parse::limited(v), render::shown(v)) }\n",
        &["util::clamp", "util::LIMIT"],
        "mod util { pub(crate) const LIMIT: u32 = 8; pub(crate) fn clamp(v: u32) -> u32 { v.min(100) } }\n\
         mod parse { use crate::util::{clamp, LIMIT}; pub(crate) fn limited(v: u32) -> bool { clamp(v) < LIMIT } }\n\
         mod render { pub(crate) fn shown(v: u32) -> u32 { crate::util::clamp(v) } }\n\
         pub fn run(v: u32) -> (bool, u32) { (parse::limited(v), render::shown(v)) }\n",
    ),
    (
        "defined-away-bound-ties-candidate",
        "defined-away-from-observed-users",
        "mod util { pub(crate) trait Marker {} pub(crate) fn clamp<T>(v: T) -> T where T: Copy { v } }\n\
         mod render { pub(crate) fn shown(v: u32) -> u32 { crate::util::clamp(v) } }\npub fn run(v: u32) -> u32 { render::shown(v) }\n",
        &["util::clamp"],
        "mod util { pub(crate) trait Marker {} pub(crate) fn clamp<T>(v: T) -> T where T: Marker { v } }\n\
         mod render { pub(crate) fn shown(v: u32) -> u32 { crate::util::clamp(v) } }\npub fn run(v: u32) -> u32 { render::shown(v) }\n",
    ),
    (
        "one-observed-caller-tiny",
        "one-observed-caller",
        "fn tiny(x: u8) -> u8 { x + 1 }\npub fn api(x: u8) -> u8 { tiny(x) }\n",
        &["tiny"],
        "fn twice(x: u8) -> u8 { x + 1 }\npub fn a(x: u8) -> u8 { twice(x) }\npub fn b(x: u8) -> u8 { twice(x) }\n\
         fn shown(x: u8) -> u8 { x }\npub fn c(x: u8) -> u8 { println!(\"{}\", shown(x)); shown(x) }\n\
         fn step(v: &[u8]) -> u8 { let mut total = 0u8; for x in v { total = total.wrapping_add(*x); } total }\n\
         pub fn d(v: &[u8]) -> u8 { step(v) }\n",
    ),
    (
        "guarded-error-path",
        "guarded-error-path",
        GUARDED_POS,
        &["checked"],
        "fn checked(n: u8) -> Result<u8, String> { if n == 0 { return Err(String::new()); } Ok(n) }\n\
         pub fn run(n: u8) -> u8 { if n == 0 { return 0; } checked(n).unwrap_or(0) }\n\
         pub fn again(n: u8) -> u8 { checked(n).unwrap_or(1) }\n\
         #[cfg(test)]\nmod tests { #[test] fn zero() { let failed = super::checked(0).is_err(); } }\n\
         fn quiet(n: u8) -> Result<u8, String> { if n == 0 { return Err(String::new()); } Ok(n) }\n\
         pub fn calm(n: u8) -> u8 { quiet(n).unwrap_or(0) }\n\
         pub fn open(n: u8) -> Result<u8, String> { if n == 0 { return Err(String::new()); } Ok(n) }\n\
         pub fn wide(n: u8) -> u8 { open(n).unwrap_or(0) }\n\
         fn passed(n: u8) -> Result<u8, String> { if n == 0 { return Err(String::new()); } Ok(n) }\n\
         pub fn relay(n: u8) -> Result<u8, String> { passed(n) }\n\
         fn start_with(n: u8) -> Result<u8, String> { if n == 0 { return Err(String::new()); } Ok(n) }\n\
         pub fn start(n: u8) -> u8 { start_with(n).unwrap_or(0) }\n\
         #[cfg(test)]\nmod more { #[test] fn t() { let _ = super::open(0); let _ = super::passed(0); let _ = super::start_with(0); } }\n",
    ),
    (
        "one-observed-alias-use-and-cfg-test",
        "one-observed-alias-use",
        "pub type Pair = (u8, u8);\npub fn swap(p: Pair) -> (u8, u8) { (p.1, p.0) }\n",
        &["Pair"],
        "pub type Pair = (u8, u8);\npub fn swap(p: Pair) -> (u8, u8) { (p.1, p.0) }\npub fn first(p: Pair) -> u8 { p.0 }\n\
         #[cfg(test)]\ntype TestPair = (u8, u8);\n#[cfg(test)]\nfn test_swap(p: TestPair) -> u8 { p.0 }\n\
         pub type Tested = (u8, u8);\npub fn use_tested(p: Tested) -> u8 { p.0 }\n\
         #[cfg(test)]\nmod tests { #[test] fn t() { let _: super::Tested = (0, 0); } }\n",
    ),
];

const INNER_FILE: (&str, &str) = (
    "src/inner.rs",
    "pub(crate) fn visible() -> u8 { narrow() }\npub(crate) fn narrow() -> u8 { 1 }\n",
);

const REEXPORT_POS: (&str, &str) = (
    "src/lib.rs",
    "mod inner { pub fn helper() -> u8 { 1 } pub fn other() -> u8 { 2 } }\n\
     pub use inner::helper;\npub use inner::other;\npub fn run() -> u8 { crate::other() }\n",
);

type MultiCase = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static [&'static str],
    &'static [(&'static str, &'static str)],
);

const MULTI_FILE_CASES: &[MultiCase] = &[
    (
        "include-blinds-census",
        "no-observed-name-use",
        &[
            MANIFEST,
            (
                "src/lib.rs",
                "pub fn orphan_entry() {}\ninclude!(\"extra.rs\");\n",
            ),
            ("src/extra.rs", "pub fn extra() { orphan_entry() }\n"),
        ],
        &[],
        &[],
    ),
    (
        "visibility-slack",
        "visibility-slack",
        &[
            MANIFEST,
            (
                "src/lib.rs",
                "mod inner;\npub fn api() -> u8 { inner::visible() }\n",
            ),
            INNER_FILE,
        ],
        &["inner::narrow"],
        &[
            MANIFEST,
            (
                "src/lib.rs",
                "mod inner;\npub fn api() -> u8 { inner::visible() + inner::narrow() }\n",
            ),
            INNER_FILE,
        ],
    ),
    (
        "no-observed-reexport-use-unpublished",
        "no-observed-reexport-use",
        &[UNPUBLISHED, REEXPORT_POS],
        &["helper"],
        &[
            UNPUBLISHED,
            (
                "src/lib.rs",
                "mod inner { pub fn helper() -> u8 { 1 } pub fn other() -> u8 { 2 } }\n\
                 pub use inner::helper;\npub use inner::other;\npub fn run() -> u8 { crate::other() + crate::helper() }\n",
            ),
        ],
    ),
    (
        "no-observed-reexport-use-publishable",
        "no-observed-reexport-use",
        &[MANIFEST, REEXPORT_POS],
        &[],
        &[],
    ),
    (
        "no-observed-dependency-use",
        "no-observed-dependency-use",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"t\"\n[dependencies]\nserde = \"1\"\nlog = \"0.4\"\n[dev-dependencies]\ntempfile = \"3\"\n",
            ),
            ("src/lib.rs", "pub fn f() -> u8 { 1 }\n"),
            (
                "tests/it.rs",
                "#[test]\nfn smoke() { log::info!(\"a dev hit\"); }\n",
            ),
        ],
        &["log", "serde", "tempfile"],
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"t\"\n[dependencies]\nserde = \"1\"\nlibz-sys = \"1\"\n[dev-dependencies]\nserde = { version = \"1\", features = [\"derive\"] }\ntempfile = \"3\"\nt = { path = \".\" }\n[build-dependencies]\ncc = \"1\"\n",
            ),
            (
                "src/lib.rs",
                "pub fn f() -> Option<serde::de::IgnoredAny> { None }\n",
            ),
            (
                "tests/it.rs",
                "#[test]\nfn smoke() { let _ = tempfile::tempdir(); }\n",
            ),
            ("build.rs", "fn main() { cc::Build::new(); }\n"),
        ],
    ),
];

#[test]
fn only_an_allow_or_expect_of_dead_code_or_unused_keeps_an_item() {
    for &(label, list, expected) in KEEPS_DEAD_CASES {
        let owned: Vec<String> = list.iter().map(|l| (*l).to_owned()).collect();
        assert_eq!(keeps_dead(&owned), expected, "{label}");
    }
}

#[test]
fn single_file_census_detectors_match_positive_and_close_negative_cases() {
    for &(label, id, positive, expected, negative) in CENSUS_CASES {
        assert_eq!(lib(positive, id), expected, "{label} positive");
        assert_eq!(lib(negative, id), Vec::<String>::new(), "{label} negative");
    }
    let meta_cases: &[(&str, &str, &str, Mode, &[&str])] = &[
        (
            "no-observed-name-use-meta",
            "no-observed-name-use",
            "pub fn orphan_entry() {}\n",
            Mode::Lexical,
            &["external-consumers", "generated-code", "macros"],
        ),
        (
            "guarded-error-path-meta",
            "guarded-error-path",
            GUARDED_POS,
            Mode::Lexical,
            &["generated-code", "macros"],
        ),
    ];
    for &(label, id, source, mode, limits) in meta_cases {
        with_leads(&[MANIFEST, ("src/lib.rs", source)], |_, leads| {
            let lead = leads.iter().find(|l| l.id == id).unwrap();
            assert_eq!(
                (lead.mode, lead.limits.as_slice()),
                (mode, limits),
                "{label}"
            );
        });
    }
}

#[test]
fn multi_file_census_detectors_match_positive_and_close_negative_cases() {
    for &(label, id, positive, expected, negative) in MULTI_FILE_CASES {
        if negative.is_empty() {
            assert_eq!(found(positive, id), expected, "{label}");
        } else {
            finds_in(id, positive, expected, negative);
        }
    }
}

/// A private function of 20 or more canonical tokens named `name` that
/// calls `next`, or sums its input when `next` is empty.
fn step(name: &str, next: &str) -> String {
    let inner = if next.is_empty() {
        "*x".to_owned()
    } else {
        format!("{next}(&[*x])")
    };
    format!(
        "fn {name}(v: &[u8]) -> u8 {{ let mut total = 0u8; for x in v {{ total = total.wrapping_add({inner}); }} total }}\n"
    )
}

#[test]
fn a_chain_of_three_single_caller_functions_is_one_lead() {
    let chain = format!("{}{}{}", step("a", "b"), step("b", "c"), step("c", ""));
    finds(
        "one-observed-caller",
        &format!("{chain}pub fn api(v: &[u8]) -> u8 {{ a(v) }}\n"),
        &["a, b, c"],
        &format!(
            "{}{}pub fn api(v: &[u8]) -> u8 {{ a(v) }}\n",
            step("a", "b"),
            step("b", "")
        ),
    );
}

#[test]
fn visibility_slack_names_pub_super_and_unattached_impl_keeps_own_module() {
    let sibling = (
        "src/a.rs",
        "pub mod b { pub(crate) fn helper() -> u8 { 1 } }\npub mod c { pub fn run() -> u8 { super::b::helper() } }\n",
    );
    let root = ("src/lib.rs", "mod a;\npub fn api() -> u8 { a::c::run() }\n");
    with_leads(&[MANIFEST, root, sibling], |_, leads| {
        let lead = leads.iter().find(|l| l.id == "visibility-slack").unwrap();
        assert!(lead.evidence.ends_with("inside what `pub(super)` reaches"));
        assert_eq!(lead.mode, Mode::Resolved);
    });
    let source = "mod a { impl Vec<u8> { pub fn paint(&self, red: bool, green: bool, blue: bool) {} } }\npub fn run() {}\n";
    with_leads(&[MANIFEST, ("src/lib.rs", source)], |run, leads| {
        let krate = &run.krates[0];
        assert_eq!(krate.impls.len(), 1);
        assert_eq!(run.attached[0][0], None);
        let a = krate.modules.iter().position(|m| m.path == ["a"]);
        let lead = leads.iter().find(|l| l.id == "same-type-params").unwrap();
        assert_eq!(lead.home(), a.map(|a| (0, a)));
    });
}

/// Writes `files` under one directory, reads the packages in `dirs` below
/// it as one run the way a run reads them, and returns the subjects of
/// each checked lead with `id`, each after its target's stem.
fn run_leads(files: &[(&str, &str)], dirs: &[&str], id: &str) -> Vec<String> {
    let tmp = tempfile::tempdir().unwrap();
    for (rel, text) in files {
        let path = tmp.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let named = dirs.iter().map(|dir| tmp.path().join(dir)).collect();
    let chosen = choose(
        &Selection::Named(named),
        &[],
        &FolderGlobs::default(),
        crate::manifest::Manifests::default(),
    )
    .unwrap();
    let listed = pipeline::targets(&chosen).unwrap();
    let mut krates = Vec::new();
    for &(p, target) in &listed {
        let dir = &chosen.packages[p].input.dir;
        let tree = modtree::walk(dir, &target.root).unwrap();
        let mut krate = collect::collect(tree, dir, &target.crate_name, &target.title);
        test_support::mark(&mut krate);
        resolve::resolve(&mut krate);
        krates.push(krate);
    }
    let deps = pipeline::crate_map(&chosen, &listed);
    resolve::link(&mut krates, &deps);
    let (targets, packages) = inputs(&chosen, &listed, &krates, deps);
    let run = AnalysisRun::build(&krates, &targets, &packages, &[]);
    run.validate().unwrap();
    let leads = leads::find(&run, &[]).leads;
    leads::validate(&leads, &run).unwrap();
    (leads.iter())
        .filter(|lead| lead.id == id)
        .map(|lead| {
            let subjects: Vec<String> = (lead.subjects.iter())
                .map(|s| format!("{}:{}", run.targets[s.target].stem, s.path.join("::")))
                .collect();
            subjects.join(", ")
        })
        .collect()
}

#[test]
fn a_library_item_that_no_other_target_names_has_no_observed_external_use() {
    let leads_of = |publish: &str| {
        let manifest = format!("[package]\nname = \"core_lib\"\n{publish}");
        let files = [
            ("core/Cargo.toml", manifest.as_str()),
            (
                "core/src/lib.rs",
                "pub fn helper() -> u8 { 1 }\npub fn shared() -> u8 { helper() }\n",
            ),
            (
                "app/Cargo.toml",
                "[package]\nname = \"app\"\n[dependencies]\ncore_lib = { path = \"../core\" }\n",
            ),
            (
                "app/src/main.rs",
                "fn main() { let _ = core_lib::shared(); }\n",
            ),
        ];
        run_leads(&files, &["core", "app"], "no-observed-external-use")
    };
    assert_eq!(leads_of("publish = false\n"), ["core_lib:helper"]);
    assert_eq!(
        leads_of(""),
        Vec::<String>::new(),
        "a package that may be published has outside users"
    );
}
