//! The detectors of names, attributes, placement, and visibility: words
//! left from another design, lint suppressions, test knobs, std names,
//! collisions, role names and synonyms, wrapper families, getter styles,
//! and the placement of impls and items.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use crate::access::spelled;
use crate::analysis::{AnalysisRun, ItemId, ItemRef, PathKind, is_value};
use crate::census::is_keyword;
use crate::macros;
use crate::md::leads::census::module_name;
use crate::md::leads::items::{Catalog, FnKind, Func, is_wire};
use crate::md::leads::types::{Ty, backticked, join_fmt, leaf};
use crate::md::leads::words::words;
use crate::md::leads::{Lead, Mode, Subject, module_of};
use crate::model::{
    Crate, DeclKind, FileId, ItemKind, Loc, MemberKind, Meta, ModId, Receiver, Shape, ValueRef, Vis,
};
use crate::model_body::Role;
use crate::order_graph::strongly_connected;
use crate::prelude::prelude_path;
use crate::root::TargetKind;
use crate::test_support::is_test_support;
use crate::typerefs::strip_raw;

/// The group's lead ids, in glossary order.
pub(crate) const IDS: &[&str] = &[
    "compat-shim",
    "lint-suppression",
    "test-knob",
    "prelude-name",
    "name-collision",
    "same-name-many-types",
    "same-type-many-role-names",
    "synonym-mix",
    "wrapper-name-family",
    "getter-style-mix",
    "impl-spread",
    "single-item-module",
    "pub-off-surface",
    "pub-mod-surface",
    "hidden-non-exhaustive",
    "stringly-typed",
    "module-cycle",
    "visibility-spelling",
];

/// The ids whose leads rest on what the run does not observe.
pub(crate) const ABSENT: &[&str] = &["pub-off-surface", "hidden-non-exhaustive"];

/// The whole words that name a compatibility shim.
const SHIM_WORDS: [&str; 5] = ["compat", "legacy", "old", "shim", "v2"];

/// The whole words that name a test knob.
const KNOB_WORDS: [&str; 5] = ["fake", "fixture", "mock", "override", "test"];

/// The `std` items outside the prelude whose names a crate item may
/// shadow, with their paths.
const STD_NAMES: [(&str, &str); 15] = [
    ("Arc", "std::sync::Arc"),
    ("BTreeMap", "std::collections::BTreeMap"),
    ("BTreeSet", "std::collections::BTreeSet"),
    ("Cell", "std::cell::Cell"),
    ("Cow", "std::borrow::Cow"),
    ("Duration", "std::time::Duration"),
    ("File", "std::fs::File"),
    ("HashMap", "std::collections::HashMap"),
    ("HashSet", "std::collections::HashSet"),
    ("Instant", "std::time::Instant"),
    ("Mutex", "std::sync::Mutex"),
    ("Path", "std::path::Path"),
    ("PathBuf", "std::path::PathBuf"),
    ("Rc", "std::rc::Rc"),
    ("RefCell", "std::cell::RefCell"),
];

/// The suffixes that name a wrapper's inner function.
const WRAPPER_SUFFIXES: [&str; 4] = ["_body", "_helper", "_impl", "_inner"];

/// The suffixes that name the private implementation behind a public
/// wrapper, such as `parse` over `parse_inner`. The suffixes of
/// [`WRAPPER_SUFFIXES`] but `_helper`: a `_helper` function is no private
/// half of a public wrapper, so it is never left out of the lead.
const IMPL_SUFFIXES: [&str; 3] = ["_body", "_impl", "_inner"];

/// One named node of the run, as the name detectors read it.
struct Named<'a> {
    item: ItemId,
    name: &'a str,
    /// The module that declares it: a member's is its declaration's, and a
    /// module's is its parent's.
    module: ModId,
    lints: &'a [String],
    attrs: &'a [String],
    /// Whether it is test support.
    support: bool,
    /// Whether a trait sets its name: a member of a trait impl.
    fixed: bool,
}

/// Returns every named node of the run: modules but the roots,
/// declarations, module values, declarations' own members and variants,
/// and impl members.
fn named_nodes<'a>(run: &AnalysisRun<'a>) -> Vec<Named<'a>> {
    let mut out = Vec::new();
    for (t, krate) in run.krates.iter().enumerate() {
        let at = |item| ItemId { target: t, item };
        let node =
            |item, name: &'a str, module, meta: &'a Meta, (support, fixed): (bool, bool)| Named {
                item: at(item),
                name,
                module,
                lints: &meta.lints,
                attrs: &meta.attrs,
                support: support || is_test_support(&meta.cfgs),
                fixed,
            };
        for (m, module) in krate.modules.iter().enumerate() {
            if let Some(name) = module.path.last() {
                out.push(Named {
                    item: at(ItemRef::Module(m)),
                    name,
                    module: module_of(run, at(ItemRef::Module(m))),
                    lints: &module.lints,
                    attrs: &[],
                    support: module.test_support,
                    fixed: false,
                });
            }
            for (k, item) in module.items.iter().enumerate() {
                let value = ItemRef::Value(ValueRef { module: m, item: k });
                if is_value(&item.kind) {
                    let flags = (module.test_support, false);
                    out.push(node(value, &item.name, m, &item.meta, flags));
                }
            }
        }
        for (d, decl) in krate.decls.iter().enumerate() {
            let (m, flags) = (decl.module, (decl.test_support, false));
            out.push(node(ItemRef::Decl(d), &decl.name, m, &decl.meta, flags));
            for (k, member) in decl.members.iter().enumerate() {
                out.push(node(
                    ItemRef::Own(d, k),
                    &member.name,
                    m,
                    &member.meta,
                    flags,
                ));
            }
            if let Shape::Enum(variants) = &decl.shape {
                for (k, variant) in variants.iter().enumerate() {
                    let at = ItemRef::Variant(d, k);
                    out.push(node(at, &variant.name, m, &variant.meta, flags));
                }
            }
        }
        for (i, imp) in krate.impls.iter().enumerate() {
            let decl = run.attached[t][i];
            let support = decl.is_some_and(|d| krate.decls[d].test_support);
            let m = run.impl_home(t, i);
            for (k, member) in imp.members.iter().enumerate() {
                let at = ItemRef::Inherent(i, k);
                out.push(node(at, &member.name, m, &member.meta, (support, false)));
            }
            for (k, member) in imp.trait_members.iter().enumerate() {
                let at = ItemRef::TraitImpl(i, k);
                out.push(node(at, &member.name, m, &member.meta, (support, true)));
            }
        }
    }
    out.retain(|node| !node.name.is_empty());
    out
}

/// Returns the words of a module's path, each also without a plural `s`,
/// which name what the module's items are about.
fn module_words(run: &AnalysisRun<'_>, t: usize, m: ModId) -> BTreeSet<String> {
    let segments = run.krates[t].modules[m].path.iter();
    let words = segments.flat_map(|segment| words(segment));
    let single = |word: String| [word.strip_suffix('s').unwrap_or(&word).to_owned(), word];
    words.flat_map(single).collect()
}

/// Finds the group's leads.
pub(crate) fn find(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    let nodes = named_nodes(run);
    words_of_nodes(run, catalog, &nodes, out);
    prelude_name(run, out);
    wrapper_name_family(run, catalog, out);
    getter_style_mix(run, catalog, out);
    let sites = sites(run, catalog);
    same_name_many_types(run, catalog, &sites, out);
    same_type_many_role_names(run, catalog, &sites, out);
    synonym_mix(run, catalog, out);
    stringly_typed(run, catalog, out);
    name_collision(run, out);
    for (t, krate) in run.krates.iter().enumerate() {
        impl_spread(run, t, krate, out);
        single_item_module(run, t, krate, out);
        if run.targets[t].kind == TargetKind::Lib {
            pub_off_surface(run, t, krate, out);
        }
        hidden_non_exhaustive(run, t, krate, out);
        module_cycle(run, t, krate, out);
        visibility_spelling(run, t, krate, out);
    }
}

/// Returns the first of a name's words that `set` holds.
fn word_in(name: &str, set: &[&str]) -> Option<String> {
    words(name)
        .into_iter()
        .find(|word| set.contains(&word.as_str()))
}

/// `compat-shim`, `lint-suppression`, and `test-knob`: a node marked
/// `deprecated` or named with a whole shim word, a node with an `allow`
/// lint attribute or an `expect` without a reason, and a node outside test
/// support named with a whole test word that no segment of its module's
/// path holds, since a module named for a word makes it the domain's. A
/// trait sets the names of its impls' members, so their names are not
/// read; a variant's named field counts as a node.
fn words_of_nodes(
    run: &AnalysisRun<'_>,
    catalog: &Catalog<'_>,
    nodes: &[Named<'_>],
    out: &mut Vec<Lead>,
) {
    let lead = |id, evidence| Lead::new(id, Mode::DirectSyntax, evidence);
    for node in nodes {
        let deprecated = node
            .attrs
            .iter()
            .find(|attr| attr.starts_with("deprecated"));
        let shim = word_in(node.name, &SHIM_WORDS).filter(|_| !node.fixed);
        let evidence = match (deprecated, shim) {
            (Some(attr), _) => Some(format!("`#[{attr}]`")),
            (None, Some(word)) => Some(format!("the word `{word}` in `{}`", node.name)),
            (None, None) => None,
        };
        if let Some(evidence) = evidence {
            out.push(lead("compat-shim", evidence).item(run, node.item));
        }
        let lints = suppressions(node.lints);
        if !lints.is_empty() {
            out.push(lead("lint-suppression", lints).item(run, node.item));
        }
        let knob = word_in(node.name, &KNOB_WORDS).filter(|_| !node.support && !node.fixed);
        if let Some(word) =
            knob.filter(|w| !module_words(run, node.item.target, node.module).contains(w))
        {
            let evidence = format!("the word `{word}` in `{}`", node.name);
            out.push(lead("test-knob", evidence).item(run, node.item));
        }
    }
    for field in catalog
        .fields
        .iter()
        .filter(|f| f.variant.is_some() && f.named)
    {
        if let Some(word) = word_in(&field.name, &SHIM_WORDS) {
            let evidence = format!("the word `{word}` in `{}`", field.name);
            out.push(field.add(run, lead("compat-shim", evidence)));
        }
        let ItemRef::Decl(d) = field.decl.item else {
            continue;
        };
        let decl = &run.krates[field.decl.target].decls[d];
        let knob = word_in(&field.name, &KNOB_WORDS).filter(|_| !decl.test_support);
        if let Some(word) =
            knob.filter(|w| !module_words(run, field.decl.target, decl.module).contains(w))
        {
            let evidence = format!("the word `{word}` in `{}`", field.name);
            out.push(field.add(run, lead("test-knob", evidence)));
        }
    }
    for field in catalog
        .fields
        .iter()
        .filter(|f| f.variant.is_some() || !f.named)
    {
        let lints = suppressions(&field.meta.lints);
        if !lints.is_empty() {
            out.push(field.add(run, lead("lint-suppression", lints)));
        }
    }
}

/// Returns the lint attributes that suppress a lint, formatted as evidence
/// shows them: each `allow`, and each `expect` without a reason. An `expect`
/// with a reason states why, and the compiler warns once its lint no
/// longer fires.
fn suppressions(lints: &[String]) -> String {
    let justified = |lint: &str| {
        lint.match_indices("reason").any(|(at, word)| {
            let rest = lint[at + word.len()..].trim_start();
            let quoted = rest.strip_prefix('=').map(str::trim_start);
            (quoted.and_then(|text| text.strip_prefix('"')))
                .is_some_and(|text| !text.starts_with('"'))
        })
    };
    join_fmt(
        lints.iter().filter(|lint| {
            lint.starts_with("allow(") || (lint.starts_with("expect(") && !justified(lint))
        }),
        ", ",
        |out, lint| {
            let _ = write!(out, "`#[{lint}]`");
        },
    )
}

/// Returns the `std` path an item's name shadows: a prelude type or
/// trait, or one of [`STD_NAMES`].
fn std_path(name: &str) -> Option<&'static str> {
    let prelude = prelude_path(name).filter(|path| !path.starts_with("std::primitive::"));
    prelude.or_else(|| {
        STD_NAMES
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, path)| *path)
    })
}

/// `prelude-name`: a declaration named like a prelude or common `std`
/// type or trait, or a function named `drop`. A `Result` alias of a
/// `Result` is the common convention and is left out.
fn prelude_name(run: &AnalysisRun<'_>, out: &mut Vec<Lead>) {
    for (t, krate) in run.krates.iter().enumerate() {
        for (d, decl) in krate.decls.iter().enumerate() {
            let name = strip_raw(&decl.name);
            let Some(path) = std_path(name) else {
                continue;
            };
            if let (DeclKind::Alias, Shape::Alias(target)) = (decl.kind, &decl.shape) {
                let target = Ty::of(run, t, target, None);
                if name == "Result" && target.is_result() {
                    continue;
                }
            }
            let evidence = format!("named like `{path}`");
            let at = ItemId::decl(t, d);
            out.push(Lead::new("prelude-name", Mode::DirectSyntax, evidence).item(run, at));
        }
        for (m, module) in krate.modules.iter().enumerate() {
            for (k, item) in module.items.iter().enumerate() {
                if matches!(item.kind, ItemKind::Fn(_)) && strip_raw(&item.name) == "drop" {
                    let at = ItemId {
                        target: t,
                        item: ItemRef::Value(ValueRef { module: m, item: k }),
                    };
                    let lead = Lead::new(
                        "prelude-name",
                        Mode::DirectSyntax,
                        "named like `std::mem::drop`",
                    );
                    out.push(lead.item(run, at));
                }
            }
        }
    }
}

/// `wrapper-name-family`: functions of one module, or methods of one type,
/// named `x` and `x_inner`, `x_impl`, `x_body`, `x_helper`, or `do_x`, one
/// lead per `x` with every sibling. A sibling of [`IMPL_SUFFIXES`] that is
/// less visible than `x` and that only the family is observed to call is
/// the private half of a public wrapper, a design, and is left out.
fn wrapper_name_family(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    let mut scopes: BTreeMap<(usize, bool, usize), BTreeMap<&str, Vec<&Func<'_>>>> =
        BTreeMap::new();
    for func in catalog.funcs.iter().filter(|f| f.is_own()) {
        let scope = match (func.kind, func.decl) {
            (FnKind::Inherent, Some(d)) => (func.item.target, true, d),
            (FnKind::Inherent, None) => continue,
            _ => (func.item.target, false, func.module),
        };
        let names = scopes.entry(scope).or_default();
        names.entry(func.name.as_str()).or_default().push(func);
    }
    for names in scopes.values() {
        let mut families: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for &name in names.keys() {
            let inner = WRAPPER_SUFFIXES
                .iter()
                .find_map(|suffix| name.strip_suffix(suffix));
            let base = inner
                .or_else(|| name.strip_prefix("do_"))
                .filter(|base| !base.is_empty() && names.contains_key(base));
            if let Some(base) = base {
                families.entry(base).or_default().push(name);
            }
        }
        for (base, siblings) in families {
            let bases = &names[base];
            let family: BTreeSet<ItemId> = (bases.iter())
                .chain(siblings.iter().flat_map(|name| &names[name]))
                .map(|func| func.item)
                .collect();
            let private_half = |name: &str| {
                IMPL_SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
                    && (names[name].iter()).all(|func| {
                        let inside =
                            (bases.iter()).any(|base| run.strictly_wider(base.item, func.item));
                        inside && called_within(run, func, &family)
                    })
            };
            let open: Vec<&str> = siblings.into_iter().filter(|n| !private_half(n)).collect();
            if open.is_empty() {
                continue;
            }
            let evidence = format!("`{base}` and {}", backticked(&open));
            let mut lead = Lead::new("wrapper-name-family", Mode::DirectSyntax, evidence);
            for func in bases
                .iter()
                .chain(open.iter().flat_map(|name| &names[name]))
            {
                lead = lead.item(run, func.item);
            }
            out.push(lead);
        }
    }
}

/// Tells whether a function has observed callers, every one a direct call
/// from a body of `family`.
fn called_within(run: &AnalysisRun<'_>, func: &Func<'_>, family: &BTreeSet<ItemId>) -> bool {
    let mut edges = run.edges_to(func.item).peekable();
    edges.peek().is_some()
        && edges.all(|edge| {
            let caller = run.body_items[edge.target][edge.body];
            edge.kind == PathKind::Call(Role::Call)
                && caller.is_some_and(|item| {
                    family.contains(&ItemId {
                        target: edge.target,
                        item,
                    })
                })
        })
}

/// `getter-style-mix`: one target has getters named `get_x` beside
/// getters named after the field they read: methods that take `&self`
/// alone and return a value.
fn getter_style_mix(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    let mut styles: BTreeMap<usize, (Vec<&Func<'_>>, Vec<&Func<'_>>)> = BTreeMap::new();
    for func in &catalog.funcs {
        let getter = func.kind == FnKind::Inherent
            && matches!(func.sig.receiver, Receiver::Shared(_))
            && func.args.is_empty()
            && func.ret.as_ref().is_some_and(|ret| !ret.is_unit());
        let Some(d) = func.decl.filter(|_| getter) else {
            continue;
        };
        let style = styles.entry(func.item.target).or_default();
        if func.name.len() > 4 && func.name.starts_with("get_") {
            style.0.push(func);
            continue;
        }
        let at = ItemId::decl(func.item.target, d);
        let field = catalog
            .fields_of(at, None)
            .any(|f| f.named && f.name == func.name);
        if field && func.self_fields.contains(&func.name) {
            style.1.push(func);
        }
    }
    for (prefixed, bare) in styles.into_values() {
        let (Some(first), Some(plain)) = (prefixed.first(), bare.first()) else {
            continue;
        };
        let evidence = format!(
            "{} `get_` getters, such as `{}`, beside {} named after their field, such as `{}`",
            prefixed.len(),
            first.name,
            bare.len(),
            plain.name
        );
        let mut lead = Lead::new("getter-style-mix", Mode::DirectSyntax, evidence);
        for func in &prefixed {
            lead = lead.item(run, func.item);
        }
        out.push(lead);
    }
}

/// The fewest names that share a word for `same-type-many-role-names`.
const ROLES_FROM: usize = 3;

/// The names that hold whatever a function is about, so that their types
/// differ by design.
const GENERIC_NAMES: [&str; 10] = [
    "arg", "args", "data", "input", "item", "items", "other", "output", "result", "value",
];

/// The words too common to show that names share a role.
const STOP_WORDS: [&str; 9] = [
    "and", "for", "from", "get", "has", "into", "new", "the", "with",
];

/// The parameter and field names that a `String` should not hold.
const STRINGLY: [&str; 6] = ["kind", "mode", "role", "state", "status", "type"];

/// The synonym sets of version 1: the words of each set name one role.
const SYNONYMS_V1: [&[&str]; 4] = [
    &["label", "name", "title"],
    &["body", "content", "source", "text"],
    &["class", "kind", "type"],
    &["id", "index", "key"],
];

/// The fewest files of a type's inherent impls for `impl-spread`.
const SPREAD_FROM: usize = 3;

/// One named field or parameter.
struct Site<'a> {
    target: usize,
    module: ModId,
    name: &'a str,
    /// The type it holds, as [`Ty::core`] gives it.
    core: Ty,
    /// The field, or the function, by its index in the catalog.
    of: Of,
}

#[derive(Clone, Copy)]
enum Of {
    Field(usize),
    Func(usize),
}

/// Tells whether a role's core type is one the detectors compare: no
/// generic parameter, `Self`, unit, or `impl` or `dyn` trait.
fn compared(core: &Ty) -> bool {
    !(core.is_generic() || core.is_unit() || core.is_opaque())
}

/// Returns every named field, and every named parameter of a function
/// whose signature no trait impl sets, whose core type is compared.
fn sites<'c>(run: &AnalysisRun<'_>, catalog: &'c Catalog<'_>) -> Vec<Site<'c>> {
    let mut out = Vec::new();
    for (f, field) in catalog.fields.iter().enumerate() {
        let ItemRef::Decl(d) = field.decl.item else {
            continue;
        };
        let core = field.ty.core();
        if field.named && compared(&core) {
            out.push(Site {
                target: field.decl.target,
                module: run.krates[field.decl.target].decls[d].module,
                name: &field.name,
                core,
                of: Of::Field(f),
            });
        }
    }
    for (f, func) in catalog.funcs.iter().enumerate() {
        if func.kind == FnKind::TraitImpl {
            continue;
        }
        for arg in &func.args {
            let core = arg.ty.core();
            if let (Some(name), true) = (arg.name.as_deref(), compared(&core)) {
                out.push(Site {
                    target: func.item.target,
                    module: func.module,
                    name,
                    core,
                    of: Of::Func(f),
                });
            }
        }
    }
    out
}

/// Adds a role to a lead as a subject: its field, or its function.
fn add_role(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, lead: Lead, of: Of) -> Lead {
    match of {
        Of::Field(f) => catalog.fields[f].add(run, lead),
        Of::Func(f) => lead.item(run, catalog.funcs[f].item),
    }
}

/// `same-name-many-types`: one field or parameter name, compared without
/// case and underscores, that holds two or more core types in one module,
/// one of them all `std`'s, such as a `PathBuf` beside a `String` or a
/// `u32` beside a `usize`. Two types of the run under one name are the
/// common naming of one role by its kind, a name of [`GENERIC_NAMES`] holds
/// anything, and a name that holds only errors chains them; all three are
/// left out.
fn same_name_many_types(
    run: &AnalysisRun<'_>,
    catalog: &Catalog<'_>,
    sites: &[Site<'_>],
    out: &mut Vec<Lead>,
) {
    let mut groups: BTreeMap<(usize, ModId, String), BTreeMap<&Ty, Vec<&Site<'_>>>> =
        BTreeMap::new();
    for site in sites.iter().filter(|s| !GENERIC_NAMES.contains(&s.name)) {
        let name = site.name.to_lowercase().replace('_', "");
        let types = groups.entry((site.target, site.module, name)).or_default();
        types.entry(&site.core).or_default().push(site);
    }
    let error = |ty: &&Ty| (ty.names().next()).is_some_and(|name| leaf(name).ends_with("Error"));
    for types in groups.values() {
        let std = types.keys().any(|ty| ty.is_std());
        if types.len() < 2 || !std || types.keys().all(error) {
            continue;
        }
        let Some(first) = types.values().flatten().next() else {
            continue;
        };
        let shown = join_fmt(types, ", ", |out, (ty, sites)| {
            let _ = write!(out, "`{}` in {}", ty.shown(), sites.len());
        });
        let evidence = format!("`{}` holds {shown}", first.name);
        let mut lead = Lead::new("same-name-many-types", Mode::DirectSyntax, evidence);
        for sites in types.values() {
            lead = add_role(run, catalog, lead, sites[0].of);
        }
        out.push(lead);
    }
}

/// `same-type-many-role-names`: one core type that [`ROLES_FROM`] or more
/// field or parameter names hold in one module, where those names share a
/// word of three or more letters that the type's own names do not hold;
/// the shared word is required for every type, primitives included.
fn same_type_many_role_names(
    run: &AnalysisRun<'_>,
    catalog: &Catalog<'_>,
    sites: &[Site<'_>],
    out: &mut Vec<Lead>,
) {
    let mut groups: BTreeMap<(usize, ModId, &Ty), BTreeMap<&str, &Site<'_>>> = BTreeMap::new();
    for site in sites {
        let names = groups
            .entry((site.target, site.module, &site.core))
            .or_default();
        names.entry(site.name).or_insert(site);
    }
    for ((_, _, ty), names) in groups {
        if names.len() < ROLES_FROM {
            continue;
        }
        let typed: BTreeSet<String> = ty.names().flat_map(|name| words(leaf(name))).collect();
        let mut stems: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for &name in names.keys() {
            let own: BTreeSet<String> = words(name).into_iter().collect();
            for word in own {
                let plain = !STOP_WORDS.contains(&word.as_str()) && !typed.contains(&word);
                if word.len() >= 3 && plain {
                    stems.entry(word).or_default().push(name);
                }
            }
        }
        let best = (stems.iter())
            .filter(|(_, named)| named.len() >= ROLES_FROM)
            .max_by(|a, b| a.1.len().cmp(&b.1.len()).then_with(|| b.0.cmp(a.0)));
        let Some((stem, named)) = best else {
            continue;
        };
        let evidence = format!(
            "`{}` as {}, which share `{stem}`",
            ty.shown(),
            backticked(named)
        );
        let mut lead = Lead::new("same-type-many-role-names", Mode::DirectSyntax, evidence);
        for name in named {
            lead = add_role(run, catalog, lead, names[name].of);
        }
        out.push(lead);
    }
}

/// `stringly-typed`: a `String` or `str` field or parameter named kind,
/// type, mode, status, role, or state. A wire type's field is left out,
/// since a protocol may define the strings it carries.
fn stringly_typed(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    let stringly = |name: &str, ty: &Ty| {
        STRINGLY.contains(&name.trim_end_matches('_')) && ty.base().is_string()
    };
    let fields = catalog
        .fields
        .iter()
        .filter(|f| f.named && !is_wire(run, f.decl));
    for field in fields.filter(|f| stringly(&f.name, &f.ty)) {
        let evidence = field.ty.typed(&field.name);
        out.push(field.add(
            run,
            Lead::new("stringly-typed", Mode::DirectSyntax, evidence),
        ));
    }
    for func in catalog.funcs.iter().filter(|f| f.kind != FnKind::TraitImpl) {
        let found = join_fmt(
            func.args
                .iter()
                .filter_map(|arg| Some((arg.name.as_deref()?, &arg.ty)))
                .filter(|(name, ty)| stringly(name, ty)),
            ", ",
            |out, (name, ty)| {
                let _ = write!(out, "`{name}: {}`", ty.shown());
            },
        );
        if !found.is_empty() {
            let lead = Lead::new("stringly-typed", Mode::DirectSyntax, found);
            out.push(lead.item(run, func.item));
        }
    }
}

/// Returns the words of the names a type writes that are not `std`'s.
fn type_words(ty: &Ty) -> Vec<String> {
    (ty.base().names())
        .filter(|name| !name.starts_with("std::") && !name.starts_with('$') && *name != "Self")
        .flat_map(|name| words(leaf(name)))
        .collect()
}

/// Returns the values that a node's `serde` attributes rename it to.
fn renames(meta: &Meta) -> Vec<&str> {
    let mut out = Vec::new();
    for attr in meta.attrs.iter().filter(|attr| attr.starts_with("serde")) {
        for (at, _) in attr.match_indices("rename = \"") {
            let rest = &attr[at + "rename = \"".len()..];
            out.extend(rest.split('"').next());
        }
    }
    out
}

/// Returns the synonyms of one [`SYNONYMS_V1`] set that a role mixes: a
/// word of its name, and another word of the set in its type or rename
/// that its name does not use. A keyword, such as `type`, is no identifier,
/// so a name that stands in for it, such as `kind`, mixes nothing with it.
fn mixed(name: &str, other: &[String]) -> Option<String> {
    fn pick<'a>(list: &'a [String], set: &[&str]) -> BTreeSet<&'a str> {
        list.iter()
            .map(String::as_str)
            .filter(|w| set.contains(w) && !is_keyword(w))
            .collect()
    }
    let own = words(name);
    SYNONYMS_V1.iter().find_map(|set| {
        let (named, elsewhere) = (pick(&own, set), pick(other, set));
        let mixes = !named.is_empty() && !elsewhere.is_empty() && named.is_disjoint(&elsewhere);
        mixes.then(|| join_fmt(named.union(&elsewhere), " and ", |out, w| out.push_str(w)))
    })
}

/// `synonym-mix`: fields, parameters, and functions whose names use a word
/// of one [`SYNONYMS_V1`] set while the names in their types or return
/// types, or their `serde` renames, use another word of that set, such as
/// `name: ArgLabel`. One lead per pair of words in a target names every
/// role that mixes them. A name that its type's own name holds, such as
/// `text: BodyText`, mixes nothing.
fn synonym_mix(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    let mut mixes: BTreeMap<(usize, String), Vec<(String, Of)>> = BTreeMap::new();
    for (f, field) in catalog.fields.iter().enumerate().filter(|(_, f)| f.named) {
        let mut other = type_words(&field.ty);
        let renamed = renames(field.meta);
        other.extend(renamed.iter().flat_map(|name| words(name)));
        if let Some(found) = mixed(&field.name, &other) {
            let mut site = format!("{}: {}", field.name, field.ty.shown());
            if let Some(name) = renamed.first() {
                site = format!("{site}, renamed {name}");
            }
            let roles = mixes.entry((field.decl.target, found)).or_default();
            roles.push((site, Of::Field(f)));
        }
    }
    let funcs =
        (catalog.funcs.iter().enumerate()).filter(|(_, f)| f.is_own() || f.kind == FnKind::Trait);
    for (f, func) in funcs {
        let mut sites: Vec<(String, &str, Vec<String>)> = Vec::new();
        if let Some(ret) = &func.ret {
            let site = format!("fn {} -> {}", func.name, ret.shown());
            sites.push((site, &func.name, type_words(ret)));
        }
        for arg in &func.args {
            if let Some(name) = &arg.name {
                sites.push((
                    format!("{name}: {}", arg.ty.shown()),
                    name,
                    type_words(&arg.ty),
                ));
            }
        }
        for (site, name, other) in sites {
            if let Some(found) = mixed(name, &other) {
                let roles = mixes.entry((func.item.target, found)).or_default();
                roles.push((site, Of::Func(f)));
            }
        }
    }
    for ((_, found), roles) in mixes {
        let mut shown: Vec<&str> = Vec::new();
        for (site, _) in &roles {
            if !shown.contains(&site.as_str()) {
                shown.push(site.as_str());
            }
        }
        let evidence = format!("{found}, synonyms of set v1, in {}", backticked(&shown));
        let mut lead = Lead::new("synonym-mix", Mode::DirectSyntax, evidence);
        for &(_, of) in &roles {
            lead = add_role(run, catalog, lead, of);
        }
        out.push(lead);
    }
}

/// `impl-spread`: a type whose inherent impls are in [`SPREAD_FROM`] or
/// more files.
fn impl_spread(run: &AnalysisRun<'_>, t: usize, krate: &Crate, out: &mut Vec<Lead>) {
    for (d, impls) in run.impls_of[t].iter().enumerate() {
        let inherent: Vec<usize> = (impls.iter().copied())
            .filter(|&i| krate.impls[i].trait_.is_none())
            .collect();
        let files: BTreeSet<FileId> = (inherent.iter())
            .map(|&i| krate.real_loc(krate.impls[i].loc).file)
            .collect();
        if files.len() < SPREAD_FROM {
            continue;
        }
        let rels = join_fmt(&files, ", ", |out, &f| out.push_str(&krate.files[f].rel));
        let evidence = format!("inherent impls in {} files: {rels}", files.len());
        let at = ItemId::decl(t, d);
        let mut lead = Lead::new("impl-spread", Mode::DirectSyntax, evidence).item(run, at);
        for &i in &inherent {
            lead = lead.at(t, krate.impls[i].loc);
        }
        out.push(lead);
    }
}

/// `single-item-module`: a module other than the root, outside test
/// support, that holds one item that is no re-export, or no item and only
/// impls. Its items are its declarations, functions, constants, statics,
/// extern items, macro definitions, and child modules. A module named
/// after its one item, such as `idle_reader` for `IdleReader`, is the
/// common file per type and is left out.
fn single_item_module(run: &AnalysisRun<'_>, t: usize, krate: &Crate, out: &mut Vec<Lead>) {
    let mut held: Vec<Vec<(Cow<'_, str>, &str)>> = vec![Vec::new(); krate.modules.len()];
    let mut impls = vec![0usize; krate.modules.len()];
    for decl in &krate.decls {
        held[decl.module].push((Cow::Borrowed(&decl.name), &decl.name));
    }
    for (m, module) in krate.modules.iter().enumerate() {
        for item in &module.items {
            let defines = match &item.kind {
                ItemKind::Mark(text) => macros::definition_name(text).is_some(),
                kind => is_value(kind),
            };
            if defines {
                held[m].push((Cow::Borrowed(&item.name), &item.name));
            }
        }
        if let (Some(p), Some(name)) = (krate.parent_module(m), module.path.last()) {
            held[p].push((Cow::Owned(format!("mod {name}")), name));
        }
    }
    for i in 0..krate.impls.len() {
        impls[krate.impls[i].module] += 1;
    }
    for (m, module) in krate.modules.iter().enumerate().skip(1) {
        if module.test_support {
            continue;
        }
        let own: BTreeSet<String> = module
            .path
            .last()
            .map(|name| words(name))
            .unwrap_or_default()
            .into_iter()
            .collect();
        let evidence = match (held[m].as_slice(), impls[m]) {
            ([(_, name)], _) if own.is_subset(&words(name).into_iter().collect()) => continue,
            ([(only, _)], _) => format!("holds only `{only}`"),
            ([], n) if n > 0 => format!("holds only {n} impls"),
            _ => continue,
        };
        let at = ItemId {
            target: t,
            item: ItemRef::Module(m),
        };
        out.push(Lead::new("single-item-module", Mode::DirectSyntax, evidence).item(run, at));
    }
}

/// `pub-off-surface`: a `pub` module, declaration, or module value of a
/// library, outside test support, that no public path from the crate root
/// reaches. A trait named `Sealed` is the common sealed-trait marker and is
/// left out; a re-export that a macro writes goes unseen.
fn pub_off_surface(run: &AnalysisRun<'_>, t: usize, krate: &Crate, out: &mut Vec<Lead>) {
    let mut items = Vec::new();
    for (m, module) in krate.modules.iter().enumerate().skip(1) {
        if module.vis == Vis::Public && !module.test_support {
            items.push(ItemRef::Module(m));
        }
    }
    for (d, decl) in krate.decls.iter().enumerate() {
        let sealed = decl.kind == DeclKind::Trait && strip_raw(&decl.name) == "Sealed";
        if decl.vis == Vis::Public && !decl.test_support && !sealed {
            items.push(ItemRef::Decl(d));
        }
    }
    for (m, module) in krate.modules.iter().enumerate() {
        for (k, item) in module.items.iter().enumerate() {
            let support = module.test_support || is_test_support(&item.meta.cfgs);
            if item.vis == Vis::Public && is_value(&item.kind) && !support {
                items.push(ItemRef::Value(ValueRef { module: m, item: k }));
            }
        }
    }
    for item in items {
        let at = ItemId { target: t, item };
        if !run.on_surface(at) {
            let evidence = "`pub`, but no public path from the crate root reaches it";
            let lead = Lead::new("pub-off-surface", Mode::Resolved, evidence).item(run, at);
            out.push(lead.limits(&["macros"]));
        } else if matches!(item, ItemRef::Module(_)) {
            let evidence = "`pub mod` on the surface: its `pub` items reach users by its path";
            out.push(Lead::new("pub-mod-surface", Mode::Resolved, evidence).item(run, at));
        }
    }
}

/// `hidden-non-exhaustive`: a `non_exhaustive` type or variant that is on
/// no surface, which a binary never has. Whether the package may be
/// published is shown, never taken as proof that it is.
fn hidden_non_exhaustive(run: &AnalysisRun<'_>, t: usize, krate: &Crate, out: &mut Vec<Lead>) {
    let marked = |attrs: &[String]| attrs.iter().any(|attr| attr == "non_exhaustive");
    let mut items = Vec::new();
    for (d, decl) in krate.decls.iter().enumerate() {
        if marked(&decl.meta.attrs) {
            items.push(ItemRef::Decl(d));
        }
        if let Shape::Enum(variants) = &decl.shape {
            let variants = variants
                .iter()
                .enumerate()
                .filter(|(_, v)| marked(&v.meta.attrs));
            items.extend(variants.map(|(k, _)| ItemRef::Variant(d, k)));
        }
    }
    let package = &run.packages[run.targets[t].package];
    for item in items {
        let at = ItemId { target: t, item };
        if !run.on_surface(at) {
            let evidence = format!(
                "`#[non_exhaustive]` off every surface; publish_allowed is {}",
                package.facts.publish_allowed
            );
            let lead = Lead::new("hidden-non-exhaustive", Mode::Resolved, evidence).item(run, at);
            out.push(lead.limits(&["macros"]));
        }
    }
}

/// `module-cycle`: modules of a target, none inside another, that use each
/// other's items, directly or around a longer cycle, as the module graph
/// of the observed uses shows. The lead is lexical when an edge of the
/// cycle rests only on qualified paths of the census.
fn module_cycle(run: &AnalysisRun<'_>, t: usize, krate: &Crate, out: &mut Vec<Lead>) {
    let graph = &run.graph[t];
    let n = krate.modules.len();
    let edges: Vec<BTreeSet<ModId>> = (graph.iter())
        .map(|to| to.keys().copied().collect())
        .collect();
    let nodes: Vec<ModId> = (0..n).collect();
    for mut cycle in strongly_connected(n, &edges, &nodes) {
        if cycle.len() < 2 {
            continue;
        }
        cycle.sort_unstable();
        let name = |m: ModId| krate.modules[m].path.join("::");
        let mut uses = String::new();
        let mut lexical = false;
        for &x in &cycle {
            for (&y, edge) in graph[x].iter().filter(|(y, _)| cycle.contains(y)) {
                if !uses.is_empty() {
                    uses.push_str("; ");
                }
                let _ = write!(uses, "`{}` uses `{}`", name(x), name(y));
                lexical |= !edge.resolved;
            }
        }
        let mode = if lexical {
            Mode::Lexical
        } else {
            Mode::Resolved
        };
        let mut lead = Lead::new("module-cycle", mode, uses);
        for m in cycle {
            lead = lead.item(
                run,
                ItemId {
                    target: t,
                    item: ItemRef::Module(m),
                },
            );
        }
        out.push(lead);
    }
}

/// `visibility-spelling`: a restricted visibility whose spelling says less
/// than it reaches. A `pub(super)` in a module directly under the crate
/// root reaches the whole crate, which `pub(crate)` says, and a
/// `pub(in path)` that names the declaring module, its parent, or the root
/// says what `pub(self)`, `pub(super)`, or `pub(crate)` says. A `use`
/// spells one visibility for all the names it binds, so one lead names
/// them all.
fn visibility_spelling(run: &AnalysisRun<'_>, t: usize, krate: &Crate, out: &mut Vec<Lead>) {
    const ID: &str = "visibility-spelling";
    let mut nodes: Vec<(ItemRef, Vis, ModId, Cow<'_, str>)> = Vec::new();
    let mut uses: BTreeMap<(ModId, Loc, &str), (Vis, Vec<&str>)> = BTreeMap::new();
    for (d, decl) in krate.decls.iter().enumerate() {
        nodes.push((
            ItemRef::Decl(d),
            decl.vis,
            decl.module,
            Cow::Borrowed(&decl.meta.vis),
        ));
        for (k, member) in decl.members.iter().enumerate() {
            if matches!(member.kind, MemberKind::Field(_)) {
                nodes.push((
                    ItemRef::Own(d, k),
                    member.vis,
                    decl.module,
                    Cow::Borrowed(&member.meta.vis),
                ));
            }
        }
    }
    for (m, module) in krate.modules.iter().enumerate() {
        if let (Some(parent), Vis::Super | Vis::In(_)) = (module.parent, module.vis) {
            let spelled = spelled(krate, module.vis);
            nodes.push((ItemRef::Module(m), module.vis, parent, spelled));
        }
        for (k, item) in module.items.iter().enumerate() {
            if matches!(item.kind, ItemKind::Reexport { .. }) {
                let names = uses.entry((m, item.loc, item.meta.vis.as_str()));
                names.or_insert((item.vis, Vec::new())).1.push(&item.name);
            } else {
                let at = ItemRef::Value(ValueRef { module: m, item: k });
                nodes.push((at, item.vis, m, Cow::Borrowed(&item.meta.vis)));
            }
        }
    }
    for (i, imp) in krate.impls.iter().enumerate() {
        for (k, member) in imp.members.iter().enumerate() {
            nodes.push((
                ItemRef::Inherent(i, k),
                member.vis,
                imp.module,
                Cow::Borrowed(&member.meta.vis),
            ));
        }
    }
    for (item, vis, from, spelled) in nodes {
        if let Some(evidence) = spelling_evidence(run, t, krate, vis, from, &spelled) {
            let at = ItemId { target: t, item };
            out.push(Lead::new(ID, Mode::DirectSyntax, evidence).item(run, at));
        }
    }
    for ((m, loc, spelled), (vis, names)) in uses {
        let Some(evidence) = spelling_evidence(run, t, krate, vis, m, spelled) else {
            continue;
        };
        let mut lead = Lead::new(ID, Mode::DirectSyntax, evidence);
        for name in names {
            let mut path = krate.modules[m].path.clone();
            path.push(name.to_owned());
            lead.subjects.push(Subject {
                target: t,
                module: m,
                path,
            });
        }
        out.push(lead.at(t, loc));
    }
}

/// Returns the evidence of a visibility `vis`, spelled `spelled` in module
/// `from`, whose spelling says less than it reaches; `None` when the
/// spelling says what it reaches.
fn spelling_evidence(
    run: &AnalysisRun<'_>,
    t: usize,
    krate: &Crate,
    vis: Vis,
    from: ModId,
    spelled: &str,
) -> Option<String> {
    let parent = krate.parent_module(from);
    let canonical = match vis {
        Vis::Super if parent == Some(0) => "pub(crate)",
        Vis::In(m) if m == from => "pub(self)",
        Vis::In(m) if Some(m) == parent => "pub(super)",
        Vis::In(0) => "pub(crate)",
        _ => return None,
    };
    Some(format!(
        "`{spelled}` in `{}` reaches what `{canonical}` says",
        module_name(run, t, from)
    ))
}

/// Returns the functions that module `p` of a crate holds or re-exports
/// under `name`.
fn functions_named(krate: &Crate, p: ModId, name: &str) -> Vec<ValueRef> {
    let mut out = Vec::new();
    for (k, item) in krate.modules[p].items.iter().enumerate() {
        if strip_raw(&item.name) != name {
            continue;
        }
        let at = match &item.kind {
            ItemKind::Fn(_) => Some(ValueRef { module: p, item: k }),
            ItemKind::Reexport { text, .. } => {
                text.refs().next().and_then(|r| krate.refs[r].value())
            }
            _ => None,
        };
        let function = at.filter(|at| {
            matches!(
                krate.modules[at.module].items[at.item].kind,
                ItemKind::Fn(_)
            )
        });
        out.extend(function);
    }
    out
}

/// `name-collision`: one path that names both a module and a function, the
/// function beside the module in its parent or re-exported there, or one
/// name in one target for two or more kinds of type or trait.
fn name_collision(run: &AnalysisRun<'_>, out: &mut Vec<Lead>) {
    const ID: &str = "name-collision";
    for (t, krate) in run.krates.iter().enumerate() {
        let at = |item| ItemId { target: t, item };
        for (m, module) in krate.modules.iter().enumerate() {
            let (Some(name), Some(p)) = (module.path.last(), krate.parent_module(m)) else {
                continue;
            };
            let name = strip_raw(name);
            let functions = functions_named(krate, p, name);
            if functions.is_empty() {
                continue;
            }
            let parent = &krate.modules[p].path;
            let place = if parent.is_empty() {
                Cow::Borrowed("the crate root")
            } else {
                Cow::Owned(format!("`{}`", parent.join("::")))
            };
            let evidence = format!("`{name}` names a module and a function in {place}");
            let mut lead =
                Lead::new(ID, Mode::DirectSyntax, evidence).item(run, at(ItemRef::Module(m)));
            for function in functions {
                lead = lead.item(run, at(ItemRef::Value(function)));
            }
            out.push(lead);
        }
        let mut types: BTreeMap<&str, Vec<(&str, usize)>> = BTreeMap::new();
        for (d, decl) in krate.decls.iter().enumerate() {
            let kind = match decl.kind {
                DeclKind::Struct => "struct",
                DeclKind::Enum => "enum",
                DeclKind::Union => "union",
                DeclKind::Trait => "trait",
                DeclKind::TraitAlias => "trait alias",
                DeclKind::Alias => "type alias",
            };
            types
                .entry(strip_raw(&decl.name))
                .or_default()
                .push((kind, d));
        }
        for (name, decls) in types {
            let kinds: BTreeSet<&str> = decls.iter().map(|(kind, _)| *kind).collect();
            if kinds.len() < 2 {
                continue;
            }
            let shown = join_fmt(kinds, " and a ", String::push_str);
            let evidence = format!("`{name}` names a {shown}");
            let mut lead = Lead::new(ID, Mode::DirectSyntax, evidence);
            for (_, d) in decls {
                lead = lead.item(run, at(ItemRef::Decl(d)));
            }
            out.push(lead);
        }
    }
}

#[cfg(test)]
#[path = "names-tests.rs"]
mod tests;
