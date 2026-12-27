//! Check the actual collected, resolved and settled leads for each contract.

use super::{IDS, LIMITS, Mode};
use crate::analysis::tests::MANIFEST;
use crate::md::leads::tests::{finds, found, lib, lib_with, shows, with_leads};

#[test]
fn c_callbacks_with_a_panic_need_review_even_without_public_docs() {
    finds(
        "ffi-panic",
        r#"extern "C" fn callback() { panic!() }
           pub extern fn run() { core::panic!("invalid input") }"#,
        &["callback", "run"],
        r#"extern "C-unwind" fn unwind() { panic!() }
           fn native() { panic!() }
           extern "C" fn sample() { let _ = stringify!(panic!()); }
           #[cfg(test)] extern "C" fn test() { panic!() }"#,
    );
}

#[test]
fn safety_belongs_to_the_unsafe_declaration_even_when_internal() {
    finds(
        "missing-safety-doc",
        r#"
            pub unsafe trait Borrow {
                /// See `# Safety` above.
                unsafe fn view(&self);
            }
            pub struct Slice;
            impl Slice {
                /// ```text
                /// # Safety
                /// ```
                pub const unsafe fn new() -> Self { Slice }
            }
            unsafe fn internal() {}
            /// # Safety checks
            pub unsafe extern "C" fn read() {}
        "#,
        &["Borrow", "Borrow::view", "internal", "read", "Slice::new"],
        r"
            /// # Safety
            /// Keep the data alive.
            pub unsafe trait Borrow {
                /// ## SAFETY ##
                /// Supply a valid address.
                unsafe fn view(&self);
            }
            pub struct Slice;
            unsafe impl Borrow for Slice { unsafe fn view(&self) {} }
            /// Safety
            /// ======
            /// The value must be initialized.
            unsafe fn internal() {}
            pub fn register(callback: unsafe fn()) {}
        ",
    );
}

#[test]
fn errors_follows_the_public_surface_once_per_definition() {
    finds(
        "missing-errors-doc",
        r"
            mod imp {
                /// Opens a stream.
                pub async fn open() -> std::io::Result<()> { Ok(()) }
                pub trait Read {
                    /// ```rust
                    /// # Errors
                    /// ```
                    fn read(&self) -> Result<(), ()>;
                }
                pub struct File;
                impl File {
                    /// See [errors](https://example.com/#errors).
                    pub fn next(&self) -> core::result::Result<(), ()> { Ok(()) }
                }
            }
            pub use imp::{open, open as load, File, Read};
        ",
        &["imp::File::next", "imp::open", "imp::Read::read"],
        r"
            mod imp {
                /// Private module.
                pub fn inner() -> Result<(), ()> { Ok(()) }
            }
            /// Internal.
            pub(crate) fn local() -> Result<(), ()> { Ok(()) }
            pub fn undocumented() -> Result<(), ()> { Ok(()) }
            /// A queue.
            pub fn nested() -> Vec<Result<(), ()>> { vec![] }
            pub trait Read {
                /// ## **Errors**
                /// Fails on end of file.
                fn read(&self) -> Result<(), ()>;
            }
            pub struct File;
            impl Read for File {
                /// Implementation details.
                fn read(&self) -> Result<(), ()> { Ok(()) }
            }
        ",
    );
    let binary = "/// Reads.\npub fn read() -> Result<(), ()> { Ok(()) }\nfn main() {}";
    assert_eq!(
        found(&[MANIFEST, ("src/main.rs", binary)], "missing-errors-doc"),
        Vec::<String>::new()
    );
}

#[test]
fn errors_tracks_result_aliases_but_not_unrelated_types_or_cycles() {
    finds(
        "missing-errors-doc",
        r"
            use std::io::Result as Io;
            type Answer<T> = Io<T>;
            type Done = Answer<()>;
            /// Reads.
            pub fn read() -> Io<u8> { todo!() }
            /// Writes.
            pub fn write() -> Done { todo!() }
            pub use write as save;
            /// Formats.
            pub fn format() -> std::fmt::Result { Ok(()) }
        ",
        &["format", "read", "write"],
        r"
            pub struct Result<T>(pub T);
            /// Returns a score.
            pub fn score() -> Result<u8> { Result(7) }
            type Wrapped = Option<std::io::Result<u8>>;
            /// Might hold a result.
            pub fn maybe() -> Wrapped { None }
            type A = B;
            type B = A;
            /// Incomplete.
            pub fn unfinished() -> A { todo!() }
        ",
    );
}

#[test]
fn panics_checks_documented_public_functions_once_per_definition() {
    finds(
        "missing-panics-doc",
        r"
            mod imp {
                /// See `# Panics` below.
                pub fn check(ok: bool) { if !ok { panic!() } }
                pub struct File;
                impl File {
                    /// ```text
                    /// # Panics
                    /// ```
                    pub fn read(&self) -> u8 { ::std::panic!() }
                }
                pub trait Load {
                    /// # Panics sometimes
                    fn load(&self) { core::panic!() }
                }
            }
            pub use imp::{check, check as verify, File, Load};
        ",
        &["imp::check", "imp::File::read", "imp::Load::load"],
        r"
            /// ## **PANICS**
            /// When the input is empty.
            pub fn check() { panic!() }
            pub fn undocumented() { panic!() }
            /// Internal.
            pub(crate) fn internal() { panic!() }
            /// Details.
            #[doc(hidden)]
            pub fn hidden() { panic!() }
            /// An initializer.
            pub const VALUE: u8 = if false { panic!() } else { 1 };
            pub trait Load {
                /// Loads a file.
                fn load(&self);
            }
            pub struct File;
            impl Load for File {
                /// Implementation details.
                fn load(&self) { panic!() }
            }
        ",
    );
}

#[test]
fn panics_respects_imports_and_macro_shadowing_at_the_call_site() {
    finds(
        "missing-panics-doc",
        r"
            pub struct File;
            mod imp {
                use core::panic as fail;
                impl super::File {
                    /// Reads a byte.
                    pub fn read(&self) { fail!() }
                }
            }
            macro_rules! panic { () => {} }
            /// Stops.
            pub fn stop() { panic!(); std::panic!() }
        ",
        &["File::read", "stop"],
        r"
            macro_rules! panic { () => {} }
            /// A local macro.
            pub fn local() { panic!() }
            pub mod imp {
                use custom::log as panic;
                /// A renamed macro.
                pub fn log() { panic!(); custom::panic!() }
            }
            pub mod nested {
                /// A block macro without an import.
                pub fn block() { macro_rules! panic { () => {} } panic!() }
            }
        ",
    );
}

#[test]
fn panics_requires_a_direct_call_and_leaves_reachability_open() {
    let source = r"
        /// Verifies an invariant.
        pub fn check(ok: bool) {
            if !ok { panic!() }
            if false { panic!() }
        }
    ";
    finds(
        "missing-panics-doc",
        source,
        &["check"],
        r#"
            /// Calls `panic!()` in an example.
            /// ```
            /// panic!();
            /// ```
            pub fn example() {
                // panic!();
                let _ = "panic!()";
                let _ = stringify!(panic!());
                assert!(true);
                debug_assert_eq!(1, 1);
                Some(1).unwrap();
                None::<u8>.expect("missing");
                helper();
                unreachable!();
            }
            fn helper() { panic!() }
        "#,
    );
    shows(
        source,
        "missing-panics-doc",
        Mode::Resolved,
        &["cfg-selection", "generated-code", "macros"],
        "body invokes `panic!` but collected docs lack a `# Panics` heading; verify whether callers can reach it",
    );
}

#[test]
fn contracts_skip_test_support_including_impl_and_module_docs() {
    let source = r#"
        #[cfg(any(test, feature = "fixtures"))]
        /// ```ignore
        /// read().unwrap();
        /// ```
        pub mod fixtures {
            pub unsafe trait Mock {}
            /// Test input.
            pub fn read() -> Result<(), ()> { panic!() }
        }
        pub struct Client;
        #[cfg(any(test, feature = "fixtures"))]
        impl Client {
            /// Test helper.
            pub unsafe fn init() -> Result<(), ()> { Ok(()) }
        }
        #[cfg(any(test, feature = "fixtures"))]
        pub struct Fake;
        impl Fake { pub unsafe fn init() {} }
        #[test]
        /// Reads a fixture.
        pub fn reads() -> Result<(), ()> { panic!() }
        use tokio::test as check;
        #[check]
        /// Reads asynchronously.
        pub async fn fetches() -> Result<(), ()> { Ok(()) }
        #[bench]
        /// Measures a read.
        pub fn measures(b: &mut Bencher) -> Result<(), ()> { Ok(()) }
    "#;
    with_leads(&[MANIFEST, ("src/lib.rs", source)], |_, leads| {
        assert!(!leads.iter().any(|l| IDS.contains(&l.id)), "{leads:?}");
    });
}

#[test]
fn only_unconditional_rust_ignore_counts_once_per_doc() {
    finds(
        "ignored-doctest",
        r"
            //! ```ignore
            //! demo();
            //! ```
            /// ~~~~rust,edition2024, ignore
            /// run();
            /// ~~~~
            /// ```ignore
            /// run();
            /// ```
            pub mod demo {}
        ",
        &["crate", "demo"],
        r"
            /// `ignore` is a directive.
            /// ````markdown
            /// ```ignore
            /// ```
            /// ````
            /// ```text,ignore
            /// skip
            /// ```
            /// ```ignore-x86_64
            /// run();
            /// ```
            /// ```no_run
            /// ignore();
            /// ```
            /// ```compile_fail
            /// unknown();
            /// ```
            pub struct Demo;
        ",
    );
}

#[test]
fn unwrap_is_a_visible_method_call_not_prose_literals_or_setup() {
    finds(
        "doc-example-unwrap",
        r"
            /// ```
            /// # let first = read().unwrap();
            /// read()
            ///    .unwrap ();
            /// ```
            pub struct Demo;
            /// ~~~rust,no_run
            /// read().unwrap().next().unwrap();
            /// ~~~
            pub fn load() {}
        ",
        &["Demo", "load"],
        r##"
            /// Use `read().unwrap()`.
            /// ```python
            /// read().unwrap()
            /// ```
            /// ```compile_fail
            /// read().unwrap();
            /// ```
            /// ```should_panic
            /// None::<u8>.unwrap();
            /// ```
            /// ```rust,compile_fail,E0308
            /// let x: String = Some(1).unwrap();
            /// ```
            /// ```rust,allow_fail
            /// read().unwrap();
            /// ```
            /// ```rust
            /// let example = stringify!(read().unwrap());
            /// let range = 0..unwrap();
            /// # let s = r"
            /// read().unwrap()
            /// # ";
            /// ```
            /// ```
            /// # let y = read().unwrap();
            /// let a = "x.unwrap()";
            /// let b = r#"read().unwrap()"#;
            /// // .unwrap()
            /// /* example
            ///    read().unwrap(); */
            /// read().unwrap_or_default();
            /// read().unwrap_err();
            /// read()?;
            /// ```
            pub struct Demo;
        "##,
    );
}

#[test]
fn malformed_examples_do_not_panic_or_hide_the_next_example() {
    for malformed in [
        "/* λ .unwrap()",
        "r###\"é.unwrap()",
        "'\\🦀",
        "\".unwrap()\\",
    ] {
        let doc = format!("```rust\n{malformed}\n```");
        assert!(!super::Cues::read(&doc, &[]).unwrap, "{doc}");
        let doc = format!("{doc}\n\n```\nδ().unwrap(/* checked */);\n```");
        assert!(super::Cues::read(&doc, &[]).unwrap, "{doc}");
    }
}

#[test]
fn handwritten_links_only_target_standard_item_pages() {
    finds(
        "doc-html-link",
        r"
            /// See [`Vec`](https://doc.rust-lang.org/std/vec/struct.Vec.html).
            pub struct List;
            /// See [copy][copy].
            ///
            /// [copy]: https://doc.rust-lang.org/stable/core/ptr/fn.copy.html
            pub fn copy() {}
        ",
        &["copy", "List"],
        r"
            /// See [`Vec`], [a guide](https://doc.rust-lang.org/book/ch01.html),
            /// [other](https://example.com/std/vec/struct.Vec.html),
            /// [old](https://doc.rust-lang.org/1.80.0/std/vec/struct.Vec.html),
            /// [section](https://doc.rust-lang.org/std/vec/struct.Vec.html#examples),
            /// [crate](https://docs.rs/pkg/latest/pkg/struct.File.html).
            /// ```text
            /// [Vec](https://doc.rust-lang.org/std/vec/struct.Vec.html)
            /// ```
            pub struct List;
        ",
    );
}

#[test]
fn hidden_owners_generated_definitions_and_boilerplate_stay_quiet() {
    let source = r"
        #[doc(hidden)]
        pub unsafe trait Hidden {
            /// ```ignore
            /// read().unwrap();
            /// ```
            unsafe fn load() -> Result<(), ()>;
        }
        #[doc(hidden)]
        pub struct Internal;
        impl Internal { pub unsafe fn init() {} }
        #[doc(hidden)]
        /// See [Vec](https://doc.rust-lang.org/std/vec/struct.Vec.html).
        pub unsafe fn raw() -> Result<(), ()> { Ok(()) }
        macro_rules! make {
            ($name:ident) => {
                /// ```ignore
                /// load().unwrap();
                /// ```
                pub unsafe fn $name() -> Result<(), ()> { panic!() }
            }
        }
        make!(generated);
    ";
    with_leads(&[MANIFEST, ("src/lib.rs", source)], |run, leads| {
        assert!(run.krates[0].files.iter().any(|file| file.origin.is_some()));
        assert!(
            !leads.iter().any(|lead| IDS.contains(&lead.id)),
            "{leads:?}"
        );
    });
    let doc = "/// ```ignore\n/// read().unwrap();\n/// ```\npub fn read() -> Result<(), ()> { panic!() }";
    assert_eq!(lib(doc, "ignored-doctest"), ["read"]);
    assert!(
        !lib_with(doc, &["read().unwrap();"])
            .iter()
            .any(|(id, _)| IDS.contains(id))
    );
}

#[test]
fn included_and_suppressed_headings_still_satisfy_the_contract() {
    let source =
        "#[doc = include_str!(\"read.md\")]\npub unsafe fn read() -> Result<(), ()> { panic!() }";
    let doc = "Reads the stream.\n\n# Safety\nKeep it live.\n\n# Errors\nFails on EOF.\n\n# Panics\nOn overflow.";
    with_leads(
        &[MANIFEST, ("src/lib.rs", source), ("src/read.md", doc)],
        |_, leads| {
            assert!(
                !leads.iter().any(|lead| IDS.contains(&lead.id)),
                "{leads:?}"
            );
        },
    );
    let written = source.replace("include_str!(\"read.md\")", &format!("{doc:?}"));
    assert!(
        !lib_with(&written, &["Keep it live.", "Fails on EOF."])
            .iter()
            .any(|(id, _)| IDS.contains(id))
    );
}

#[test]
fn evidence_distinguishes_missing_headings_from_direct_cues() {
    let source = r"
        /// See [Vec](https://doc.rust-lang.org/std/vec/struct.Vec.html).
        /// ```ignore
        /// load().unwrap();
        /// ```
        pub unsafe fn load() -> Result<(), ()> { Ok(()) }
    ";
    shows(
        source,
        "missing-safety-doc",
        Mode::Resolved,
        LIMITS,
        "`unsafe fn` lacks a `# Safety` heading in the collected docs",
    );
    shows(
        source,
        "missing-errors-doc",
        Mode::Resolved,
        LIMITS,
        "public `Result` return lacks a `# Errors` heading in the collected docs",
    );
    shows(
        source,
        "ignored-doctest",
        Mode::DirectSyntax,
        &[],
        "Rust example marked `ignore`",
    );
    shows(
        source,
        "doc-example-unwrap",
        Mode::DirectSyntax,
        &[],
        "visible Rust example calls `.unwrap()`",
    );
    shows(
        source,
        "doc-html-link",
        Mode::DirectSyntax,
        &[],
        "links to the HTML page for `std::vec::Vec` on doc.rust-lang.org",
    );
}
