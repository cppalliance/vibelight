//! Tests the macro look-through: which definition an invocation names,
//! which invocations stay marks and why, and where the items an expansion
//! writes land.

use crate::analysis::tests::{MANIFEST, fixture, run};
use crate::collect::tests::collected;
use crate::md::leads;

type DeclRow = (&'static str, u32);
type DiagCase = (
    &'static str,
    &'static str,
    &'static [DeclRow],
    &'static [&'static str],
    usize,
);

const EXPAND_DIAG_CASES: &[DiagCase] = &[
    (
        "nearest definition",
        "macro_rules! make { () => { pub struct Outer; }; }\n\
         mod inner {\n    macro_rules! make { () => { pub struct Inner; }; }\n    \
         make!();\n}\nmake!();\n",
        &[("Outer", 6), ("inner::Inner", 4)],
        &[],
        2,
    ),
    (
        "sibling module ambiguity",
        "mod a {\n    macro_rules! make { () => { pub struct A; }; }\n}\n\
         mod b {\n    macro_rules! make { () => { pub struct B; }; }\n}\nmake!();\n",
        &[],
        &[
            "src/lib.rs:7: macro `make!` not expanded: the crate defines it 2 times, and no module around the invocation does",
        ],
        0,
    ),
    (
        "same module duplicate",
        "macro_rules! dup { () => { pub struct A; }; }\n\
         macro_rules! dup { () => { pub struct B; }; }\ndup!();\n",
        &[],
        &["src/lib.rs:3: macro `dup!` not expanded: one module defines it 2 times"],
        0,
    ),
    (
        "mod item and bad def",
        "macro_rules! hide { () => { mod hidden {} }; }\nhide!();\n\
         macro_rules! odd { ($x:ident) => {}; junk }\nodd!(a);\n",
        &[],
        &[
            "src/lib.rs:2: macro `hide!` not expanded: the expansion writes a `mod` item",
            "src/lib.rs:4: macro `odd!` not expanded: unsupported: a rule that is not `(matcher) => {transcriber}`",
        ],
        0,
    ),
    (
        "test-only foreign cfg",
        "macro_rules! make { ($name:ident) => { pub struct $name; }; }\n\
         #[cfg(test)]\nmake!(Tested);\nother::make!(Foreign);\n\
         #[cfg(feature = \"x\")]\nmake!(Gated);\n",
        &[("Gated", 6)],
        &[],
        1,
    ),
    (
        "crate-qualified path",
        "macro_rules! make { ($name:ident) => { pub struct $name; }; }\ncrate::make!(Qualified);\n",
        &[("Qualified", 2)],
        &[],
        1,
    ),
    (
        "empty expansion",
        "macro_rules! empty { () => {}; }\nempty!();\n",
        &[],
        &[],
        0,
    ),
];

#[test]
fn macro_expansions_resolve_warn_and_record_origins() {
    for &(label, lib, expected_decls, expected_warnings, virtual_files) in EXPAND_DIAG_CASES {
        let krate = collected(lib);
        let mut found: Vec<(String, u32)> = (0..krate.decls.len())
            .map(|d| {
                (
                    krate.decl_path(d).join("::"),
                    krate.real_loc(krate.decls[d].loc).line,
                )
            })
            .collect();
        found.sort();
        let got: Vec<(&str, u32)> = found.iter().map(|(p, l)| (p.as_str(), *l)).collect();
        let warns: Vec<String> = krate
            .warnings
            .iter()
            .map(|w| format!("{}:{}: {}", w.file, w.line, w.message))
            .collect();
        assert_eq!(got, expected_decls, "{label}");
        assert_eq!(warns, expected_warnings, "{label}");
        let vfiles = krate.files.iter().filter(|f| f.origin.is_some()).count();
        assert_eq!(vfiles, virtual_files, "{label}");
        match label {
            "nearest definition" => {
                let d = krate.decls.iter().find(|d| d.name == "Inner").unwrap();
                assert_eq!(krate.via(d.loc.file), Some("make!"), "{label}");
                assert_eq!(krate.files[d.loc.file].rel, "src/lib.rs", "{label}");
            }
            "mod item and bad def" => assert_eq!(krate.modules.len(), 1, "{label}"),
            "test-only foreign cfg" => {
                assert_eq!(krate.decls[0].meta.cfgs, ["feature = \"x\""], "{label}");
            }
            "crate-qualified path" => {
                assert_eq!(
                    krate.via(krate.decls[0].loc.file),
                    Some("crate::make!"),
                    "{label}"
                );
            }
            _ => {}
        }
    }
}

#[test]
fn a_lead_names_the_macro_at_its_invocation_and_twins_inside_one_expansion_drop() {
    let lib = "macro_rules! twins {\n    () => {\n        \
               pub struct Left { pub x: u8, pub y: String }\n        \
               pub struct Right { pub y: String, pub x: u8 }\n    };\n}\ntwins!();\n\
               pub struct Up { pub top: u8, pub tag: String }\n\
               pub struct Down { pub tag: String, pub top: u8 }\n\
               mod inner {\n    macro_rules! helper { () => { pub fn assist() {} }; }\n    \
               helper!();\n}\n";
    let fx = fixture(&[MANIFEST, ("src/lib.rs", lib)]);
    let run = run(&fx);
    let found = leads::find(&run, &[]).leads;
    leads::validate(&found, &run).unwrap();
    let twins: Vec<Vec<String>> = (found.iter())
        .filter(|lead| lead.id == "same-shape")
        .map(|lead| lead.subjects.iter().map(|s| s.path.join("::")).collect())
        .collect();
    assert_eq!(twins, [["Down", "Up"]]);
    let off = found.iter().find(|lead| lead.id == "pub-off-surface");
    let off = off.expect("the macro's function is off the surface");
    assert!(
        off.evidence.ends_with("; written by `helper!`"),
        "{}",
        off.evidence
    );
    assert_eq!((off.locs.len(), off.locs[0].line), (1, 12));
}
