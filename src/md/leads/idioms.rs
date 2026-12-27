//! Rust idioms visible in production function bodies. Keep method spellings
//! separate from operation chains and calls through named paths.

use std::collections::BTreeSet;

use super::items::{Catalog, FnKind, Func, imported, is_test_code, written_in};
use super::types::{Tok, Ty, primitive_toks};
use super::{Lead, Mode};
use crate::analysis::{AnalysisRun, ItemId};
use crate::macros;
use crate::model::{ItemKind, Module, Receiver};
use crate::model_body::{BodyFacts, Role, Root, Single};

pub(super) const IDS: &[&str] = &[
    "unwrap-in-production",
    "expect-in-production",
    "dbg-macro",
    "unfinished-macro",
    "clone-in-loop",
    "clone-getter",
    "cloned-copy-items",
    "collect-then-len",
    "blocking-in-async",
    "unbounded-channel",
    "transmute-call",
];
pub(super) const ABSENT: &[&str] = &[];

pub(super) fn find(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    for func in &catalog.funcs {
        let Some(b) = run.body_of(func.item) else {
            continue;
        };
        if is_test_code(run, func.item) {
            continue;
        }
        let krate = &run.krates[func.item.target];
        let facts = &krate.bodies[b].facts;
        let mut report = |id, mode, evidence| {
            out.push(Lead::new(id, mode, evidence).item(run, func.item));
        };
        // Method names come from tokens, even inside macro arguments. The
        // receiver and the invariant behind an expect are unknown here.
        for (name, id) in [
            ("unwrap", "unwrap-in-production"),
            ("expect", "expect-in-production"),
        ] {
            if facts.methods.iter().any(|m| m == name) && !quoted_only(facts, name) {
                report(
                    id,
                    Mode::Lexical,
                    format!("body tokens include `.{name}(...)`"),
                );
            }
        }
        let mut direct = |id, evidence| report(id, Mode::DirectSyntax, evidence);
        let module = &krate.modules[written_in(run, func.item)];
        let invokes = |names: &[&str]| {
            facts
                .macros
                .iter()
                .any(|path| macro_matches(module, path, names))
        };
        if invokes(&["dbg", "std::dbg"]) {
            direct("dbg-macro", "body invokes `dbg!`".to_owned());
        }
        let todo = invokes(&["todo", "std::todo", "core::todo"]);
        let stub = invokes(&["unimplemented", "std::unimplemented", "core::unimplemented"]);
        if todo || stub {
            let names = match (todo, stub) {
                (true, true) => "`todo!` and `unimplemented!`",
                (true, false) => "`todo!`",
                _ => "`unimplemented!`",
            };
            direct("unfinished-macro", format!("body invokes {names}"));
        }
        chains(catalog, func, facts, &mut direct);
        calls(run, func, facts, &mut direct);
    }
}

/// Match a written macro path, accounting for explicit imports and
/// definitions in the module where the body was written.
pub(super) fn macro_matches(module: &Module, path: &str, names: &[&str]) -> bool {
    let name = path.trim_start_matches("::");
    if name.contains("::") {
        return names.contains(&name);
    }
    if let Some(path) = imported(module, name) {
        return names.contains(&path.join("::").as_str());
    }
    names.contains(&name) && !module.items.iter().any(|i| {
        matches!(&i.kind, ItemKind::Mark(mark) if macros::definition_name(mark) == Some(name))
    })
}

// A token in a quoting macro is data. Be conservative in mixed bodies:
// the lexical census doesn't attach individual methods to their macros.
fn quoted_only(facts: &BodyFacts, name: &str) -> bool {
    facts.macro_idents.iter().any(|id| id == name)
        && facts.methods.iter().filter(|m| *m == name).count() == 1
        && facts.macros.iter().all(|path| {
            matches!(
                path.rsplit("::").next(),
                Some("stringify" | "quote" | "quote_spanned" | "macro_rules")
            )
        })
        && !facts
            .chains
            .iter()
            .any(|c| c.methods.iter().any(|m| m == name))
        && !matches!(&facts.single, Some(Single::Method(m)) if m == name)
}

fn root_type<'a>(catalog: &'a Catalog<'_>, func: &'a Func<'_>, root: &Root) -> Option<&'a Ty> {
    match root {
        Root::Param(name) => func
            .args
            .iter()
            .find(|arg| arg.name.as_ref() == Some(name))
            .map(|arg| &arg.ty),
        Root::Field(name) => catalog
            .fields_of(ItemId::decl(func.item.target, func.decl?), None)
            .find(|field| field.name == *name)
            .map(|field| &field.ty),
    }
}

/// Restrict clone leads to known owned buffers. In particular, a clone of
/// a reference-counted handle is a different operation.
fn buffer(ty: &Ty) -> bool {
    match ty.0.as_slice() {
        [Tok::Name(name)] => matches!(
            name.as_str(),
            "std::string::String" | "std::path::PathBuf" | "std::ffi::OsString"
        ),
        [Tok::Name(name), ..] => name == "std::vec::Vec",
        _ => false,
    }
}

fn copy_items(ty: &Ty) -> bool {
    let inner = match ty.deref_toks() {
        [Tok::Code(open), item, Tok::Code(close)] if open == "[" && close == "]" => item,
        [Tok::Name(name), Tok::Code(open), item, Tok::Code(close)]
            if name == "std::vec::Vec" && open == "<" && close == ">" =>
        {
            item
        }
        _ => return false,
    };
    primitive_toks(std::slice::from_ref(inner)).is_some_and(|name| name != "str")
}

fn chains(
    catalog: &Catalog<'_>,
    func: &Func<'_>,
    facts: &BodyFacts,
    report: &mut impl FnMut(&'static str, String),
) {
    let mut cloned = Vec::new();
    let mut copied = Vec::new();
    let mut collected = Vec::new();
    for chain in &facts.chains {
        let methods = &chain.methods;
        let name = || match &chain.root {
            Root::Param(name) => format!("`{name}`"),
            Root::Field(name) => format!("`self.{name}`"),
        };
        if methods.windows(2).any(|pair| pair == ["collect", "len"]) {
            collected.push(name());
        }
        if matches!(methods.as_slice(), [first, second, ..] if first == "iter" && second == "cloned")
            && root_type(catalog, func, &chain.root).is_some_and(copy_items)
        {
            copied.push(name());
        }
        if methods.first().is_none_or(|m| m != "clone") {
            continue;
        }
        let Some(ty) = root_type(catalog, func, &chain.root).filter(|ty| buffer(ty)) else {
            continue;
        };
        if chain.in_loop {
            cloned.push(name());
        }
        if let Root::Field(field) = &chain.root {
            if func.kind == FnKind::Inherent
                && matches!(func.sig.receiver, Receiver::Shared(_))
                && func.args.is_empty()
                && (func.name == *field || func.name.strip_prefix("get_") == Some(field))
                && func.ret.as_ref() == Some(ty)
                && matches!(&facts.single, Some(Single::Method(m)) if m == "clone")
                && facts.methods == ["clone"]
            {
                report(
                    "clone-getter",
                    format!("one `clone` on {} returning `{}`", name(), ty.shown()),
                );
            }
        }
    }
    for (id, operation, mut roots) in [
        ("clone-in-loop", "`clone` inside a loop", cloned),
        (
            "cloned-copy-items",
            "`iter().cloned()` on primitive items",
            copied,
        ),
        (
            "collect-then-len",
            "successive `collect` and `len` methods",
            collected,
        ),
    ] {
        roots.dedup();
        if !roots.is_empty() {
            report(
                id,
                format!("{operation} in a chain from {}", roots.join(", ")),
            );
        }
    }
}

fn calls(
    run: &AnalysisRun<'_>,
    func: &Func<'_>,
    facts: &BodyFacts,
    report: &mut impl FnMut(&'static str, String),
) {
    let mut blocking = BTreeSet::new();
    let mut unbounded = BTreeSet::new();
    let mut transmute = BTreeSet::new();
    // Closures are part of the enclosing body. A blocking call could be
    // inside the offloaded work, even if the executor handle is unknown.
    let offload = |name: &String| matches!(name.as_str(), "spawn_blocking" | "block_in_place");
    let mut offloaded = facts.methods.iter().any(offload);
    let target = func.item.target;
    for call in facts.calls.iter().filter(|c| c.role == Role::Call) {
        let reference = &run.krates[target].refs[call.full_ref];
        let path = reference.outside().unwrap_or(&call.path);
        offloaded |= path.last().is_some_and(offload);
        if path.len() < 2 || run.item_of_ref(target, call.full_ref).is_some() {
            continue;
        }
        let path = path.join("::");
        let paths = match path.as_str() {
            "std::mem::transmute"
            | "std::mem::transmute_copy"
            | "core::mem::transmute"
            | "core::mem::transmute_copy" => &mut transmute,
            "std::sync::mpsc::channel"
            | "tokio::sync::mpsc::unbounded_channel"
            | "crossbeam_channel::unbounded" => &mut unbounded,
            "std::thread::spawn" | "std::thread::scope" => {
                offloaded = true;
                continue;
            }
            "std::thread::sleep"
            | "futures::executor::block_on"
            | "async_std::task::block_on"
            | "futures_lite::future::block_on"
            | "reqwest::blocking::get"
            | "std::fs::read"
            | "std::fs::read_to_string"
            | "std::fs::read_dir"
            | "std::fs::write"
            | "std::fs::File::open"
            | "std::fs::File::create" => &mut blocking,
            _ => continue,
        };
        paths.insert(format!("`{path}`"));
    }
    if offloaded || !func.sig.quals.iter().any(|q| q == "async") {
        blocking.clear();
    }
    for (id, prefix, paths) in [
        ("blocking-in-async", "`async fn` body calls", blocking),
        ("unbounded-channel", "calls", unbounded),
        ("transmute-call", "calls", transmute),
    ] {
        if !paths.is_empty() {
            let names = paths.into_iter().collect::<Vec<_>>().join(", ");
            report(id, format!("{prefix} {names}"));
        }
    }
}

#[cfg(test)]
#[path = "idioms-tests.rs"]
mod tests;
