//! Check trait and type leads on resolved library interfaces and close counterexamples.

use crate::md::leads::Mode;
use crate::md::leads::tests::{finds, lib, shows};

#[test]
fn standard_conversions_include_aliases_but_not_local_traits() {
    finds(
        "explicit-into",
        "struct Counter(u32);
         impl Into<u32> for Counter { fn into(self) -> u32 { self.0 } }
         use core::convert::TryInto as Convert;
         pub struct Number;
         impl Convert<u8> for Number {
             type Error = ();
             fn try_into(self) -> Result<u8, ()> { Err(()) }
         }",
        &["Counter", "Number"],
        "trait Into<T> {} trait TryInto<T> {}
         struct Counter(u32);
         impl Into<u32> for Counter {} impl TryInto<u8> for Counter {}
         impl From<Counter> for u32 { fn from(c: Counter) -> Self { c.0 } }
         impl TryFrom<Counter> for u8 {
             type Error = ();
             fn try_from(_: Counter) -> Result<Self, ()> { Err(()) }
         }",
    );
    shows(
        "struct Code;
         impl std::convert::TryInto<u8> for Code {}",
        "explicit-into",
        Mode::DirectSyntax,
        &[],
        "`impl std::convert::TryInto<u8> for Code`; `TryFrom` supplies the conversion through a blanket impl",
    );
}

#[test]
fn a_generic_destination_may_prevent_the_reverse_impl() {
    let source = "struct Source<T>(T); impl<T> Into<T> for Source<T> {}
                  impl<T> TryInto<Box<T>> for Source<T> {}";
    assert_eq!(lib(source, "explicit-into"), Vec::<String>::new());
}

#[test]
fn parsers_can_name_the_input_lifetime_and_return_static_errors() {
    finds(
        "parse-str-without-from-str",
        "pub struct Code;
         impl Code { pub fn parse_str<'a>(s: &'a str) -> Result<Self, &'static str> { Ok(Self) } }
         pub struct Word;
         impl Word { pub fn parse_str(s: &str) -> Result<Self, &'static str> { Ok(Self) } }",
        &["Code::parse_str", "Word::parse_str"],
        "pub struct Code;
         pub struct Failure<'a>(&'a str);
         impl Code { pub fn parse_str<'a>(s: &'a str) -> Result<Self, Failure<'a>> { Err(Failure(s)) } }
         pub struct Word;
         impl Word { pub fn parse_str<T>(s: &str) -> Result<Self, T> { Ok(Self) } }",
    );
}

#[test]
fn generic_new_requires_the_same_instantiation() {
    finds(
        "new-without-default",
        "pub struct List<T>(Vec<T>);
         impl<T> List<T> { pub fn new() -> List<T> { List(vec![]) } }",
        &["List::new"],
        "pub struct List<T>(Vec<T>);
         impl<T> List<T> { pub fn new() -> List<u8> { List(vec![]) } }
         use core::default::Default as Make;
         #[derive(Make)] pub struct Queue;
         impl Queue { pub fn new() -> Self { Self } }",
    );
}

#[test]
fn test_support_impls_neither_trigger_nor_cover_production_contracts() {
    let source = r#"
        pub struct JobBuilder;
        #[cfg(any(test, feature = "fixtures"))]
        impl Into<bool> for JobBuilder { fn into(self) -> bool { true } }
        impl JobBuilder {
            pub fn new() -> Self { Self }
            pub fn size(self, n: usize) -> Self { self }
        }
        #[cfg(any(test, feature = "fixtures"))]
        pub mod fixtures {
            use super::JobBuilder;
            pub struct Mock;
            impl JobBuilder { pub fn build(self) -> u8 { 0 } }
            impl Default for JobBuilder { fn default() -> Self { Self::new() } }
            impl Into<u8> for JobBuilder { fn into(self) -> u8 { 0 } }
        }
        impl fixtures::Mock { pub fn new() -> Self { Self } }
        impl Into<bool> for fixtures::Mock { fn into(self) -> bool { true } }
    "#;
    assert_eq!(lib(source, "new-without-default"), ["JobBuilder::new"]);
    for id in ["explicit-into", "unmarked-builder-setter"] {
        assert_eq!(lib(source, id), Vec::<String>::new(), "{id}");
    }
}

#[test]
fn parser_requires_the_standard_signature_and_an_unserved_type() {
    finds(
        "parse-str-without-from-str",
        "trait FromStr {}
         pub struct Code; impl FromStr for Code {}
         impl Code { pub fn parse_str(s: &str) -> Result<Self, ()> { Err(()) } }
         mod private { pub struct Value; }
         pub use private::Value as Data;
         impl Data { pub fn parse_str(s: &str) -> core::result::Result<Data, ()> { Err(()) } }",
        &["Code::parse_str", "private::Value::parse_str"],
        "pub struct Code;
         impl Code { pub fn parse_str(s: &str) -> Result<Self, ()> { Err(()) } }
         use core::str::FromStr as Parse;
         impl Parse for Code {
             type Err = ();
             fn from_str(s: &str) -> Result<Self, ()> { Self::parse_str(s) }
         }
         #[derive(strum::EnumString)]
         pub enum Kind { One }
         impl Kind { pub fn parse_str(s: &str) -> Result<Self, ()> { Err(()) } }
         #[derive(derive_more::FromStr)]
         pub struct Word(String);
         impl Word { pub fn parse_str(s: &str) -> Result<Self, ()> { Err(()) } }",
    );
}

#[test]
fn parser_excludes_lookalikes_and_borrowed_results() {
    let cases = [
        "pub struct Result<T, E>(T, E); pub struct A;
         impl A { pub fn parse_str(s: &str) -> Result<Self, ()> { todo!() } }",
        "pub struct str; pub struct A;
         impl A { pub fn parse_str(s: &str) -> Result<Self, ()> { todo!() } }",
        "pub struct A<'s>(&'s str);
         impl<'s> A<'s> { pub fn parse_str(s: &'s str) -> Result<Self, ()> { Ok(A(s)) } }",
        "pub struct A; impl A { pub fn parse_str(s: &str) -> Result<Self, &str> { Err(s) } }",
        "pub struct A; pub struct Failure<'a>(&'a str);
         impl A { pub fn parse_str(s: &str) -> Result<Self, Failure<'_>> { Err(Failure(s)) } }",
        "pub struct A; impl A { pub fn parse_str(s: &'static str) -> Result<Self, ()> { Ok(A) } }",
        "pub struct A; impl A { pub fn parse_str(&self, s: &str) -> Result<Self, ()> { Ok(A) } }",
        "pub struct A; impl A { pub fn parse_str(s: &str) -> Result<u32, ()> { Err(()) } }",
        "pub struct A; impl A { pub fn parse_str(s: &str, mode: u8) -> Result<Self, ()> { Ok(A) } }",
    ];
    for source in cases {
        assert_eq!(
            lib(source, "parse-str-without-from-str"),
            Vec::<String>::new(),
            "{source}"
        );
    }
}

#[test]
fn only_an_observed_standard_default_or_derive_covers_new() {
    let source = "pub struct Queue;
                  trait Default {} impl Default for Queue {}
                  impl Queue { pub const fn new() -> Queue { Queue } }";
    finds(
        "new-without-default",
        source,
        &["Queue::new"],
        "#[derive(Default)] pub struct Queue;
         impl Queue { pub fn new() -> Self { Self } }
         pub struct Buffer;
         impl Buffer { pub fn new() -> Self { Self } }
         mod defaults {
             use std::default::Default as Make;
             impl Make for super::Buffer { fn default() -> Self { Self::new() } }
         }
         #[cfg_attr(feature = \"default\", derive(Default))] pub struct Optional;
         impl Optional { pub fn new() -> Self { Self } }",
    );
    shows(
        source,
        "new-without-default",
        Mode::Resolved,
        &["cfg-selection", "generated-code", "macros"],
        "`new() -> Self`; no observed `Default` derive or impl for `Queue`",
    );
}

#[test]
fn only_public_infallible_independent_constructors_qualify() {
    let source = "pub trait Factory { fn new() -> Self; }
                  pub struct A; impl Factory for A { fn new() -> Self { A } }
                  pub struct B; impl B { pub fn new(self) -> Self { self } }
                  pub struct C; impl C { pub fn new(size: u8) -> Self { C } }
                  pub struct D; impl D { pub async fn new() -> Self { D } }
                  pub struct E; impl E { pub unsafe fn new() -> Self { E } }
                  pub struct F; impl F { pub fn new() -> Result<Self, ()> { Ok(F) } }
                  pub struct G; impl G { pub fn new<T>() -> Self { G } }
                  pub struct H; impl H { pub(crate) fn new() -> Self { H } }
                  mod private { pub struct I; impl I { pub fn new() -> Self { Self } } }
                  pub struct J; impl J { #[doc(hidden)] pub fn new() -> Self { J } }";
    assert_eq!(lib(source, "new-without-default"), Vec::<String>::new());
}

#[test]
fn public_tuple_construction_can_bypass_the_same_try_from() {
    let source = "use core::convert::TryFrom as Check;
         pub struct Port(pub u16); impl Check<u16> for Port {
             type Error = ();
             fn try_from(n: u16) -> Result<Self, ()> { Err(()) }
         }";
    finds(
        "public-try-from-field",
        source,
        &["Port::0"],
        "pub struct Port(u16); impl TryFrom<u16> for Port {}
         pub struct Wide(pub u16); impl TryFrom<u32> for Wide {}
         pub struct Ref(pub u16); impl TryFrom<&u16> for Ref {}
         pub struct Range(pub u16, pub u16); impl TryFrom<u16> for Range {}
         pub struct Fake(#[cfg(any(test, unix))] pub u16); impl TryFrom<u16> for Fake {}
         mod private { pub struct Code(pub u16); impl TryFrom<u16> for Code {} }
         mod local { trait TryFrom<T> {} pub struct Id(pub u16); impl TryFrom<u16> for Id {} }
         pub use local::Id;",
    );
    shows(
        source,
        "public-try-from-field",
        Mode::Resolved,
        &[],
        "`Port(pub u16)` allows construction without calling `TryFrom<u16>`",
    );
}

#[test]
fn non_exhaustive_public_field_allows_mutation_only() {
    let source = "#[non_exhaustive] pub struct Guard(pub u16);
        impl TryFrom<u16> for Guard {
            type Error = ();
            fn try_from(n: u16) -> Result<Self, ()> {
                if n == 0 { Err(()) } else { Ok(Self(n)) }
            }
        }";
    finds(
        "public-try-from-field",
        source,
        &["Guard::0"],
        "#[non_exhaustive] pub struct Private(u16); impl TryFrom<u16> for Private {}
         #[non_exhaustive] pub struct Wide(pub u16); impl TryFrom<u32> for Wide {}
         #[non_exhaustive] pub struct Pair(pub u16, pub u16); impl TryFrom<u16> for Pair {}",
    );
    shows(
        source,
        "public-try-from-field",
        Mode::Resolved,
        &[],
        "`Guard(pub u16)` allows direct mutation of `.0` without calling `TryFrom<u16>`",
    );
}

#[test]
fn exhaustive_enums_need_evidence_that_they_are_public_errors() {
    finds(
        "exhaustive-error-enum",
        "use thiserror::Error as Fail;
         #[derive(Fail)] pub enum Invalid { Empty, Bad }
         pub enum Trouble { Io, Timeout } impl core::error::Error for Trouble {}",
        &["Invalid", "Trouble"],
        "pub enum Error { Empty, Full } pub enum Status { Up, Down }
         trait LocalError {} impl LocalError for Error {}
         #[derive(another::Error)] pub enum Other { A, B }
         #[non_exhaustive] pub enum Open { A, B } impl std::error::Error for Open {}
         #[derive(thiserror::Error)] #[non_exhaustive] pub enum Bad { A, B }
         mod local { pub trait Error {} pub enum Problem { A, B } impl Error for Problem {} }
         pub use local::Problem;
         mod private { pub enum Internal { A, B } impl std::error::Error for Internal {} }",
    );
}

#[test]
fn builder_setters_can_be_marked_on_the_type_or_method() {
    finds(
        "unmarked-builder-setter",
        "pub struct JobBuilder;
         impl JobBuilder { pub fn limit(mut self, n: usize) -> Self { self } }
         impl JobBuilder { pub fn build(self) -> u8 { 0 } }
         pub struct ListBuilder<T>(T);
         impl<T> ListBuilder<T> {
             pub fn with(self, t: T) -> ListBuilder<T> { ListBuilder(t) }
             pub fn build(self) -> T { self.0 }
         }",
        &["JobBuilder::limit", "ListBuilder::with"],
        "#[must_use] pub struct JobBuilder;
         impl JobBuilder {
             pub fn limit(self, n: usize) -> Self { self }
             pub fn build(self) -> u8 { 0 }
         }
         pub struct TaskBuilder;
         impl TaskBuilder {
             #[must_use = \"keep the new builder\"] pub fn limit(self, n: usize) -> Self { self }
             pub fn label(&mut self, s: String) -> &mut Self { self }
             pub fn copy(&self, n: usize) -> Self { Self }
             pub fn from_box(self: Box<Self>, n: usize) -> Self { *self }
             pub fn build(self) -> u8 { 0 }
         }
         pub struct TextBuilder;
         impl TextBuilder { pub fn push(self, s: String) -> Self { self } }
         pub struct Document;
         impl Document {
             pub fn limit(self, n: usize) -> Self { self }
             pub fn build(self) -> u8 { 0 }
         }",
    );
}
