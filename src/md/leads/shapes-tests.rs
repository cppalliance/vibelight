//! Tests each detector of fields, variants, twins, impls, conversions,
//! parameters, traits, and enum payloads on a small library where it finds
//! its lead, and on a close one where it finds none.

use crate::analysis::tests::MANIFEST;
use crate::md::leads::Mode;
use crate::md::leads::tests::{finds_in, found, lib, with_leads};
use crate::md::leads::types::tests::{Case, check_cases};

const EQUAL_ENUMS: &str = "pub enum Phase { Queued, Running, Done }\n\
    pub enum State { Done, Queued, Running }\npub enum Step { Queued, Running }\n";

const NEAR_PAIR: &str = "pub enum Probe { Dial, Handshake, Ready, Timeout }\n\
    pub enum Attempt { Dial, Handshake, Ready, Refused }\n";

const NEAR_HELD: &str = "pub enum Probe { Dial, Handshake, Ready, Timeout }\n\
    pub enum Attempt { Dial, Handshake, Ready, Refused }\n\
    pub enum Stage { Dial, Handshake, Ready }\n";

const CASES: &[Case] = &[
    Case::new(
        "option-as-flag",
        "pub struct Config { pub verbose: Option<bool> }\npub fn run(dry: Option<()>) {}\n",
        &["Config::verbose", "run"],
        "pub struct Config { pub verbose: bool, pub level: Option<u8> }\n\
         pub fn run(dry: bool) -> Option<u8> { None }\n\
         #[derive(serde::Deserialize)]\npub struct Wire { pub verbose: Option<bool> }\n",
    ),
    Case::new(
        "contained-shape",
        "pub struct Point { pub x: u32, pub y: u32, pub z: u32 }\n\
         pub enum Shape { Dot { x: u32, y: u32, z: u32, size: u8 } }\n",
        &["Point, Shape::Dot"],
        "pub struct Point { pub x: u32, pub y: u32, pub z: u64 }\n\
         pub enum Shape { Dot { x: u32, y: u32, z: u32, size: u8 } }\n",
    ),
    Case::positive(
        "contained-shape-multiple-holders",
        "contained-shape",
        "pub struct Classification { kind: u8, span: u32, name: String }\n\
         pub enum Error { ParseStructured { kind: u8, span: u32, message: String, name: String } }\n\
         pub struct ParseError { kind: u8, span: u32, name: String, inner: Box<Error> }\n",
        &["Classification, Error::ParseStructured, ParseError"],
    ),
    Case::new(
        "derived-field",
        "pub struct Token { pub span: std::ops::Range<usize>, pub line: u32, src: std::sync::Arc<str> }\n\
         pub struct Mark<'a> { pub range: std::ops::Range<usize>, pub column: u32, pub content: &'a str }\n\
         pub struct List { pub items: Vec<u8>, pub items_len: usize }\n",
        &[
            "List::items, List::items_len",
            "Mark::column, Mark::range",
            "Token::line, Token::span",
        ],
        "pub struct Token { pub span: std::ops::Range<usize>, pub text: String }\n\
         pub struct List { pub items: Vec<u8>, pub total: usize }\n",
    ),
    Case::negative(
        "derived-field-without-text",
        "derived-field",
        "use std::num::NonZeroU32;\nuse std::ops::Range;\n\
         pub enum Error {\n\
         ParseStructured { kind: u8, span: Option<Range<usize>>, message: String, name: Option<String>, \
         line: Option<NonZeroU32>, column: Option<NonZeroU32> },\n}\n\
         pub struct ParseError { kind: u8, span: Option<Range<usize>>, name: Option<String>, \
         line: Option<NonZeroU32>, column: Option<NonZeroU32>, inner: Box<Error> }\n\
         struct Classification { kind: u8, span: Option<Range<usize>>, name: Option<String>, \
         line: Option<NonZeroU32>, column: Option<NonZeroU32> }\n",
    ),
    Case::new(
        "drop-option",
        "pub struct Guard { pub handle: Option<u32>, pub name: String }\n\
         impl Drop for Guard { fn drop(&mut self) { self.handle.take(); } }\n",
        &["Guard::handle"],
        "pub struct Guard { pub handle: Option<u32>, pub name: String }\n",
    ),
    Case::new(
        "fallible-accessor",
        "pub struct Conn { socket: Option<u32> }\n\
         impl Conn { pub fn open_socket(&self) -> Result<u32, String> { self.socket.ok_or(String::new()) } }\n",
        &["Conn::open_socket, Conn::socket"],
        "pub struct Conn { socket: Option<u32> }\n\
         impl Conn { pub fn socket(&self) -> Option<u32> { self.socket } }\n",
    ),
    Case::new(
        "direct-field-clusters",
        "pub struct Engine { a: u8, b: u8, c: u8, d: u8 }\nimpl Engine {\n\
         pub fn one(&self) -> u8 { self.a }\npub fn two(&self) -> u8 { self.a + self.b }\n\
         pub fn three(&self) -> u8 { self.c }\npub fn four(&self) -> u8 { self.c + self.d }\n}\n",
        &["Engine"],
        "pub struct Engine { a: u8, b: u8, c: u8, d: u8 }\nimpl Engine {\n\
         pub fn one(&self) -> u8 { self.a }\npub fn two(&self) -> u8 { self.a + self.b }\n\
         pub fn three(&self) -> u8 { self.c }\npub fn four(&self) -> u8 { self.c + self.d }\n\
         pub fn five(&self) -> u8 { self.b + self.c }\n}\n",
    ),
    Case::new(
        "option-shaped-enum",
        "pub enum Limit { Unlimited, Count(u32) }\n",
        &["Limit"],
        "pub enum Limit { Unlimited, Range(u32, u32) }\n",
    ),
    Case::labeled(
        "same-shape-structs",
        "same-shape",
        "pub struct A { pub x: u8, pub y: String }\npub struct B { pub y: String, pub x: u8 }\n",
        &["A, B"],
        "pub struct A { pub x: u8, pub y: String }\npub struct B { pub x: u8, pub z: String }\n",
    ),
    Case::labeled(
        "same-shape-unions-and-tuples",
        "same-shape",
        "pub union U1 { pub a: u8, pub b: u16 }\npub union U2 { pub b: u16, pub a: u8 }\n\
         pub struct T1(pub u8, pub String);\npub struct T2(pub u8, pub String);\n",
        &["T1, T2", "U1, U2"],
        "pub struct S1 { pub a: u8, pub b: u16 }\npub union U1 { pub a: u8, pub b: u16 }\n\
         pub struct T1(pub u8, pub String);\npub struct T2(pub String, pub u8);\n",
    ),
    Case::new(
        "generic-twin",
        "use std::collections::BTreeMap;\npub struct Arg;\npub struct Role;\n\
         pub struct Args { fields: BTreeMap<String, Arg>, implicit: bool }\n\
         impl Args {\n\
         pub fn get(&self, name: &str) -> Option<&Arg> { self.fields.get(name) }\n\
         pub fn len(&self) -> usize { self.fields.len() }\n\
         pub fn is_empty(&self) -> bool { self.fields.is_empty() }\n}\n\
         pub struct Roles { roles: BTreeMap<String, Role> }\n\
         impl Roles {\n\
         pub fn get(&self, label: &str) -> Option<&Role> { None }\n\
         pub fn len(&self) -> usize { self.roles.len() }\n\
         pub fn is_empty(&self) -> bool { self.roles.is_empty() }\n}\n",
        &["Args, Roles"],
        "use std::collections::BTreeMap;\npub struct Arg;\npub struct Role;\n\
         pub struct Args { fields: BTreeMap<String, Arg>, implicit: bool }\n\
         impl Args {\n\
         pub fn get(&self, name: &str) -> Option<&Arg> { self.fields.get(name) }\n\
         pub fn len(&self) -> usize { self.fields.len() }\n\
         pub fn is_empty(&self) -> bool { self.fields.is_empty() }\n}\n\
         pub struct Roles { roles: BTreeMap<String, Role> }\n\
         impl Roles {\n\
         pub fn get(&self, index: usize) -> Option<&Role> { None }\n\
         pub fn len(&self) -> usize { self.roles.len() }\n\
         pub fn is_empty(&self) -> bool { self.roles.is_empty() }\n}\n",
    ),
    Case::new(
        "mirror-enum",
        "pub enum Mode { Fast, Slow(u8) }\npub enum Speed { Slow, Fast }\n",
        &["Mode, Speed"],
        "pub enum Mode { Fast, Slow }\npub enum Speed { Fast, Slow }\npub enum Gear { Fast, Slower }\n",
    ),
    Case::positive(
        "mirror-enum-equal-reordered",
        "mirror-enum",
        EQUAL_ENUMS,
        &["Phase, State"],
    ),
    Case::new(
        "contained-enum",
        "pub enum Phase { Queued, Running, Done }\n\
         pub enum State { Queued, Running, Done, Failed }\n",
        &["Phase, State"],
        EQUAL_ENUMS,
    ),
    Case::positive(
        "contained-enum-absorbs-near-pair",
        "contained-enum",
        NEAR_HELD,
        &["Attempt, Probe, Stage"],
    ),
    Case::new(
        "near-mirror-enum",
        NEAR_PAIR,
        &["Attempt, Probe"],
        NEAR_HELD,
    ),
    Case::negative(
        "near-mirror-enum-equal-excluded",
        "near-mirror-enum",
        EQUAL_ENUMS,
    ),
    Case::labeled(
        "near-mirror-enum-one-in-five",
        "near-mirror-enum",
        "pub enum Call { Open, Read, Write, Seek, Stat, List, Make, Move, Copy, Link, Lock, Sync, Close }\n\
         pub enum Reply { Open, Read, Write, Seek, Stat, List, Make, Move, Copy, Link, Lock, Sync, Data, Done }\n",
        &["Call, Reply"],
        "pub enum Request { Open, Read, Write, Seek, Stat, List, Make, Move, Copy, Link, Lock, Sync, Close, Flush, Watch, Mount }\n\
         pub enum Answer { Open, Read, Write, Seek, Stat, List, Make, Move, Copy, Link, Lock, Sync, Close, Data, Done }\n",
    ),
    Case::new(
        "field-and-accessor",
        "pub struct Item { pub name: String }\nimpl Item { pub fn name(&self) -> &str { &self.name } }\n",
        &["Item::name"],
        "pub struct Item { pub(crate) name: String }\nimpl Item { pub fn name(&self) -> &str { &self.name } }\n",
    ),
    Case::new(
        "same-signature",
        "pub struct Doc;\n\
         pub mod html { pub fn render(doc: &crate::Doc, width: usize) -> String { String::new() } }\n\
         pub mod text { pub fn print(doc: &crate::Doc, width: usize) -> String { String::new() } }\n",
        &["html::render, text::print"],
        "pub struct Doc;\n\
         pub mod html { pub fn render(doc: &crate::Doc, width: usize) -> String { String::new() } }\n\
         pub mod text { pub fn render(doc: &crate::Doc, width: usize) -> String { String::new() } }\n",
    ),
    Case::new(
        "redundant-constructor",
        "pub struct Port(u16);\n\
         impl Port { pub fn new(n: u16) -> Self { Port(n) } pub fn from_number(n: u16) -> Self { Port(n) } }\n\
         #[derive(Default)]\npub struct Pool { size: u8 }\n\
         impl Pool { pub fn new() -> Self { Pool { size: 1 } } }\n",
        &["Pool, Pool::new", "Port::from_number, Port::new"],
        "pub struct Port(u16);\n\
         impl Port { pub fn new(n: u16) -> Self { Port(n) } pub fn pair(a: u16, b: u16) -> Self { Port(a) } }\n\
         #[derive(Default)]\npub struct Pool { size: u8 }\n\
         impl Pool { pub fn new() -> Self { Self::default() } }\n\
         pub enum Failure { Read(String), Write(String) }\n\
         impl Failure { pub fn read(m: String) -> Self { Failure::Read(m) } pub fn write(m: String) -> Self { Failure::Write(m) } }\n",
    ),
    Case::new(
        "inverse-pair",
        "pub struct Celsius(f64);\npub struct Fahrenheit(f64);\n\
         impl From<Celsius> for Fahrenheit { fn from(c: Celsius) -> Self { Fahrenheit(c.0) } }\n\
         impl From<Fahrenheit> for Celsius { fn from(f: Fahrenheit) -> Self { Celsius(f.0) } }\n\
         pub struct Code(u8);\npub enum Kind { A }\n\
         pub fn to_code(kind: Kind) -> Code { Code(0) }\n\
         pub fn from_code(code: Code) -> Kind { Kind::A }\n",
        &["Celsius, Fahrenheit", "from_code, to_code"],
        "pub struct Celsius(f64);\npub struct Fahrenheit(f64);\n\
         impl From<Celsius> for Fahrenheit { fn from(c: Celsius) -> Self { Fahrenheit(c.0) } }\n\
         pub struct Code(u8);\n\
         impl Code { pub fn new(n: u8) -> Self { Code(n) } pub fn get(&self) -> u8 { self.0 } }\n",
    ),
    Case::new(
        "spelling-table",
        "pub enum Color { Red, Green }\n\
         impl Color { pub fn as_str(self) -> &'static str { \"red\" } }\n\
         pub fn color_name(color: Color) -> &'static str { \"red\" }\n\
         #[derive(serde::Deserialize)]\n#[serde(rename_all = \"lowercase\")]\n\
         pub enum Shade { Light, Dark }\n\
         impl std::fmt::Display for Shade { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Ok(()) } }\n",
        &["Color, Color::as_str, color_name", "Shade"],
        "pub enum Color { Red, Green }\n\
         impl Color { pub fn as_str(self) -> &'static str { \"red\" } }\n",
    ),
    Case::new(
        "param-clump",
        "pub struct Ctx;\npub fn a(cx: &Ctx, depth: usize) {}\n\
         pub fn b(cx: &Ctx, depth: usize, x: u8) {}\npub fn c(cx: &Ctx, depth: usize) {}\n",
        &["a, b, c"],
        "pub struct Ctx;\npub fn a(cx: &Ctx, depth: usize) {}\n\
         pub fn b(cx: &Ctx, level: usize) {}\npub fn c(cx: &Ctx, depth: usize) {}\n",
    ),
    Case::new(
        "tuple-return",
        "pub fn bounds() -> (u32, u32) { (0, 0) }\n\
         pub fn parts() -> Result<(String, u8, bool), ()> { Err(()) }\n\
         pub fn opt_pair() -> Option<(u8, u8)> { None }\n",
        &["bounds", "opt_pair", "parts"],
        "pub fn pair() -> (u32, String) { (0, String::new()) }\n\
         pub fn opt_mixed() -> Option<(u8, bool)> { None }\n",
    ),
    Case::new(
        "out-param-cursor",
        "pub fn count(total: &mut usize) {}\npub fn mark(done: &mut bool) {}\n",
        &["count", "mark"],
        "pub fn advance(pos: usize) -> usize { pos }\npub fn fill(out: &mut String) {}\n\
         pub fn step(idx: &mut usize) {}\n",
    ),
    Case::negative(
        "out-param-cursor-named-and-recursive",
        "out-param-cursor",
        "pub struct Heading { pub level: u8 }\n\
         pub fn build_sections(headings: &[Heading], pos: &mut usize, parent: u8) -> Vec<u8> {\n\
         let mut out = Vec::new();\n\
         while *pos < headings.len() { *pos += 1; out.extend(build_sections(headings, pos, parent + 1)); }\n\
         out\n}\n\
         pub fn skip(byte_offset: &mut u32) {}\n\
         pub fn depth(level: &mut u8, n: u8) { if n > 0 { depth(level, n - 1) } }\n\
         pub fn even(seen: &mut u8, n: u8) -> bool { n == 0 || odd(seen, n - 1) }\n\
         pub fn odd(seen: &mut u8, n: u8) -> bool { n != 0 && even(seen, n - 1) }\n",
    ),
    Case::new(
        "same-type-params",
        "pub fn paint(red: bool, green: bool, blue: bool) {}\n",
        &["paint"],
        "pub fn paint(red: bool, green: bool, blue: u8) {}\n",
    ),
    Case::new(
        "underscore-param",
        "pub fn handle(_request: u8) {}\n",
        &["handle"],
        "pub trait Hook { fn on(&self, value: u8); }\npub struct Quiet;\n\
         impl Hook for Quiet { fn on(&self, _value: u8) {} }\n\
         pub fn callback(_event: u8) {}\n\
         pub fn register() { let _f: fn(u8) = callback; }\n",
    ),
    Case::new(
        "error-family",
        "pub enum ReadError { Io(String), Missing }\npub enum WriteError { Io(String), Full }\n",
        &["ReadError, WriteError"],
        "pub enum ReadError { Io(String), Missing }\npub enum WriteError { Disk(String), Full }\n",
    ),
    Case::new(
        "uniform-payload",
        "pub enum Event { Start(u64), Stop(u64), Pause(u64) }\n",
        &["Event"],
        "pub enum Event { Start(u64), Stop(u32), Pause(u64) }\npub enum Pair { Start(u64), Stop(u64) }\n",
    ),
    Case::negative(
        "uniform-payload-error-enum-excluded",
        "uniform-payload",
        "pub struct PackId(u32);\n#[derive(Debug, thiserror::Error)]\n\
         pub(crate) enum PackListError {\n\
         #[error(\"declared twice\")]\nDuplicate(PackId),\n\
         #[error(\"reserved\")]\nReserved(PackId),\n\
         #[error(\"unknown\")]\nUnknown(PackId),\n}\n\
         #[derive(Debug)]\npub enum LoadError { Missing(String), Locked(String), Broken(String) }\n\
         impl std::fmt::Display for LoadError { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Ok(()) } }\n\
         impl std::error::Error for LoadError {}\n",
    ),
    Case::new(
        "single-variant-enum",
        "pub enum Only { One }\n",
        &["Only"],
        "pub enum Two { One, Other }\n",
    ),
    Case::new(
        "thin-wrapper-one-observed-user",
        "struct Meters(u32);\npub fn total() -> u32 { let m = Meters(3); m.0 }\n",
        &["Meters"],
        "struct Meters(u32);\nimpl Meters { fn get(&self) -> u32 { self.0 } }\n\
         pub fn total() -> u32 { Meters(3).get() }\n",
    ),
    Case::negative(
        "thin-wrapper-serde-excluded",
        "thin-wrapper-one-observed-user",
        "#[derive(serde::Deserialize)]\nstruct Derived(u32);\n\
         #[serde(transparent)]\nstruct Transparent(u32);\n\
         pub fn total() -> u32 { let a = Derived(1); let b = Transparent(2); a.0 + b.0 }\n",
    ),
    Case::new(
        "manual-serde",
        "use serde::Deserialize;\npub struct Decl { kind: u8 }\n\
         #[derive(Deserialize)]\nstruct DeclWire { kind: u8 }\n\
         impl<'de> Deserialize<'de> for Decl {\n\
         fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {\n\
         let wire = DeclWire::deserialize(deserializer)?;\nOk(Decl { kind: wire.kind })\n}\n}\n\
         pub enum Mode { On, Off }\n\
         impl<'de> serde::Deserialize<'de> for Mode {\n\
         fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> { todo!() }\n}\n",
        &["Decl, DeclWire", "Mode"],
        "#[derive(serde::Deserialize)]\npub enum Mode { On, Off }\n\
         pub enum Five { A, B, C, D, E }\n\
         impl<'de> serde::Deserialize<'de> for Five {\n\
         fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> { todo!() }\n}\n",
    ),
];

#[test]
fn shape_detectors_find_leads_and_skip_close_cases() {
    check_cases(CASES);
}

#[test]
fn multi_file_and_multi_target_shape_leads() {
    let mirror = [
        MANIFEST,
        ("src/lib.rs", "pub enum Mode { Fast, Slow }\n"),
        ("src/main.rs", "enum Speed { Fast, Slow }\nfn main() {}\n"),
    ];
    assert_eq!(found(&mirror, "mirror-enum"), ["0:Mode, 1:Speed"]);

    let contained = [
        MANIFEST,
        ("src/lib.rs", "pub enum Phase { Queued, Running, Done }\n"),
        (
            "src/main.rs",
            "enum State { Queued, Running, Done, Failed }\nfn main() {}\n",
        ),
    ];
    assert_eq!(found(&contained, "contained-enum"), ["0:Phase, 1:State"]);

    let dup_lib = (
        "src/lib.rs",
        "pub fn checksum_bytes(data: &[u8], seed: u32) -> u32 { seed }\n",
    );
    finds_in(
        "cross-crate-duplicate",
        &[
            MANIFEST,
            dup_lib,
            (
                "src/main.rs",
                "fn checksum_bytes(data: &[u8], seed: u32) -> u32 { 0 }\nfn main() {}\n",
            ),
        ],
        &["0:checksum_bytes, 1:checksum_bytes"],
        &[
            MANIFEST,
            dup_lib,
            (
                "src/main.rs",
                "fn checksum_bytes(data: &[u8]) -> u32 { 0 }\nfn main() {}\n",
            ),
        ],
    );

    let extra = (
        "src/extra.rs",
        "impl crate::Store { pub fn second(&self) -> u8 { self.b } }\n",
    );
    finds_in(
        "direct-impl-field-split",
        &[
            MANIFEST,
            (
                "src/lib.rs",
                "pub struct Store { a: u8, b: u8, c: u8 }\n\
                 impl Store { pub fn all(&self) -> u8 { self.a + self.b + self.c } pub fn first(&self) -> u8 { self.a } }\nmod extra;\n",
            ),
            extra,
        ],
        &["Store, Store::second"],
        &[
            MANIFEST,
            (
                "src/lib.rs",
                "pub struct Store { a: u8, b: u8, c: u8 }\n\
                 impl Store { pub fn first(&self) -> u8 { self.a } }\nmod extra;\n",
            ),
            extra,
        ],
    );
}

#[test]
fn public_seams_over_crate_visible_items_are_excluded() {
    let detail = |seam: &str| {
        format!(
            "pub enum Error {{ Internal }}\npub struct ParseError {{ inner: Box<Error> }}\n\
             impl ParseError {{\n\
             pub(crate) fn into_inner(self) -> Error {{ *self.inner }}\n\
             pub(crate) fn from_inner(inner: Error) -> ParseError {{ ParseError {{ inner: Box::new(inner) }} }}\n\
             }}\n\
             pub mod detail {{\n\
             use super::{{Error, ParseError}};\n\
             {seam} fn parse_error_into_inner(error: ParseError) -> Error {{ error.into_inner() }}\n\
             {seam} fn parse_error_from_inner(inner: Error) -> ParseError {{ ParseError::from_inner(inner) }}\n\
             }}\n"
        )
    };
    assert_eq!(lib(&detail("pub"), "inverse-pair"), Vec::<String>::new());
    assert_eq!(
        lib(&detail("pub(crate)"), "inverse-pair"),
        ["detail::parse_error_from_inner, detail::parse_error_into_inner"],
        "conversions as visible as what they call"
    );
    assert_eq!(lib(&detail("pub"), "forwarder"), Vec::<String>::new());
    assert_eq!(
        lib(&detail("pub(crate)"), "forwarder"),
        ["detail::parse_error_from_inner"]
    );
}

#[test]
fn a_trait_with_one_observed_impl_names_its_blind_spots() {
    let store = "pub trait Store { fn get(&self) -> u8; }\npub struct Disk;\n\
         impl Store for Disk { fn get(&self) -> u8 { 1 } }\n";
    with_leads(&[MANIFEST, ("src/lib.rs", store)], |_, leads| {
        let lead = leads
            .iter()
            .find(|l| l.id == "one-observed-trait-impl")
            .unwrap();
        assert_eq!(
            (lead.mode, lead.limits.as_slice()),
            (Mode::Resolved, &["external-impls", "macros"][..])
        );
    });
    assert_eq!(lib(store, "one-observed-trait-impl"), ["Disk, Store"]);
    let two = format!(
        "{store}pub struct Memory;\nimpl Store for Memory {{ fn get(&self) -> u8 {{ 2 }} }}\n"
    );
    assert_eq!(lib(&two, "one-observed-trait-impl"), Vec::<String>::new());
    let tested = format!(
        "{store}#[cfg(test)]\nmod tests {{ struct Fake; impl super::Store for Fake {{ fn get(&self) -> u8 {{ 0 }} }} }}\n"
    );
    assert_eq!(
        lib(&tested, "one-observed-trait-impl"),
        Vec::<String>::new()
    );
}
