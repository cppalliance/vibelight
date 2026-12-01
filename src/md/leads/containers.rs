//! The detectors of containers and access profiles: which collections a
//! type's fields hold and what each is keyed by, keys shared across owned
//! types, and how bodies use the collections that fields and parameters
//! hold. A local variable's provenance is never inferred, so a collection
//! reached through a `let` goes unseen.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::iter;

use crate::analysis::{AnalysisRun, ItemId, ItemRef};
use crate::md::leads::items::{Catalog, Field, Func};
use crate::md::leads::types::{
    Tok, Ty, backticked, generic_head, is_collection_toks, is_slice_toks, join_fmt, leaf,
    primitive_toks,
};
use crate::md::leads::{Lead, Mode};
use crate::model::{DeclId, DeclKind, MemberKind, Shape, Text};
use crate::model_body::{OpChain, Root};

/// The group's lead ids, in glossary order.
pub(crate) const IDS: &[&str] = &[
    "container-smell",
    "parallel-collections",
    "shared-key",
    "linear-search",
    "front-ops-on-vec",
    "sort-after-push",
    "sorted-unordered-map",
    "co-mutated",
];

/// The ids whose leads rest on what the run does not observe: none, since
/// every lead of the group points at a written type or operation.
pub(crate) const ABSENT: &[&str] = &[];

/// The maps and sets whose first generic argument is their key, by the
/// last segment of their path.
const KEYED: [&str; 6] = [
    "BTreeMap", "BTreeSet", "HashMap", "HashSet", "IndexMap", "IndexSet",
];

/// The maps among [`KEYED`].
const MAPS: [&str; 3] = ["BTreeMap", "HashMap", "IndexMap"];

/// The sequences whose element is what they are keyed by, by the last
/// segment of their path.
const SEQUENCES: [&str; 2] = ["Vec", "VecDeque"];

/// The fewest collection fields of one key in one type for
/// `parallel-collections`.
const PARALLEL_FROM: usize = 2;

/// Finds the group's leads.
pub(crate) fn find(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    container_smell(run, catalog, out);
    let keyed = keyed(catalog);
    parallel_collections(run, &keyed, out);
    shared_key(run, &keyed, out);
    ops_leads(run, catalog, out);
}

/// One collection field of a struct or union, with the type it is keyed
/// by.
struct Keyed<'c, 'a> {
    field: &'c Field<'a>,
    /// The key, as [`Ty::key`] spells it.
    key: String,
    /// The key as a reader sees it.
    shown: String,
}

/// Returns the head of a type written as one name and its generic
/// arguments, as the last segment of its path, with the arguments.
fn head(ty: &Ty) -> Option<(&str, Vec<Ty>)> {
    let (head, args) = ty.generic()?;
    Some((leaf(head), args))
}

/// How a collection holds its key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keying {
    /// As a map's or set's key.
    Key,
    /// As the first part of a sequence's tuple element.
    Pair,
    /// As a sequence's element.
    Element,
}

/// Returns what a field's collection is keyed by, at its core, and how: a
/// map's or set's key, the first part of a sequence's element that is a
/// tuple, or a sequence's element. A key made only of `std` types, such as
/// a number, a string, or a path, names no identity of the crate's own, so
/// two collections of it are common and say nothing; such a key, a generic
/// one, and an `impl` or `dyn` one count as none.
fn key_of(ty: &Ty) -> Option<(Ty, Keying)> {
    let core = ty.core();
    let (head, args) = head(&core)?;
    let first = args.into_iter().next()?;
    let (key, keying) = if KEYED.contains(&head) {
        (first, Keying::Key)
    } else if SEQUENCES.contains(&head) {
        match first.tuple() {
            Some(parts) => (parts.into_iter().next()?, Keying::Pair),
            None => (first, Keying::Element),
        }
    } else {
        return None;
    };
    let key = key.core();
    let named = key.names().next().is_some();
    (named && !key.is_std() && !key.is_generic() && !key.is_opaque()).then_some((key, keying))
}

/// Returns the keyed collection fields of each struct and union, in field
/// order. A sequence's plain element counts as a key only when a map, a
/// set, or a sequence of pairs of the same target is keyed by its type, so
/// that two lists of one record type are no lead while two lists of one
/// identity are. An enum's variants are alternatives rather than parts
/// held together, so their fields are left out.
fn keyed<'c, 'a>(catalog: &'c Catalog<'a>) -> BTreeMap<ItemId, Vec<Keyed<'c, 'a>>> {
    let found: Vec<(&Field<'a>, Ty, Keying)> = (catalog.fields.iter())
        .filter_map(|field| key_of(&field.ty).map(|(key, keying)| (field, key, keying)))
        .collect();
    let mut known: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    for (field, key, keying) in &found {
        if *keying != Keying::Element {
            known
                .entry(field.decl.target)
                .or_default()
                .insert(key.key());
        }
    }
    let mut out: BTreeMap<ItemId, Vec<Keyed<'c, 'a>>> = BTreeMap::new();
    for (field, key, keying) in found {
        let spelled = key.key();
        let identity = keying != Keying::Element
            || known
                .get(&field.decl.target)
                .is_some_and(|set| set.contains(&spelled));
        if field.variant.is_none() && identity {
            out.entry(field.decl).or_default().push(Keyed {
                field,
                key: spelled,
                shown: key.shown(),
            });
        }
    }
    out
}

/// Returns the pair a `Vec` of pairs holds, behind references and an
/// `Option`, when its first part may be a key: a number, a `bool`, or a
/// `char` first is a position or a measure, such as the ends of a range.
fn pair_of(ty: &Ty) -> Option<[Ty; 2]> {
    let ty = ty.deref();
    let ty = ty.option().map_or(ty, |held| held.deref());
    let (head, args) = head(&ty)?;
    let [k, v]: [Ty; 2] = args
        .first()
        .filter(|_| head == "Vec")?
        .tuple()?
        .try_into()
        .ok()?;
    let measure = primitive_toks(k.deref_toks()).is_some_and(|p| p != "str");
    (!measure).then_some([k, v])
}

/// Returns a map whose values are maps, at its core, as the evidence
/// shows it.
fn nested_map(ty: &Ty) -> Option<String> {
    let core = ty.core();
    let (outer, args) = head(&core).filter(|(outer, _)| MAPS.contains(outer))?;
    let inner_core = args.get(1)?.core();
    let (inner, _) = head(&inner_core)?;
    MAPS.contains(&inner)
        .then(|| format!("a `{inner}` inside a `{outer}`"))
}

/// Returns what about a field's type is a container smell: a
/// `LinkedList`, a `Vec` of pairs, a map of maps, or an `Rc<RefCell<_>>`,
/// each named from outside the run.
fn smells(ty: &Ty) -> Vec<Cow<'static, str>> {
    let outside = |name: &str| !name.starts_with('#');
    let mut found = Vec::new();
    if ty
        .names()
        .any(|name| outside(name) && leaf(name) == "LinkedList")
    {
        found.push(Cow::Borrowed("a `LinkedList`"));
    }
    if let Some([k, v]) = pair_of(ty) {
        found.push(Cow::Owned(format!(
            "a `Vec` of `({}, {})`",
            k.shown(),
            v.shown()
        )));
    }
    found.extend(nested_map(ty).map(Cow::Owned));
    let shared = ty.0.windows(3).any(|w| match w {
        [Tok::Name(rc), Tok::Code(open), Tok::Name(cell)] => {
            outside(rc) && leaf(rc) == "Rc" && open == "<" && leaf(cell) == "RefCell"
        }
        _ => false,
    });
    if shared {
        found.push(Cow::Borrowed("an `Rc<RefCell<_>>`"));
    }
    found
}

/// `container-smell`: a field of a struct, union, or variant whose type
/// holds a `LinkedList`, a `Vec` of pairs whose first part is no number,
/// `bool`, or `char`, a map whose values are maps, or an `Rc<RefCell<_>>`.
fn container_smell(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    for field in &catalog.fields {
        let found = smells(&field.ty);
        if found.is_empty() {
            continue;
        }
        let evidence = format!(
            "`{}: {}` holds {}",
            field.name,
            field.ty.shown(),
            found.join(" and ")
        );
        let lead = Lead::new("container-smell", Mode::DirectSyntax, evidence);
        out.push(field.add(run, lead));
    }
}

/// `parallel-collections`: [`PARALLEL_FROM`] or more collection fields of
/// one struct or union keyed by one type, as [`keyed`] reads them.
fn parallel_collections(
    run: &AnalysisRun<'_>,
    keyed: &BTreeMap<ItemId, Vec<Keyed<'_, '_>>>,
    out: &mut Vec<Lead>,
) {
    for fields in keyed.values() {
        let mut by_key: BTreeMap<&str, Vec<&Keyed<'_, '_>>> = BTreeMap::new();
        for field in fields {
            by_key.entry(field.key.as_str()).or_default().push(field);
        }
        for group in by_key.values().filter(|g| g.len() >= PARALLEL_FROM) {
            let shown = join_fmt(group, ", ", |out, k| {
                let _ = write!(out, "`{}: {}`", k.field.name, k.field.ty.shown());
            });
            let evidence = format!("{shown} are keyed by `{}`", group[0].shown);
            let mut lead = Lead::new("parallel-collections", Mode::DirectSyntax, evidence);
            for keyed in group {
                lead = keyed.field.add(run, lead);
            }
            out.push(lead);
        }
    }
}

/// The fewest collections of one key for `shared-key`.
const SHARED_FROM: usize = 2;

/// The pointers that share what they point at rather than own it, by the
/// last segment of their path.
const SHARED: [&str; 3] = ["Arc", "Rc", "Weak"];

/// `shared-key`: [`SHARED_FROM`] or more collections keyed by one type,
/// held by a struct or union and the types it owns, not all by itself;
/// keys that only one type holds are `parallel-collections`. A type owns
/// each struct, union, and alias of its target that a field's type names,
/// unless that type borrows or shares, and what those own in turn; an
/// enum's variants are alternatives, so an enum owns nothing. Each key is
/// found once on each outermost owner: a type that no other owner of the
/// same collections owns, or the first of types that own each other.
fn shared_key(
    run: &AnalysisRun<'_>,
    keyed: &BTreeMap<ItemId, Vec<Keyed<'_, '_>>>,
    out: &mut Vec<Lead>,
) {
    for (t, krate) in run.krates.iter().enumerate() {
        let edges = owns(run, t);
        let reach: Vec<BTreeSet<DeclId>> =
            (0..krate.decls.len()).map(|d| reached(&edges, d)).collect();
        let at = |d: DeclId| ItemId::decl(t, d);
        let held = |d: DeclId| keyed.get(&at(d)).map_or(&[][..], Vec::as_slice);
        let mut owners: BTreeMap<&str, BTreeSet<DeclId>> = BTreeMap::new();
        let mut groups: BTreeMap<(DeclId, &str), Vec<&Keyed<'_, '_>>> = BTreeMap::new();
        for (d, decl) in krate.decls.iter().enumerate() {
            if !is_owner(decl.kind) || reach[d].is_empty() {
                continue;
            }
            let mut by_key: BTreeMap<&str, Vec<&Keyed<'_, '_>>> = BTreeMap::new();
            let inner = reach[d].iter().copied().filter(|&e| e != d);
            for e in iter::once(d).chain(inner) {
                for field in held(e) {
                    by_key.entry(field.key.as_str()).or_default().push(field);
                }
            }
            for (key, group) in by_key {
                let elsewhere = group.iter().any(|k| k.field.decl != at(d));
                if group.len() >= SHARED_FROM && elsewhere {
                    owners.entry(key).or_default().insert(d);
                    groups.insert((d, key), group);
                }
            }
        }
        for (key, set) in &owners {
            for &d in set {
                let inside = |e: DeclId| {
                    e != d && reach[e].contains(&d) && (!reach[d].contains(&e) || e < d)
                };
                if set.iter().any(|&e| inside(e)) {
                    continue;
                }
                let Some(group) = groups.get(&(d, *key)) else {
                    continue;
                };
                out.push(shared_key_lead(run, at(d), group));
            }
        }
    }
}

/// Builds the lead of one owner and the collections it holds of one key.
fn shared_key_lead(run: &AnalysisRun<'_>, owner: ItemId, group: &[&Keyed<'_, '_>]) -> Lead {
    let shown = join_fmt(group, ", ", |out, k| {
        let holder = run.name(k.field.decl).unwrap_or_default();
        let _ = write!(out, "`{holder}::{}: {}`", k.field.name, k.field.ty.shown());
    });
    let evidence = format!(
        "`{}` holds `{}` in {shown}",
        run.name(owner).unwrap_or_default(),
        group[0].shown,
    );
    let mut lead = Lead::new("shared-key", Mode::DirectSyntax, evidence).item(run, owner);
    for keyed in group {
        lead = keyed.field.add(run, lead);
    }
    lead
}

/// Tells whether a declaration of this kind can own a collection: a
/// struct or a union.
fn is_owner(kind: DeclKind) -> bool {
    matches!(kind, DeclKind::Struct | DeclKind::Union)
}

/// Tells whether a type borrows or shares part of what it names: it holds
/// a reference, a raw pointer, or one of [`SHARED`] from outside the run.
fn shares(ty: &Ty) -> bool {
    let pointer = (ty.0.iter()).any(|tok| matches!(tok.code(), Some("&" | "*")));
    let shared = |name: &str| !name.starts_with('#') && SHARED.contains(&leaf(name));
    pointer || ty.names().any(shared)
}

/// Returns, for each declaration of target `t`, the structs, unions, and
/// aliases of `t` that its fields' types name, or that an alias's target
/// names; itself left out. A type that [`shares`] owns nothing, so a view
/// or a handle is no owner.
fn owns(run: &AnalysisRun<'_>, t: usize) -> Vec<BTreeSet<DeclId>> {
    let krate = &run.krates[t];
    let mut out = vec![BTreeSet::new(); krate.decls.len()];
    for (d, decl) in krate.decls.iter().enumerate() {
        let mut record = |text: &Text| {
            if shares(&Ty::of(run, t, text, None)) {
                return;
            }
            for r in text.refs() {
                let Some((target, owned)) = run.decl_of_ref(t, r) else {
                    continue;
                };
                if target != t || owned == d {
                    continue;
                }
                let kind = krate.decls[owned].kind;
                if is_owner(kind) || kind == DeclKind::Alias {
                    out[d].insert(owned);
                }
            }
        };
        match &decl.shape {
            Shape::Named if is_owner(decl.kind) => {
                for member in &decl.members {
                    if let MemberKind::Field(ty) = &member.kind {
                        record(ty);
                    }
                }
            }
            Shape::Tuple(params) => {
                for param in params {
                    record(&param.text);
                }
            }
            Shape::Alias(text) if decl.kind == DeclKind::Alias => record(text),
            Shape::Named | Shape::Enum(_) | Shape::Unit | Shape::Trait { .. } | Shape::Alias(_) => {
            }
        }
    }
    out
}

/// Returns the declarations that `d` owns, directly or through others.
fn reached(edges: &[BTreeSet<DeclId>], d: DeclId) -> BTreeSet<DeclId> {
    let mut seen = BTreeSet::new();
    let mut stack: Vec<DeclId> = edges[d].iter().copied().collect();
    while let Some(next) = stack.pop() {
        if seen.insert(next) {
            stack.extend(edges[next].iter().copied().filter(|e| !seen.contains(e)));
        }
    }
    seen
}

/// The methods that start iterating a sequence.
const ITERATES: [&str; 3] = ["into_iter", "iter", "iter_mut"];

/// The iterator adapters that may sit between [`ITERATES`] and a search.
const ADAPTERS: [&str; 6] = ["cloned", "copied", "enumerate", "filter", "map", "rev"];

/// The iterator methods that search item by item.
const SEARCHES: [&str; 3] = ["any", "find", "position"];

/// The sequence methods that scan every item.
const SCANS: [&str; 2] = ["contains", "retain"];

/// The `Vec` methods that add at the end.
const PUSHES: [&str; 4] = ["append", "extend", "extend_from_slice", "push"];

/// The slice methods that sort in place.
const SORTS: [&str; 7] = [
    "sort",
    "sort_by",
    "sort_by_cached_key",
    "sort_by_key",
    "sort_unstable",
    "sort_unstable_by",
    "sort_unstable_by_key",
];

/// The map methods that start iterating its entries, keys, or values.
const MAP_ITERATES: [&str; 9] = [
    "drain",
    "into_iter",
    "into_keys",
    "into_values",
    "iter",
    "iter_mut",
    "keys",
    "values",
    "values_mut",
];

/// The collection methods besides [`SORTS`] that change what a collection
/// holds or its order, or give mutable access to its items.
const MUTATORS: [&str; 34] = [
    "append",
    "clear",
    "dedup",
    "dedup_by",
    "dedup_by_key",
    "drain",
    "entry",
    "extend",
    "extend_from_slice",
    "first_mut",
    "get_mut",
    "insert",
    "iter_mut",
    "last_mut",
    "pop",
    "pop_back",
    "pop_first",
    "pop_front",
    "pop_last",
    "push",
    "push_back",
    "push_front",
    "remove",
    "remove_entry",
    "resize",
    "retain",
    "retain_mut",
    "reverse",
    "shift_remove",
    "split_off",
    "swap",
    "swap_remove",
    "truncate",
    "values_mut",
];

/// The fewest methods of a type that search one of its fields for a
/// `linear-search` lead outside a loop.
const SEARCHED_FROM: usize = 2;

/// The fewest methods that mutate both fields for `co-mutated`.
const CO_MUTATED_SHARED: usize = 2;

/// The least share, in percent, of the methods that mutate either field
/// that mutate both, for `co-mutated`.
const CO_MUTATED_PERCENT: usize = 80;

/// A body's item, with what its chains may start at.
struct Site<'c, 'a> {
    item: ItemId,
    /// The type that the body is a method of, whose fields `self` reaches.
    decl: Option<ItemId>,
    func: Option<&'c Func<'a>>,
}

/// What a chain starts at: a field, or a parameter by name, with its
/// declared type.
enum Start<'c, 'a> {
    Field(&'c Field<'a>),
    Param(&'c str, &'c Ty),
}

impl Start<'_, '_> {
    fn ty(&self) -> &Ty {
        match self {
            Start::Field(field) => &field.ty,
            Start::Param(_, ty) => ty,
        }
    }
}

impl<'c, 'a> Site<'c, 'a> {
    /// Returns what a chain's root is, when its type is declared.
    fn start(&self, catalog: &'c Catalog<'a>, root: &'c Root) -> Option<Start<'c, 'a>> {
        match root {
            Root::Field(name) => (catalog.fields_of(self.decl?, None))
                .find(|f| f.name == *name)
                .map(Start::Field),
            Root::Param(name) => {
                let args = &self.func?.args;
                let arg = args.iter().find(|a| a.name.as_deref() == Some(name))?;
                Some(Start::Param(name, &arg.ty))
            }
        }
    }

    /// Builds a lead of the body's item and, for a field, the field.
    fn lead(
        &self,
        run: &AnalysisRun<'_>,
        id: &'static str,
        start: &Start<'_, '_>,
        seen: &[String],
    ) -> Lead {
        let lead = Lead::new(id, Mode::DirectSyntax, seen.join(", ")).item(run, self.item);
        match start {
            Start::Field(field) => field.add(run, lead),
            Start::Param(..) => lead,
        }
    }
}

/// Returns the head of a type without the `&` and `mut` before it, with
/// a slice as `[]`.
fn held(ty: &Ty) -> Option<&str> {
    let toks = ty.deref_toks();
    if let Some(head) = generic_head(toks) {
        Some(head)
    } else {
        is_slice_toks(toks).then_some("[]")
    }
}

/// Shows a chain from its start up to and including method `last`, then
/// `args` as written after it, with ` in a loop` when it sits in one.
fn shown_chain(start: &Start<'_, '_>, chain: &OpChain, last: usize, args: &str) -> String {
    let mut out = String::from("`");
    match start {
        Start::Field(field) => {
            out.push_str("self.");
            out.push_str(&field.name);
        }
        Start::Param(name, _) => out.push_str(name),
    }
    for (i, method) in chain.methods[..=last].iter().enumerate() {
        out.push_str(if i == 0 { "." } else { "()." });
        out.push_str(method);
    }
    out.push_str(args);
    out.push('`');
    if chain.in_loop {
        out.push_str(" in a loop");
    }
    out
}

/// Finds the group's leads in operation chains.
fn ops_leads(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    let funcs: BTreeMap<ItemId, &Func<'_>> = catalog.funcs.iter().map(|f| (f.item, f)).collect();
    let mut methods: BTreeMap<ItemId, Vec<(ItemId, &[OpChain])>> = BTreeMap::new();
    for (t, krate) in run.krates.iter().enumerate() {
        for (b, body) in krate.bodies.iter().enumerate() {
            let Some(item) = run.body_items[t][b] else {
                continue;
            };
            let at = ItemId { target: t, item };
            let decl = match item {
                ItemRef::Inherent(i, _) | ItemRef::TraitImpl(i, _) => run.attached[t][i],
                _ => None,
            };
            let site = Site {
                item: at,
                decl: decl.map(|d| ItemId::decl(t, d)),
                func: funcs.get(&at).copied(),
            };
            let chains = body.facts.chains.as_slice();
            body_leads(run, catalog, &site, chains, out);
            if let Some(decl) = site.decl {
                methods.entry(decl).or_default().push((at, chains));
            }
        }
    }
    for (&decl, bodies) in &methods {
        searched_fields(run, catalog, decl, bodies, out);
        sort_after_push(run, catalog, decl, bodies, out);
        co_mutated(run, catalog, decl, bodies, out);
    }
}

/// `linear-search` at the `Vec` and slice fields of one type: one lead per
/// field, with every method that searches it, when a search sits in a
/// loop or [`SEARCHED_FROM`] or more methods search it, since a field that
/// many methods look up by scanning may want a map.
fn searched_fields(
    run: &AnalysisRun<'_>,
    catalog: &Catalog<'_>,
    decl: ItemId,
    bodies: &[(ItemId, &[OpChain])],
    out: &mut Vec<Lead>,
) {
    for field in fields_held(catalog, decl, |ty| is_sequence(held(ty))) {
        let start = Start::Field(field);
        let mut searches: BTreeMap<ItemId, Vec<String>> = BTreeMap::new();
        let mut looped = false;
        for &(method, chains) in bodies {
            for chain in on_field(chains, &field.name) {
                if let Some(last) = linear_search(chain) {
                    looped |= chain.in_loop;
                    let seen = searches.entry(method).or_default();
                    seen.push(shown_chain(&start, chain, last, ""));
                }
            }
        }
        if searches.is_empty() || (!looped && searches.len() < SEARCHED_FROM) {
            continue;
        }
        let evidence = join_fmt(&searches, "; ", |out, (&method, seen)| {
            let name = run.name(method).unwrap_or_default();
            let _ = write!(out, "`{name}` with {}", seen.join(", "));
        });
        let mut lead = Lead::new("linear-search", Mode::DirectSyntax, evidence);
        for &method in searches.keys() {
            lead = lead.item(run, method);
        }
        out.push(field.add(run, lead));
    }
}

/// Finds `front-ops-on-vec` and `sorted-unordered-map` in one body, and
/// `linear-search` at its parameters, one lead of each per root. A
/// parameter's search counts only inside a loop, since a lookup in a short
/// list that a caller passes is common.
fn body_leads(
    run: &AnalysisRun<'_>,
    catalog: &Catalog<'_>,
    site: &Site<'_, '_>,
    chains: &[OpChain],
    out: &mut Vec<Lead>,
) {
    let mut found: BTreeMap<(&'static str, &Root), Vec<String>> = BTreeMap::new();
    for chain in chains {
        let Some(start) = site.start(catalog, &chain.root) else {
            continue;
        };
        let head = held(start.ty());
        let mut note = |id: &'static str, last: usize, args: &str| {
            let seen = found.entry((id, &chain.root)).or_default();
            seen.push(shown_chain(&start, chain, last, args));
        };
        let param = matches!(start, Start::Param(..)) && chain.in_loop;
        if let Some(last) = linear_search(chain).filter(|_| param && is_sequence(head)) {
            note("linear-search", last, "");
        }
        if let Some(args) = front_op(chain).filter(|_| head == Some("Vec")) {
            note("front-ops-on-vec", 0, args);
        }
        let hashed = head.is_some_and(|h| h.ends_with("HashMap"));
        if let Some(last) = sorted_iteration(chain).filter(|_| hashed) {
            note("sorted-unordered-map", last, "");
        }
    }
    for ((id, root), seen) in found {
        if let Some(start) = site.start(catalog, root) {
            out.push(site.lead(run, id, &start, &seen));
        }
    }
}

/// Tells whether a head that [`held`] returns is a `Vec` or a slice.
fn is_sequence(head: Option<&str>) -> bool {
    matches!(head, Some("Vec" | "[]"))
}

/// `linear-search`: a chain that scans a sequence with `contains` or
/// `retain`, or iterates it and searches with `any`, `find`, or
/// `position`. Returns the index of the searching method.
fn linear_search(chain: &OpChain) -> Option<usize> {
    let methods = &chain.methods;
    let first = methods.first()?.as_str();
    if SCANS.contains(&first) {
        return Some(0);
    }
    if !ITERATES.contains(&first) {
        return None;
    }
    let at = 1 + methods[1..]
        .iter()
        .position(|m| !ADAPTERS.contains(&m.as_str()))?;
    SEARCHES.contains(&methods[at].as_str()).then_some(at)
}

/// `front-ops-on-vec`: a chain that calls `remove(0)` or `insert(0, _)`.
/// Returns its arguments as the evidence shows them.
fn front_op(chain: &OpChain) -> Option<&'static str> {
    if !chain.first_literal.as_deref().is_some_and(is_zero) {
        return None;
    }
    match chain.methods.first()?.as_str() {
        "remove" => Some("(0)"),
        "insert" => Some("(0, _)"),
        _ => None,
    }
}

/// Tells whether a literal as written is the number 0, with or without a
/// suffix such as `usize`.
fn is_zero(literal: &str) -> bool {
    let digits = literal.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '_');
    digits == "0"
}

/// `sorted-unordered-map`: a chain that iterates a map and then sorts what
/// it collects, with a `sorted` method or a sort after `collect`. Returns
/// the index of the sorting method.
fn sorted_iteration(chain: &OpChain) -> Option<usize> {
    let methods = &chain.methods;
    if !MAP_ITERATES.contains(&methods.first()?.as_str()) {
        return None;
    }
    let collected = methods.iter().position(|m| m == "collect");
    methods.iter().enumerate().skip(1).find_map(|(i, m)| {
        let after = collected.is_some_and(|c| c < i) && SORTS.contains(&m.as_str());
        (m.starts_with("sorted") || after).then_some(i)
    })
}

/// Returns the fields of a declaration whose type `keep` accepts.
fn fields_held<'c, 'a>(
    catalog: &'c Catalog<'a>,
    decl: ItemId,
    keep: impl Fn(&Ty) -> bool,
) -> impl Iterator<Item = &'c Field<'a>> {
    catalog.fields_of(decl, None).filter(move |f| keep(&f.ty))
}

/// Tells whether a type, without `&` and `mut`, is a `Vec`.
fn is_vec(ty: &Ty) -> bool {
    generic_head(ty.deref_toks()) == Some("Vec")
}

/// Returns the chains of one body that start at field `name`.
fn on_field<'b>(chains: &'b [OpChain], name: &'b str) -> impl Iterator<Item = &'b OpChain> {
    chains
        .iter()
        .filter(move |c| matches!(&c.root, Root::Field(f) if f == name))
}

/// Tells whether a chain's first method is one of `set`.
fn first_in(chain: &OpChain, set: &[&str]) -> bool {
    chain
        .methods
        .first()
        .is_some_and(|m| set.contains(&m.as_str()))
}

/// Returns whether chains of one body that start at field `name` and call
/// one of `set` first appear outside a loop (`[0]`) and inside one (`[1]`).
fn loop_levels(chains: &[OpChain], name: &str, set: &[&str]) -> [bool; 2] {
    let mut levels = [false, false];
    for chain in on_field(chains, name).filter(|c| first_in(c, set)) {
        levels[usize::from(chain.in_loop)] = true;
    }
    levels
}

/// `sort-after-push`: a `Vec` field that the same methods of its type
/// push to and sort, where one of them pushes and sorts at the same loop
/// level. A method that pushes in a loop and sorts once after it builds a
/// batch, which is no lead alone.
fn sort_after_push(
    run: &AnalysisRun<'_>,
    catalog: &Catalog<'_>,
    decl: ItemId,
    bodies: &[(ItemId, &[OpChain])],
    out: &mut Vec<Lead>,
) {
    for field in fields_held(catalog, decl, is_vec) {
        let mut pushers = BTreeSet::new();
        let mut sorters = BTreeSet::new();
        let mut level = false;
        for &(method, chains) in bodies {
            let push_levels = loop_levels(chains, &field.name, &PUSHES);
            let sort_levels = loop_levels(chains, &field.name, &SORTS);
            if push_levels != [false, false] {
                pushers.insert(method);
            }
            if sort_levels != [false, false] {
                sorters.insert(method);
            }
            level |= (push_levels[0] && sort_levels[0]) || (push_levels[1] && sort_levels[1]);
        }
        if pushers.is_empty() || pushers != sorters || !level {
            continue;
        }
        let evidence = format!(
            "`self.{}` is pushed to and sorted by {}",
            field.name,
            backticked(pushers.iter().map(|&m| run.name(m).unwrap_or_default()))
        );
        let mut lead = Lead::new("sort-after-push", Mode::DirectSyntax, evidence);
        for &method in &pushers {
            lead = lead.item(run, method);
        }
        out.push(field.add(run, lead));
    }
}

/// `co-mutated`: two collection fields of one type whose sets of mutating
/// methods share [`CO_MUTATED_SHARED`] or more methods and
/// [`CO_MUTATED_PERCENT`] percent or more of their union. A method
/// mutates a field when a chain from it assigns it, borrows it as `&mut`,
/// or calls one of [`MUTATORS`] or [`SORTS`] on it first.
fn co_mutated(
    run: &AnalysisRun<'_>,
    catalog: &Catalog<'_>,
    decl: ItemId,
    bodies: &[(ItemId, &[OpChain])],
    out: &mut Vec<Lead>,
) {
    let fields: Vec<&Field<'_>> =
        fields_held(catalog, decl, |ty| is_collection_toks(ty.deref_toks())).collect();
    let mutators: Vec<BTreeSet<ItemId>> = (fields.iter())
        .map(|field| {
            (bodies.iter())
                .filter(|(_, chains)| {
                    on_field(chains, &field.name)
                        .any(|c| c.write || first_in(c, &MUTATORS) || first_in(c, &SORTS))
                })
                .map(|&(method, _)| method)
                .collect()
        })
        .collect();
    for (i, a) in fields.iter().enumerate() {
        for (j, b) in fields.iter().enumerate().skip(i + 1) {
            let both: BTreeSet<ItemId> = mutators[i].intersection(&mutators[j]).copied().collect();
            let either = mutators[i].union(&mutators[j]).count();
            if both.len() < CO_MUTATED_SHARED || both.len() * 100 < CO_MUTATED_PERCENT * either {
                continue;
            }
            let evidence = format!(
                "`{}` and `{}` are mutated by {} of {} methods: {}",
                a.name,
                b.name,
                both.len(),
                either,
                backticked(both.iter().map(|&m| run.name(m).unwrap_or_default()))
            );
            let lead = Lead::new("co-mutated", Mode::DirectSyntax, evidence);
            out.push(b.add(run, a.add(run, lead)));
        }
    }
}

#[cfg(test)]
#[path = "containers-tests.rs"]
mod tests;
