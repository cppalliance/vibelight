//! Signature choices visible to library callers.

use std::collections::BTreeSet;

use super::items::{Catalog, Func, escapes, is_test_code};
use super::types::{Tok, Ty, generic_head, primitive_toks};
use super::{Lead, Mode};
use crate::analysis::AnalysisRun;
use crate::model::{Meta, Receiver};

pub(super) const IDS: &[&str] = &[
    "borrowed-container",
    "borrowed-option-getter",
    "get-prefix",
    "bool-flags",
    "opaque-iterator",
    "as-owned",
    "erased-error",
    "string-error",
    "ffi-buffer",
];
pub(super) const ABSENT: &[&str] = &[];

pub(super) fn hidden(meta: &Meta) -> bool {
    meta.attrs.iter().any(|attr| attr == "doc(hidden)")
}

pub(super) fn public_api(run: &AnalysisRun<'_>, f: &Func<'_>) -> bool {
    let krate = &run.krates[f.item.target];
    run.on_surface(f.item)
        && !is_test_code(run, f.item)
        && !run.meta(f.item).is_some_and(hidden)
        && f.decl.is_none_or(|d| !hidden(&krate.decls[d].meta))
}

pub(super) fn find(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    // The names group already lists every prefixed getter in a mixed target.
    let mixed: BTreeSet<_> = out
        .iter()
        .filter(|lead| lead.id == "getter-style-mix")
        .flat_map(|lead| lead.subjects.iter().map(|s| s.target))
        .collect();
    for f in &catalog.funcs {
        if !f.is_own() {
            continue;
        }
        if let Some(abi) = f.sig.quals.iter().find(|q| q.starts_with("extern")) {
            // Private callbacks can cross the same boundary as exported functions.
            if matches!(
                abi.as_str(),
                "extern" | "extern \"C\"" | "extern \"C-unwind\""
            ) && !is_test_code(run, f.item)
            {
                let buffers = f
                    .args
                    .iter()
                    .map(|arg| &arg.ty)
                    .chain(&f.ret)
                    .filter(|ty| {
                        container(&ty.0) || shared(ty).and_then(primitive_toks) == Some("str")
                    })
                    .map(|ty| format!("`{}`", ty.shown()))
                    .collect::<BTreeSet<_>>();
                if !buffers.is_empty() {
                    let types = buffers.into_iter().collect::<Vec<_>>().join(", ");
                    let evidence = format!("`{abi}` signature passes {types} across the ABI");
                    out.push(
                        Lead::new("ffi-buffer", Mode::DirectSyntax, evidence).item(run, f.item),
                    );
                }
            }
            continue;
        }
        if !public_api(run, f) || escapes(run, f.item) {
            continue;
        }
        let mut report = |id, evidence| {
            out.push(Lead::new(id, Mode::Resolved, evidence).item(run, f.item));
        };
        let mut borrowed = Vec::new();
        let mut flags = Vec::new();
        let mut erased = Vec::new();
        for arg in &f.args {
            let name = arg.name.as_deref().unwrap_or("_");
            if shared(&arg.ty).is_some_and(container) {
                borrowed.push(arg.ty.typed(name));
            } else if arg.ty.is_bool() {
                flags.push(arg.ty.typed(name));
            }
            if let Some(error) = erased_error(&arg.ty) {
                erased.push(format!("`{error}` in parameter `{name}`"));
            }
        }
        if !borrowed.is_empty() {
            report("borrowed-container", borrowed.join(", "));
        }
        if flags.len() >= 2 {
            report("bool-flags", flags.join(", "));
        }
        if let Some(error) = f.ret.as_ref().and_then(erased_error) {
            erased.push(format!("`{error}` in return type"));
        }
        if !erased.is_empty() {
            report("erased-error", erased.join(", "));
        }
        let Some(ret) = &f.ret else { continue };
        if string_error(ret) {
            report("string-error", format!("returns `{}`", ret.shown()));
        }
        if opaque_iterator(ret) {
            report("opaque-iterator", format!("returns `{}`", ret.shown()));
        }
        if !matches!(f.sig.receiver, Receiver::Shared(_))
            || !f.args.is_empty()
            || f.sig.quals.iter().any(|q| q == "async" || q == "unsafe")
            || ret.is_unit()
        {
            continue;
        }
        let signature = || format!("`{}(&self) -> {}`", f.name, ret.shown());
        if shared(ret).is_some_and(|inner| generic(inner, "std::option::Option")) {
            report("borrowed-option-getter", signature());
        }
        if f.name.starts_with("get_")
            && f.name.len() > 4
            && f.name != "get_mut"
            && !mixed.contains(&f.item.target)
        {
            report("get-prefix", signature());
        }
        // The return type establishes ownership, not a runtime allocation.
        if f.name.starts_with("as_") && f.name.len() > 3 && container(&ret.0) {
            report("as-owned", signature());
        }
    }
}

/// Strip one reference and its lifetime. `mut` and further `&` tokens
/// stay in front of the name so only direct shared borrows match.
fn shared(ty: &Ty) -> Option<&[Tok]> {
    let (first, rest) = ty.0.split_first()?;
    (first.code() == Some("&")).then_some(match rest {
        [Tok::Code(lifetime), inner @ ..] if lifetime == "'static" => inner,
        _ => rest,
    })
}

fn generic(toks: &[Tok], path: &str) -> bool {
    matches!(toks.first(), Some(Tok::Name(name)) if name == path) && generic_head(toks).is_some()
}

fn container(toks: &[Tok]) -> bool {
    match toks {
        [Tok::Name(name)] => matches!(name.as_str(), "std::string::String" | "std::path::PathBuf"),
        _ => generic(toks, "std::vec::Vec"),
    }
}

fn string_error(ret: &Ty) -> bool {
    let Some(("std::result::Result", args)) = ret.generic() else {
        return false;
    };
    matches!(args.as_slice(), [_, error] if error.key() == "std::string::String")
}

/// A one-argument error alias uses its erased default. An explicit
/// second argument, as in `anyhow::Result<T, E>`, can be concrete.
fn erased_error(ty: &Ty) -> Option<&str> {
    if let Some(name) = ty
        .names()
        .find(|n| matches!(*n, "anyhow::Error" | "eyre::Report"))
    {
        return Some(name);
    }
    for (i, tok) in ty.0.iter().enumerate() {
        let Tok::Name(name) = tok else { continue };
        if ty.0.get(i + 1).and_then(Tok::code) != Some("<") {
            continue;
        }
        let args = &ty.0[i + 2..];
        match name.as_str() {
            "anyhow::Result" | "eyre::Result" if !outer(args).any(|t| t.code() == Some(",")) => {
                return Some(name);
            }
            "std::boxed::Box"
                if args.first().and_then(Tok::code) == Some("dyn")
                    && outer(args)
                        .any(|t| matches!(t, Tok::Name(n) if n == "std::error::Error")) =>
            {
                return Some("Box<dyn Error>");
            }
            _ => {}
        }
    }
    None
}

/// Visit this argument list or bound list up to its closing delimiter.
fn outer(toks: &[Tok]) -> impl Iterator<Item = &Tok> {
    toks.iter()
        .scan(0usize, |depth, tok| {
            match tok.code() {
                Some("<" | "(" | "[") => *depth += 1,
                Some(">" | ")" | "]") => *depth = depth.checked_sub(1)?,
                _ => {}
            }
            Some((*depth == 0).then_some(tok))
        })
        .flatten()
}

/// Only count bounds on the returned `impl` itself, not on an associated
/// type like the output of `impl Future<Output = impl Iterator<...>>`.
fn opaque_iterator(ty: &Ty) -> bool {
    const ITERATORS: &[&str] = &[
        "std::iter::Iterator",
        "std::iter::DoubleEndedIterator",
        "std::iter::ExactSizeIterator",
        "std::iter::FusedIterator",
    ];
    ty.0.first().and_then(Tok::code) == Some("impl")
        && outer(&ty.0).any(|t| matches!(t, Tok::Name(n) if ITERATORS.contains(&n.as_str())))
}

#[cfg(test)]
#[path = "api-tests.rs"]
mod tests;
