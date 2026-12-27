//! Project leads through the same manifest and Rust collectors as a real run.

use super::IDS;
use crate::analysis::tests::MANIFEST;
use crate::md::leads::Mode;
use crate::md::leads::tests::{finds_in, found, shows, with_leads};
use crate::md::leads::types::tests::{Case, check_cases};
use crate::root::TargetKind;

const LIB: (&str, &str) = ("src/lib.rs", "");

#[test]
fn package_not_target_name() {
    finds_in(
        "package-name-affix",
        &[
            (
                "Cargo.toml",
                "[package]\nname = 'rust-parser'\n[lib]\nname = 'parser'",
            ),
            LIB,
        ],
        &["rust-parser"],
        &[
            (
                "Cargo.toml",
                "[package]\nname = 'rusty-rs-tools'\n[[bin]]\nname = 'rust-parser-rs'\npath = 'src/main.rs'",
            ),
            ("src/main.rs", "fn main() {}"),
        ],
    );
    let binary = [
        ("Cargo.toml", "[package]\nname = 'parser-rs'"),
        ("src/main.rs", "fn main() {}"),
    ];
    assert_eq!(found(&binary, "package-name-affix"), ["parser-rs"]);
}

#[test]
fn declared_features_even_when_the_dependency_key_matches() {
    let declared = [
        (
            "Cargo.toml",
            "[package]\nname = 't'\n[features]\nuse-json = ['dep:use-json']\nwith-log = []\nno_std = []\n[dependencies]\nuse-json = {version = '1', optional = true}",
        ),
        LIB,
    ];
    let other = [
        (
            "Cargo.toml",
            r#"
            [package]
            name = "t"
            [features]
            default = ["std"]
            std = []
            useful = []
            without = []
            no_std_io = []
            [dependencies]
            use-implicit = { version = "1", optional = true }
            no_std = { version = "1", optional = true }
            codec = { version = "1", features = ["with-wire", "no_std"] }
        "#,
        ),
        ("src/lib.rs", "#![no_std]"),
    ];
    finds_in(
        "feature-prefix",
        &declared,
        &["use-json", "with-log"],
        &other,
    );
    finds_in("no-std-feature", &declared, &["no_std"], &other);
}

#[test]
fn dependency_package_not_alias_once_across_tables() {
    let files = [
        (
            "Cargo.toml",
            r#"
            [package]
            name = "t"
            [workspace.dependencies]
            config = { package = "serde_yaml", version = "0.9" }
            [dependencies]
            config.workspace = true
            legacy = { package = "error-chain", version = "0.12" }
            [dev-dependencies]
            legacy = { package = "error-chain", version = "0.12" }
            [target.'cfg(unix)'.build-dependencies]
            lazy_static = "1"
        "#,
        ),
        LIB,
    ];
    finds_in(
        "superseded-dependency",
        &files,
        &["config", "lazy_static", "legacy"],
        &[
            (
                "Cargo.toml",
                r#"
            [package]
            name = "t"
            [dependencies]
            failure = { package = "anyhow", version = "1" }
            once_cell = "1"
            memmap2 = "0.9"
            serde_yaml_ng = "0.10"
        "#,
            ),
            LIB,
        ],
    );
    with_leads(&files, |_, leads| {
        assert!(leads.iter().any(|l| l.id == "superseded-dependency"
            && l.evidence == "Cargo dependency `config` names package `serde_yaml`"));
    });
}

#[test]
fn common_must_be_a_test_root() {
    let common = ("tests/common.rs", "pub fn helper() {}");
    finds_in(
        "common-test-root",
        &[MANIFEST, LIB, common],
        &["tests/common.rs"],
        &[
            MANIFEST,
            LIB,
            ("tests/common/mod.rs", ""),
            ("tests/smoke.rs", "mod common;"),
            ("tests/it/main.rs", ""),
            ("tests/it/common.rs", ""),
        ],
    );
    let disabled = ("Cargo.toml", "[package]\nname = 't'\nautotests = false");
    assert_eq!(
        found(&[disabled, LIB, common], "common-test-root"),
        Vec::<String>::new()
    );
    let explicit = (
        "Cargo.toml",
        "[package]\nname = 't'\nautotests = false\n[[test]]\nname = 'fixture'\npath = './tests//./common.rs'",
    );
    assert_eq!(
        found(&[explicit, LIB, common], "common-test-root"),
        ["tests/common.rs"]
    );
}

#[test]
fn same_line_conditional_macro_invocations_share_a_site() {
    let files = [
        MANIFEST,
        (
            "src/lib.rs",
            r"macro_rules! state { ($name:ident) => { pub static mut $name: u8 = 0; }; }
macro_rules! other { ($name:ident) => { pub static mut $name: u8 = 1; }; }
#[cfg(windows)] state!(A); state!(B); #[cfg(not(windows))] state!(A);
#[cfg(windows)] state!(C); #[cfg(not(windows))] other!(C);",
        ),
    ];
    with_leads(&files, |_, leads| {
        let evidence: Vec<_> = leads
            .iter()
            .filter(|l| l.id == "mutable-static")
            .map(|l| l.evidence.as_str())
            .collect();
        assert_eq!(
            evidence,
            [
                "`static mut A`; written by `state!`",
                "`static mut B`; written by `state!`",
                "`static mut C`; written by `other!`",
                "`static mut C`; written by `state!`",
            ]
        );
    });
}

#[test]
fn one_manifest_per_package_in_registry_order() {
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = 'rust-widget'\n[features]\nwith-ui = []\nno_std = []\n[dependencies]\nmemmap = '0.7'",
        ),
        (
            "src/lib.rs",
            "#![warn(clippy::restriction)]\nmod utils { static mut N: u8 = 0; }",
        ),
        ("src/bin/app.rs", "fn main() {}"),
        ("tests/common.rs", ""),
    ];
    with_leads(&files, |run, leads| {
        assert_eq!(run.targets.len(), 2);
        let mut ids = Vec::new();
        for lead in leads.iter().filter(|l| IDS.contains(&l.id)) {
            ids.push(lead.id);
            assert_eq!(lead.mode, Mode::DirectSyntax);
            assert_eq!(lead.target_files.len(), 1);
            assert_eq!(run.targets[lead.target_files[0]].kind, TargetKind::Lib);
        }
        assert_eq!(ids, IDS);
    });
}

#[test]
fn root_lints_statics_and_module_names() {
    check_cases(&[
        Case::new(
            "root-lint-group",
            "#![deny(warnings)]\n#![warn(dead_code, clippy::pedantic)]\n#![forbid(clippy::restriction)]",
            &["crate"],
            concat!(
                "#![allow(warnings)]\n",
                "#![warn(clippy::all, clippy::pedantic, unused)]\n",
                "#![deny(dead_code, reason = \"no, warnings, clippy::all, here\")]\n",
                "#![forbid(unsafe_code)]\n",
                "#![warn(clippy::unwrap_used)]\n",
                "#[deny(clippy::nursery)] mod inner { #![warn(unused)] }",
            ),
        ),
        Case::new(
            "mutable-static",
            "mod state { pub static mut COUNT: usize = 0; }",
            &["state::COUNT"],
            r#"unsafe extern "C" { pub static mut EXTERNAL: u32; }
               static COUNT: usize = 0;
               static LOCK: &mut u8 = &mut 1;
               const TEXT: &str = "static mut CODE: u32";"#,
        ),
        Case::new(
            "catch-all-module",
            "mod utils {} mod io { mod helpers {} mod misc {} mod common {} }",
            &["io::common", "io::helpers", "io::misc", "utils"],
            r#"mod io_utils {} mod models {} mod types {}
               mod tests { mod helpers {} }
               mod r#test_support { mod r#utils {} }
               #[cfg(any(test, feature = "test-support"))] mod utils {}
               #[cfg(test)] mod common {}
               fn misc() {}"#,
        ),
    ]);
    shows(
        "#![warn(clippy::nursery, clippy::all, clippy::nursery)]",
        "root-lint-group",
        Mode::DirectSyntax,
        &[],
        "crate root sets `warn(clippy::nursery)`",
    );
    shows(
        "#![deny(r#warnings)]\n#![warn(r#clippy::r#nursery)]",
        "root-lint-group",
        Mode::DirectSyntax,
        &[],
        "crate root sets `deny(warnings)`, `warn(clippy::nursery)`",
    );
}
