//! The detectors of the source-observed census: what the run's resolved
//! uses, qualified paths, and name hits do not show. They report only what
//! the compilers leave quiet: an item on a library's surface, an item that
//! an `allow` or `expect` of `dead_code` reaches, a visibility wider than
//! the observed uses, uses that only tests make, items defined away from
//! their users, unused re-exports, single-caller functions, guarded error
//! paths, single-use aliases, and unused manifest dependencies. Every lead
//! rests on what the run does not see, so each names its blind spots.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::access::{Access, covers, encloses, join, reexported, spell, written as written_access};
use crate::analysis::{AnalysisRun, ItemId, ItemRef, PathKind, Use, UseKind, is_value, library_of};
use crate::census::{Context, Form, NameCount, SourceId};
use crate::manifest_facts::{DepEntry, DepKind};
use crate::md::leads::items::Catalog;
use crate::md::leads::types::{Ty, leaf};
use crate::md::leads::words::words;
use crate::md::leads::{Lead, Mode, Subject};
use crate::model::{
    DeclId, DeclKind, Holder, ItemKind, MacroKind, MemberKind, Meta, ModId, Receiver, Shape, Text,
    ValueRef, VariantFields, Vis,
};
use crate::model_body::{BodyId, Role};
use crate::root::TargetKind;
use crate::route::derive_path;
use crate::surface::module_at;
use crate::test_support::is_test_support;
use crate::typerefs::strip_raw;

/// The group's lead ids, in glossary order.
pub(crate) const IDS: &[&str] = &[
    "no-observed-name-use",
    "no-observed-path-use",
    "test-only-observed-use",
    "no-observed-construction",
    "no-observed-pattern",
    "no-observed-field-read",
    "defined-away-from-observed-users",
    "no-observed-external-use",
    "visibility-slack",
    "no-observed-reexport-use",
    "one-observed-caller",
    "guarded-error-path",
    "one-observed-alias-use",
    "no-observed-dependency-use",
];

/// The ids whose leads rest on what the run does not observe: all of them.
pub(crate) const ABSENT: &[&str] = IDS;

/// The fewest other declarations and module values an item's module holds
/// for `defined-away-from-observed-users`: a module that holds only the
/// item is its own file, which is a common layout.
const NEIGHBORS_FROM: usize = 1;

/// The fewest consuming uses for `defined-away-from-observed-users`.
const USES_FROM: usize = 2;

/// The fewest letters of a word that ties an item's name to its module's,
/// such as `harden` in `hardening`.
const STEM_FROM: usize = 4;

/// The fewest functions of a chain of single callers that one
/// `one-observed-caller` lead names whatever their sizes.
const CHAIN_FROM: usize = 3;

/// The canonical token count from which a function with one caller, off a
/// long chain, is a named step rather than an inline candidate.
const TINY_BODY: usize = 20;

/// The suffixes of a package that links a native library, which a crate
/// may depend on only to link it.
const NATIVE_SUFFIXES: [&str; 2] = ["-sys", "_sys"];

/// Finds the group's leads.
pub(crate) fn find(run: &AnalysisRun<'_>, _catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    let scope = Scope::new(run);
    let candidates = candidates(run);
    for c in &candidates {
        if scope.skipped(run, c) && !scope.unseen(run, c) {
            let count = run.census.count(c.name);
            no_observed_name_use(run, c, &count, out);
            no_observed_path_use(run, c, &count, out);
            test_only_observed_use(run, c, &count, out);
        }
    }
    variants_and_fields(run, &scope, &candidates, out);
    for c in &candidates {
        if c.support || scope.unseen(run, c) {
            continue;
        }
        defined_away(run, c, out);
        no_observed_external_use(run, c, out);
        visibility_slack(run, c, out);
    }
    no_observed_reexport_use(run, &scope, out);
    one_observed_caller(run, &scope, &candidates, out);
    guarded_error_path(run, &scope, &candidates, out);
    for c in &candidates {
        let open = !c.support && !scope.unseen(run, c);
        if open && c.kind == Kind::Decl(DeclKind::Alias) {
            one_observed_alias_use(run, c, out);
        }
    }
    no_observed_dependency_use(run, &scope, out);
}

/// Starts a lead on a candidate with the limits it names.
fn lead(
    run: &AnalysisRun<'_>,
    id: &'static str,
    mode: Mode,
    c: &Candidate<'_>,
    evidence: String,
    base: &[&'static str],
) -> Lead {
    let mut lead = Lead::new(id, mode, evidence).item(run, c.item).limits(base);
    if run.on_surface(c.item) {
        lead = lead.limits(&["external-consumers"]);
    }
    lead
}

/// `no-observed-name-use`: a quiet candidate whose name no scanned source
/// writes beyond the run's declarations of it. A field or variant of a
/// declaration that is not plain is left out, since a derive or `serde`
/// reads and builds it unseen.
fn no_observed_name_use(
    run: &AnalysisRun<'_>,
    c: &Candidate<'_>,
    count: &NameCount,
    out: &mut Vec<Lead>,
) {
    if count.uses() > 0 || generated_part(run, c) {
        return;
    }
    let evidence = format!(
        "no hit of `{}` in the scanned sources beyond its {} declaration{}",
        c.name,
        count.declared,
        if count.declared == 1 { "" } else { "s" }
    );
    out.push(lead(
        run,
        "no-observed-name-use",
        Mode::Lexical,
        c,
        evidence,
        &["generated-code", "macros"],
    ));
}

/// Tells whether a body path that the run leaves unresolved may reach an
/// associated candidate: a path whose prefix names the candidate's type
/// and whose last segment is its name, such as `Self::new` in a trait impl.
fn loose_member(run: &AnalysisRun<'_>, c: &Candidate<'_>) -> bool {
    let Some(d) = c.decl else {
        return false;
    };
    let owner = ItemId::decl(c.item.target, d);
    run.uses_of(owner).iter().any(|u| {
        let UseKind::Qualifier(e) = u.kind else {
            return false;
        };
        run.edges[e].item.is_none() && edge_path(run, e).last().map(String::as_str) == Some(c.name)
    })
}

/// `no-observed-path-use`: a quiet declaration, module value, or
/// associated item whose name production code writes outside macros, yet
/// no consuming use, resolved or a unique qualified path, reaches it. A
/// declaration counts as reached when one of its members or variants is.
fn no_observed_path_use(
    run: &AnalysisRun<'_>,
    c: &Candidate<'_>,
    count: &NameCount,
    out: &mut Vec<Lead>,
) {
    let pathed = matches!(
        c.kind,
        Kind::Decl(_) | Kind::Function | Kind::Value | Kind::Associated
    );
    let production = (count.by_place.keys()).all(|(_, _, c)| *c == Context::Production);
    if !pathed || count.uses() == 0 || !production || in_macro(run, c.name) {
        return;
    }
    if consumers(run, c.item).next().is_some() || loose_member(run, c) {
        return;
    }
    if let (Kind::Decl(_), Some(d)) = (c.kind, c.decl) {
        let t = c.item.target;
        let at = |item| ItemId { target: t, item };
        let has_member = run
            .members(t, d)
            .any(|(item, _)| consumers(run, at(item)).next().is_some());
        let has_variant = match &run.krates[t].decls[d].shape {
            Shape::Enum(variants) => (0..variants.len())
                .any(|k| consumers(run, at(ItemRef::Variant(d, k))).next().is_some()),
            Shape::Named
            | Shape::Tuple(_)
            | Shape::Unit
            | Shape::Trait { .. }
            | Shape::Alias(_) => false,
        };
        if has_member || has_variant {
            return;
        }
    }
    let evidence = format!(
        "{} production hits of `{}` outside macros, none a resolved or unique qualified path to it",
        count.uses(),
        c.name
    );
    out.push(lead(
        run,
        "no-observed-path-use",
        Mode::Resolved,
        c,
        evidence,
        &["macros"],
    ));
}

/// `test-only-observed-use`: a quiet candidate outside test support whose
/// every consuming use is a qualified path in test, bench, example, or
/// doc test code, and whose name production code writes nowhere beyond
/// its declarations, so that no bare token hides a production use. A
/// field or variant of a declaration that is not plain is left out, since
/// `serde` or a derive may build it in production unseen.
fn test_only_observed_use(
    run: &AnalysisRun<'_>,
    c: &Candidate<'_>,
    count: &NameCount,
    out: &mut Vec<Lead>,
) {
    let produced = hits_in(count, Context::Production) > count.declared;
    if c.support || produced || generated_part(run, c) {
        return;
    }
    let uses: Vec<&Use> = consumers(run, c.item).collect();
    let tested = |u: &&Use| {
        matches!(
            u.context,
            Context::Test | Context::Bench | Context::Example | Context::Doctest
        )
    };
    if uses.is_empty() || !uses.iter().all(tested) {
        return;
    }
    let mut contexts: Vec<&str> = (uses.iter())
        .map(|u| match u.context {
            Context::Bench => "bench",
            Context::Example => "example",
            Context::Doctest => "doc test",
            Context::Test | Context::Production | Context::Build => "test",
        })
        .collect();
    contexts.sort_unstable();
    contexts.dedup();
    let evidence = format!(
        "{} qualified paths, all in {} code, and no production hit beyond its declarations",
        uses.len(),
        contexts.join(" and ")
    );
    out.push(lead(
        run,
        "test-only-observed-use",
        Mode::Lexical,
        c,
        evidence,
        &["macros"],
    ));
}

/// Tells whether a name and a module's name share a word stem: one word
/// of [`STEM_FROM`] or more letters that starts the other.
fn namesake(name: &str, module: &str) -> bool {
    let theirs = words(module);
    words(name).iter().any(|word| {
        theirs.iter().any(|other| {
            let (short, long) = if word.len() <= other.len() {
                (word, other)
            } else {
                (other, word)
            };
            short.len() >= STEM_FROM && long.starts_with(short.as_str())
        })
    })
}

/// Returns the module an item is in: a module's is itself, a part's is its
/// declaration's, and an impl member's is its type's, or the impl's for an
/// impl of no declaration of the run.
fn home(run: &AnalysisRun<'_>, item: ItemId) -> ModId {
    let krate = &run.krates[item.target];
    match item.item {
        ItemRef::Module(m) => m,
        ItemRef::Decl(d) | ItemRef::Own(d, _) | ItemRef::Variant(d, _) => krate.decls[d].module,
        ItemRef::Value(at) => at.module,
        ItemRef::Inherent(i, _) | ItemRef::TraitImpl(i, _) => run.impl_home(item.target, i),
    }
}

/// Tells whether an item is part of a candidate: the candidate itself, or a
/// field, variant, trait item, or impl member of its declaration.
fn part_of(run: &AnalysisRun<'_>, c: &Candidate<'_>, item: ItemId) -> bool {
    if item.target != c.item.target {
        return false;
    }
    match (item.item, c.item.item) {
        (ItemRef::Own(x, _) | ItemRef::Variant(x, _), ItemRef::Decl(d)) => x == d,
        (ItemRef::Inherent(i, _) | ItemRef::TraitImpl(i, _), ItemRef::Decl(d)) => {
            run.attached[item.target][i] == Some(d)
        }
        (item, own) => item == own,
    }
}

/// Tells whether an item is another item of a candidate's module.
fn neighbor(run: &AnalysisRun<'_>, c: &Candidate<'_>, item: ItemId) -> bool {
    item.target == c.item.target && !part_of(run, c, item) && home(run, item) == c.module
}

/// Returns the texts a candidate's declaration writes and the bodies it
/// owns: a function's signature, generics and bounds included, and block, a
/// constant's or static's type and initializer, and a declaration's fields,
/// variants, alias target, and members, its impls' members included. `None`
/// for any other item.
fn written<'a>(run: &AnalysisRun<'a>, c: &Candidate<'_>) -> Option<(Vec<&'a Text>, Vec<BodyId>)> {
    let t = c.item.target;
    let krate = &run.krates[t];
    let mut texts: Vec<&'a Text> = Vec::new();
    let mut bodies: Vec<BodyId> = run.body_of(c.item).into_iter().collect();
    match c.item.item {
        ItemRef::Value(at) => match &krate.modules[at.module].items[at.item].kind {
            ItemKind::Fn(sig) => texts.extend(sig.texts()),
            ItemKind::Const { ty, .. } | ItemKind::Static { ty, .. } => texts.push(ty),
            ItemKind::Reexport { .. }
            | ItemKind::Foreign { .. }
            | ItemKind::Mark(_)
            | ItemKind::Unsupported(_) => return None,
        },
        ItemRef::Decl(d) => {
            for (part, member) in run.members(t, d) {
                match &member.kind {
                    MemberKind::Fn(sig) => texts.extend(sig.texts()),
                    MemberKind::Field(ty) | MemberKind::Const { ty, .. } | MemberKind::Type(ty) => {
                        texts.push(ty);
                    }
                    MemberKind::Mark(_) | MemberKind::Unsupported(_) => {}
                }
                bodies.extend(run.body_of(ItemId {
                    target: t,
                    item: part,
                }));
            }
            match &krate.decls[d].shape {
                Shape::Tuple(params) => texts.extend(params.iter().map(|p| &p.text)),
                Shape::Enum(variants) => {
                    for variant in variants {
                        if let VariantFields::Tuple(params) | VariantFields::Named(params) =
                            &variant.fields
                        {
                            texts.extend(params.iter().map(|p| &p.text));
                        }
                    }
                }
                Shape::Alias(target) => texts.push(target),
                Shape::Named | Shape::Unit | Shape::Trait { .. } => {}
            }
        }
        ItemRef::Module(_)
        | ItemRef::Own(..)
        | ItemRef::Variant(..)
        | ItemRef::Inherent(..)
        | ItemRef::TraitImpl(..) => return None,
    }
    Some((texts, bodies))
}

/// Tells whether a candidate is tied to its own module: its name shares a
/// word stem with the module's, or a type its texts name, an item its
/// bodies reach, or a name its bodies call as a method or write in macro
/// arguments is another item of that module, or the candidate is no
/// function, constant, static, or declaration.
fn tied(run: &AnalysisRun<'_>, c: &Candidate<'_>) -> bool {
    let t = c.item.target;
    let krate = &run.krates[t];
    let own = krate.modules[c.module].path.last();
    if own.is_some_and(|module| namesake(c.name, module)) {
        return true;
    }
    let Some((texts, bodies)) = written(run, c) else {
        return true;
    };
    let typed = |r| {
        run.item_of_ref(t, r)
            .is_some_and(|item| neighbor(run, c, item))
    };
    if texts.iter().flat_map(|text| text.refs()).any(typed) {
        return true;
    }
    let reached = |item: Option<ItemId>| item.is_some_and(|item| neighbor(run, c, item));
    let edges = bodies.iter().flat_map(|&b| run.edges_from(t, b));
    if edges
        .into_iter()
        .any(|e| reached(e.item) || reached(e.prefix))
    {
        return true;
    }
    let mut names: BTreeSet<&str> = BTreeSet::new();
    for (d, decl) in krate.decls.iter().enumerate() {
        if decl.module == c.module && c.decl != Some(d) {
            names.insert(&decl.name);
            names.extend(run.members(t, d).map(|(_, member)| member.name.as_str()));
        }
    }
    let values = krate.modules[c.module].items.iter();
    names.extend(
        values
            .filter(|item| item.name != c.name)
            .map(|item| item.name.as_str()),
    );
    bodies.iter().any(|&b| {
        let facts = &krate.bodies[b].facts;
        (facts.methods.iter().chain(&facts.macro_idents)).any(|name| names.contains(name.as_str()))
    })
}

/// Tells whether a use is in a body that is part of the candidate, such as
/// a method of its type.
fn own_body(run: &AnalysisRun<'_>, c: &Candidate<'_>, found: &Use) -> bool {
    let (UseKind::Path(e) | UseKind::Qualifier(e)) = found.kind else {
        return false;
    };
    let edge = &run.edges[e];
    let owner = run.body_items[edge.target][edge.body];
    owner.is_some_and(|item| {
        let item = ItemId {
            target: edge.target,
            item,
        };
        part_of(run, c, item)
    })
}

/// Returns the declarations and module values of module `m` of target `t`.
fn held(run: &AnalysisRun<'_>, t: usize, m: ModId) -> Vec<ItemId> {
    let krate = &run.krates[t];
    let at = |item| ItemId { target: t, item };
    let decls = (krate.decls.iter().enumerate())
        .filter(|(_, decl)| decl.module == m)
        .map(|(d, _)| at(ItemRef::Decl(d)));
    let values = (krate.modules[m].items.iter().enumerate())
        .filter(|(_, item)| is_value(&item.kind))
        .map(|(k, _)| at(ItemRef::Value(ValueRef { module: m, item: k })));
    decls.chain(values).collect()
}

/// `defined-away-from-observed-users`: a declaration or module value off
/// every surface, in a module that holds other items, that nothing ties to
/// that module, whose two or more consuming uses outside its own bodies,
/// re-exports left out, are all in one other module of its target that is
/// not around its own, and that is the one item the user module takes from
/// its module. A module's entry point that reaches the rest of its module,
/// a helper module that gives one user several items, and a child's item
/// that its parent uses are the common split of one concern. Every hit of
/// its name is in its own file or that module's file, outside macros and
/// test code, so no bare token hides a user.
fn defined_away(run: &AnalysisRun<'_>, c: &Candidate<'_>, out: &mut Vec<Lead>) {
    let t = c.item.target;
    let listed = matches!(c.kind, Kind::Decl(_) | Kind::Function | Kind::Value);
    let neighbors: Vec<ItemId> = (held(run, t, c.module).into_iter())
        .filter(|&item| item != c.item)
        .collect();
    if !listed || run.on_surface(c.item) || neighbors.len() < NEIGHBORS_FROM {
        return;
    }
    let seen: Vec<&Use> = consumers(run, c.item)
        .filter(|u| u.kind != UseKind::Reexport && !own_body(run, c, u))
        .collect();
    let place_of = |u: &Use| (run.census.sources[u.source].target, u.module);
    let Some(first) = seen.first() else {
        return;
    };
    let place = place_of(first);
    let (Some(user_target), Some(user)) = place else {
        return;
    };
    if !seen.iter().all(|u| place_of(u) == place) {
        return;
    }
    let krate = &run.krates[t];
    let (own, theirs) = (&krate.modules[c.module].path, &krate.modules[user].path);
    if user_target != t || own.starts_with(theirs) || seen.len() < USES_FROM || tied(run, c) {
        return;
    }
    let shared = neighbors.into_iter().any(|item| {
        consumers(run, item).any(|u| u.kind != UseKind::Reexport && u.module == Some(user))
    });
    if shared {
        return;
    }
    let Some(loc) = run.loc(c.item) else {
        return;
    };
    let files = [
        run.census.tree_source(t, loc.file),
        run.census.tree_source(t, krate.modules[user].file),
    ];
    let stray = (run.census.token_hits(c.name).iter()).any(|hit| !files.contains(&hit.source));
    if stray || elsewhere(&run.census.count(c.name)) || in_macro(run, c.name) {
        return;
    }
    let lexical = seen.iter().all(|u| matches!(u.kind, UseKind::Qualified(_)));
    let mode = if lexical {
        Mode::Lexical
    } else {
        Mode::Resolved
    };
    let evidence = format!(
        "{} observed uses, all in `{}`; nothing ties it to `{}`",
        seen.len(),
        module_name(run, t, user),
        module_name(run, t, c.module)
    );
    out.push(lead(
        run,
        "defined-away-from-observed-users",
        mode,
        c,
        evidence,
        &["macros"],
    ));
}

/// `no-observed-external-use`: a declaration or module value on the
/// surface of a library whose package does not allow publishing, so that
/// every consumer is a crate of its repository, without `doc(hidden)`,
/// whose consuming uses are all in its own target's tree and whose name
/// no other target, package test, bench, example, or doc test writes. A
/// declaration that a signature names stays out, since a public signature
/// may expose it to users who never write its name.
fn no_observed_external_use(run: &AnalysisRun<'_>, c: &Candidate<'_>, out: &mut Vec<Lead>) {
    let t = c.item.target;
    let info = &run.targets[t];
    let listed = matches!(c.kind, Kind::Decl(_) | Kind::Function | Kind::Value);
    let published = run.packages[info.package].facts.publish_allowed;
    if !listed || info.kind != TargetKind::Lib || published || !run.on_surface(c.item) {
        return;
    }
    if c.meta.attrs.iter().any(|attr| attr == "doc(hidden)") {
        return;
    }
    let inside = |source: SourceId| {
        let source = &run.census.sources[source];
        source.target == Some(t) && source.context != Context::Doctest
    };
    let uses: Vec<&Use> = consumers(run, c.item).collect();
    if uses.is_empty() || !uses.iter().all(|u| inside(u.source)) {
        return;
    }
    let signed = uses.iter().any(|u| u.kind == UseKind::Signature);
    let named = (run.census.token_hits(c.name).iter()).any(|hit| !inside(hit.source));
    if (signed && matches!(c.kind, Kind::Decl(_))) || named || in_macro(run, c.name) {
        return;
    }
    let evidence = format!(
        "{} observed uses, all inside `{}`; no other target of the run writes `{}`",
        uses.len(),
        info.crate_name,
        c.name
    );
    out.push(lead(
        run,
        "no-observed-external-use",
        Mode::Lexical,
        c,
        evidence,
        &["macros"],
    ));
}

/// `visibility-slack`: a declaration, function, constant, static, or
/// associated function or constant whose observed uses need less reach
/// than it has. The need is the lowest module that holds the item's own
/// module and every use, widened to the reach of each re-export of it.
/// Every use must be in its own target's tree, and every hit of its name,
/// which the run declares once, in a file that the need holds whole. A
/// library's surface item, a `pub` item of a library, which
/// `pub-off-surface` names, and a declaration that a signature names stay
/// out. The lead is lexical when only qualified paths of the census widen
/// the need.
fn visibility_slack(run: &AnalysisRun<'_>, c: &Candidate<'_>, out: &mut Vec<Lead>) {
    let t = c.item.target;
    let krate = &run.krates[t];
    let listed = matches!(
        c.kind,
        Kind::Decl(_) | Kind::Function | Kind::Value | Kind::Associated
    );
    let lib = run.targets[t].kind == TargetKind::Lib;
    let unique = run.census.declared(c.name) == 1;
    let open = run.on_surface(c.item) || (lib && c.vis == Vis::Public);
    if !listed || !unique || open || in_macro(run, c.name) {
        return;
    }
    let Some(reach) = run.access_of(c.item) else {
        return;
    };
    let uses: Vec<&Use> = consumers(run, c.item).collect();
    let signed = uses.iter().any(|u| u.kind == UseKind::Signature);
    if uses.is_empty() || (signed && matches!(c.kind, Kind::Decl(_))) {
        return;
    }
    let mut need = Access::Within(c.module);
    let mut resolved = need;
    for u in &uses {
        let source = &run.census.sources[u.source];
        if source.target != Some(t) || source.context == Context::Doctest {
            return;
        }
        let at = Access::Within(u.module.unwrap_or(0));
        need = join(krate, need, at);
        if !matches!(u.kind, UseKind::Qualified(_)) {
            resolved = join(krate, resolved, at);
        }
    }
    for (m, module) in krate.modules.iter().enumerate() {
        for item in &module.items {
            if let ItemKind::Reexport { text, .. } = &item.kind {
                if reexported(krate, m, text) == Some(c.item.item) {
                    need = join(krate, need, written_access(krate, item.vis, m));
                }
            }
        }
    }
    let Access::Within(holder) = need else {
        return;
    };
    if need == reach || !covers(krate, reach, need) {
        return;
    }
    for hit in run.census.token_hits(c.name) {
        let source = &run.census.sources[hit.source];
        let tree = source.target == Some(t) && source.context != Context::Doctest;
        let Some(f) = source.file.filter(|_| tree) else {
            return;
        };
        if !(run.scopes[t][f].iter()).all(|&(_, m)| encloses(krate, holder, m)) {
            return;
        }
    }
    let mode = if covers(krate, resolved, need) {
        Mode::Resolved
    } else {
        Mode::Lexical
    };
    let reaches = spell(krate, reach, c.module);
    let written = if reaches == c.meta.vis {
        format!("`{reaches}`")
    } else {
        format!("`{}` reaches `{reaches}`", c.meta.vis)
    };
    let evidence = format!(
        "{written}, but every observed use is inside what `{}` reaches",
        spell(krate, need, c.module)
    );
    out.push(lead(
        run,
        "visibility-slack",
        mode,
        c,
        evidence,
        &["generated-code", "macros", "method-calls"],
    ));
}

/// Records the target module reached by one glob import path.
fn record_glob(
    run: &AnalysisRun<'_>,
    u: usize,
    from: ModId,
    path: &[String],
    global: bool,
    out: &mut BTreeSet<(usize, ModId)>,
) {
    let krate = &run.krates[u];
    if let Some(m) = module_at(krate, from, path, global) {
        out.insert((u, m));
        return;
    }
    let Some((first, rest)) = path.split_first() else {
        return;
    };
    if let Some(&t) = run.analysis_deps[u].get(first) {
        if let Some(m) = module_at(&run.krates[t], 0, rest, false) {
            out.insert((t, m));
        }
    }
}

/// Returns the modules that a glob import of the run's production code
/// imports from, with their targets: a `use` of `path::*`, or a `pub use`
/// of one.
fn globbed(run: &AnalysisRun<'_>) -> BTreeSet<(usize, ModId)> {
    let mut out = BTreeSet::new();
    for (u, krate) in run.krates.iter().enumerate() {
        for (from, module) in krate.modules.iter().enumerate() {
            for import in module.uses.iter().filter(|import| import.name.is_none()) {
                record_glob(run, u, from, &import.path, import.global, &mut out);
            }
            for item in &module.items {
                if let (ItemKind::Reexport { text, .. }, "*") = (&item.kind, item.name.as_str()) {
                    let written = text.visible(&krate.refs);
                    let global = written.starts_with("::");
                    let segments = written.trim_start_matches("::").split("::");
                    let path: Vec<String> = segments
                        .filter(|s| *s != "*")
                        .map(|s| strip_raw(s).to_owned())
                        .collect();
                    record_glob(run, u, from, &path, global, &mut out);
                }
            }
        }
    }
    out
}

/// Tells whether a re-export of target `t` names a declaration that a
/// signature of the run names, which the re-export may only make nameable
/// to the users of that signature.
fn nameable(run: &AnalysisRun<'_>, t: usize, text: &Text) -> bool {
    let reached = text.refs().next().and_then(|r| run.item_of_ref(t, r));
    reached.is_some_and(|item| {
        matches!(item.item, ItemRef::Decl(_))
            && (run.uses_of(item).iter()).any(|u| u.kind == UseKind::Signature)
    })
}

/// `no-observed-reexport-use`: a `pub use` of one name in a binary, or in
/// a library whose package does not allow publishing, when no qualified
/// path of the run writes that name right after the re-exporting module's
/// name, the name another target writes for the crate at the root, or
/// `crate`, `self`, or `super`, and no glob import of production code
/// reads the module. A name that test code writes is left out, since its
/// glob imports go unread, and so is a declaration that a signature
/// names, since the re-export may keep it nameable.
fn no_observed_reexport_use(run: &AnalysisRun<'_>, scope: &Scope<'_>, out: &mut Vec<Lead>) {
    let mut pairs: BTreeSet<(&str, &str)> = BTreeSet::new();
    for path in &run.census.paths {
        pairs.extend(
            path.segments
                .windows(2)
                .map(|w| (w[0].as_str(), w[1].as_str())),
        );
    }
    let globbed = globbed(run);
    for (t, krate) in run.krates.iter().enumerate() {
        let info = &run.targets[t];
        let lib = info.kind == TargetKind::Lib;
        if scope.blind_surface(t) || (lib && run.packages[info.package].facts.publish_allowed) {
            continue;
        }
        let mut roots: Vec<&str> = vec![info.crate_name.as_str()];
        for deps in &run.analysis_deps {
            roots.extend(
                deps.iter()
                    .filter(|&(_, &d)| d == t)
                    .map(|(n, _)| n.as_str()),
            );
        }
        for (m, module) in krate.modules.iter().enumerate() {
            if module.test_support || globbed.contains(&(t, m)) {
                continue;
            }
            let own = module.path.last().map(|n| strip_raw(n));
            let mut through: Vec<&str> = vec!["crate", "self", "super"];
            match own {
                Some(name) => through.push(name),
                None => through.extend(&roots),
            }
            for item in &module.items {
                let ItemKind::Reexport { text, .. } = &item.kind else {
                    continue;
                };
                let name = strip_raw(&item.name);
                let shown = item.vis == Vis::Public && name != "*";
                if !shown || is_test_support(&item.meta.cfgs) {
                    continue;
                }
                let imported = through.iter().any(|q| pairs.contains(&(*q, name)));
                if imported || elsewhere(&run.census.count(name)) || nameable(run, t, text) {
                    continue;
                }
                let evidence = format!(
                    "`pub use {}`, but no observed path imports `{name}` through `{}`",
                    text.visible(&krate.refs),
                    module_name(run, t, m)
                );
                let mut lead = Lead::new("no-observed-reexport-use", Mode::Lexical, evidence);
                let mut path = module.path.clone();
                path.push(name.to_owned());
                lead.subjects.push(Subject {
                    target: t,
                    module: m,
                    path,
                });
                let base: &[&str] = if lib {
                    &["macros", "external-consumers"]
                } else {
                    &["macros"]
                };
                out.push(lead.at(t, item.loc).limits(base));
            }
        }
    }
}

/// Returns the single other item whose body calls `item` directly, along
/// with how many direct calls that body makes, when every edge to `item`
/// is a direct call from that one body.
fn sole_caller(run: &AnalysisRun<'_>, item: ItemId) -> Option<(ItemId, usize)> {
    let mut count = 0;
    let mut origin: Option<(usize, BodyId)> = None;
    for edge in run.edges_to(item) {
        if edge.kind != PathKind::Call(Role::Call) {
            return None;
        }
        let at = (edge.target, edge.body);
        match origin {
            Some(prev) if prev != at => return None,
            None => origin = Some(at),
            Some(_) => {}
        }
        count += 1;
    }
    let (ct, cb) = origin?;
    let caller = ItemId {
        target: ct,
        item: run.body_items[ct][cb]?,
    };
    (caller != item).then_some((caller, count))
}

/// Tells whether a candidate is a module function or inherent impl function,
/// including `self` methods only when `include_methods` is true.
fn is_fn(run: &AnalysisRun<'_>, c: &Candidate<'_>, include_methods: bool) -> bool {
    match c.kind {
        Kind::Function => true,
        Kind::Method => include_methods,
        Kind::Associated => matches!(
            run.member(c.item.target, c.item.item).map(|m| &m.kind),
            Some(MemberKind::Fn(_))
        ),
        Kind::Decl(_) | Kind::Value | Kind::Field | Kind::Variant | Kind::TraitItem => false,
    }
}

/// `one-observed-caller`: a private function of a module or an inherent
/// impl, other than `main`, whose every edge is a call from one body other
/// than its own, when the hits of its name beyond the run's declarations
/// are exactly those calls, so that no call in macro arguments, test code,
/// or method syntax hides. Functions whose one caller is such a function
/// form a chain: one lead names a chain of [`CHAIN_FROM`] or more, and a
/// shorter chain yields a lead for each function of fewer than
/// [`TINY_BODY`] canonical tokens. A larger helper with one caller is the
/// common way to name a step, so it alone is no lead.
fn one_observed_caller(
    run: &AnalysisRun<'_>,
    scope: &Scope<'_>,
    candidates: &[Candidate<'_>],
    out: &mut Vec<Lead>,
) {
    let mut sole: BTreeMap<ItemId, ItemId> = BTreeMap::new();
    for c in candidates {
        let open = is_fn(run, c, false) && c.vis == Vis::Private && c.name != "main" && !c.support;
        if !open || scope.unseen(run, c) {
            continue;
        }
        let Some((caller, calls)) = sole_caller(run, c.item) else {
            continue;
        };
        if run.census.count(c.name).uses() == calls {
            sole.insert(c.item, caller);
        }
    }
    let mut chains: BTreeMap<ItemId, Vec<ItemId>> = BTreeMap::new();
    for &callee in sole.keys() {
        let mut top = callee;
        let mut seen = BTreeSet::from([callee]);
        while let Some(&caller) = sole.get(&top) {
            if !sole.contains_key(&caller) || !seen.insert(caller) {
                break;
            }
            top = caller;
        }
        chains.entry(top).or_default().push(callee);
    }
    let tokens = |item: ItemId| {
        let body = run.body_of(item);
        body.map_or(0, |b| {
            run.krates[item.target].bodies[b].facts.fingerprint.tokens
        })
    };
    for chain in chains.into_values() {
        if chain.len() >= CHAIN_FROM {
            out.push(caller_lead(run, &sole, &chain, tokens));
            continue;
        }
        for &callee in chain.iter().filter(|&&callee| tokens(callee) < TINY_BODY) {
            out.push(caller_lead(run, &sole, &[callee], tokens));
        }
    }
}

/// Builds a `one-observed-caller` lead on functions with one observed
/// caller each, named with their sizes and callers.
fn caller_lead(
    run: &AnalysisRun<'_>,
    sole: &BTreeMap<ItemId, ItemId>,
    callees: &[ItemId],
    tokens: impl Fn(ItemId) -> usize,
) -> Lead {
    let mut evidence = String::from("one observed caller each: ");
    for (i, &callee) in callees.iter().enumerate() {
        if i > 0 {
            evidence.push_str(", ");
        }
        let _ = write!(
            evidence,
            "`{}` of {} tokens from `{}`",
            run.path(callee).join("::"),
            tokens(callee),
            run.path(sole[&callee]).join("::")
        );
    }
    let mut lead = Lead::new("one-observed-caller", Mode::Resolved, evidence);
    for &callee in callees {
        lead = lead.item(run, callee);
    }
    lead.limits(&["generated-code", "macros"])
}

/// Tells whether an item is a function of a module or an impl that returns
/// a `Result`.
fn returns_result(run: &AnalysisRun<'_>, item: ItemId) -> bool {
    let t = item.target;
    let sig = match item.item {
        ItemRef::Value(at) => match &run.krates[t].modules[at.module].items[at.item].kind {
            ItemKind::Fn(sig) => Some(sig),
            ItemKind::Const { .. }
            | ItemKind::Static { .. }
            | ItemKind::Foreign { .. }
            | ItemKind::Reexport { .. }
            | ItemKind::Mark(_)
            | ItemKind::Unsupported(_) => None,
        },
        ItemRef::Module(_)
        | ItemRef::Decl(_)
        | ItemRef::Own(..)
        | ItemRef::Variant(..)
        | ItemRef::Inherent(..)
        | ItemRef::TraitImpl(..) => match run.member(t, item.item).map(|member| &member.kind) {
            Some(MemberKind::Fn(sig)) => Some(sig),
            Some(
                MemberKind::Field(_)
                | MemberKind::Const { .. }
                | MemberKind::Type(_)
                | MemberKind::Mark(_)
                | MemberKind::Unsupported(_),
            )
            | None => None,
        },
    };
    let ret = sig.and_then(|sig| sig.ret.as_ref());
    ret.is_some_and(|ret| Ty::of(run, t, ret, None).is_result())
}

/// `guarded-error-path`: a function that is not `pub`, of a module or an
/// inherent impl, outside test support, that returns a `Result` and builds
/// an `Err`, whose every observed edge is a direct call from one function
/// of production code other than its own, and whose name, which the run
/// declares once and no macro argument writes, production code writes
/// only at those calls while test code writes it too. The caller returns
/// no `Result`, so it handles the error rather than passing it on, and is
/// not the stem of the function's name, as `start` is of `start_with`, a
/// seam that lets tests pass their own parts. The tests reach the error
/// path that the one caller may already rule out.
fn guarded_error_path(
    run: &AnalysisRun<'_>,
    scope: &Scope<'_>,
    candidates: &[Candidate<'_>],
    out: &mut Vec<Lead>,
) {
    let support: BTreeSet<ItemId> = (candidates.iter().filter(|c| c.support))
        .map(|c| c.item)
        .collect();
    for c in candidates {
        let t = c.item.target;
        let open = is_fn(run, c, true) && c.vis != Vis::Public && !c.support;
        let unique = run.census.declared(c.name) == 1 && !in_macro(run, c.name);
        if !open || !unique || scope.unseen(run, c) || !returns_result(run, c.item) {
            continue;
        }
        let builds =
            (run.body_of(c.item)).is_some_and(|b| run.krates[t].bodies[b].facts.counts.errs > 0);
        if !builds {
            continue;
        }
        let Some((caller, calls)) = sole_caller(run, c.item) else {
            continue;
        };
        let count = run.census.count(c.name);
        let produced = hits_in(&count, Context::Production).saturating_sub(count.declared);
        let tested = hits_in(&count, Context::Test);
        let sole = !support.contains(&caller) && produced == calls;
        let caller_path = run.path(caller);
        let seam = caller_path.last().is_some_and(|name| {
            c.name
                .strip_prefix(strip_raw(name))
                .is_some_and(|rest| rest.starts_with('_'))
        });
        if !sole || tested == 0 || seam || returns_result(run, caller) {
            continue;
        }
        let evidence = format!(
            "`{}` returns a `Result` and builds `Err`; its one observed production caller is `{}`, and test code writes `{}` {tested} times, so the caller may already rule the error out",
            c.name,
            caller_path.join("::"),
            c.name
        );
        out.push(lead(
            run,
            "guarded-error-path",
            Mode::Lexical,
            c,
            evidence,
            &["generated-code", "macros"],
        ));
    }
}

/// `one-observed-alias-use`: a type alias whose name the scanned sources
/// write once beyond the run's declarations, where a consuming use other
/// than a re-export resolves to it.
fn one_observed_alias_use(run: &AnalysisRun<'_>, c: &Candidate<'_>, out: &mut Vec<Lead>) {
    let Some(first) = consumers(run, c.item).find(|u| u.kind != UseKind::Reexport) else {
        return;
    };
    if run.census.count(c.name).uses() != 1 {
        return;
    }
    let source = &run.census.sources[first.source];
    let place: Cow<'_, str> = match (source.target, first.module) {
        (Some(t), Some(m)) => Cow::Owned(format!("`{}`", module_name(run, t, m))),
        _ => Cow::Borrowed(&source.rel),
    };
    let evidence = format!(
        "one hit of `{}` beyond its declaration, a use in {place}",
        c.name
    );
    out.push(lead(
        run,
        "one-observed-alias-use",
        Mode::Resolved,
        c,
        evidence,
        &["macros"],
    ));
}

/// Returns the contexts whose code can use a dependency entry.
fn dep_contexts(kind: DepKind) -> &'static [Context] {
    match kind {
        DepKind::Normal => &[Context::Production],
        DepKind::Build => &[Context::Build],
        DepKind::Dev => &[
            Context::Test,
            Context::Bench,
            Context::Example,
            Context::Doctest,
        ],
    }
}

/// Returns the table a dependency entry is in, as a manifest writes it.
fn dep_table(dep: &DepEntry) -> Cow<'static, str> {
    let kind = dep.kind.table();
    match &dep.target {
        Some(target) => Cow::Owned(format!("target.'{target}'.{kind}")),
        None => Cow::Borrowed(kind),
    }
}

/// `no-observed-dependency-use`: a dependency entry of a package whose
/// code the census reads in full, so of none that uses `include!`, when no
/// source of the package in a context that can use the entry writes the
/// crate name the entry gives, with `-` read as `_` or dropped. A native
/// `-sys` package, the package itself, which a dev entry names to turn on
/// features, and a dev entry beside a normal or build entry of one name,
/// which may only add features, are left out.
fn no_observed_dependency_use(run: &AnalysisRun<'_>, scope: &Scope<'_>, out: &mut Vec<Lead>) {
    for (p, package) in run.packages.iter().enumerate() {
        let lib = library_of(run.targets, p);
        let Some(home) = lib.or_else(|| run.targets.iter().position(|t| t.package == p)) else {
            continue;
        };
        if scope.unread(p) {
            continue;
        }
        let facts = &package.facts;
        let deps = &facts.deps;
        for dep in deps {
            let native = NATIVE_SUFFIXES.iter().any(|s| dep.name.ends_with(s));
            let named = dep.package.as_ref().unwrap_or(&dep.name);
            let itself = facts.name.as_ref() == Some(named);
            let augments = dep.kind == DepKind::Dev
                && (deps.iter()).any(|d| d.name == dep.name && d.kind != DepKind::Dev);
            if native || itself || augments {
                continue;
            }
            let (underscored, stripped): (Cow<'_, str>, Option<String>) = if dep.name.contains('-')
            {
                (
                    Cow::Owned(dep.name.replace('-', "_")),
                    Some(dep.name.replace('-', "")),
                )
            } else {
                (Cow::Borrowed(dep.name.as_str()), None)
            };
            let wanted = dep_contexts(dep.kind);
            let has_hit = |name: &str| {
                (run.census.token_hits(name).iter()).any(|hit| {
                    wanted.contains(&hit.context) && run.census.sources[hit.source].package == p
                })
            };
            if has_hit(&underscored) || stripped.as_deref().is_some_and(has_hit) {
                continue;
            }
            let place = match dep.kind {
                DepKind::Normal => "production",
                DepKind::Build => "build script",
                DepKind::Dev => "test, bench, example, or doc test",
            };
            let evidence = format!(
                "`{}` in `[{}]`, but no {place} source of the package writes `{underscored}`",
                dep.name,
                dep_table(dep),
            );
            let mut lead = Lead::new("no-observed-dependency-use", Mode::Lexical, evidence);
            lead.subjects.push(Subject {
                target: home,
                module: 0,
                path: vec![dep.name.clone()],
            });
            let limits: &[&str] = if dep.target.is_some() {
                &["generated-code", "macros", "cfg-selection"]
            } else {
                &["generated-code", "macros"]
            };
            out.push(lead.limits(limits));
        }
    }
}

/// The lints whose `allow` or `expect` keeps the compiler quiet about an
/// unused item.
const DEAD_LINTS: [&str; 2] = ["dead_code", "unused"];

/// The attributes that hand an item to code outside the run's sources: a
/// linker symbol, or a procedural macro's entry point.
const EXPORTS: [&str; 5] = [
    "export_name",
    "no_mangle",
    "proc_macro",
    "proc_macro_attribute",
    "proc_macro_derive",
];

/// The module problems that leave some of a target's code unread.
const UNREAD: [&str; 3] = ["missing file", "module file loop", "unparsable file"];

/// The macro that pulls a file into a source, which the census does not
/// read.
const INCLUDE: &str = "include";

/// What kind of item a candidate is, which decides how the run can observe
/// its uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A struct, enum, union, trait, trait alias, or type alias.
    Decl(DeclKind),
    /// A module's function.
    Function,
    /// A module's constant, static, or extern item.
    Value,
    /// A named field of a struct or union.
    Field,
    Variant,
    /// A trait's own function, constant, or type.
    TraitItem,
    /// An inherent function that takes `self`.
    Method,
    /// An inherent function without `self`, or an inherent constant.
    Associated,
}

/// One item that a census detector may report.
struct Candidate<'a> {
    item: ItemId,
    /// Its name without `r#`.
    name: &'a str,
    kind: Kind,
    vis: Vis,
    meta: &'a Meta,
    /// The module whose lint attributes reach it: its own, its
    /// declaration's, or its impl's.
    module: ModId,
    /// Its declaration: its own, or that of its field, variant, or trait,
    /// or the type of its impl.
    decl: Option<DeclId>,
    /// The inherent impl that holds it.
    holder: Option<usize>,
    support: bool,
}

/// Returns every module value, declaration, named field, variant, trait
/// item, and inherent member of the run.
fn candidates<'a>(run: &'a AnalysisRun<'a>) -> Vec<Candidate<'a>> {
    let mut out = Vec::new();
    for (t, krate) in run.krates.iter().enumerate() {
        let at = |item| ItemId { target: t, item };
        for (m, module) in krate.modules.iter().enumerate() {
            for (k, item) in module.items.iter().enumerate() {
                let kind = match item.kind {
                    ItemKind::Fn(_) => Kind::Function,
                    ItemKind::Const { .. } | ItemKind::Static { .. } | ItemKind::Foreign { .. } => {
                        Kind::Value
                    }
                    ItemKind::Reexport { .. } | ItemKind::Mark(_) | ItemKind::Unsupported(_) => {
                        continue;
                    }
                };
                out.push(Candidate {
                    item: at(ItemRef::Value(ValueRef { module: m, item: k })),
                    name: strip_raw(&item.name),
                    kind,
                    vis: item.vis,
                    meta: &item.meta,
                    module: m,
                    decl: None,
                    holder: None,
                    support: module.test_support || is_test_support(&item.meta.cfgs),
                });
            }
        }
        for (d, decl) in krate.decls.iter().enumerate() {
            let own = |item, name: &'a str, kind, vis, meta| Candidate {
                item: at(item),
                name: strip_raw(name),
                kind,
                vis,
                meta,
                module: decl.module,
                decl: Some(d),
                holder: None,
                support: decl.test_support,
            };
            out.push(own(
                ItemRef::Decl(d),
                &decl.name,
                Kind::Decl(decl.kind),
                decl.vis,
                &decl.meta,
            ));
            let traited = decl.kind == DeclKind::Trait;
            for (k, member) in decl.members.iter().enumerate() {
                let kind = match (&member.kind, traited) {
                    (MemberKind::Field(_), false) => Kind::Field,
                    (MemberKind::Fn(_) | MemberKind::Const { .. } | MemberKind::Type(_), true) => {
                        Kind::TraitItem
                    }
                    (
                        MemberKind::Field(_)
                        | MemberKind::Fn(_)
                        | MemberKind::Const { .. }
                        | MemberKind::Type(_)
                        | MemberKind::Mark(_)
                        | MemberKind::Unsupported(_),
                        _,
                    ) => continue,
                };
                let item = ItemRef::Own(d, k);
                out.push(own(item, &member.name, kind, member.vis, &member.meta));
            }
            if let Shape::Enum(variants) = &decl.shape {
                for (k, variant) in variants.iter().enumerate() {
                    let item = ItemRef::Variant(d, k);
                    let kind = Kind::Variant;
                    out.push(own(item, &variant.name, kind, Vis::Public, &variant.meta));
                }
            }
        }
        for (i, imp) in krate.impls.iter().enumerate() {
            let decl = run.attached[t][i];
            let support = decl.is_some_and(|d| krate.decls[d].test_support);
            for (k, member) in imp.members.iter().enumerate() {
                let kind = match &member.kind {
                    MemberKind::Fn(sig) if sig.receiver != Receiver::None => Kind::Method,
                    MemberKind::Fn(_) | MemberKind::Const { .. } => Kind::Associated,
                    MemberKind::Field(_)
                    | MemberKind::Type(_)
                    | MemberKind::Mark(_)
                    | MemberKind::Unsupported(_) => continue,
                };
                out.push(Candidate {
                    item: at(ItemRef::Inherent(i, k)),
                    name: strip_raw(&member.name),
                    kind,
                    vis: member.vis,
                    meta: &member.meta,
                    module: krate.impls[i].module,
                    decl,
                    holder: Some(i),
                    support: support || is_test_support(&member.meta.cfgs),
                });
            }
        }
    }
    out
}

/// Tells whether lint attributes allow or expect an unused item.
pub(crate) fn keeps_dead(lints: &[String]) -> bool {
    lints.iter().any(|lint| {
        let args = (lint.strip_prefix("allow("))
            .or_else(|| lint.strip_prefix("expect("))
            .and_then(|args| args.strip_suffix(')'));
        args.is_some_and(|args| args.split(',').any(|arg| DEAD_LINTS.contains(&arg.trim())))
    })
}

/// What the census detectors know of every target before they look at an
/// item.
struct Scope<'a> {
    /// For each target and module, whether a lint attribute on it or on a
    /// module around it keeps unused items quiet.
    quiet: Vec<Vec<bool>>,
    /// For each target, whether some code of its own goes unread: a source
    /// that cannot be read or lexed, a file that `include!` pulls in, or a
    /// module file that is missing or does not parse.
    own: Vec<bool>,
    /// For each target, whether code that can name its surface goes
    /// unread: its own, another target's that can reach it, or a package
    /// test, bench, example, or build script that can.
    surface: Vec<bool>,
    /// For each package, whether some of its code goes unread.
    unread: Vec<bool>,
    /// The last segment of every path that a `serde` attribute names in a
    /// string, which no token shows.
    attr_names: BTreeSet<&'a str>,
}

impl<'a> Scope<'a> {
    fn new(run: &'a AnalysisRun<'a>) -> Scope<'a> {
        let quiet = (run.krates.iter())
            .map(|krate| {
                let by_path: BTreeMap<&[String], ModId> = (krate.modules.iter().enumerate())
                    .map(|(m, module)| (module.path.as_slice(), m))
                    .collect();
                (krate.modules.iter())
                    .map(|module| {
                        (0..=module.path.len()).any(|n| {
                            let around = by_path.get(&module.path[..n]);
                            around.is_some_and(|&a| keeps_dead(&krate.modules[a].lints))
                        })
                    })
                    .collect()
            })
            .collect();
        let n = run.krates.len();
        let mut own = vec![false; n];
        let mut unread = vec![false; run.packages.len()];
        let included = (run.census.token_hits(INCLUDE).iter())
            .filter(|hit| hit.form == Form::Macro)
            .map(|hit| hit.source);
        for source in run.census.unread().chain(included) {
            let source = &run.census.sources[source];
            unread[source.package] = true;
            if let Some(t) = source.target {
                own[t] = true;
            }
        }
        let lost = |kind: &ItemKind| matches!(kind, ItemKind::Unsupported(why) if UNREAD.contains(&why.as_str()));
        for (t, krate) in run.krates.iter().enumerate() {
            let mut items = krate.modules.iter().flat_map(|m| &m.items);
            if items.any(|item| lost(&item.kind)) {
                own[t] = true;
                unread[run.targets[t].package] = true;
            }
        }
        let surface = (0..n)
            .map(|t| {
                let reaches =
                    |u: &usize| *u == t || run.analysis_deps[*u].values().any(|&d| d == t);
                (0..n)
                    .filter(reaches)
                    .any(|u| unread[run.targets[u].package])
            })
            .collect();
        let attr_names = (run.krates.iter())
            .flat_map(|krate| &krate.attr_paths)
            .filter_map(|attr| attr.path.last().map(String::as_str))
            .collect();
        Scope {
            quiet,
            own,
            surface,
            unread,
            attr_names,
        }
    }

    /// Tells whether code that can name an item goes unread: its target's
    /// own, or for an item on a library's surface, any code that can reach
    /// the library.
    fn blind(&self, run: &AnalysisRun<'_>, item: ItemId) -> bool {
        let t = item.target;
        self.own[t] || (self.surface[t] && run.on_surface(item))
    }

    /// Tells whether code that can name the surface of target `t` goes
    /// unread.
    fn blind_surface(&self, t: usize) -> bool {
        self.surface[t]
    }

    /// Tells whether some code of package `p` goes unread.
    fn unread(&self, p: usize) -> bool {
        self.unread[p]
    }

    /// Tells whether code the run does not read may use a candidate: code
    /// that can name it goes unread, a `serde` attribute names it in a
    /// string, or it is handed off to code outside the run's sources.
    fn unseen(&self, run: &AnalysisRun<'_>, c: &Candidate<'_>) -> bool {
        self.blind(run, c.item) || self.attr_names.contains(c.name) || handed_off(run, c)
    }

    /// Tells whether an `allow` or `expect` of `dead_code` or `unused`
    /// reaches a candidate: on itself, its declaration, or a module around
    /// it. An impl's own lint attributes go unread.
    fn kept(&self, run: &AnalysisRun<'_>, c: &Candidate<'_>) -> bool {
        let krate = &run.krates[c.item.target];
        keeps_dead(&c.meta.lints)
            || c.decl
                .is_some_and(|d| keeps_dead(&krate.decls[d].meta.lints))
            || self.quiet[c.item.target][c.module]
    }

    /// Tells whether the compilers stay quiet about a candidate that
    /// nothing uses: it is on its library's surface, or an `allow` or
    /// `expect` of `dead_code` reaches it.
    fn skipped(&self, run: &AnalysisRun<'_>, c: &Candidate<'_>) -> bool {
        run.on_surface(c.item) || self.kept(run, c)
    }
}

/// Tells whether code outside the run's sources may use a candidate: an
/// attribute macro marks it, its declaration, or its impl, or its file
/// writes an attribute that exports a symbol or a procedural macro.
fn handed_off(run: &AnalysisRun<'_>, c: &Candidate<'_>) -> bool {
    let t = c.item.target;
    let Some(loc) = run.loc(c.item) else {
        return true;
    };
    let marked = run.krates[t].macros.iter().any(|mark| {
        let holder = match mark.holder {
            Holder::Decl(d) => c.decl == Some(d),
            Holder::Impl(i) => c.holder == Some(i),
            Holder::Module(_) => false,
        };
        mark.kind == MacroKind::Attribute && (holder || mark.loc == loc)
    });
    let source = run.census.tree_source(t, loc.file);
    let exported = EXPORTS
        .iter()
        .any(|name| (run.census.token_hits(name).iter()).any(|hit| hit.source == source));
    marked || exported
}

/// Returns the path of edge `e` as its body writes it.
fn edge_path<'r>(run: &'r AnalysisRun<'_>, e: usize) -> &'r [String] {
    let edge = &run.edges[e];
    let facts = &run.krates[edge.target].bodies[edge.body].facts;
    match edge.kind {
        PathKind::Call(_) => &facts.calls[edge.fact].path,
        PathKind::Construct => &facts.constructs[edge.fact].path,
        PathKind::Pattern => &facts.patterns[edge.fact].path,
    }
}

/// Tells whether declaration `d` of target `t` is plain: only the
/// compilers' own derives, no `serde` attribute, and no attribute macro,
/// so no code the run does not see reads its fields or builds its
/// variants.
fn plain(run: &AnalysisRun<'_>, t: usize, d: DeclId) -> bool {
    let decl = &run.krates[t].decls[d];
    let derived = (decl.written_derives.iter()).all(|name| derive_path(leaf(name)).is_some());
    let marked = (run.krates[t].macros.iter())
        .any(|mark| mark.kind == MacroKind::Attribute && mark.holder == Holder::Decl(d));
    let serde = decl.meta.attrs.iter().any(|attr| attr.starts_with("serde"));
    derived && !marked && !serde
}

/// Tells whether a candidate is a field or a variant of a declaration that
/// is not plain, which code the run does not see may read or build.
fn generated_part(run: &AnalysisRun<'_>, c: &Candidate<'_>) -> bool {
    let part = matches!(c.kind, Kind::Field | Kind::Variant);
    part && c.decl.is_some_and(|d| !plain(run, c.item.target, d))
}

/// Returns the observed uses of an item that consume it: every use but a
/// doc link and a re-export in its own target.
fn consumers<'r>(run: &'r AnalysisRun<'_>, item: ItemId) -> impl Iterator<Item = &'r Use> {
    (run.uses_of(item).iter()).filter(move |u| match u.kind {
        UseKind::Doc => false,
        UseKind::Reexport => run.census.sources[u.source].target != Some(item.target),
        UseKind::Signature
        | UseKind::Body
        | UseKind::Derive
        | UseKind::Attr
        | UseKind::Path(_)
        | UseKind::Qualifier(_)
        | UseKind::Qualified(_) => true,
    })
}

/// Tells whether a hit of a name is inside macro arguments or a
/// `macro_rules!` body.
fn in_macro(run: &AnalysisRun<'_>, name: &str) -> bool {
    run.census.token_hits(name).iter().any(|hit| hit.in_macro)
}

/// Returns how many hits of a name are in one context.
fn hits_in(count: &NameCount, context: Context) -> usize {
    (count.by_place.iter())
        .filter(|((_, _, c), _)| *c == context)
        .map(|(_, n)| n)
        .sum()
}

/// Tells whether a name has a hit outside production code.
fn elsewhere(count: &NameCount) -> bool {
    (count.by_place.keys()).any(|(_, _, context)| *context != Context::Production)
}

/// Names a module of target `t` as a reader sees it: its path, or its
/// crate's name for the root.
pub(crate) fn module_name(run: &AnalysisRun<'_>, t: usize, m: ModId) -> String {
    let path = &run.krates[t].modules[m].path;
    if path.is_empty() {
        run.targets[t].crate_name.clone()
    } else {
        path.join("::")
    }
}

/// The last segments of the body paths that reach nothing: those in
/// expression position or struct literals, and those in patterns. A
/// variant one of them names may be built or matched through a glob import
/// or a path the rules leave unresolved.
struct Loose<'a> {
    built: BTreeSet<&'a str>,
    matched: BTreeSet<&'a str>,
}

impl<'a> Loose<'a> {
    fn new(run: &'a AnalysisRun<'a>) -> Loose<'a> {
        let mut loose = Loose {
            built: BTreeSet::new(),
            matched: BTreeSet::new(),
        };
        for (e, edge) in run.edges.iter().enumerate() {
            let Some(last) = edge_path(run, e).last().filter(|_| edge.item.is_none()) else {
                continue;
            };
            let names = match edge.kind {
                PathKind::Pattern => &mut loose.matched,
                PathKind::Call(_) | PathKind::Construct => &mut loose.built,
            };
            names.insert(last.as_str());
        }
        loose
    }
}

/// Finds the group's leads on variants and fields.
fn variants_and_fields(
    run: &AnalysisRun<'_>,
    scope: &Scope<'_>,
    candidates: &[Candidate<'_>],
    out: &mut Vec<Lead>,
) {
    let loose = Loose::new(run);
    for c in candidates {
        let t = c.item.target;
        let (Kind::Variant | Kind::Field, Some(d)) = (c.kind, c.decl) else {
            continue;
        };
        let quiet = scope.skipped(run, c) && !scope.unseen(run, c);
        if !quiet || c.support || !plain(run, t, d) {
            continue;
        }
        if elsewhere(&run.census.count(c.name)) || in_macro(run, c.name) {
            continue;
        }
        if c.kind == Kind::Variant {
            variant(run, c, d, &loose, out);
        } else {
            field(run, c, d, out);
        }
    }
}

/// Returns a declaration's name as written.
fn owner_name<'a>(run: &AnalysisRun<'a>, t: usize, d: DeclId) -> &'a str {
    &run.krates[t].decls[d].name
}

/// `no-observed-construction` and `no-observed-pattern`: a variant that no
/// body path in expression position or struct literal reaches, and a
/// variant that body paths build but that no pattern and no comparison
/// operand reaches. A path the rules leave unresolved that ends in the
/// variant's name counts as both, and the leads of a variant whose name
/// test code or macro arguments write are left out, since the census
/// cannot tell a build from a match there.
fn variant(
    run: &AnalysisRun<'_>,
    c: &Candidate<'_>,
    d: DeclId,
    loose: &Loose<'_>,
    out: &mut Vec<Lead>,
) {
    let t = c.item.target;
    let (mut built, mut matched) = (0usize, 0usize);
    for edge in run.edges_to(c.item) {
        match edge.kind {
            PathKind::Call(Role::OtherReference) => {
                built += 1;
                matched += 1;
            }
            PathKind::Call(Role::Call | Role::ValueEscape) | PathKind::Construct => built += 1,
            PathKind::Pattern => matched += 1,
        }
    }
    let shown = format!("{}::{}", owner_name(run, t, d), c.name);
    if built == 0 && !loose.built.contains(c.name) {
        let evidence = format!(
            "no observed path builds `{shown}`; {matched} patterns or comparisons match it"
        );
        out.push(lead(
            run,
            "no-observed-construction",
            Mode::Resolved,
            c,
            evidence,
            &["generated-code", "macros"],
        ));
    }
    if built > 0 && matched == 0 && !loose.matched.contains(c.name) {
        let evidence = format!(
            "{built} observed paths build `{shown}`, and no pattern or comparison matches it"
        );
        out.push(lead(
            run,
            "no-observed-pattern",
            Mode::Resolved,
            c,
            evidence,
            &["generated-code", "macros"],
        ));
    }
}

/// `no-observed-field-read`: a named field of a struct without `repr`
/// whose name no scanned source writes after a dot, `.name`, and whose
/// struct no body pattern destructures. Struct literals set the field, so
/// its other hits are writes.
fn field(run: &AnalysisRun<'_>, c: &Candidate<'_>, d: DeclId, out: &mut Vec<Lead>) {
    let t = c.item.target;
    let decl = &run.krates[t].decls[d];
    let laid_out = decl.meta.attrs.iter().any(|attr| attr.starts_with("repr"));
    if decl.kind != DeclKind::Struct || laid_out {
        return;
    }
    let dotted = (run.census.token_hits(c.name).iter()).any(|hit| hit.form == Form::Field);
    if dotted {
        return;
    }
    let owner = ItemId::decl(t, d);
    let mut built = 0usize;
    for edge in run.edges_to(owner) {
        match edge.kind {
            PathKind::Pattern => return,
            PathKind::Construct => built += 1,
            PathKind::Call(_) => {}
        }
    }
    let evidence = format!(
        "{built} struct literals of `{}` set it, and no `.{}` access or pattern reads it",
        decl.name, c.name
    );
    out.push(lead(
        run,
        "no-observed-field-read",
        Mode::Lexical,
        c,
        evidence,
        &["generated-code", "macros"],
    ));
}

#[cfg(test)]
#[path = "census-tests.rs"]
mod tests;
