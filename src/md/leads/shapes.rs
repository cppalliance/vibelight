//! The detectors of signatures, shapes, and impls: what types' fields,
//! variants, impls, and functions show about their state, their twins,
//! their traits, and their parameters.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use crate::access::{covers, narrowed};
use crate::analysis::{AnalysisRun, ItemId, ItemRef, PathKind, Use, UseKind};
use crate::census::Context;
use crate::md::leads::items::{
    Catalog, Field, FnKind, Func, escapes, impls_of_trait, is_deserialize, is_seam, is_wire,
    trait_of,
};
use crate::md::leads::types::{
    Tok, Ty, backticked, is_collection_toks, item_name, join_fmt, leaf, primitive_name,
    primitive_toks, push_join_fmt, render_toks,
};
use crate::md::leads::words::words;
use crate::md::leads::{Lead, Mode};
use crate::model::{
    Decl, DeclId, DeclKind, FileId, MemberKind, ModId, Shape, VariantFields, Vis, name_order,
};
use crate::model_body::{Role, Root, Single};
use crate::typerefs::strip_raw;

/// The fewest variants of a `uniform-payload` enum; two variants of one
/// payload are the common pair of states, such as found and missing.
const UNIFORM_FROM: usize = 3;

/// The words of a field that holds a text a span measures, beside the
/// string types that may hold one.
const TEXT_WORDS: [&str; 4] = ["body", "content", "source", "text"];

/// The words of a string field that holds no source text, such as a
/// message about it or a name in it.
const LABEL_WORDS: [&str; 7] = [
    "description",
    "label",
    "message",
    "msg",
    "name",
    "reason",
    "title",
];

/// The group's lead ids, in glossary order.
pub(crate) const IDS: &[&str] = &[
    "option-as-flag",
    "contained-shape",
    "derived-field",
    "drop-option",
    "fallible-accessor",
    "direct-field-clusters",
    "option-shaped-enum",
    "same-shape",
    "generic-twin",
    "mirror-enum",
    "contained-enum",
    "near-mirror-enum",
    "field-and-accessor",
    "redundant-constructor",
    "inverse-pair",
    "spelling-table",
    "same-signature",
    "cross-crate-duplicate",
    "direct-impl-field-split",
    "param-clump",
    "tuple-return",
    "out-param-cursor",
    "same-type-params",
    "underscore-param",
    "error-family",
    "uniform-payload",
    "single-variant-enum",
    "one-observed-trait-impl",
    "thin-wrapper-one-observed-user",
    "manual-serde",
];

/// The ids whose leads rest on what the run does not observe.
pub(crate) const ABSENT: &[&str] = &["one-observed-trait-impl", "thin-wrapper-one-observed-user"];

/// Finds the group's leads.
pub(crate) fn find(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    option_as_flag(run, catalog, out);
    derived_field(run, catalog, out);
    drop_option(run, catalog, out);
    fallible_accessor(run, catalog, out);
    field_and_accessor(run, catalog, out);
    enum_shapes(run, catalog, out);
    same_shape(run, catalog, out);
    contained_shape(run, catalog, out);
    generic_twin(run, catalog, out);
    mirror_enum(run, catalog, out);
    cross_crate_duplicate(run, catalog, out);
    same_signature(run, catalog, out);
    let mut merged: BTreeMap<BTreeSet<String>, Vec<ItemId>> = BTreeMap::new();
    for (names, enums) in name_sets(run) {
        let names: BTreeSet<String> = names.into_iter().collect();
        if names.len() >= SHARED_FROM {
            merged.entry(names).or_default().extend(enums);
        }
    }
    let sets: Vec<NameSet> = (merged.into_iter())
        .map(|(names, mut enums)| {
            enums.sort();
            NameSet { names, enums }
        })
        .collect();
    let mut index: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (s, set) in sets.iter().enumerate() {
        for name in &set.names {
            index.entry(name.as_str()).or_default().push(s);
        }
    }
    let reported = contained_enum(run, &sets, &index, out);
    near_mirror_enum(run, &sets, &index, &reported, out);
    let mut methods: Methods<'_, '_> = BTreeMap::new();
    for func in &catalog.funcs {
        if let (FnKind::Inherent, Some(d)) = (func.kind, func.decl) {
            let at = ItemId::decl(func.item.target, d);
            methods.entry(at).or_default().push(func);
        }
    }
    direct_field_clusters(run, catalog, &methods, out);
    direct_impl_field_split(run, catalog, &methods, out);
    redundant_constructor(run, &methods, out);
    inverse_pair(run, catalog, out);
    spelling_table(run, catalog, out);
    manual_serde(run, out);
    one_observed_trait_impl(run, out);
    thin_wrapper(run, catalog, out);
    error_family(run, out);
    param_clump(run, catalog, out);
    for func in catalog.funcs.iter().filter(|f| f.kind != FnKind::TraitImpl) {
        tuple_return(run, func, out);
        out_param_cursor(run, func, out);
        same_type_params(run, func, out);
        if func.is_own() {
            underscore_param(run, func, out);
        }
    }
}

/// Tells whether a type is `Option<()>` or `Option<bool>`.
fn is_flag(ty: &Ty) -> bool {
    ty.option()
        .is_some_and(|inner| inner.is_unit() || inner.is_bool())
}

/// `option-as-flag`: an `Option<()>` or `Option<bool>` field, parameter,
/// or return type. A wire type's field is left out, since an optional
/// boolean on the wire is the common way to say a flag was not sent.
fn option_as_flag(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    const ID: &str = "option-as-flag";
    for field in catalog
        .fields
        .iter()
        .filter(|f| is_flag(&f.ty) && !is_wire(run, f.decl))
    {
        let evidence = field.ty.typed(&field.name);
        out.push(field.add(run, Lead::new(ID, Mode::DirectSyntax, evidence)));
    }
    for func in catalog.funcs.iter().filter(|f| f.is_own()) {
        let mut seen = join_fmt(
            func.args.iter().filter(|arg| is_flag(&arg.ty)),
            ", ",
            |out, arg| {
                let name = arg.name.as_deref().unwrap_or("_");
                let _ = write!(out, "`{name}: {}`", arg.ty.shown());
            },
        );
        if let Some(ret) = func.ret.as_ref().filter(|ret| is_flag(ret)) {
            if !seen.is_empty() {
                seen.push_str(", ");
            }
            let _ = write!(seen, "returns `{}`", ret.shown());
        }
        if !seen.is_empty() {
            let lead = Lead::new(ID, Mode::DirectSyntax, seen);
            out.push(lead.item(run, func.item));
        }
    }
}

/// Returns a lowercase name and its singular.
fn stems(name: &str) -> [String; 2] {
    let lower = name.to_lowercase();
    let single = lower.strip_suffix('s').unwrap_or(&lower).to_owned();
    [lower, single]
}

/// Tells whether a field holds a text that a span may measure: a field
/// named with one of [`TEXT_WORDS`], or a `String`, `str`, `Arc<str>`,
/// `Rc<str>`, or `Cow<str>` field that none of [`LABEL_WORDS`] names.
fn holds_text(field: &Field<'_>) -> bool {
    let named = |set: &[&str]| words(&field.name).iter().any(|w| set.contains(&w.as_str()));
    let ty = field.ty.deref();
    let shared = ty.generic().is_some_and(|(head, args)| {
        matches!(leaf(head), "Arc" | "Cow" | "Rc")
            && matches!(args.as_slice(), [only] if only.is_string())
    });
    named(&TEXT_WORDS) || ((ty.is_string() || shared) && !named(&LABEL_WORDS))
}

/// `derived-field`: a span or range field beside a line, column, or offset
/// field, in one struct, union, or variant that also holds a text the
/// span measures, since without the text the position cannot be computed;
/// or a collection field beside a count, length, or `is_` field of the
/// same stem.
fn derived_field(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    for owned in catalog
        .fields
        .chunk_by(|a, b| (a.decl, a.variant) == (b.decl, b.variant))
    {
        let fields: Vec<&Field<'_>> = owned.iter().filter(|f| f.named).collect();
        let has =
            |f: &Field<'_>, set: &[&str]| words(&f.name).iter().any(|w| set.contains(&w.as_str()));
        let mut found: Vec<(Vec<&Field<'_>>, String)> = Vec::new();
        let spans: Vec<&Field<'_>> = fields
            .iter()
            .copied()
            .filter(|f| has(f, &["span", "range"]))
            .collect();
        let places: Vec<&Field<'_>> = (fields.iter().copied())
            .filter(|f| has(f, &["line", "column", "offset"]))
            .collect();
        let text = fields.iter().any(|f| holds_text(f));
        if !spans.is_empty() && !places.is_empty() && text {
            let evidence = format!(
                "{} beside {}",
                backticked(spans.iter().map(|f| f.name.as_str())),
                backticked(places.iter().map(|f| f.name.as_str()))
            );
            found.push((spans.into_iter().chain(places).collect(), evidence));
        }
        for &held in fields
            .iter()
            .filter(|f| is_collection_toks(f.ty.deref_toks()))
        {
            let held_stems = stems(&held.name);
            let shares = |other: &str| stems(other).iter().any(|s| held_stems.contains(s));
            for &other in fields.iter().filter(|f| f.name != held.name) {
                let name = other.name.as_str();
                let counted = (name
                    .strip_suffix("_len")
                    .or_else(|| name.strip_suffix("_count")))
                .is_some_and(shares);
                let flagged = name
                    .strip_prefix("is_")
                    .is_some_and(|rest| words(rest).iter().any(|w| shares(w)));
                if counted || flagged {
                    let evidence = format!("`{}` beside `{}`", held.name, other.name);
                    found.push((vec![held, other], evidence));
                }
            }
        }
        for (fields, evidence) in found {
            let mut lead = Lead::new("derived-field", Mode::DirectSyntax, evidence);
            for field in fields {
                lead = field.add(run, lead);
            }
            out.push(lead);
        }
    }
}

/// `drop-option`: the `Option` fields of a type with a `Drop` impl.
fn drop_option(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    for (t, krate) in run.krates.iter().enumerate() {
        for d in 0..krate.decls.len() {
            let Some(drop) = impls_of_trait(run, t, d, "std::ops::Drop").next() else {
                continue;
            };
            let at = ItemId::decl(t, d);
            let options: Vec<&Field<'_>> = (catalog.fields_of(at, None))
                .filter(|f| f.ty.option().is_some())
                .collect();
            if options.is_empty() {
                continue;
            }
            let shown = join_fmt(&options, ", ", |out, f| {
                let _ = write!(out, "`{}: {}`", f.name, f.ty.shown());
            });
            let evidence = format!("a Drop impl beside {shown}");
            let mut lead = Lead::new("drop-option", Mode::DirectSyntax, evidence);
            lead = lead.at(t, krate.impls[drop].loc);
            for field in options {
                lead = field.add(run, lead);
            }
            out.push(lead);
        }
    }
}

/// Tells whether a member of declaration `decl` calls `take` on its field
/// `field` through `self`.
fn taken(run: &AnalysisRun<'_>, decl: ItemId, field: &str) -> bool {
    let ItemRef::Decl(d) = decl.item else {
        return false;
    };
    let t = decl.target;
    run.members(t, d).any(|(item, _)| {
        let body = run.body_of(ItemId { target: t, item });
        body.is_some_and(|b| {
            run.krates[t].bodies[b].facts.chains.iter().any(|chain| {
                matches!(&chain.root, Root::Field(name) if name == field)
                    && chain.methods.first().is_some_and(|m| m == "take")
            })
        })
    })
}

/// `fallible-accessor`: a method of no parameter besides `self` that
/// returns an `Option` or a `Result` and reaches only one field through
/// `self`, an `Option`. An `Option` accessor counts only when its type has
/// a `Drop` impl or a member takes the field, since an optional field with
/// an optional getter is common.
fn fallible_accessor(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    for func in catalog.funcs.iter().filter(|f| f.args.is_empty()) {
        let (FnKind::Inherent, Some(d), [field], Some(ret)) =
            (func.kind, func.decl, func.self_fields, &func.ret)
        else {
            continue;
        };
        let result = ret.is_result();
        if !result && ret.option().is_none() {
            continue;
        }
        let t = func.item.target;
        let at = ItemId::decl(t, d);
        let held = catalog
            .fields_of(at, None)
            .find(|f| f.named && f.name == *field);
        let Some(held) = held.filter(|f| f.ty.option().is_some()) else {
            continue;
        };
        let why = if result {
            "it returns a Result"
        } else if impls_of_trait(run, t, d, "std::ops::Drop").next().is_some() {
            "its type has a Drop impl"
        } else if taken(run, at, field) {
            "a method takes the field"
        } else {
            continue;
        };
        let evidence = format!(
            "`{}` reaches only `{}: {}`, and {why}",
            func.name,
            held.name,
            held.ty.shown()
        );
        let lead = Lead::new("fallible-accessor", Mode::DirectSyntax, evidence);
        out.push(held.add(run, lead.item(run, func.item)));
    }
}

/// `field-and-accessor`: a field that is not private beside a method that
/// reaches only that field and is named after it, or `get_` and its name,
/// when the field can be named from everywhere the method can. A narrower
/// field behind a wider getter is the common read-only view.
fn field_and_accessor(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    for func in &catalog.funcs {
        let (FnKind::Inherent, Some(d), [read]) = (func.kind, func.decl, func.self_fields) else {
            continue;
        };
        let named = func.name == *read || func.name.strip_prefix("get_") == Some(read.as_str());
        if !named || !func.args.is_empty() || !func.has_receiver() || func.ret.is_none() {
            continue;
        }
        let at = ItemId::decl(func.item.target, d);
        let krate = &run.krates[at.target];
        let method = run.access_of(func.item);
        let field_reach = |vis: Vis| {
            (run.access_of(at)).and_then(|base| narrowed(krate, base, vis, krate.decls[d].module))
        };
        let field = (catalog.fields_of(at, None)).find(|f| {
            let reach = field_reach(f.vis);
            let covered = matches!((reach, method), (Some(a), Some(b)) if covers(krate, a, b));
            f.named && f.name == *read && f.vis != Vis::Private && covered
        });
        if let Some(field) = field {
            let evidence = format!("`{} {}` and `fn {}`", field.meta.vis, field.name, func.name);
            let lead = Lead::new("field-and-accessor", Mode::DirectSyntax, evidence);
            out.push(field.add(run, lead.item(run, func.item)));
        }
    }
}

/// Tells whether declaration `d` of target `t` is an error type: it
/// derives an `Error`, such as `thiserror`'s, or implements
/// `std::error::Error`.
fn is_error_type(run: &AnalysisRun<'_>, t: usize, d: DeclId) -> bool {
    let derived = (run.krates[t].decls[d].written_derives.iter()).any(|name| leaf(name) == "Error");
    derived
        || impls_of_trait(run, t, d, "std::error::Error")
            .next()
            .is_some()
}

/// `single-variant-enum`, `option-shaped-enum`, and `uniform-payload`: an
/// enum of one variant; of one unit variant and one variant of one value;
/// and of [`UNIFORM_FROM`] or more variants that all carry the same
/// payload, unless it is an error type, whose variants name failures that
/// carry what failed.
fn enum_shapes(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    for (t, krate) in run.krates.iter().enumerate() {
        for (d, decl) in krate.decls.iter().enumerate() {
            let Shape::Enum(variants) = &decl.shape else {
                continue;
            };
            let at = ItemId::decl(t, d);
            let payload = |v: usize| {
                catalog
                    .fields_of(at, Some(v))
                    .map(|f| (if f.named { f.name.as_str() } else { "" }, f.ty.key()))
            };
            let shown = |v: usize| -> String {
                join_fmt(catalog.fields_of(at, Some(v)), ", ", |out, f| {
                    out.push_str(&f.ty.shown());
                })
            };
            let lead = |id, evidence| Lead::new(id, Mode::DirectSyntax, evidence).item(run, at);
            if let [only] = variants.as_slice() {
                out.push(lead(
                    "single-variant-enum",
                    format!("one variant, `{}`", only.name),
                ));
                continue;
            }
            let one = |fields: &VariantFields| match fields {
                VariantFields::Tuple(params) | VariantFields::Named(params) => params.len() == 1,
                VariantFields::Unit => false,
            };
            if let [a, b] = variants.as_slice() {
                let pair = match (&a.fields, &b.fields) {
                    (VariantFields::Unit, fields) if one(fields) => Some((a, 1)),
                    (fields, VariantFields::Unit) if one(fields) => Some((b, 0)),
                    _ => None,
                };
                if let Some((unit, value)) = pair {
                    let evidence = format!(
                        "`{}` beside `{}({})`",
                        unit.name,
                        variants[value].name,
                        shown(value)
                    );
                    out.push(lead("option-shaped-enum", evidence));
                }
            }
            if variants.len() >= UNIFORM_FROM
                && payload(0).next().is_some()
                && (1..variants.len()).all(|v| payload(v).eq(payload(0)))
                && !is_error_type(run, t, d)
            {
                let evidence = format!("every variant carries `({})`", shown(0));
                out.push(lead("uniform-payload", evidence));
            }
        }
    }
}

/// The fewest fields a shape has for `contained-shape`.
const CONTAINED_FROM: usize = 3;

/// The fewest inherent methods each of two generic twins has, and the
/// fewest of them whose signatures match.
const TWIN_METHODS: usize = 3;

/// The fewest variants an enum has for `mirror-enum`.
const MIRROR_FROM: usize = 2;

/// The most items of the run with one name for `cross-crate-duplicate` to
/// call the name uncommon.
const UNCOMMON: usize = 3;

/// Returns the shape that declarations of one kind share: the kind's label
/// and one entry per variant in order, or per field sorted by name, each
/// type as `render` writes it; `None` for fewer than two entries. Docs never
/// count.
fn shape(
    catalog: &Catalog<'_>,
    at: ItemId,
    decl: &Decl,
    render: fn(&Ty) -> String,
) -> Option<(&'static str, Vec<String>)> {
    let entry = |f: &Field<'_>| {
        if f.named {
            format!("{}: {}", f.name, render(&f.ty))
        } else {
            render(&f.ty)
        }
    };
    let (kind, entries) = match (decl.kind, &decl.shape) {
        (DeclKind::Enum, Shape::Enum(variants)) => {
            let entries = variants.iter().enumerate().map(|(v, variant)| {
                let mut fields = catalog.fields_of(at, Some(v)).peekable();
                let Some(first) = fields.peek().copied() else {
                    return variant.name.clone();
                };
                let list = join_fmt(fields, ", ", |out, f| {
                    if f.named {
                        let _ = write!(out, "{}: {}", f.name, render(&f.ty));
                    } else {
                        out.push_str(&render(&f.ty));
                    }
                });
                if first.named {
                    format!("{} {{ {list} }}", variant.name)
                } else {
                    format!("{}({list})", variant.name)
                }
            });
            ("enums", entries.collect())
        }
        (DeclKind::Struct | DeclKind::Union, Shape::Named) => {
            let mut fields: Vec<String> = catalog.fields_of(at, None).map(entry).collect();
            fields.sort_by(|a, b| name_order(a, b));
            let kind = if decl.kind == DeclKind::Union {
                "unions"
            } else {
                "structs"
            };
            (kind, fields)
        }
        (DeclKind::Struct, Shape::Tuple(_)) => (
            "tuple structs",
            catalog.fields_of(at, None).map(entry).collect(),
        ),
        _ => return None,
    };
    (entries.len() > 1).then_some((kind, entries))
}

/// `same-shape`: declarations of one kind in one target whose variants, in
/// order, or whose fields have the same names and types.
fn same_shape(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    let mut groups: BTreeMap<(usize, &str, Vec<String>), Vec<ItemId>> = BTreeMap::new();
    for (t, krate) in run.krates.iter().enumerate() {
        for (d, decl) in krate.decls.iter().enumerate() {
            let at = ItemId::decl(t, d);
            if let Some((kind, entries)) = shape(catalog, at, decl, Ty::key) {
                groups.entry((t, kind, entries)).or_default().push(at);
            }
        }
    }
    for ((_, kind, entries), decls) in groups {
        if decls.len() < 2 {
            continue;
        }
        let noun = if kind == "enums" {
            "variants"
        } else {
            "fields"
        };
        let evidence = format!("{kind} with the same {} {noun}", entries.len());
        let mut lead = Lead::new("same-shape", Mode::DirectSyntax, evidence);
        for at in decls {
            lead = lead.item(run, at);
        }
        out.push(lead);
    }
}

/// Returns a shape's owner: its declaration, or the variant of it.
fn owner(decl: ItemId, variant: Option<usize>) -> ItemId {
    match (variant, decl.item) {
        (Some(v), ItemRef::Decl(d)) => ItemId {
            target: decl.target,
            item: ItemRef::Variant(d, v),
        },
        _ => decl,
    }
}

/// Returns an owner's name: a declaration's, or `Enum::Variant`.
fn owner_name(run: &AnalysisRun<'_>, item: ItemId) -> String {
    let path = run.path(item);
    let keep = if matches!(item.item, ItemRef::Variant(..)) {
        2
    } else {
        1
    };
    path[path.len().saturating_sub(keep)..].join("::")
}

/// A struct, union, or variant whose fields all have names, as
/// `contained-shape` compares it: each field's name and type.
struct Held<'c> {
    decl: ItemId,
    variant: Option<usize>,
    fields: BTreeSet<(&'c str, String)>,
}

/// `contained-shape`: a struct, union, or named variant payload of at
/// least [`CONTAINED_FROM`] fields whose every field, by name and type, is
/// a field of another one in its target, one lead with every one that
/// holds it. Two structs with the same fields are `same-shape`'s.
fn contained_shape(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    let mut shapes: Vec<Held<'_>> = Vec::new();
    for group in catalog
        .fields
        .chunk_by(|a, b| (a.decl, a.variant) == (b.decl, b.variant))
    {
        if group.iter().all(|f| f.named) {
            shapes.push(Held {
                decl: group[0].decl,
                variant: group[0].variant,
                fields: group
                    .iter()
                    .map(|f| (f.name.as_str(), f.ty.key()))
                    .collect(),
            });
        }
    }
    let mut index: BTreeMap<&(&str, String), Vec<usize>> = BTreeMap::new();
    for (s, shape) in shapes.iter().enumerate() {
        for field in &shape.fields {
            index.entry(field).or_default().push(s);
        }
    }
    let kind = |decl: ItemId| match decl.item {
        ItemRef::Decl(d) => Some(run.krates[decl.target].decls[d].kind),
        _ => None,
    };
    for (s, shape) in shapes.iter().enumerate() {
        let fields = &shape.fields;
        let Some(first) = fields
            .iter()
            .next()
            .filter(|_| fields.len() >= CONTAINED_FROM)
        else {
            continue;
        };
        let mut bigs = Vec::new();
        for &o in &index[first] {
            let other = &shapes[o];
            if o == s || other.decl.target != shape.decl.target || !fields.is_subset(&other.fields)
            {
                continue;
            }
            let equal = fields.len() == other.fields.len();
            let structs = shape.variant.is_none() && other.variant.is_none();
            if equal && (o < s || (structs && kind(shape.decl) == kind(other.decl))) {
                continue;
            }
            bigs.push(owner(other.decl, other.variant));
        }
        if bigs.is_empty() {
            continue;
        }
        let small = owner(shape.decl, shape.variant);
        let names = join_fmt(fields, ", ", |out, (name, _)| out.push_str(name));
        let holders = backticked(bigs.iter().map(|&big| owner_name(run, big)));
        let verb = if bigs.len() == 1 { "holds" } else { "hold" };
        let held = owner_name(run, small);
        let evidence = format!("{holders} {verb} every field of `{held}`: {names}");
        let lead = Lead::new("contained-shape", Mode::DirectSyntax, evidence).item(run, small);
        out.push(bigs.into_iter().fold(lead, |lead, big| lead.item(run, big)));
    }
}

/// One struct as `generic-twin` compares it: its fields' types, its
/// inherent methods' signatures, and the traits it implements, with each
/// name that starts with its own, such as its iterator's, as `Self` and the
/// rest of the name.
struct Twin<'c> {
    at: ItemId,
    fields: Vec<Ty>,
    methods: BTreeMap<&'c str, Ty>,
    traits: BTreeSet<String>,
}

/// Returns a type with each name of the run that starts with `own` and a
/// capital after it written as `Self` and the rest of the name.
fn selfish(ty: &Ty, own: &str) -> Ty {
    let tok = |tok: &Tok| match tok {
        Tok::Name(name) if name.starts_with('#') => match leaf(name).strip_prefix(own) {
            Some(rest) if rest.starts_with(char::is_uppercase) => Tok::Name(format!("Self{rest}")),
            _ => tok.clone(),
        },
        _ => tok.clone(),
    };
    Ty(ty.0.iter().map(tok).collect())
}

/// Returns the structs of target `t` with at least [`TWIN_METHODS`]
/// inherent methods.
fn twins<'c>(run: &AnalysisRun<'_>, catalog: &'c Catalog<'_>, t: usize) -> Vec<Twin<'c>> {
    let mut methods: BTreeMap<DeclId, Vec<&Func<'_>>> = BTreeMap::new();
    for func in &catalog.funcs {
        if let (FnKind::Inherent, Some(d), true) = (func.kind, func.decl, func.item.target == t) {
            methods.entry(d).or_default().push(func);
        }
    }
    let krate = &run.krates[t];
    let mut out = Vec::new();
    for (d, funcs) in methods {
        let decl = &krate.decls[d];
        if decl.kind != DeclKind::Struct || funcs.len() < TWIN_METHODS {
            continue;
        }
        let at = ItemId::decl(t, d);
        let name = strip_raw(&decl.name);
        let fields: Vec<Ty> = catalog
            .fields_of(at, None)
            .map(|f| selfish(&f.ty, name))
            .collect();
        if fields.is_empty() {
            continue;
        }
        let methods = (funcs.iter())
            .map(|f| (f.name.as_str(), selfish(&f.signature(run), name)))
            .collect();
        let traits = run.impls_of[t][d]
            .iter()
            .filter_map(|&i| trait_of(run, t, i));
        let traits = traits.map(|name| leaf(&name).to_owned()).collect();
        out.push(Twin {
            at,
            fields,
            methods,
            traits,
        });
    }
    out
}

/// `generic-twin`: two structs of one target that are the same after one
/// name in a generic field type of the first is replaced by another name:
/// their fields, but for at most one, and at least [`TWIN_METHODS`]
/// methods of one name and signature, one of which writes the replaced
/// name or a name that starts with its struct's.
fn generic_twin(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    for t in 0..run.krates.len() {
        let twins = twins(run, catalog, t);
        let mut holes: BTreeMap<Vec<Tok>, Vec<(usize, &str)>> = BTreeMap::new();
        for (w, twin) in twins.iter().enumerate() {
            for ty in twin.fields.iter().filter(|ty| ty.generic().is_some()) {
                for (p, tok) in ty.0.iter().enumerate().skip(1) {
                    let Tok::Name(name) = tok else {
                        continue;
                    };
                    if primitive_name(name).is_none() {
                        let mut skeleton = ty.0.clone();
                        skeleton[p] = Tok::Code("_".to_owned());
                        holes.entry(skeleton).or_default().push((w, name.as_str()));
                    }
                }
            }
        }
        let mut seen = BTreeSet::new();
        for (skeleton, list) in &holes {
            for (i, &(a, x)) in list.iter().enumerate() {
                for &(b, y) in &list[i + 1..] {
                    if a == b || x == y || seen.contains(&(a, b)) {
                        continue;
                    }
                    if let Some(evidence) = twin_evidence(&twins[a], &twins[b], (x, y), skeleton) {
                        seen.insert((a, b));
                        let lead = Lead::new("generic-twin", Mode::DirectSyntax, evidence);
                        out.push(lead.item(run, twins[a].at).item(run, twins[b].at));
                    }
                }
            }
        }
    }
}

/// Returns what makes `a` and `b` generic twins once name `from` in `a` is
/// `to`, or `None` when they are not.
fn twin_evidence(
    a: &Twin<'_>,
    b: &Twin<'_>,
    (from, to): (&str, &str),
    skeleton: &[Tok],
) -> Option<String> {
    let swap = |ty: &Ty| {
        let tok = |tok: &Tok| match tok {
            Tok::Name(name) if name == from => Tok::Name(to.to_owned()),
            _ => tok.clone(),
        };
        Ty(ty.0.iter().map(tok).collect())
    };
    let mut unmatched: Vec<&Ty> = b.fields.iter().collect();
    let mut extra = 0;
    for field in a.fields.iter().map(swap) {
        match unmatched.iter().position(|other| **other == field) {
            Some(found) => {
                unmatched.swap_remove(found);
            }
            None => extra += 1,
        }
    }
    if extra + unmatched.len() > 1 {
        return None;
    }
    let matched: Vec<&str> = (a.methods.iter())
        .filter(|(name, sig)| b.methods.get(*name) == Some(&swap(sig)))
        .map(|(&name, _)| name)
        .collect();
    let holed = matched.iter().any(|name| {
        (b.methods[*name].names()).any(|n| n == to || (n.starts_with("Self") && n != "Self"))
    });
    if matched.len() < TWIN_METHODS || !holed {
        return None;
    }
    let shared = render_toks(skeleton, leaf);
    let mut evidence = format!("`{shared}`; methods {}", matched.join(", "));
    let traits = join_fmt(a.traits.intersection(&b.traits), ", ", |out, t| {
        out.push_str(t);
    });
    if !traits.is_empty() {
        let _ = write!(evidence, "; impls {traits}");
    }
    Some(evidence)
}

/// `mirror-enum`: enums anywhere in the run with the same variant names,
/// unless they are one target's enums of one shape, which `same-shape`
/// names.
fn mirror_enum(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    for (names, enums) in name_sets(run) {
        if names.len() < MIRROR_FROM || enums.len() < 2 {
            continue;
        }
        let shapes: BTreeSet<Option<Vec<String>>> = (enums.iter())
            .map(|&at| {
                let ItemRef::Decl(d) = at.item else {
                    return None;
                };
                let decl = &run.krates[at.target].decls[d];
                shape(catalog, at, decl, Ty::key).map(|(_, entries)| entries)
            })
            .collect();
        let one_target = enums.iter().all(|e| e.target == enums[0].target);
        if one_target && shapes.len() == 1 && !shapes.contains(&None) {
            continue;
        }
        let evidence = format!("variants {}", names.join(", "));
        let mut lead = Lead::new("mirror-enum", Mode::DirectSyntax, evidence);
        for at in enums {
            lead = lead.item(run, at);
        }
        out.push(lead);
    }
}

/// `cross-crate-duplicate`: a name that at most [`UNCOMMON`] items of the
/// run have, declared in two or more targets with the same fields or
/// variants, or as free functions with the same parameter and return
/// types, each type compared by its last name.
fn cross_crate_duplicate(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    let mut groups: BTreeMap<(&str, &str, String), Vec<ItemId>> = BTreeMap::new();
    for (t, krate) in run.krates.iter().enumerate() {
        for (d, decl) in krate.decls.iter().enumerate() {
            let at = ItemId::decl(t, d);
            if let Some((kind, entries)) = shape(catalog, at, decl, Ty::shown) {
                let key = (strip_raw(&decl.name), kind, entries.join("; "));
                groups.entry(key).or_default().push(at);
            }
        }
    }
    for func in &catalog.funcs {
        if func.kind == FnKind::Free && !func.args.is_empty() {
            let key = (func.name.as_str(), "functions", func.shown());
            groups.entry(key).or_default().push(func.item);
        }
    }
    for ((name, kind, _), items) in groups {
        let targets: BTreeSet<usize> = items.iter().map(|item| item.target).collect();
        if targets.len() < 2 || run.census.declared(name) > UNCOMMON {
            continue;
        }
        let evidence = format!("`{name}` in {} targets, {kind} of one shape", targets.len());
        let mut lead = Lead::new("cross-crate-duplicate", Mode::DirectSyntax, evidence);
        for item in items {
            lead = lead.item(run, item);
        }
        out.push(lead);
    }
}

/// `same-signature`: functions of a target, under two or more names in
/// two or more modules, with one signature of at least two parameters
/// besides the receiver that names something other than a primitive.
/// `Self` stands for the function's own type, and a function that a body
/// passes as a value, such as a handler, has the signature its callback
/// sets and is left out.
fn same_signature(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    let mut groups: BTreeMap<(usize, Ty), Vec<&Func<'_>>> = BTreeMap::new();
    let funcs = (catalog.funcs.iter()).filter(|f| f.is_own() && f.args.len() >= 2);
    for func in funcs.filter(|f| !escapes(run, f.item)) {
        let mut sig = func.signature(run);
        if let Some(d) = func.decl {
            let own = Tok::Name(item_name(run, ItemId::decl(func.item.target, d)));
            for tok in &mut sig.0 {
                if matches!(tok, Tok::Name(name) if name == "Self") {
                    *tok = own.clone();
                }
            }
        }
        if sig.names().any(|name| primitive_name(name).is_none()) {
            groups
                .entry((func.item.target, sig))
                .or_default()
                .push(func);
        }
    }
    for funcs in groups.into_values() {
        let names: BTreeSet<&str> = funcs.iter().map(|f| f.name.as_str()).collect();
        let modules: BTreeSet<ModId> = funcs.iter().map(|f| f.module).collect();
        if names.len() < 2 || modules.len() < 2 {
            continue;
        }
        let shown = join_fmt(names, ", ", String::push_str);
        let evidence = format!("`{}` under {shown}", funcs[0].shown());
        let mut lead = Lead::new("same-signature", Mode::DirectSyntax, evidence);
        for func in funcs {
            lead = lead.item(run, func.item);
        }
        out.push(lead);
    }
}

/// The fewest variant names of the smaller enum for `contained-enum`, and
/// of the names that two enums share for `near-mirror-enum`.
const SHARED_FROM: usize = 3;

/// The most names that only one of two enums has for `near-mirror-enum`,
/// whatever their size.
const APART: usize = 2;

/// For `near-mirror-enum`, the names that only one of two enums has may
/// also number up to one in this many of all their names.
const APART_ONE_IN: usize = 5;

/// The most names that evidence lists for what an enum adds; more are
/// counted.
const LISTED: usize = 3;

/// A set of variant names, and the enums of the run that have it, in run
/// order.
struct NameSet {
    names: BTreeSet<String>,
    enums: Vec<ItemId>,
}

/// Returns every enum of the run under its variant names, sorted, each
/// without its `r#`.
fn name_sets(run: &AnalysisRun<'_>) -> BTreeMap<Vec<String>, Vec<ItemId>> {
    let mut groups: BTreeMap<Vec<String>, Vec<ItemId>> = BTreeMap::new();
    for (t, krate) in run.krates.iter().enumerate() {
        for (d, decl) in krate.decls.iter().enumerate() {
            let Shape::Enum(variants) = &decl.shape else {
                continue;
            };
            let mut names: Vec<String> = variants
                .iter()
                .map(|v| strip_raw(&v.name).to_owned())
                .collect();
            names.sort();
            groups.entry(names).or_default().push(ItemId::decl(t, d));
        }
    }
    groups
}

/// `contained-enum`: the enums of at least [`SHARED_FROM`] variants whose
/// every variant name is a variant name of enums with more variants
/// anywhere in the run, one lead per set of names with every enum of the
/// set and every enum that holds it. Returns the sets it reports.
fn contained_enum(
    run: &AnalysisRun<'_>,
    sets: &[NameSet],
    index: &BTreeMap<&str, Vec<usize>>,
    out: &mut Vec<Lead>,
) -> Vec<usize> {
    let mut reported = Vec::new();
    for (s, small) in sets.iter().enumerate() {
        let Some(first) = small.names.first() else {
            continue;
        };
        let mut bigs: Vec<(ItemId, &NameSet)> = Vec::new();
        for &b in &index[first.as_str()] {
            let big = &sets[b];
            if big.names.len() > small.names.len() && small.names.is_subset(&big.names) {
                bigs.extend(big.enums.iter().map(|&at| (at, big)));
            }
        }
        if bigs.is_empty() {
            continue;
        }
        bigs.sort_by_key(|&(at, _)| at);
        reported.push(s);
        let adds = join_fmt(&bigs, ", ", |out, &(at, big)| {
            write_adding(out, run, at, big, |n| small.names.contains(n));
        });
        let smalls = backticked(small.enums.iter().map(|&at| run.path(at).join("::")));
        let variants = join_fmt(&small.names, ", ", |out, name| out.push_str(name));
        let evidence = format!("variants {variants} of {smalls} in {adds}");
        let lead = Lead::new("contained-enum", Mode::DirectSyntax, evidence);
        let lead = (small.enums.iter()).fold(lead, |lead, &at| lead.item(run, at));
        out.push((bigs.into_iter()).fold(lead, |lead, (at, _)| lead.item(run, at)));
    }
    reported
}

/// `near-mirror-enum`: two enums anywhere in the run that share at least
/// [`SHARED_FROM`] variant names, neither inside the other, where the
/// names only one of them has number at most [`APART`], or at most one in
/// [`APART_ONE_IN`] of all their names, one lead per pair of sets with
/// every enum of either. A pair whose shared names hold a set that
/// `contained-enum` reports is left to that lead.
fn near_mirror_enum(
    run: &AnalysisRun<'_>,
    sets: &[NameSet],
    index: &BTreeMap<&str, Vec<usize>>,
    reported: &[usize],
    out: &mut Vec<Lead>,
) {
    for (i, one) in sets.iter().enumerate() {
        let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
        for name in &one.names {
            for &j in index[name.as_str()].iter().filter(|&&j| j > i) {
                *counts.entry(j).or_default() += 1;
            }
        }
        for (j, count) in counts {
            let other = &sets[j];
            let all = one.names.len() + other.names.len() - count;
            let apart = all - count;
            let nested = count == one.names.len().min(other.names.len());
            if count < SHARED_FROM || nested || (apart > APART && apart * APART_ONE_IN > all) {
                continue;
            }
            let shared: BTreeSet<&str> = one
                .names
                .intersection(&other.names)
                .map(String::as_str)
                .collect();
            if reported
                .iter()
                .any(|&k| sets[k].names.iter().all(|n| shared.contains(n.as_str())))
            {
                continue;
            }
            let mut both: Vec<(ItemId, &NameSet)> = (one.enums.iter().map(|&at| (at, one)))
                .chain(other.enums.iter().map(|&at| (at, other)))
                .collect();
            both.sort_by_key(|&(at, _)| at);
            let adds = join_fmt(&both, ", ", |out, &(at, set)| {
                write_adding(out, run, at, set, |n| shared.contains(n));
            });
            let variants = join_fmt(&shared, ", ", |out, name| out.push_str(name));
            let evidence = format!("variants {variants} in {adds}");
            let lead = Lead::new("near-mirror-enum", Mode::DirectSyntax, evidence);
            out.push((both.into_iter()).fold(lead, |lead, (at, _)| lead.item(run, at)));
        }
    }
}

/// Writes an enum of a set by its path below its crate's root, and the
/// names of the set beyond `is_shared`: up to [`LISTED`] of them, or how
/// many.
fn write_adding(
    out: &mut String,
    run: &AnalysisRun<'_>,
    at: ItemId,
    set: &NameSet,
    is_shared: impl Fn(&str) -> bool,
) {
    let extra: Vec<&str> = set
        .names
        .iter()
        .map(String::as_str)
        .filter(|n| !is_shared(n))
        .collect();
    let _ = write!(out, "`{}` (adds ", run.path(at).join("::"));
    if extra.len() > LISTED {
        let _ = write!(out, "{} more", extra.len());
    } else {
        push_join_fmt(out, &extra, ", ", |out, name| out.push_str(name));
    }
    out.push(')');
}

/// The fewest methods that reach fields for `direct-field-clusters`.
const CLUSTERS_FROM: usize = 4;

/// The fewest methods in each group of `direct-field-clusters`.
const CLUSTER_METHODS: usize = 2;

/// The fewest named fields a type has for `direct-impl-field-split`.
const SPLIT_FIELDS: usize = 3;

/// The inherent methods of each declaration.
type Methods<'c, 'a> = BTreeMap<ItemId, Vec<&'c Func<'a>>>;

/// Conversion functions grouped by input type then output type.
type Ways<'c, 'a> = BTreeMap<String, BTreeMap<String, Vec<&'c Func<'a>>>>;

/// Returns the named fields of a declaration.
fn field_names<'c>(catalog: &'c Catalog<'_>, at: ItemId) -> BTreeSet<&'c str> {
    (catalog.fields_of(at, None))
        .filter(|f| f.named)
        .map(|f| f.name.as_str())
        .collect()
}

/// `direct-field-clusters`: the inherent methods of a type that reach its
/// fields through `self`, at least [`CLUSTERS_FROM`] of them, fall into two
/// or more groups of at least [`CLUSTER_METHODS`] methods once each hub, a
/// field more than half of them reach, is left out. Aliases are not
/// followed.
fn direct_field_clusters(
    run: &AnalysisRun<'_>,
    catalog: &Catalog<'_>,
    methods: &Methods<'_, '_>,
    out: &mut Vec<Lead>,
) {
    for (&at, funcs) in methods {
        let fields = field_names(catalog, at);
        let reaches = |func: &Func<'_>, field: &str| func.self_fields.iter().any(|s| s == field);
        let reaching: Vec<&Func<'_>> = (funcs.iter().copied())
            .filter(|f| fields.iter().any(|field| reaches(f, field)))
            .collect();
        if reaching.len() < CLUSTERS_FROM || fields.len() < 2 {
            continue;
        }
        let hubs: BTreeSet<&str> = (fields.iter().copied())
            .filter(|field| {
                reaching.iter().filter(|f| reaches(f, field)).count() * 2 > reaching.len()
            })
            .collect();
        let mut groups: Vec<(BTreeSet<&str>, Vec<&str>)> = Vec::new();
        for func in &reaching {
            let own: BTreeSet<&str> = (func.self_fields.iter().map(String::as_str))
                .filter(|f| fields.contains(f) && !hubs.contains(f))
                .collect();
            if own.is_empty() {
                continue;
            }
            let mut group = (own, vec![func.name.as_str()]);
            groups.retain(|other| {
                if other.0.is_disjoint(&group.0) {
                    return true;
                }
                group.0.extend(other.0.iter().copied());
                group.1.extend(other.1.iter().copied());
                false
            });
            groups.push(group);
        }
        groups.retain(|group| group.1.len() >= CLUSTER_METHODS);
        if groups.len() < 2 {
            continue;
        }
        for group in &mut groups {
            group.1.sort_unstable();
        }
        groups.sort();
        let mut evidence = join_fmt(&groups, "; ", |out, (fields, by)| {
            push_join_fmt(out, fields, ", ", |s, f| s.push_str(f));
            out.push_str(" by ");
            push_join_fmt(out, by, ", ", |s, name| s.push_str(name));
        });
        if !hubs.is_empty() {
            evidence.push_str("; hubs ");
            push_join_fmt(&mut evidence, &hubs, ", ", |s, h| s.push_str(h));
        }
        let lead = Lead::new("direct-field-clusters", Mode::DirectSyntax, evidence);
        out.push(lead.item(run, at));
    }
}

/// `direct-impl-field-split`: the inherent methods of a type of at least
/// [`SPLIT_FIELDS`] named fields that sit in one file reach, through
/// `self`, only some fields, all of which the methods in another file
/// reach.
fn direct_impl_field_split(
    run: &AnalysisRun<'_>,
    catalog: &Catalog<'_>,
    methods: &Methods<'_, '_>,
    out: &mut Vec<Lead>,
) {
    for (&at, funcs) in methods {
        let fields = field_names(catalog, at);
        if fields.len() < SPLIT_FIELDS {
            continue;
        }
        let mut files: BTreeMap<FileId, (BTreeSet<&str>, Vec<ItemId>)> = BTreeMap::new();
        for func in funcs {
            let reached: Vec<&str> = (func.self_fields.iter().map(String::as_str))
                .filter(|f| fields.contains(f))
                .collect();
            if let (Some(loc), false) = (run.loc(func.item), reached.is_empty()) {
                let real = run.krates[func.item.target].real_loc(loc);
                let file = files.entry(real.file).or_default();
                file.0.extend(reached);
                file.1.push(func.item);
            }
        }
        let rel = |file: FileId| run.krates[at.target].files[file].rel.as_str();
        for (&file, (reached, items)) in &files {
            if reached.len() == fields.len() {
                continue;
            }
            let other =
                (files.iter()).find(|(o, (wider, _))| **o != file && reached.is_subset(wider));
            let Some((&other, _)) = other else {
                continue;
            };
            let names = join_fmt(reached, ", ", |out, name| out.push_str(name));
            let evidence = format!(
                "the methods in {} reach only fields the methods in {} reach: {names}",
                rel(file),
                rel(other),
            );
            let mut lead = Lead::new("direct-impl-field-split", Mode::DirectSyntax, evidence);
            lead = lead.item(run, at);
            for &item in items {
                lead = lead.item(run, item);
            }
            out.push(lead);
        }
    }
}

/// Tells whether a return type is `Self`, or a `Result` or an `Option` of
/// it.
fn constructs(ret: &Ty) -> bool {
    let is_self = |ty: &Ty| ty.key() == "Self";
    is_self(ret)
        || ret.generic().is_some_and(|(head, args)| {
            matches!(leaf(head), "Result" | "Option") && args.first().is_some_and(is_self)
        })
}

/// Tells whether an item's body is one call to a path whose last segment
/// is `name`.
fn forwards(run: &AnalysisRun<'_>, item: ItemId, name: &str) -> bool {
    run.body_of(item).is_some_and(|b| {
        matches!(&run.krates[item.target].bodies[b].facts.single,
            Some(Single::Call(path)) if path.last().is_some_and(|last| last == name))
    })
}

/// `redundant-constructor`: two or more inherent functions of a struct or
/// union that return `Self` and take the same parameter types, or `new()`
/// beside a derived or written `Default` when neither calls the other. An
/// enum's constructors that take one type build different variants, and
/// are left out.
fn redundant_constructor(run: &AnalysisRun<'_>, methods: &Methods<'_, '_>, out: &mut Vec<Lead>) {
    const ID: &str = "redundant-constructor";
    for (&at, funcs) in methods {
        let ctors: Vec<&Func<'_>> = (funcs.iter().copied())
            .filter(|f| !f.has_receiver() && f.ret.as_ref().is_some_and(constructs))
            .collect();
        let enumerated = match at.item {
            ItemRef::Decl(d) => matches!(run.krates[at.target].decls[d].shape, Shape::Enum(_)),
            _ => true,
        };
        let mut by_args: BTreeMap<Vec<String>, Vec<&Func<'_>>> = BTreeMap::new();
        for &ctor in ctors.iter().filter(|_| !enumerated) {
            let types = ctor.args.iter().map(|arg| arg.ty.key()).collect();
            by_args.entry(types).or_default().push(ctor);
        }
        for same in by_args.values().filter(|same| same.len() > 1) {
            let names = join_fmt(same, ", ", |out, f| out.push_str(&f.name));
            let types = join_fmt(&same[0].args, ", ", |out, arg| {
                out.push_str(&arg.ty.shown());
            });
            let evidence = format!("{names} each take `({types})`");
            let mut lead = Lead::new(ID, Mode::DirectSyntax, evidence);
            for func in same {
                lead = lead.item(run, func.item);
            }
            out.push(lead);
        }
        let new = ctors.iter().find(|f| f.name == "new" && f.args.is_empty());
        let (Some(new), ItemRef::Decl(d)) = (new, at.item) else {
            continue;
        };
        let (t, krate) = (at.target, &run.krates[at.target]);
        let derived = (krate.decls[d].written_derives.iter()).any(|name| leaf(name) == "Default");
        let written = impls_of_trait(run, t, d, "std::default::Default").next();
        let default = written.and_then(|i| {
            let members = krate.impls[i].trait_members.iter().enumerate();
            let mut fns =
                members.filter(|(_, m)| m.name == "default" && matches!(m.kind, MemberKind::Fn(_)));
            fns.next().map(|(k, _)| ItemId {
                target: t,
                item: ItemRef::TraitImpl(i, k),
            })
        });
        let calls = forwards(run, new.item, "default")
            || default.is_some_and(|item| forwards(run, item, "new"));
        if (derived || written.is_some()) && !calls {
            let how = if derived { "a derived" } else { "a written" };
            let evidence = format!("`new()` beside {how} Default, and neither calls the other");
            out.push(
                Lead::new(ID, Mode::DirectSyntax, evidence)
                    .item(run, new.item)
                    .item(run, at),
            );
        }
    }
}

/// Returns the one name a type is, as compared, with `Self` as `own`;
/// `None` for anything else or a generic parameter.
fn named(ty: &Ty, own: Option<&String>) -> Option<String> {
    match ty.deref_toks() {
        [Tok::Name(name)] if name == "Self" => own.cloned(),
        [Tok::Name(name)] if !name.starts_with('$') => Some(name.clone()),
        _ => None,
    }
}

/// `inverse-pair`: `From` impls both ways between two types of the run,
/// and functions of one module, free or associated without `self`, that
/// turn one type into another and back. A constructor and a getter of one
/// type are the common newtype pair and are left out, and so is a pair of
/// access seams, which open a narrower pair to wider callers.
fn inverse_pair(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    const ID: &str = "inverse-pair";
    let mut from: BTreeMap<String, BTreeMap<String, (ItemId, usize)>> = BTreeMap::new();
    for (t, krate) in run.krates.iter().enumerate() {
        for (i, imp) in krate.impls.iter().enumerate() {
            let arg = imp.trait_.as_ref().and_then(|base| base.arg.as_ref());
            let (Some(d), Some(arg)) = (run.attached[t][i], arg) else {
                continue;
            };
            if trait_of(run, t, i).as_deref() != Some("std::convert::From") {
                continue;
            }
            let mut source = Ty::of(run, t, arg, None);
            if source.0.last().and_then(Tok::code) == Some("&") {
                source.0.pop();
            }
            let to = ItemId::decl(t, d);
            if let Some(source) = named(&source, None) {
                from.entry(source)
                    .or_default()
                    .insert(item_name(run, to), (to, i));
            }
        }
    }
    for (a, targets) in &from {
        for (b, &(to, i)) in targets {
            if a >= b {
                continue;
            }
            let Some(&(back, j)) = from.get(b).and_then(|m| m.get(a)) else {
                continue;
            };
            let evidence = format!(
                "`From<{}> for {}` and `From<{}> for {}`",
                leaf(a),
                leaf(b),
                leaf(b),
                leaf(a)
            );
            let lead = Lead::new(ID, Mode::DirectSyntax, evidence)
                .item(run, to)
                .item(run, back);
            let (here, there) = (
                &run.krates[to.target].impls[i],
                &run.krates[back.target].impls[j],
            );
            out.push(lead.at(to.target, here.loc).at(back.target, there.loc));
        }
    }
    let mut ways: BTreeMap<(usize, ModId), Ways<'_, '_>> = BTreeMap::new();
    for func in catalog
        .funcs
        .iter()
        .filter(|f| f.is_own() && !f.has_receiver())
    {
        let t = func.item.target;
        let own = (func.decl).map(|d| item_name(run, ItemId::decl(t, d)));
        let input = match func.args.as_slice() {
            [arg] => named(&arg.ty, own.as_ref()),
            _ => None,
        };
        let output = func.ret.as_ref().and_then(|ret| named(ret, own.as_ref()));
        let (Some(x), Some(y)) = (input, output) else {
            continue;
        };
        if x != y && (x.starts_with('#') || y.starts_with('#')) {
            ways.entry((t, func.module))
                .or_default()
                .entry(x)
                .or_default()
                .entry(y)
                .or_default()
                .push(func);
        }
    }
    for by_from in ways.values() {
        for (x, by_to) in by_from {
            for (y, there) in by_to {
                if x >= y {
                    continue;
                }
                let Some(back) = by_from.get(y).and_then(|m| m.get(x)) else {
                    continue;
                };
                if (there.iter().chain(back)).all(|func| is_seam(run, catalog, func)) {
                    continue;
                }
                let evidence = format!(
                    "`{}` to `{}` by {}, and back by {}",
                    leaf(x),
                    leaf(y),
                    backticked(there.iter().map(|f| f.name.as_str())),
                    backticked(back.iter().map(|f| f.name.as_str()))
                );
                let mut lead = Lead::new(ID, Mode::DirectSyntax, evidence);
                for func in there.iter().chain(back) {
                    lead = lead.item(run, func.item);
                }
                out.push(lead);
            }
        }
    }
}

/// `spelling-table`: an enum of two or more unit variants whose spellings
/// are written in two or more places: `serde` renames, a `Display` impl or
/// derive, and each function of the run that takes it, or a method of it
/// that takes `self`, and returns a `&'static str`.
fn spelling_table(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    let mut tables: BTreeMap<String, Vec<&Func<'_>>> = BTreeMap::new();
    for func in catalog.funcs.iter().filter(|f| f.is_own()) {
        let spells =
            (func.ret.as_ref()).is_some_and(|ret| ret.key() == "&'static std::primitive::str");
        let t = func.item.target;
        let spelled = match (spells, func.has_receiver(), func.args.as_slice(), func.decl) {
            (true, true, [], Some(d)) => Some(item_name(run, ItemId::decl(t, d))),
            (true, false, [arg], _) => named(&arg.ty, None).filter(|name| name.starts_with('#')),
            _ => None,
        };
        if let Some(spelled) = spelled {
            tables.entry(spelled).or_default().push(func);
        }
    }
    for (t, krate) in run.krates.iter().enumerate() {
        for (d, decl) in krate.decls.iter().enumerate() {
            let Shape::Enum(variants) = &decl.shape else {
                continue;
            };
            let unit = variants
                .iter()
                .all(|v| matches!(v.fields, VariantFields::Unit));
            if variants.len() < 2 || !unit {
                continue;
            }
            let at = ItemId::decl(t, d);
            let renamed = |attrs: &[String]| {
                attrs
                    .iter()
                    .any(|a| a.starts_with("serde") && a.contains("rename"))
            };
            let serde =
                renamed(&decl.meta.attrs) || variants.iter().any(|v| renamed(&v.meta.attrs));
            let derived = (decl.written_derives.iter()).any(|n| {
                matches!(
                    leaf(n),
                    "AsRefStr" | "Display" | "EnumString" | "IntoStaticStr"
                )
            });
            let display = derived
                || impls_of_trait(run, t, d, "std::fmt::Display")
                    .next()
                    .is_some();
            let fns = tables
                .get(&item_name(run, at))
                .map_or(&[][..], Vec::as_slice);
            let mut places: Vec<Cow<'static, str>> = Vec::new();
            if serde {
                places.push(Cow::Borrowed("serde renames"));
            }
            if display {
                places.push(Cow::Borrowed("Display"));
            }
            places.extend(fns.iter().map(|f| Cow::Owned(format!("`{}`", f.name))));
            if places.len() < 2 {
                continue;
            }
            let evidence = format!(
                "{} unit variants spelled by {}",
                variants.len(),
                places.join(", ")
            );
            let mut lead = Lead::new("spelling-table", Mode::DirectSyntax, evidence).item(run, at);
            for func in fns {
                lead = lead.item(run, func.item);
            }
            out.push(lead);
        }
    }
}

/// The most unit variants of an enum whose hand-written `Deserialize` is a
/// `manual-serde` lead.
const TINY_ENUM: usize = 4;

/// Returns the declaration that the `deserialize` member of trait impl `i`
/// of target `t` reads through `Other::deserialize`, other than `own`.
fn wire_twin(run: &AnalysisRun<'_>, t: usize, i: usize, own: ItemId) -> Option<ItemId> {
    let krate = &run.krates[t];
    let members = krate.impls[i].trait_members.iter().enumerate();
    let mut fns =
        members.filter(|(_, m)| m.name == "deserialize" && matches!(m.kind, MemberKind::Fn(_)));
    fns.find_map(|(k, _)| {
        let item = ItemId {
            target: t,
            item: ItemRef::TraitImpl(i, k),
        };
        let body = run.body_of(item)?;
        let calls = &krate.bodies[body].facts.calls;
        run.edges_from(t, body).iter().find_map(|edge| {
            let named = matches!(edge.kind, PathKind::Call(_))
                && (calls.get(edge.fact))
                    .is_some_and(|call| call.path.last().is_some_and(|last| last == "deserialize"));
            edge.prefix.filter(|&prefix| named && prefix != own)
        })
    })
}

/// `manual-serde`: a hand-written `Deserialize` for a type of the run that
/// reads another declaration of the run through its own `deserialize`, a
/// wire twin, or for an enum of at most [`TINY_ENUM`] unit variants.
fn manual_serde(run: &AnalysisRun<'_>, out: &mut Vec<Lead>) {
    const ID: &str = "manual-serde";
    for (t, krate) in run.krates.iter().enumerate() {
        for (i, imp) in krate.impls.iter().enumerate() {
            let Some(d) = run.attached[t][i] else {
                continue;
            };
            if !trait_of(run, t, i).is_some_and(|name| is_deserialize(&name)) {
                continue;
            }
            let at = ItemId::decl(t, d);
            let decl = &krate.decls[d];
            let lead = if let Some(twin) = wire_twin(run, t, i, at) {
                let other = run.name(twin).unwrap_or_default();
                let evidence = format!(
                    "a hand-written Deserialize for `{}` reads `{other}::deserialize`",
                    decl.name
                );
                Lead::new(ID, Mode::Resolved, evidence)
                    .item(run, at)
                    .item(run, twin)
            } else {
                let Shape::Enum(variants) = &decl.shape else {
                    continue;
                };
                let unit = variants
                    .iter()
                    .all(|v| matches!(v.fields, VariantFields::Unit));
                if !unit || variants.is_empty() || variants.len() > TINY_ENUM {
                    continue;
                }
                let evidence = format!(
                    "a hand-written Deserialize for an enum of {} unit variants",
                    variants.len()
                );
                Lead::new(ID, Mode::DirectSyntax, evidence).item(run, at)
            };
            out.push(lead.at(t, imp.loc));
        }
    }
}

/// `one-observed-trait-impl`: a trait of the run that one impl in the run
/// implements for one of the run's own types. A blanket impl, an extension
/// trait for an outside type, and a trait that tests, benches, or examples
/// name are left out; impls by macros and outside the run go unseen.
fn one_observed_trait_impl(run: &AnalysisRun<'_>, out: &mut Vec<Lead>) {
    let mut impls: BTreeMap<ItemId, Vec<(usize, usize)>> = BTreeMap::new();
    for (t, krate) in run.krates.iter().enumerate() {
        for (i, imp) in krate.impls.iter().enumerate() {
            let path = imp.trait_.as_ref().and_then(|base| base.path_ref);
            if let Some(item) = path.and_then(|r| run.item_of_ref(t, r)) {
                impls.entry(item).or_default().push((t, i));
            }
        }
    }
    for (t, krate) in run.krates.iter().enumerate() {
        for (d, decl) in krate.decls.iter().enumerate() {
            let at = ItemId::decl(t, d);
            let found = impls.get(&at).map_or(&[][..], Vec::as_slice);
            let (DeclKind::Trait, [(it, i)]) = (decl.kind, found) else {
                continue;
            };
            let (it, i) = (*it, *i);
            let Some(owner) = run.attached[it][i] else {
                continue;
            };
            let imp = &run.krates[it].impls[i];
            let blanket = imp.self_text.refs().next().is_some_and(|r| {
                let reference = &run.krates[it].refs[r];
                reference.path.len() == 1 && reference.generics.contains(&reference.path[0])
            });
            let tested = (run.census.token_hits(strip_raw(&decl.name)).iter()).any(|hit| {
                matches!(
                    hit.context,
                    Context::Test | Context::Bench | Context::Example
                )
            });
            if blanket || tested {
                continue;
            }
            let evidence = format!("one impl in the run: `{}`", imp.header);
            let lead = Lead::new("one-observed-trait-impl", Mode::Resolved, evidence);
            let owner = ItemId::decl(it, owner);
            let lead = lead.item(run, at).item(run, owner).at(it, imp.loc);
            out.push(lead.limits(&["external-impls", "macros"]));
        }
    }
}

/// Tells whether declaration `d` of target `t` has a method in any impl.
fn has_methods(run: &AnalysisRun<'_>, t: usize, d: DeclId) -> bool {
    run.impls_of[t][d].iter().any(|&i| {
        let imp = &run.krates[t].impls[i];
        (imp.members.iter().chain(&imp.trait_members)).any(|m| matches!(m.kind, MemberKind::Fn(_)))
    })
}

/// `thin-wrapper-one-observed-user`: a struct of one field with no
/// methods, off every surface and with no `serde` derive or attribute,
/// whose observed uses outside docs, re-exports, and derives are all in
/// one module. The evidence is lexical when every use is a qualified path
/// of the census. Macros and outside users go unseen.
fn thin_wrapper(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    for (t, krate) in run.krates.iter().enumerate() {
        for (d, decl) in krate.decls.iter().enumerate() {
            let at = ItemId::decl(t, d);
            let mut fields = catalog.fields_of(at, None);
            let (Some(field), None, DeclKind::Struct, false) =
                (fields.next(), fields.next(), decl.kind, decl.test_support)
            else {
                continue;
            };
            if is_wire(run, at) || has_methods(run, t, d) || run.on_surface(at) {
                continue;
            }
            let uses: Vec<&Use> = (run.uses_of(at).iter())
                .filter(|u| !matches!(u.kind, UseKind::Doc | UseKind::Reexport | UseKind::Derive))
                .collect();
            let places: BTreeSet<(Option<usize>, Option<ModId>)> = (uses.iter())
                .map(|u| (run.census.sources[u.source].target, u.module))
                .collect();
            let (1, Some((Some(holder), Some(m)))) = (places.len(), places.into_iter().next())
            else {
                continue;
            };
            let path = &run.krates[holder].modules[m].path;
            let module = if path.is_empty() {
                Cow::Borrowed(run.targets[holder].crate_name.as_str())
            } else {
                Cow::Owned(path.join("::"))
            };
            let evidence = format!(
                "one field `{}`, no methods, {} observed uses, all in `{module}`",
                field.ty.shown(),
                uses.len()
            );
            let lexical = uses.iter().all(|u| matches!(u.kind, UseKind::Qualified(_)));
            let mode = if lexical {
                Mode::Lexical
            } else {
                Mode::Resolved
            };
            let lead = Lead::new("thin-wrapper-one-observed-user", mode, evidence);
            out.push(lead.item(run, at).limits(&["external-consumers", "macros"]));
        }
    }
}

/// `error-family`: the error types of a target, the structs and enums
/// whose name ends in `Error` or that implement `std::error::Error`, when
/// two or more of them have a variant of one name.
fn error_family(run: &AnalysisRun<'_>, out: &mut Vec<Lead>) {
    for (t, krate) in run.krates.iter().enumerate() {
        let errors: Vec<DeclId> = (0..krate.decls.len())
            .filter(|&d| {
                let decl = &krate.decls[d];
                let typed = matches!(decl.kind, DeclKind::Struct | DeclKind::Enum);
                let named = words(&decl.name).last().is_some_and(|w| w == "error");
                typed
                    && (named
                        || impls_of_trait(run, t, d, "std::error::Error")
                            .next()
                            .is_some())
            })
            .collect();
        let mut shared: BTreeMap<&str, Vec<DeclId>> = BTreeMap::new();
        for &d in &errors {
            if let Shape::Enum(variants) = &krate.decls[d].shape {
                for variant in variants {
                    let users = shared.entry(strip_raw(&variant.name)).or_default();
                    if users.last() != Some(&d) {
                        users.push(d);
                    }
                }
            }
        }
        shared.retain(|_, users| users.len() > 1);
        if shared.is_empty() {
            continue;
        }
        let found = join_fmt(&shared, "; ", |out, (variant, users)| {
            let _ = write!(
                out,
                "`{variant}` in {}",
                backticked(users.iter().map(|&d| krate.decls[d].name.as_str()))
            );
        });
        let evidence = format!("{} error types; {found}", errors.len());
        let mut lead = Lead::new("error-family", Mode::DirectSyntax, evidence);
        let members: BTreeSet<DeclId> = shared.into_values().flatten().collect();
        for d in members {
            lead = lead.item(run, ItemId::decl(t, d));
        }
        out.push(lead);
    }
}

/// The most parameters of one function that `param-clump` combines.
const CLUMP_ARGS: usize = 8;

/// The last words of the name of a `&mut` primitive parameter that moves
/// through the input on purpose, such as `pos` or `byte_offset`.
const CURSOR_WORDS: [&str; 7] = ["at", "cursor", "idx", "index", "offset", "pos", "position"];

/// The fewest functions that one clump of parameters is in.
const CLUMP_FROM: usize = 3;

/// A clump of parameters: its target and its two or three parameter ids,
/// padded with `u32::MAX`.
type Clump = (usize, [u32; 3]);

/// The fewest parameters of one primitive type for `same-type-params`.
const SAME_TYPE_FROM: usize = 3;

/// `param-clump`: two or three parameters, each a name and a type, that
/// [`CLUMP_FROM`] or more functions of one target all take, and that half
/// or more of the functions taking each of them take together, so that a
/// context parameter most functions take clumps with nothing. A pair whose
/// functions are exactly a triple's is left to the triple, and, widest and
/// most shared first, a clump whose every function a kept clump already
/// names is left out.
fn param_clump(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    const NONE: u32 = u32::MAX;
    let mut ids: BTreeMap<(usize, &str, String), u32> = BTreeMap::new();
    let mut shown: Vec<String> = Vec::new();
    let mut taken: Vec<usize> = Vec::new();
    let mut clumps: BTreeMap<Clump, Vec<usize>> = BTreeMap::new();
    for (f, func) in catalog.funcs.iter().enumerate() {
        if func.kind == FnKind::TraitImpl {
            continue;
        }
        let t = func.item.target;
        let mut keys: Vec<u32> = Vec::new();
        for arg in &func.args {
            let Some(name) = arg.name.as_deref() else {
                continue;
            };
            let next = u32::try_from(ids.len()).unwrap_or(NONE);
            let id = *ids.entry((t, name, arg.ty.key())).or_insert_with(|| {
                shown.push(arg.ty.typed(name));
                taken.push(0);
                next
            });
            keys.push(id);
        }
        keys.sort_unstable();
        keys.dedup();
        for &id in &keys {
            if let Some(count) = usize::try_from(id).ok().and_then(|i| taken.get_mut(i)) {
                *count += 1;
            }
        }
        keys.truncate(CLUMP_ARGS);
        for (i, &a) in keys.iter().enumerate() {
            for (j, &b) in keys.iter().enumerate().skip(i + 1) {
                clumps.entry((t, [a, b, NONE])).or_default().push(f);
                for &c in &keys[j + 1..] {
                    clumps.entry((t, [a, b, c])).or_default().push(f);
                }
            }
        }
    }
    clumps.retain(|&(_, ids), funcs| {
        let together = (ids.iter().filter(|&&id| id != NONE))
            .filter_map(|&id| taken.get(usize::try_from(id).ok()?))
            .all(|&alone| funcs.len() * 2 >= alone);
        funcs.len() >= CLUMP_FROM && together
    });
    let mut covered: BTreeSet<Clump> = BTreeSet::new();
    for (&(t, [a, b, c]), funcs) in &clumps {
        if c == NONE {
            continue;
        }
        for pair in [[a, b, NONE], [a, c, NONE], [b, c, NONE]] {
            if clumps.get(&(t, pair)) == Some(funcs) {
                covered.insert((t, pair));
            }
        }
    }
    let width = |key: &Clump| key.1.iter().filter(|&&id| id != NONE).count();
    let mut kept: Vec<(&Clump, &Vec<usize>)> = clumps
        .iter()
        .filter(|(key, _)| !covered.contains(key))
        .collect();
    kept.sort_by(|a, b| {
        (width(b.0).cmp(&width(a.0)))
            .then(b.1.len().cmp(&a.1.len()))
            .then(a.0.cmp(b.0))
    });
    let mut named: BTreeSet<usize> = BTreeSet::new();
    for (key, funcs) in kept {
        if funcs.iter().all(|f| named.contains(f)) {
            continue;
        }
        named.extend(funcs.iter().copied());
        let params = join_fmt(
            key.1
                .iter()
                .filter(|&&id| id != NONE)
                .filter_map(|&id| shown.get(usize::try_from(id).ok()?)),
            ", ",
            |out, param| out.push_str(param),
        );
        let evidence = format!("{params} in {} functions", funcs.len());
        let mut lead = Lead::new("param-clump", Mode::DirectSyntax, evidence);
        for &f in funcs {
            lead = lead.item(run, catalog.funcs[f].item);
        }
        out.push(lead);
    }
}

/// `tuple-return`: a function that returns a tuple of three or more parts,
/// or of two parts of one type, bare or in a `Result` or an `Option`.
fn tuple_return(run: &AnalysisRun<'_>, func: &Func<'_>, out: &mut Vec<Lead>) {
    let Some(ret) = &func.ret else {
        return;
    };
    let held = match ret.generic() {
        Some((head, args)) if matches!(leaf(head), "Option" | "Result") => args.into_iter().next(),
        _ => None,
    };
    let Some(parts) = ret.tuple().or_else(|| held.as_ref().and_then(Ty::tuple)) else {
        return;
    };
    let evidence = match parts.as_slice() {
        [a, b] if a == b => format!("returns two `{}`", a.shown()),
        [_, _] => return,
        _ => {
            let shown = join_fmt(&parts, ", ", |out, part| out.push_str(&part.shown()));
            format!("returns a tuple of {}: `({shown})`", parts.len())
        }
    };
    out.push(Lead::new("tuple-return", Mode::DirectSyntax, evidence).item(run, func.item));
}

/// `out-param-cursor`: a parameter of type `&mut` and a primitive. One
/// whose name's last word is one of [`CURSOR_WORDS`] is a cursor by
/// design, and so is every one of a function that calls itself, directly
/// or through other functions, along observed call edges, such as a
/// recursive descent that moves one position.
fn out_param_cursor(run: &AnalysisRun<'_>, func: &Func<'_>, out: &mut Vec<Lead>) {
    let cursor = |name: Option<&str>| {
        let last = name.and_then(|name| words(name).pop());
        last.is_some_and(|word| CURSOR_WORDS.contains(&word.as_str()))
    };
    let cursors = join_fmt(
        func.args.iter().filter(|arg| {
            let mutable = matches!(arg.ty.0.as_slice(), [Tok::Code(amp), Tok::Code(m), ..] if amp == "&" && m == "mut");
            mutable && primitive_toks(arg.ty.deref_toks()).is_some() && !cursor(arg.name.as_deref())
        }),
        ", ",
        |out, arg| {
            let name = arg.name.as_deref().unwrap_or("_");
            let _ = write!(out, "`{name}: {}`", arg.ty.shown());
        },
    );
    if !cursors.is_empty() && !recurses(run, func.item) {
        let evidence = format!("`&mut` primitive parameters {cursors}");
        let lead = Lead::new("out-param-cursor", Mode::DirectSyntax, evidence);
        out.push(lead.item(run, func.item));
    }
}

/// Tells whether an item's body reaches the item again through observed
/// direct calls, at once or through other bodies.
fn recurses(run: &AnalysisRun<'_>, item: ItemId) -> bool {
    let mut seen: BTreeSet<ItemId> = BTreeSet::new();
    let mut next = vec![item];
    while let Some(at) = next.pop() {
        let Some(b) = run.body_of(at) else {
            continue;
        };
        for edge in run.edges_from(at.target, b) {
            let Some(callee) = edge
                .item
                .filter(|_| edge.kind == PathKind::Call(Role::Call))
            else {
                continue;
            };
            if callee == item {
                return true;
            }
            if seen.insert(callee) {
                next.push(callee);
            }
        }
    }
    false
}

/// `same-type-params`: [`SAME_TYPE_FROM`] or more parameters of one
/// primitive type, references included.
fn same_type_params(run: &AnalysisRun<'_>, func: &Func<'_>, out: &mut Vec<Lead>) {
    let mut by_type: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for arg in &func.args {
        if let Some(primitive) = primitive_toks(arg.ty.deref_toks()) {
            let name = arg.name.as_deref().unwrap_or("_");
            by_type.entry(primitive).or_default().push(name);
        }
    }
    for (primitive, names) in by_type {
        if names.len() >= SAME_TYPE_FROM {
            let evidence = format!(
                "{} `{primitive}` parameters: {}",
                names.len(),
                names.join(", ")
            );
            let lead = Lead::new("same-type-params", Mode::DirectSyntax, evidence);
            out.push(lead.item(run, func.item));
        }
    }
}

/// `underscore-param`: a parameter named with a leading underscore, which
/// marks it unused, in a function whose signature no trait sets and that
/// no body passes as a value, such as a handler whose callback sets it.
fn underscore_param(run: &AnalysisRun<'_>, func: &Func<'_>, out: &mut Vec<Lead>) {
    if escapes(run, func.item) {
        return;
    }
    let names: Vec<&str> = (func.args.iter())
        .filter_map(|arg| arg.name.as_deref())
        .filter(|name| name.len() > 1 && name.starts_with('_'))
        .collect();
    if !names.is_empty() {
        let evidence = format!("parameters {}", backticked(&names));
        let lead = Lead::new("underscore-param", Mode::DirectSyntax, evidence);
        out.push(lead.item(run, func.item));
    }
}

#[cfg(test)]
#[path = "shapes-tests.rs"]
mod tests;
