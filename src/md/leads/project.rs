//! Rulebook leads from Cargo declarations, crate attributes and module items.

use std::collections::BTreeSet;
use std::path::Path;

use syn::ext::IdentExt;
use syn::punctuated::Punctuated;
use syn::{Meta, Token};

use super::{Lead, Mode, items::Catalog};
use crate::analysis::{AnalysisRun, ItemId, ItemRef, library_of};
use crate::manifest_facts::ManifestFacts;
use crate::model::{ItemKind, ValueRef};
use crate::typerefs::strip_raw;

pub(super) const IDS: &[&str] = &[
    "package-name-affix",
    "feature-prefix",
    "no-std-feature",
    "superseded-dependency",
    "common-test-root",
    "root-lint-group",
    "mutable-static",
    "catch-all-module",
];
pub(super) const ABSENT: &[&str] = &[];

pub(super) fn find(run: &AnalysisRun<'_>, _: &Catalog<'_>, out: &mut Vec<Lead>) {
    // Report a manifest once, in the same target as the dependency census.
    for (p, package) in run.packages.iter().enumerate() {
        let home =
            library_of(run.targets, p).or_else(|| run.targets.iter().position(|t| t.package == p));
        if let Some(target) = home {
            manifest(run, target, &package.facts, out);
        }
    }
    for (target, krate) in run.krates.iter().enumerate() {
        let at = |item| ItemId { target, item };
        let groups = lint_groups(&krate.modules[0].lints);
        if !groups.is_empty() {
            let evidence = format!("crate root sets {}", groups.join(", "));
            out.push(
                Lead::new("root-lint-group", Mode::DirectSyntax, evidence).part(
                    run,
                    at(ItemRef::Module(0)),
                    &["crate".into()],
                ),
            );
        }
        let mut report = |id, item, evidence: String| {
            out.push(Lead::new(id, Mode::DirectSyntax, evidence).item(run, at(item)));
        };
        for (m, module) in krate.modules.iter().enumerate() {
            if let Some(name) = module.path.last() {
                if matches!(strip_raw(name), "utils" | "helpers" | "common" | "misc")
                    && !module.test_support
                    && !module
                        .path
                        .iter()
                        .any(|s| matches!(strip_raw(s), "tests" | "test" | "test_support"))
                {
                    let evidence = format!("module named `{name}`");
                    report("catch-all-module", ItemRef::Module(m), evidence);
                }
            }
            for (i, item) in module.items.iter().enumerate() {
                // An extern block's static is a Foreign item, not a definition.
                if matches!(item.kind, ItemKind::Static { mutable: true, .. }) {
                    let value = ValueRef { module: m, item: i };
                    let evidence = format!("`static mut {}`", item.name);
                    report("mutable-static", ItemRef::Value(value), evidence);
                }
            }
        }
    }
}

fn manifest(run: &AnalysisRun<'_>, target: usize, facts: &ManifestFacts, out: &mut Vec<Lead>) {
    // Manifest facts have names but no source lines in a target's Rust files.
    let root = ItemId {
        target,
        item: ItemRef::Module(0),
    };
    let mut report = |id, name: &str, evidence: String| {
        if !name.is_empty() && !name.contains(char::is_control) {
            out.push(Lead::new(id, Mode::DirectSyntax, evidence).part(run, root, &[name.into()]));
        }
    };
    if let Some(name) = &facts.name {
        if name.starts_with("rust-") || name.ends_with("-rs") {
            report(
                "package-name-affix",
                name,
                format!("`[package]` name `{name}`"),
            );
        }
    }
    for feature in facts.features.iter().filter(|f| !f.implicit) {
        let name = feature.name.as_str();
        let id = if name == "no_std" {
            "no-std-feature"
        } else if name.starts_with("use-") || name.starts_with("with-") {
            "feature-prefix"
        } else {
            continue;
        };
        report(id, name, format!("`[features]` declares `{name}`"));
    }
    // A key can occur in several dependency tables or name different packages.
    // Exclude once_cell: the rulebook only replaces its use for statics.
    for dep in &facts.deps {
        let package = dep.package.as_deref().unwrap_or(&dep.name);
        if matches!(
            package,
            "lazy_static"
                | "static_assertions"
                | "error-chain"
                | "failure"
                | "err-derive"
                | "structopt"
                | "serde_yaml"
                | "memmap"
        ) {
            let evidence = if package == dep.name {
                format!("Cargo dependency `{package}`")
            } else {
                format!("Cargo dependency `{}` names package `{package}`", dep.name)
            };
            report("superseded-dependency", &dep.name, evidence);
        }
    }
    // Discovery includes default paths even when a named [[test]] redirects
    // one elsewhere. The facts retain paths, not target names.
    if facts.tests.iter().any(|path| {
        Path::new(path)
            .iter()
            .filter(|part| *part != ".")
            .eq(["tests", "common.rs"])
    }) {
        report(
            "common-test-root",
            "tests/common.rs",
            "`tests/common.rs` is a candidate integration test target".into(),
        );
    }
}

/// Read only lint paths, never a group mentioned in a reason string.
fn lint_groups(lints: &[String]) -> Vec<String> {
    let mut groups = BTreeSet::new();
    for lint in lints {
        let Ok(Meta::List(list)) = syn::parse_str(lint) else {
            continue;
        };
        let Some(level) = list.path.get_ident() else {
            continue;
        };
        if !matches!(level.to_string().as_str(), "warn" | "deny" | "forbid") {
            continue;
        }
        let Ok(args) = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated) else {
            continue;
        };
        for arg in args {
            let Meta::Path(path) = arg else { continue };
            let group = path
                .segments
                .iter()
                .map(|s| s.ident.unraw().to_string())
                .collect::<Vec<_>>()
                .join("::");
            if matches!(group.as_str(), "clippy::restriction" | "clippy::nursery")
                || (group == "warnings" && level != "warn")
            {
                groups.insert(format!("`{level}({group})`"));
            }
        }
    }
    groups.into_iter().collect()
}

#[cfg(test)]
#[path = "project-tests.rs"]
mod tests;
