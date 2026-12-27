//! Public signature leads, their reachability and their close counterexamples.

use super::IDS;
use crate::analysis::tests::MANIFEST;
use crate::md::leads::Mode;
use crate::md::leads::tests::{leads_in, lib, shows};
use crate::md::leads::types::tests::{Case, check_cases};

#[test]
fn public_signatures_and_close_cases() {
    check_cases(&[
        Case::new(
            "ffi-buffer",
            r#"extern "C" fn callback(s: &str) {}
               pub extern fn take(v: Vec<u8>) {}
               pub extern "C-unwind" fn make() -> String { String::new() }"#,
            &["callback", "make", "take"],
            r#"struct String;
               extern "C" fn local(s: String) {}
               extern "C" fn raw(bytes: *const u8, len: usize) {}
               extern "Rust" fn native(s: &str) {}
               #[cfg(test)] extern "C" fn test(v: Vec<u8>) {}"#,
        ),
        Case::new(
            "borrowed-container",
            "use std::path::PathBuf as FileName;\n\
             pub fn open(p: &FileName) {}\n\
             pub fn parse<'a>(text: &'a String) {}\n\
             pub fn total<T>(items: &std::vec::Vec<T>) {}",
            &["open", "parse", "total"],
            "pub fn read(p: &std::path::Path, s: &str, bytes: &[u8]) {}\n\
             pub fn grow(s: &mut String, v: &mut Vec<u8>) {}\n\
             pub fn nested(s: &&String, v: Option<&Vec<u8>>) {}",
        ),
        Case::new(
            "borrowed-option-getter",
            "pub struct A(Option<u8>);\n\
             impl A { pub fn value(&self) -> &Option<u8> { &self.0 } }",
            &["A::value"],
            "pub struct A(Option<u8>);\n\
             impl A {\n\
                 pub fn value(&self) -> Option<&u8> { self.0.as_ref() }\n\
                 pub fn slot(&mut self) -> &mut Option<u8> { &mut self.0 }\n\
                 pub fn at(&self, i: usize) -> &Option<u8> { &self.0 }\n\
             }",
        ),
        Case::new(
            "get-prefix",
            "pub struct A(u8);\n\
             impl A { pub fn get_size(&self) -> u8 { self.0 } }",
            &["A::get_size"],
            "pub struct A;\n\
             impl A {\n\
                 pub fn get(&self) -> u8 { 1 }\n\
                 pub fn get_mut(&mut self) -> &mut Self { self }\n\
                 pub fn get_at(&self, index: usize) -> u8 { 1 }\n\
                 pub fn get_ready(&self) -> () {}\n\
                 pub fn get_default() -> u8 { 0 }\n\
             }",
        ),
        Case::new(
            "bool-flags",
            "pub fn render(fancy: bool, width: usize, dark: core::primitive::bool) {}",
            &["render"],
            "pub fn toggle(enabled: bool) {}\n\
             pub fn read(ready: &bool, valid: bool, mode: Option<bool>) {}",
        ),
        Case::new(
            "opaque-iterator",
            "use core::iter::Iterator as Items;\n\
             pub fn numbers() -> impl Clone + Items<Item = u8> { 1..3 }\n\
             pub fn values() -> impl DoubleEndedIterator<Item = u8> { 1..3 }",
            &["numbers", "values"],
            "pub fn named() -> std::ops::Range<u8> { 1..3 }\n\
             pub fn input(xs: impl Iterator<Item = u8>) {}\n\
             pub fn nested() -> impl Future<Output = impl Iterator<Item = u8>> { async { 1..3 } }\n\
             pub fn boxed() -> Box<dyn Iterator<Item = u8>> { Box::new(1..3) }",
        ),
        Case::new(
            "as-owned",
            "pub struct A;\n\
             impl A {\n\
                 pub fn as_string(&self) -> String { String::new() }\n\
                 pub fn as_vec(&self) -> Vec<u8> { vec![] }\n\
             }",
            &["A::as_string", "A::as_vec"],
            "pub struct A(String);\n\
             impl A {\n\
                 pub fn as_str(&self) -> &str { &self.0 }\n\
                 pub fn as_len(&self) -> usize { self.0.len() }\n\
                 pub fn to_string(&self) -> String { self.0.clone() }\n\
             }",
        ),
        Case::new(
            "erased-error",
            "use std::error::Error as StdError;\n\
             pub fn boxed() -> Result<(), Box<dyn StdError + Send>> { Ok(()) }\n\
             pub fn parse() -> anyhow::Result<u8> { Ok(1) }\n\
             pub fn record(e: &eyre::Report) {}\n\
             pub fn run() -> Result<(), anyhow::Error> { Ok(()) }",
            &["boxed", "parse", "record", "run"],
            "pub trait Error {}\n\
             pub fn custom() -> Result<(), Box<dyn Error>> { Ok(()) }\n\
             pub fn concrete() -> anyhow::Result<(), std::io::Error> { Ok(()) }\n\
             pub fn view(e: &dyn std::error::Error) {}",
        ),
    ]);
}

#[test]
fn string_errors_require_the_standard_outer_result_and_owned_string() {
    let source = "use core::result::Result as Outcome;
                  use std::string::String as Message;
                  pub struct Parser;
                  impl Parser {
                      pub fn parse(&self) -> Outcome<(u8, u8), Message> { todo!() }
                  }";
    check_cases(&[
        Case::new(
            "string-error",
            "pub fn read<T>() -> Result<T, String> { todo!() }",
            &["read"],
            "pub fn input(r: Result<(), String>) {}
             pub fn nested() -> Option<Result<(), String>> { None }
             pub fn value() -> Result<String, ()> { Err(()) }
             pub fn borrowed() -> Result<(), &'static str> { Ok(()) }
             pub fn wrapped() -> Result<(), Box<String>> { Ok(()) }
             pub fn generic<String>() -> Result<(), String> { Ok(()) }
             #[doc(hidden)] pub fn hidden() -> Result<(), String> { Ok(()) }
             fn private() -> Result<(), String> { Ok(()) }",
        ),
        Case::labeled(
            "import aliases and local lookalikes",
            "string-error",
            source,
            &["Parser::parse"],
            "pub struct Result<T, E>(T, E);
             pub struct String;
             pub fn custom_result() -> Result<(), std::string::String> { todo!() }
             pub fn custom_error() -> std::result::Result<(), String> { Ok(()) }",
        ),
    ]);
    shows(
        source,
        "string-error",
        Mode::Resolved,
        &[],
        "returns `Result<(u8,u8),String>`",
    );
}

#[test]
fn mixed_getters_are_reported_once() {
    let source = "pub struct A { size: u8 }\n\
        impl A {\n\
            pub fn size(&self) -> u8 { self.size }\n\
            pub fn get_size(&self) -> u8 { self.size }\n\
        }";
    assert_eq!(lib(source, "getter-style-mix"), ["A::get_size"]);
    assert_eq!(lib(source, "get-prefix"), Vec::<String>::new());
}

#[test]
fn erased_aliases_and_box_bounds_inside_public_types() {
    check_cases(&[Case::new(
        "erased-error",
        "use anyhow::Result as Outcome;
         use std::error::Error as Failure;
         pub fn batch() -> Vec<Outcome<(u8, u8)>> { vec![] }
         pub fn visit(f: impl Fn(eyre::Result<u8>)) {}
         pub fn notify(e: Box<dyn Send + Sync + Failure>) {}",
        &["batch", "notify", "visit"],
        "use anyhow::Result as Outcome;
         pub fn batch() -> Vec<Outcome<(), std::io::Error>> { vec![] }
         pub fn visit(f: impl Fn(eyre::Result<(), ()>)) {}
         pub fn notify(e: Box<dyn Send>, cause: &dyn std::error::Error) {}",
    )]);
}

#[test]
fn standalone_tests_are_not_public_api() {
    let source = r"
        #[test] pub fn unit() -> anyhow::Result<()> { Ok(()) }
        #[bench] pub fn speed(b: &mut Bencher) -> anyhow::Result<()> { Ok(()) }
        #[tokio::test] pub async fn io() -> anyhow::Result<()> { Ok(()) }
        #[case] pub fn fixture() -> anyhow::Result<()> { Ok(()) }
        use rstest::rstest as case;
        #[cfg_attr(test, test)] pub fn production() -> anyhow::Result<()> { Ok(()) }
    ";
    assert_eq!(lib(source, "erased-error"), ["production"]);
}

#[test]
fn skip_support_and_hidden_signatures_even_on_production_types() {
    let source = r#"
        #[cfg(any(test, feature = "fixtures"))]
        pub fn stub(s: &String) {}
        #[doc(hidden)] pub fn internal(s: &String) {}
        #[doc(hidden)] pub struct Internal;
        impl Internal { pub fn init(s: &String) {} }
        pub struct Config;
        impl Config {
            #[cfg(any(test, feature = "fixtures"))]
            pub fn seeded(s: &String) {}
        }
        #[cfg(any(test, feature = "fixtures"))]
        pub mod fixtures {
            pub fn mock(s: &String) {}
            impl super::Config { pub fn fixture(s: &String) {} }
        }
        pub fn production(s: &'static String) {}
    "#;
    assert_eq!(lib(source, "borrowed-container"), ["production"]);
}

#[test]
fn reexports_count_and_parameters_share_one_lead() {
    let source = "mod private {\n\
        pub fn read(text: &String, items: &Vec<u8>) {}\n\
        pub fn hidden(text: &String) {}\n\
    }\npub use private::read as parse;";
    assert_eq!(lib(source, "borrowed-container"), ["private::read"]);
    shows(
        source,
        "borrowed-container",
        Mode::Resolved,
        &[],
        "`text: &String`, `items: &Vec<u8>`",
    );
}

#[test]
fn skip_lookalikes_and_fixed_signatures() {
    let source = r#"
        pub struct String;
        pub struct PathBuf;
        pub struct Vec<T>(T);
        pub struct Option<T>(T);
        pub trait Iterator {}
        pub fn read(s: &String, p: &PathBuf, v: &Vec<u8>) {}
        pub fn custom<bool>(one: bool, two: bool) {}
        pub fn values() -> impl Iterator { String }
        impl Iterator for String {}
        impl String {
            pub fn as_text(&self) -> String { String }
            pub fn item(&self) -> &Option<u8> { todo!() }
            fn get_size(&self) -> usize { 0 }
        }
        pub trait Fixed { fn get_value(&self) -> &std::option::Option<u8>; }
        impl Fixed for String { fn get_value(&self) -> &std::option::Option<u8> { &None } }
        pub extern "C" fn foreign(a: bool, b: bool) {}
        pub fn callback(a: bool, b: bool) {}
        fn register(f: fn(bool, bool)) {}
        fn setup() { register(callback); }
        pub struct Handler;
        impl Handler { pub fn handle(s: &std::string::String) {} }
        fn install(f: fn(&std::string::String)) {}
        fn init() { install(Handler::handle); }
    "#;
    for (id, subjects) in leads_in(&[MANIFEST, ("src/lib.rs", source)]) {
        assert!(!IDS.contains(&id), "{id}: {subjects}");
    }
}
