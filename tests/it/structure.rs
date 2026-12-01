//! Tests for the structure rules in `build/structure.rs`, each on a small temporary package.

#[path = "../../build/structure.rs"]
mod rules;

use std::fs;
use std::path::Path;

use tempfile::TempDir;

use rules::Violation;

/// A package that passes every rule.
const CLEAN: [(&str, &str); 3] = [
    ("Cargo.toml", "[package]\nname = \"demo\"\n"),
    ("src/main.rs", "//! Demo binary.\n\nfn main() {}\n"),
    ("plans/2026-10-25-demo.plan.md", "# Demo plan\n"),
];

/// A temporary package holding the `CLEAN` files, then `files` written over them.
fn package(files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().expect("the system temp directory accepts a new directory");
    for (path, text) in CLEAN.iter().chain(files) {
        let path = dir.path().join(path);
        let parent = path.parent().expect("a joined path has a parent");
        fs::create_dir_all(parent).expect("the temp directory accepts new folders");
        fs::write(path, text).expect("the temp directory accepts new files");
    }
    dir
}

/// The path and rule of each violation, in order.
fn summary(violations: &[Violation]) -> Vec<(&str, &str)> {
    violations
        .iter()
        .map(|violation| (violation.path.as_str(), violation.rule))
        .collect()
}

/// Fails, listing every violation, when there are any.
fn assert_clean(violations: &[Violation]) {
    let messages: Vec<String> = violations.iter().map(ToString::to_string).collect();
    assert!(
        messages.is_empty(),
        "unexpected violations:\n{}",
        messages.join("\n")
    );
}

struct RuleCase {
    label: &'static str,
    files: &'static [(&'static str, &'static str)],
    expected: &'static [(&'static str, &'static str)],
    fixes: &'static [&'static str],
}

impl RuleCase {
    const fn fail(
        label: &'static str,
        files: &'static [(&'static str, &'static str)],
        expected: &'static [(&'static str, &'static str)],
        hints: &'static [&'static str],
    ) -> Self {
        Self {
            label,
            files,
            expected,
            fixes: hints,
        }
    }
}

const CLEAN_CASES: &[(&str, &[(&str, &str)])] = &[
    ("root manifest alone", &[]),
    (
        "manifest without workspace",
        &[(
            "Cargo.toml",
            "[package]\nname = \"demo\"\ndescription = \"has no [workspace] table\"\n\n\
             [lints.rust]\nunsafe_code = \"forbid\"\n",
        )],
    ),
    (
        "registry and git dependencies",
        &[(
            "Cargo.toml",
            "[package]\nname = \"demo\"\n\n[dependencies]\npathdiff = \"0.2\"\n\
             typed-path = { version = \"0.9\", features = [\"path\"] }\n\
             remote = { git = \"https://example.com/path.git\" } # path = \"../remote\"\n",
        )],
    ),
    (
        "test target path",
        &[(
            "Cargo.toml",
            "[package]\nname = \"demo\"\nautotests = false\n\n[dependencies]\nanyhow = \"1\"\n\n\
             [[test]]\nname = \"it\"\npath = \"tests/it/main.rs\"\n",
        )],
    ),
    (
        "module named lib",
        &[("src/parse/lib.rs", "//! A module named lib.\n")],
    ),
    (
        "module named after module",
        &[
            ("src/parse.rs", "//! Parser.\n"),
            ("src/parse/lexer.rs", "//! Lexer.\n"),
        ],
    ),
    (
        "leading module doc",
        &[
            ("src/crlf.rs", "//! CRLF.\r\nfn crlf() {}\r\n"),
            ("src/bom.rs", "\u{feff}//! Byte order mark.\n"),
            ("tests/it/main.rs", "fn outside_src() {}\n"),
        ],
    ),
    (
        "outer lint attributes",
        &[
            (
                "src/main.rs",
                "//! Demo.\n#![doc(html_no_source)]\n\n\
                 #[allow(dead_code, reason = \"an example\")]\nfn unused() {}\n",
            ),
            ("tests/it/main.rs", "#![allow(dead_code)]\n"),
        ],
    ),
    (
        "shared code and same-side imports",
        &[
            (
                "src/pipeline.rs",
                "//! Runs both sides.\nuse crate::{html, md};\nuse crate::md::leads;\n",
            ),
            (
                "src/html/page.rs",
                "//! Page.\nuse crate::html::layout::Block;\nuse crate::{model, html::order};\n\
                 use crate::md_index::Entry;\nuse mycrate::md::Lead;\n",
            ),
            (
                "src/md/slop.rs",
                "//! Records.\nuse crate::md::leads::Lead;\nuse crate::model::{html, Text};\n",
            ),
            (
                "src/mdx/page.rs",
                "//! Not a side.\nuse crate::html::Page;\n",
            ),
        ],
    ),
    (
        "valid plan names",
        &[
            ("plans/2026-10-25-a.plan.md", ""),
            ("plans/2026-10-25-tool.plan.md", ""),
            ("plans/2026-10-25-one-two-three.plan.md", ""),
            ("plans/1999-01-01-v2-r10.plan.md", ""),
        ],
    ),
    (
        "target and git skipped",
        &[
            ("target/package/demo-0.1.0/Cargo.toml", "[package]\n"),
            ("target/debug/build/mod.rs", ""),
            (".git/modules/helper/Cargo.toml", ""),
        ],
    ),
];

const FAIL_CASES: &[RuleCase] = &[
    RuleCase::fail(
        "second manifest",
        &[("crates/helper/Cargo.toml", "[package]\n")],
        &[("crates/helper/Cargo.toml", rules::SECOND_MANIFEST)],
        &[],
    ),
    RuleCase::fail(
        "workspace table",
        &[(
            "Cargo.toml",
            "[package]\nname = \"demo\"\n\n[workspace]\nmembers = [\"helper\"]\n\n\
             [ workspace.lints.rust ]\nunsafe_code = \"forbid\"\n",
        )],
        &[("Cargo.toml", rules::WORKSPACE); 2],
        &[
            "remove the [workspace] table at line 4",
            "remove the [workspace.lints.rust] table at line 7",
        ],
    ),
    RuleCase::fail(
        "workspace table crlf",
        &[(
            "Cargo.toml",
            "[package]\r\nname = \"demo\"\r\n\r\n[workspace]\r\nmembers = []\r\n",
        )],
        &[("Cargo.toml", rules::WORKSPACE)],
        &["remove the [workspace] table at line 4"],
    ),
    RuleCase::fail(
        "path dependency",
        &[(
            "Cargo.toml",
            "[package]\nname = \"demo\"\n\n[dependencies]\n\
             helper = { path = \"../helper\" }\npinned = { version = \"1\", path = \"../pinned\" }\n\n\
             [dev-dependencies]\nfixture.path = \"../fixture\"\n\n\
             [build-dependencies.generator]\npath = \"../generator\"\n\n\
             [target.'cfg(windows)'.dependencies]\nshim = {path=\"../shim\"}\n",
        )],
        &[("Cargo.toml", rules::PATH_DEPENDENCY); 5],
        &[
            "at line 5 ",
            "at line 6 ",
            "at line 9 ",
            "at line 12 ",
            "at line 15 ",
        ],
    ),
    RuleCase::fail(
        "lib.rs",
        &[("src/lib.rs", "//! A library.\n")],
        &[("src/lib.rs", rules::LIB_TARGET)],
        &[],
    ),
    RuleCase::fail(
        "mod.rs",
        &[
            ("src/parse/mod.rs", "//! Parser.\n"),
            ("tests/it/common/mod.rs", "//! Helpers.\n"),
        ],
        &[
            ("src/parse/mod.rs", rules::MOD_RS),
            ("tests/it/common/mod.rs", rules::MOD_RS),
        ],
        &["rename it to src/parse.rs"],
    ),
    RuleCase::fail(
        "missing module doc",
        &[
            ("src/main.rs", "// A plain comment.\nfn main() {}\n"),
            ("src/empty.rs", ""),
            ("src/late.rs", "\n//! Not the first line.\n"),
        ],
        &[
            ("src/empty.rs", rules::MODULE_DOC),
            ("src/late.rs", rules::MODULE_DOC),
            ("src/main.rs", rules::MODULE_DOC),
        ],
        &[],
    ),
    RuleCase::fail(
        "lint level attributes",
        &[
            ("src/main.rs", "//! Demo.\n#![allow(dead_code)]\n"),
            (
                "src/parse.rs",
                "//! Parser.\n    #![deny(missing_docs)]\n#![expect(unused)]\n\
                 #![forbid(unsafe_code)]\n#![warn(clippy::pedantic)]\n",
            ),
        ],
        &[
            ("src/main.rs", rules::LINT_LEVEL),
            ("src/parse.rs", rules::LINT_LEVEL),
            ("src/parse.rs", rules::LINT_LEVEL),
            ("src/parse.rs", rules::LINT_LEVEL),
            ("src/parse.rs", rules::LINT_LEVEL),
        ],
        &[
            "`#![allow(dead_code)]` at line 2 ",
            "`#![deny(missing_docs)]` at line 2 ",
        ],
    ),
    RuleCase::fail(
        "side imports",
        &[
            (
                "src/html.rs",
                "//! HTML.\nuse crate::{\n    md,\n    model,\n};\n",
            ),
            (
                "src/html/page.rs",
                "//! Page.\n\nuse crate::md::leads::Lead;\n",
            ),
            (
                "src/md/slop.rs",
                "//! Records.\nfn f() {\n    crate::html::layout::width();\n}\n",
            ),
            (
                "src/md/leads-tests.rs",
                "//! Tests.\nuse crate::{model, html::{self, layout}};\n",
            ),
        ],
        &[
            ("src/html.rs", rules::SIDE_IMPORT),
            ("src/html/page.rs", rules::SIDE_IMPORT),
            ("src/md/leads-tests.rs", rules::SIDE_IMPORT),
            ("src/md/slop.rs", rules::SIDE_IMPORT),
        ],
        &[
            "line 2 takes from crate::md ",
            "line 3 takes from crate::md ",
            "line 2 takes from crate::html ",
            "line 3 takes from crate::html ",
        ],
    ),
    RuleCase::fail(
        "combined mod.rs and side import",
        &[("src/md/mod.rs", "//! Markdown.\nuse crate::html::Page;\n")],
        &[
            ("src/md/mod.rs", rules::MOD_RS),
            ("src/md/mod.rs", rules::SIDE_IMPORT),
        ],
        &["rename it to src/md.rs", "line 2 takes from crate::html "],
    ),
    RuleCase::fail(
        "misnamed plans",
        &[
            ("plans/notes.md", ""),
            ("plans/2026-10-25.plan.md", ""),
            ("plans/2026-10-25-one-two-three-four.plan.md", ""),
            ("plans/2026-10-5-short-day.plan.md", ""),
            ("plans/2026-10-25-Upper.plan.md", ""),
            ("plans/2026-10-25-double--hyphen.plan.md", ""),
            ("plans/2026-10-25-snake_case.plan.md", ""),
            ("plans/2026-10-25-tool.md", ""),
            ("plans/old/2026-10-25-demo.plan.md", ""),
        ],
        &[
            ("plans/2026-10-25-Upper.plan.md", rules::PLAN_NAME),
            ("plans/2026-10-25-double--hyphen.plan.md", rules::PLAN_NAME),
            (
                "plans/2026-10-25-one-two-three-four.plan.md",
                rules::PLAN_NAME,
            ),
            ("plans/2026-10-25-snake_case.plan.md", rules::PLAN_NAME),
            ("plans/2026-10-25-tool.md", rules::PLAN_NAME),
            ("plans/2026-10-25.plan.md", rules::PLAN_NAME),
            ("plans/2026-10-5-short-day.plan.md", rules::PLAN_NAME),
            ("plans/notes.md", rules::PLAN_NAME),
            ("plans/old/", rules::PLAN_NAME),
        ],
        &[],
    ),
];

#[test]
fn structure_rule_cases() {
    for &(label, files) in CLEAN_CASES {
        let dir = package(files);
        let found = rules::check(dir.path()).unwrap();
        assert!(found.is_empty(), "{label}: {:?}", summary(&found));
    }
    for case in FAIL_CASES {
        let dir = package(case.files);
        let found = rules::check(dir.path()).unwrap();
        assert_eq!(summary(&found), case.expected, "{}", case.label);
        for (violation, wanted) in found.iter().zip(case.fixes) {
            assert!(
                violation.fix.contains(wanted),
                "{}: {violation}",
                case.label
            );
        }
    }
}

#[test]
fn a_file_has_no_length_limit() {
    let long = "//! Line.\n".repeat(5000);
    let dir = package(&[
        ("build/big.rs", long.as_str()),
        ("src/big.rs", long.as_str()),
        ("tests/it/big.rs", long.as_str()),
    ]);
    assert_clean(&rules::check(dir.path()).unwrap());
}

#[test]
fn fixtures_are_exempt() {
    let long = "// Line.\n".repeat(600);
    let dir = package(&[
        ("tests/fixtures/sample/Cargo.toml", "[workspace]\n"),
        ("tests/fixtures/sample/src/lib.rs", "#![allow(unused)]\n"),
        ("tests/fixtures/sample/src/a/mod.rs", "struct A;\n"),
        ("tests/fixtures/sample/src/long.rs", long.as_str()),
    ]);
    assert_clean(&rules::check(dir.path()).unwrap());
}

#[test]
fn published_package_is_not_checked() {
    let dir = package(&[
        ("Cargo.toml", "[workspace]\n"),
        ("src/lib.rs", "fn undocumented() {}\n"),
        ("src/parse/mod.rs", ""),
    ]);
    assert!(!rules::is_packaged(dir.path()));
    assert!(!rules::check(dir.path()).unwrap().is_empty());

    fs::write(dir.path().join("Cargo.toml.orig"), "[package]\n").unwrap();
    assert!(rules::is_packaged(dir.path()));
    assert_clean(&rules::check(dir.path()).unwrap());
}

#[test]
fn check_sorts_by_path_then_rule() {
    let dir = package(&[
        ("Cargo.toml", "[package]\nname = \"demo\"\n\n[workspace]\n"),
        ("crates/helper/Cargo.toml", ""),
        ("src/lib.rs", "#![allow(dead_code)]\n"),
    ]);
    let found = rules::check(dir.path()).unwrap();
    assert_eq!(found.len(), 5);
    let sorted = found.is_sorted_by(|a, b| (&a.path, a.rule) <= (&b.path, b.rule));
    assert!(sorted, "{:?}", summary(&found));
}

#[test]
fn this_package_passes() {
    assert_clean(&rules::check(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap());
}
