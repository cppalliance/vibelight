//! Review the contracts that a type's constructors, conversions, and
//! representation offer callers. Compare resolved traits, not their names.

use super::api::{hidden, public_api};
use crate::analysis::{AnalysisRun, ItemId, ItemRef};
use crate::md::leads::items::{Catalog, Func, impls_of_trait, is_test_code};
use crate::md::leads::types::{Tok, Ty, identity, is_word, leaf};
use crate::md::leads::{Lead, Mode};
use crate::model::{Decl, DeclId, MemberKind, Meta, Receiver, Seg, Shape, Text, Vis};
use crate::test_support::is_test_support;

pub(super) const IDS: &[&str] = &[
    "explicit-into",
    "parse-str-without-from-str",
    "new-without-default",
    "public-try-from-field",
    "exhaustive-error-enum",
    "unmarked-builder-setter",
];

pub(super) const ABSENT: &[&str] = &[
    "parse-str-without-from-str",
    "new-without-default",
    "exhaustive-error-enum",
    "unmarked-builder-setter",
];

const LIMITS: &[&str] = &["cfg-selection", "generated-code", "macros"];

fn production_impl(run: &AnalysisRun<'_>, t: usize, i: usize) -> bool {
    let krate = &run.krates[t];
    let imp = &krate.impls[i];
    !krate.modules[imp.module].test_support
        && !imp
            .trait_members
            .iter()
            .any(|m| is_test_support(&m.meta.cfgs))
}

pub(super) fn find(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    for (t, krate) in run.krates.iter().enumerate() {
        for (d, decl) in krate.decls.iter().enumerate() {
            let owner = ItemId::decl(t, d);
            if is_test_code(run, owner) || hidden(&decl.meta) {
                continue;
            }
            for &i in &run.impls_of[t][d] {
                conversion(run, catalog, t, d, i, out);
            }
            if matches!(decl.shape, Shape::Enum(_)) && run.on_surface(owner) {
                error_enum(run, t, d, out);
            }
        }
    }
    for func in &catalog.funcs {
        let (ItemRef::Inherent(i, k), Some(d), Some(ret)) = (func.item.item, func.decl, &func.ret)
        else {
            continue;
        };
        let t = func.item.target;
        let krate = &run.krates[t];
        let member = &krate.impls[i].members[k];
        if !public_api(run, func) || func.sig.quals.iter().any(|q| q != "constexpr") {
            continue;
        }
        if func.has_receiver() {
            builder_setter(run, func, d, &member.meta, ret, out);
        } else if func.sig.where_clause.is_none() {
            constructor(run, func, d, ret, out);
        }
    }
}

/// Read the Rust trait path: the display argument in `Base::arg` adds a
/// reference to a by-value input.
fn conversion(
    run: &AnalysisRun<'_>,
    catalog: &Catalog<'_>,
    t: usize,
    d: DeclId,
    i: usize,
    out: &mut Vec<Lead>,
) {
    let imp = &run.krates[t].impls[i];
    let Some(base) = imp.trait_.as_ref().filter(|base| base.arg.is_some()) else {
        return;
    };
    let path = Ty::of(run, t, &base.text, None);
    let Some((name, args)) = path.generic() else {
        return;
    };
    let [arg] = args.as_slice() else {
        return;
    };
    if !production_impl(run, t, i) {
        return;
    }
    if name == "std::convert::TryFrom" {
        public_field(run, catalog, t, d, i, arg, out);
        return;
    }
    let reverse = match name {
        "std::convert::Into" => "From",
        "std::convert::TryInto" => "TryFrom",
        _ => return,
    };
    // A generic destination can make the reverse impl illegal.
    if arg.is_generic() {
        return;
    }
    let header = imp.header.split_whitespace().collect::<Vec<_>>().join(" ");
    let evidence =
        format!("`{header}`; `{reverse}` supplies the conversion through a blanket impl");
    out.push(
        Lead::new("explicit-into", Mode::DirectSyntax, evidence)
            .item(run, ItemId::decl(t, d))
            .at(t, imp.loc),
    );
}

/// `#[non_exhaustive]` restricts the tuple constructor, but callers can
/// still overwrite a public field on an existing value.
fn public_field(
    run: &AnalysisRun<'_>,
    catalog: &Catalog<'_>,
    t: usize,
    d: DeclId,
    i: usize,
    arg: &Ty,
    out: &mut Vec<Lead>,
) {
    let decl = &run.krates[t].decls[d];
    let owner = ItemId::decl(t, d);
    if !run.on_surface(owner)
        || !matches!(&decl.shape, Shape::Tuple(fields) if fields.len() == 1)
        || decl.arity != 0
    {
        return;
    }
    let Some(field) = catalog.fields_of(owner, None).next() else {
        return;
    };
    if field.vis == Vis::Public
        && !hidden(field.meta)
        && !is_test_support(&field.meta.cfgs)
        && &field.ty == arg
    {
        let ty = field.ty.shown();
        let bypass = if decl.meta.attrs.iter().any(|a| a == "non_exhaustive") {
            "direct mutation of `.0`"
        } else {
            "construction"
        };
        let evidence = format!(
            "`{}(pub {ty})` allows {bypass} without calling `TryFrom<{ty}>`",
            decl.name
        );
        let lead = Lead::new("public-try-from-field", Mode::Resolved, evidence);
        out.push(field.add(run, lead).at(t, run.krates[t].impls[i].loc));
    }
}

/// `List<T>` in `impl<T> List<T>` also means `Self`, but `List<u8>` need not.
fn returns_self(run: &AnalysisRun<'_>, func: &Func<'_>, d: DeclId, ret: &Ty) -> bool {
    let ItemRef::Inherent(i, _) = func.item.item else {
        return false;
    };
    let t = func.item.target;
    let [Tok::Name(name), args @ ..] = ret.0.as_slice() else {
        return false;
    };
    let owner = &run.krates[t].impls[i].self_text;
    name == "Self" && (args.is_empty() || *ret == Ty::of(run, t, owner, Some(ItemId::decl(t, d))))
}

fn constructor(run: &AnalysisRun<'_>, func: &Func<'_>, d: DeclId, ret: &Ty, out: &mut Vec<Lead>) {
    let t = func.item.target;
    let decl = &run.krates[t].decls[d];
    let (id, standard) = match func.name.as_str() {
        "new"
            if func.args.is_empty()
                && func.sig.generics.rust().is_empty()
                && returns_self(run, func, d, ret) =>
        {
            ("new-without-default", "std::default::Default")
        }
        "parse_str"
            if Ty::of(run, t, &func.sig.generics, None).0.is_empty()
                && from_str_signature(func, decl, ret) =>
        {
            ("parse-str-without-from-str", "std::str::FromStr")
        }
        _ => return,
    };
    let name = leaf(standard);
    let provides =
        |path: &str| leaf(path) == name || (name == "FromStr" && leaf(path) == "EnumString");
    let derived = decl.written_derives.iter().any(|path| provides(path))
        || decl
            .derive_refs
            .iter()
            .any(|&r| provides(&identity(run, t, r, None)));
    if derived || impls_of_trait(run, t, d, standard).any(|i| production_impl(run, t, i)) {
        return;
    }
    let evidence = format!(
        "`{}{}`; no observed `{name}` derive or impl for `{}`",
        func.name,
        func.shown(),
        decl.name
    );
    out.push(
        Lead::new(id, Mode::Resolved, evidence)
            .item(run, func.item)
            .limits(LIMITS),
    );
}

/// `FromStr` cannot borrow from the input in either `Self` or `Err`.
/// Leave generic owners and non-static borrows out.
fn from_str_signature(func: &Func<'_>, decl: &Decl, ret: &Ty) -> bool {
    let [arg] = func.args.as_slice() else {
        return false;
    };
    let Some(("std::result::Result", args)) = ret.generic() else {
        return false;
    };
    // Compared types drop lifetimes, including the one in `ParseError<'_>`.
    let lifetime = func.sig.ret.iter().flat_map(Text::rust).any(|seg| {
        matches!(seg, Seg::Plain(text) if text.split(|c| c != '\'' && !is_word(c))
            .any(|word| word.starts_with('\'') && word != "'static"))
    });
    let borrowed = ret
        .0
        .windows(2)
        .any(|pair| pair[0].code() == Some("&") && pair[1].code() != Some("'static"));
    decl.arity == 0
        && !lifetime
        && !borrowed
        && arg.ty.key() == "&std::primitive::str"
        && matches!(args.as_slice(), [value, _] if value.key() == "Self")
}

/// A type called `Error` alone says nothing about its role.
fn error_enum(run: &AnalysisRun<'_>, t: usize, d: DeclId, out: &mut Vec<Lead>) {
    let decl = &run.krates[t].decls[d];
    if decl.meta.attrs.iter().any(|a| a == "non_exhaustive") {
        return;
    }
    let written =
        impls_of_trait(run, t, d, "std::error::Error").find(|&i| production_impl(run, t, i));
    let derived = decl
        .derive_refs
        .iter()
        .any(|&r| identity(run, t, r, None) == "thiserror::Error");
    if written.is_none() && !derived {
        return;
    }
    let evidence = format!(
        "public error enum `{}` lacks `#[non_exhaustive]`; callers can match every variant",
        decl.name
    );
    let mut lead = Lead::new("exhaustive-error-enum", Mode::Resolved, evidence)
        .item(run, ItemId::decl(t, d))
        .limits(LIMITS);
    if let Some(i) = written {
        lead = lead.at(t, run.krates[t].impls[i].loc);
    }
    out.push(lead);
}

/// A consuming setter drops the updated builder if its result is ignored.
/// Either the type or the method can ask the compiler to warn.
fn builder_setter(
    run: &AnalysisRun<'_>,
    func: &Func<'_>,
    d: DeclId,
    meta: &Meta,
    ret: &Ty,
    out: &mut Vec<Lead>,
) {
    let t = func.item.target;
    let decl = &run.krates[t].decls[d];
    let marked = |m: &Meta| m.attrs.iter().any(|a| a.starts_with("must_use"));
    if !decl.name.ends_with("Builder")
        || func.sig.receiver != Receiver::Value
        || !func.sig.params.first().is_some_and(|p| {
            matches!(
                p.text.rust_visible(&run.krates[t].refs).as_str(),
                "self" | "mut self"
            )
        })
        || func.args.is_empty()
        || func.name == "build"
        || !returns_self(run, func, d, ret)
        || marked(meta)
        || marked(&decl.meta)
    {
        return;
    }
    let builds = run.members(t, d).any(|(item, m)| {
        m.name == "build"
            && matches!(item, ItemRef::Inherent(..))
            && m.vis == Vis::Public
            && !is_test_code(run, ItemId { target: t, item })
            && !hidden(&m.meta)
            && matches!(&m.kind, MemberKind::Fn(sig) if sig.receiver != Receiver::None && sig.ret.is_some())
    });
    if builds {
        let evidence = format!(
            "`{}` takes ownership and returns `Self`; neither it nor `{}` has `#[must_use]`",
            func.name, decl.name
        );
        out.push(
            Lead::new("unmarked-builder-setter", Mode::Resolved, evidence)
                .item(run, func.item)
                .limits(LIMITS),
        );
    }
}

#[cfg(test)]
#[path = "traits-tests.rs"]
mod tests;
