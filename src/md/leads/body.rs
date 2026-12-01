//! The detectors of function bodies: bodies that only forward a call or a
//! field, bodies of one shape, `Result` functions without an error path of
//! their own, parameters that are only passed on, arguments that every
//! caller passes alike, literals that several bodies repeat, and docs far
//! longer than the code they describe.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::analysis::{AnalysisRun, ItemId, PathKind, UseKind};
use crate::census::Context;
use crate::md::leads::doc_text::{boilerplate, without};
use crate::md::leads::items::{Catalog, FnKind, Func};
use crate::md::leads::types::Ty;
use crate::md::leads::words::words;
use crate::md::leads::{Lead, Mode};
use crate::model::Vis;
use crate::model_body::{Body, BodyFacts, BodyId, BodyKind, CallFact, Role, Single};

/// The group's lead ids, in glossary order.
pub(crate) const IDS: &[&str] = &[
    "forwarder",
    "body-clone",
    "no-direct-error-path",
    "tramp-param",
    "constant-arg",
    "repeated-literal",
    "repeated-number",
    "doc-outweighs-body",
];

/// The ids whose leads rest on what the run does not observe.
pub(crate) const ABSENT: &[&str] = &["no-direct-error-path", "constant-arg"];

/// The fewest observed calls whose literal arguments `constant-arg`
/// compares.
const CONSTANT_ARG_CALLS: usize = 2;

/// The macros that build an error.
const ERROR_MACROS: [&str; 5] = ["anyhow", "bail", "ensure", "eyre", "format_err"];

/// The methods that build an error or pass one through.
const ERROR_METHODS: [&str; 7] = [
    "and_then",
    "context",
    "ok_or",
    "ok_or_else",
    "or_else",
    "transpose",
    "with_context",
];

/// The least overlap of two bodies' shingle sets, as a percentage of their
/// union. Two sets over it have sizes within this percentage of each other,
/// and two compared bodies must have token counts within it too.
const CLONE_PERCENT: usize = 80;

/// The fewest distinct shingles of a compared body. A body that repeats
/// one short pattern, such as a table of `match` arms, has few, and any
/// two such bodies overlap.
const CLONE_MIN_SHINGLES: usize = 32;

/// The most bodies that one shingle may be in and still find candidates.
const COMMON_SHINGLE: usize = 64;

/// The fewest characters of a string literal that `repeated-literal`
/// compares, format placeholders such as `{name:?}` left out.
const LITERAL_CHARS: usize = 8;

/// The fewest bodies that one string literal is in.
const LITERAL_BODIES: usize = 3;

/// The fewest targets whose bodies hold one string literal, however few
/// bodies that is.
const LITERAL_TARGETS: usize = 2;

/// The most characters of a literal that evidence shows.
const LITERAL_SHOWN: usize = 60;

/// The most literals of one lead that evidence shows.
const LITERALS_SHOWN: usize = 4;

/// The fewest function bodies that one number is in.
const NUMBER_BODIES: usize = 3;

/// The magnitude below which `repeated-number` leaves a number out, since
/// small numbers such as a count of three repeat by chance.
const NUMBER_FROM: f64 = 10.0;

/// The round numbers that `repeated-number` leaves out, such as a buffer
/// size or a percent base; a sign is not kept.
const ROUND_NUMBERS: [&str; 9] = ["16", "32", "64", "100", "128", "256", "512", "1000", "1024"];

/// The fewest doc words, outside code blocks, of a `doc-outweighs-body` lead.
const DOC_WORDS: usize = 100;

/// How many times the body's canonical tokens the doc's words must exceed.
const DOC_TIMES: usize = 3;

/// The functions of a run by item.
type Funcs<'c, 'a> = BTreeMap<ItemId, &'c Func<'a>>;

/// A chain of `tramp-param`: the function a parameter goes to, the name it
/// takes there, and the function that one passes it on to.
type Chain<'c> = (ItemId, &'c str, ItemId);

/// The items whose bodies share some literals, each once.
type Sites = BTreeSet<ItemId>;

/// One compared body for `body-clone`.
struct Compared<'a> {
    item: ItemId,
    shingles: &'a [u64],
    tokens: usize,
}

/// One clone group: its bodies, and the least and the most overlap, in
/// percent, of the pairs that join them.
struct Group {
    compared: Vec<usize>,
    low: usize,
    high: usize,
}

/// Finds the group's leads.
pub(crate) fn find(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    let funcs: Funcs<'_, '_> = (catalog.funcs.iter()).map(|f| (f.item, f)).collect();
    let forwarders = forwarder(run, catalog, &funcs, out);
    tramp_param(run, catalog, &funcs, &forwarders, out);
    no_direct_error_path(run, catalog, &funcs, out);
    constant_arg(run, catalog, out);
    let all_bodies = bodies(run);
    body_clone(run, &all_bodies, out);
    repeated_literal(run, &all_bodies, out);
    repeated_number(run, &all_bodies, out);
    doc_outweighs_body(run, &all_bodies, out);
}

/// Returns each body of an item, with the item, in target and body order.
fn bodies<'a>(run: &AnalysisRun<'a>) -> Vec<(ItemId, &'a Body)> {
    let mut out = Vec::new();
    for (t, krate) in run.krates.iter().enumerate() {
        for (b, body) in krate.bodies.iter().enumerate() {
            if let Some(item) = run.body_items[t][b] {
                out.push((ItemId { target: t, item }, body));
            }
        }
    }
    out
}

/// Tells whether a body is a function's.
fn is_function(body: &Body) -> bool {
    matches!(
        body.kind,
        BodyKind::Fn | BodyKind::Method | BodyKind::TraitImplMethod | BodyKind::TraitDefault
    )
}

/// Returns an item's body and its facts.
fn body<'a>(run: &AnalysisRun<'a>, item: ItemId) -> Option<(BodyId, &'a BodyFacts)> {
    let b = run.body_of(item)?;
    Some((b, &run.krates[item.target].bodies[b].facts))
}

/// Returns the function of the run that call `fact` of body `b` of target
/// `t` reaches.
fn callee<'c, 'a>(
    run: &AnalysisRun<'_>,
    funcs: &Funcs<'c, 'a>,
    t: usize,
    b: BodyId,
    fact: usize,
) -> Option<&'c Func<'a>> {
    let edge = run.edges_from(t, b).get(fact)?;
    let call = matches!(edge.kind, PathKind::Call(_)) && edge.fact == fact;
    funcs.get(&edge.item.filter(|_| call)?).copied()
}

/// Tells whether a function is behind no `cfg`. A function behind one
/// often picks one platform's code.
fn plain(run: &AnalysisRun<'_>, func: &Func<'_>) -> bool {
    run.meta(func.item).is_some_and(|meta| meta.cfgs.is_empty())
}

/// Tells whether a function name is `of` or starts with `of` and `_`,
/// such as `parse_with` for `parse`.
fn variant_of(name: &str, of: &str) -> bool {
    name.strip_prefix(of)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('_'))
}

/// Returns an item's path below its crate's root, joined by `::`.
fn shown(run: &AnalysisRun<'_>, item: ItemId) -> String {
    run.path(item).join("::")
}

/// Returns the function of the run that a body's one call reaches, when
/// that call passes each of the body's parameters on unchanged, once, and
/// nothing else, and the body names no parameter elsewhere; a `self` that
/// the body never names is no parameter here.
fn pure_call<'c, 'a>(
    run: &AnalysisRun<'_>,
    funcs: &Funcs<'c, 'a>,
    item: ItemId,
    b: BodyId,
    facts: &BodyFacts,
) -> Option<&'c Func<'a>> {
    let [call] = facts.calls.as_slice() else {
        return None;
    };
    let passed = |name: &str| {
        (call.passed_params.iter())
            .filter(|(_, n)| n == name)
            .count()
    };
    let params: Vec<_> = (facts.params.iter())
        .filter(|p| p.name != "self" || p.uses > 0)
        .collect();
    let each_once = (params.iter()).all(|p| p.uses == 1 && passed(&p.name) == 1);
    let only = call.args == call.passed_params.len() && call.args == params.len();
    if call.role != Role::Call || params.is_empty() || !each_once || !only {
        return None;
    }
    callee(run, funcs, item.target, b, 0).filter(|f| f.item != item)
}

/// `forwarder`: a free or inherent function whose body is one call to a
/// function of the run that passes each parameter on unchanged, once, and
/// nothing else; or a private method whose body only reads a private field
/// of its own type through `self`, which each of its callers can read. A
/// function behind a `cfg`, which picks one platform's code, is left out,
/// and so is an access seam: a function more visible than its callee,
/// which opens the callee to wider callers. Returns the functions it
/// finds.
fn forwarder(
    run: &AnalysisRun<'_>,
    catalog: &Catalog<'_>,
    funcs: &Funcs<'_, '_>,
    out: &mut Vec<Lead>,
) -> BTreeSet<ItemId> {
    let mut found = BTreeSet::new();
    for func in (catalog.funcs.iter()).filter(|f| f.is_own() && plain(run, f)) {
        let Some((b, facts)) = body(run, func.item) else {
            continue;
        };
        let evidence = match &facts.single {
            Some(Single::Call(_)) => match pure_call(run, funcs, func.item, b, facts) {
                Some(to) if run.strictly_wider(func.item, to.item) => {
                    found.insert(func.item);
                    continue;
                }
                Some(to) => format!(
                    "one call to `{}` that passes every parameter on unchanged",
                    shown(run, to.item)
                ),
                None => continue,
            },
            Some(Single::Field(name)) if private_read(catalog, func, name) => {
                format!("a private method that only reads the private field `{name}`")
            }
            Some(Single::Field(_) | Single::Method(_)) | None => continue,
        };
        found.insert(func.item);
        let lead = Lead::new("forwarder", Mode::DirectSyntax, evidence);
        out.push(lead.item(run, func.item));
    }
    found
}

/// Tells whether a function is a private method of no parameter besides
/// `self` that reaches only its type's private field `name`.
fn private_read(catalog: &Catalog<'_>, func: &Func<'_>, name: &str) -> bool {
    let (FnKind::Inherent, Some(d), [only]) = (func.kind, func.decl, func.self_fields) else {
        return false;
    };
    let own = ItemId::decl(func.item.target, d);
    let field = (catalog.fields_of(own, None)).find(|f| f.named && f.name == name);
    only == name
        && func.vis == Vis::Private
        && func.has_receiver()
        && func.args.is_empty()
        && field.is_some_and(|f| f.vis == Vis::Private)
}

/// Returns the function of the run that a body passes its parameter `name`
/// on to, with the name of the parameter it becomes there, when the body
/// names it only once: as an argument of that call, bare or behind `&`.
fn passed_once<'c, 'a>(
    run: &AnalysisRun<'_>,
    funcs: &Funcs<'c, 'a>,
    item: ItemId,
    b: BodyId,
    facts: &BodyFacts,
    name: &str,
) -> Option<(&'c Func<'a>, &'c str)> {
    let uses = facts.params.iter().find(|p| p.name == name)?.uses;
    let mut sites = (facts.calls.iter().enumerate()).flat_map(|(k, call)| {
        let at = call.passed_params.iter().filter(|(_, n)| n == name);
        at.map(move |(position, _)| (k, *position))
    });
    let (Some((k, position)), None, 1) = (sites.next(), sites.next(), uses) else {
        return None;
    };
    let to = callee(run, funcs, item.target, b, k).filter(|f| f.item != item)?;
    let index = position.checked_sub(usize::from(to.has_receiver()))?;
    let becomes = to.args.get(index)?.name.as_deref()?;
    Some((to, becomes))
}

/// `tramp-param`: a parameter, other than `self`, of a free or inherent
/// function that is no forwarder and is behind no `cfg`, which the body
/// names only to pass it on unchanged to one function of the run that in
/// turn only passes it on to one function of the run. A callee named after
/// the function that calls it, such as `parse` or `parse_with` for
/// `parse`, is a variant of it, which `wrapper-name-family` covers, and a
/// chain back to the function is a recursion that passes its context;
/// both are left out. One lead per chain names every function whose
/// parameter takes it.
fn tramp_param(
    run: &AnalysisRun<'_>,
    catalog: &Catalog<'_>,
    funcs: &Funcs<'_, '_>,
    forwarders: &BTreeSet<ItemId>,
    out: &mut Vec<Lead>,
) {
    let candidate = |f: &&Func<'_>| f.is_own() && plain(run, f) && !forwarders.contains(&f.item);
    let mut chains: BTreeMap<Chain<'_>, Vec<(ItemId, &str)>> = BTreeMap::new();
    for func in catalog.funcs.iter().filter(candidate) {
        let Some((b, facts)) = body(run, func.item) else {
            continue;
        };
        for param in facts.params.iter().filter(|p| p.name != "self") {
            let Some((to, becomes)) = passed_once(run, funcs, func.item, b, facts, &param.name)
            else {
                continue;
            };
            if variant_of(&to.name, &func.name) {
                continue;
            }
            let Some((next_b, next_facts)) = body(run, to.item) else {
                continue;
            };
            let Some((last, _)) = passed_once(run, funcs, to.item, next_b, next_facts, becomes)
            else {
                continue;
            };
            if last.item == func.item || variant_of(&last.name, &to.name) {
                continue;
            }
            let chain = chains.entry((to.item, becomes, last.item)).or_default();
            chain.push((func.item, param.name.as_str()));
        }
    }
    for ((to, _, last), takers) in chains {
        let names: BTreeSet<&str> = takers.iter().map(|&(_, name)| name).collect();
        let verb = if names.len() == 1 { "goes" } else { "go" };
        let mut evidence = String::new();
        for (i, name) in names.into_iter().enumerate() {
            if i > 0 {
                evidence.push_str(", ");
            }
            let _ = write!(evidence, "`{name}`");
        }
        let _ = write!(
            evidence,
            " only {verb} to `{}`, which only passes it on to `{}`",
            shown(run, to),
            shown(run, last)
        );
        let mut lead = Lead::new("tramp-param", Mode::DirectSyntax, evidence);
        for &(item, _) in &takers {
            lead = lead.item(run, item);
        }
        out.push(lead);
    }
}

/// Tells whether a name's last word is `err` or `error`, such as
/// `ParseError` or `map_err`.
fn names_error(name: &str) -> bool {
    matches!(
        words(name).last().map(String::as_str),
        Some("err" | "error")
    )
}

/// Tells whether a body writes a direct error path: `?`, `Err`, an `Err`
/// pattern, a path, macro, macro argument, or method named as an error, a
/// macro that builds one, or a method that builds one or passes one
/// through.
fn has_error_path(facts: &BodyFacts) -> bool {
    let paths =
        (facts.calls.iter().map(|c| &c.path)).chain(facts.constructs.iter().map(|p| &p.path));
    facts.counts.tries > 0
        || facts.counts.errs > 0
        || paths.flatten().any(|segment| names_error(segment))
        || (facts.patterns.iter()).any(|p| p.path.last().is_some_and(|l| l == "Err"))
        || (facts.macros.iter())
            .map(|m| m.rsplit("::").next().unwrap_or(m))
            .any(|m| ERROR_MACROS.contains(&m) || names_error(m))
        || facts.macro_idents.iter().any(|ident| names_error(ident))
        || (facts.methods.iter()).any(|m| ERROR_METHODS.contains(&m.as_str()) || names_error(m))
}

/// `no-direct-error-path`: a `pub` free or inherent function that returns
/// a `Result` and whose body calls `Ok` but writes no direct error path
/// and calls no function of the run that returns a `Result`. A method or
/// a function outside the run whose `Result` the body returns may still
/// fail, and so may code that macros write.
fn no_direct_error_path(
    run: &AnalysisRun<'_>,
    catalog: &Catalog<'_>,
    funcs: &Funcs<'_, '_>,
    out: &mut Vec<Lead>,
) {
    let fallible = |func: &Func<'_>| func.ret.as_ref().is_some_and(Ty::is_result);
    for func in (catalog.funcs.iter()).filter(|f| f.is_own() && f.vis == Vis::Public && fallible(f))
    {
        let Some((b, facts)) = body(run, func.item) else {
            continue;
        };
        let ok = (facts.calls.iter())
            .any(|c| c.role == Role::Call && c.path.last().is_some_and(|l| l == "Ok"));
        let calls_fallible = run.edges_from(func.item.target, b).iter().any(|edge| {
            let reached = edge.item.and_then(|item| funcs.get(&item));
            matches!(edge.kind, PathKind::Call(_)) && reached.is_some_and(|f| fallible(f))
        });
        if !ok || calls_fallible || has_error_path(facts) {
            continue;
        }
        let ret = func.ret.as_ref().map(Ty::shown).unwrap_or_default();
        let evidence = format!(
            "returns `{ret}` and calls `Ok`, with no `?`, `Err`, or error constructor; a returned callee may still fail"
        );
        let lead = Lead::new("no-direct-error-path", Mode::Resolved, evidence);
        out.push(
            lead.item(run, func.item)
                .limits(&["dynamic-dispatch", "macros"]),
        );
    }
}

/// Counts the body paths of the run by last segment, with whether one of
/// them reaches nothing.
fn paths_by_last<'a>(run: &AnalysisRun<'a>) -> BTreeMap<&'a str, (usize, bool)> {
    let mut out: BTreeMap<&'a str, (usize, bool)> = BTreeMap::new();
    for edge in &run.edges {
        let facts = &run.krates[edge.target].bodies[edge.body].facts;
        let path = match edge.kind {
            PathKind::Call(_) => facts.calls.get(edge.fact).map(|c| &c.path),
            PathKind::Construct => facts.constructs.get(edge.fact).map(|p| &p.path),
            PathKind::Pattern => facts.patterns.get(edge.fact).map(|p| &p.path),
        };
        if let Some(last) = path.and_then(|path| path.last()) {
            let entry = out.entry(last.as_str()).or_default();
            entry.0 += 1;
            entry.1 |= edge.item.is_none();
        }
    }
    out
}

/// `constant-arg`: a private free or inherent function that bodies of the
/// run call [`CONSTANT_ARG_CALLS`] or more times, always through a path,
/// each call passing the same literal in one position. Every hit of its
/// name in the scanned sources is a declaration or a body path that
/// resolves, no body passes it as a value, and no attribute, re-export, or
/// test, bench, example, or doc test names it; code that macros write goes
/// unseen.
fn constant_arg(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    let by_last = paths_by_last(run);
    for func in (catalog.funcs.iter()).filter(|f| f.is_own() && f.vis == Vis::Private) {
        let edges: Vec<_> = run.edges_to(func.item).collect();
        let called = edges.iter().all(|e| e.kind == PathKind::Call(Role::Call));
        if edges.len() < CONSTANT_ARG_CALLS || !called {
            continue;
        }
        let accounted = by_last.get(func.name.as_str()).copied().unwrap_or_default();
        let hits = run.name_count(func.item).map(|count| count.uses());
        let named_elsewhere = run.uses_of(func.item).iter().any(|u| {
            matches!(u.kind, UseKind::Attr | UseKind::Reexport) || u.context != Context::Production
        });
        if hits != Some(accounted.0) || accounted.1 || named_elsewhere {
            continue;
        }
        let calls: Vec<&CallFact> = (edges.iter())
            .filter_map(|e| run.krates[e.target].bodies[e.body].facts.calls.get(e.fact))
            .collect();
        if calls.len() == edges.len() {
            if let Some(found) = same_literals(func, &calls) {
                let evidence = format!("all {} observed calls pass {found}", calls.len());
                let lead = Lead::new("constant-arg", Mode::Resolved, evidence);
                out.push(lead.item(run, func.item).limits(&["macros"]));
            }
        }
    }
}

/// Formats each position where every call passes one literal, such as
/// `` `4` as `width` ``, joined by `, `, or `None` when none match.
fn same_literals(func: &Func<'_>, calls: &[&CallFact]) -> Option<String> {
    let first = calls.first()?;
    if calls.iter().any(|c| c.args != first.args) {
        return None;
    }
    let receiver = usize::from(func.has_receiver());
    let mut out = String::new();
    for (position, literal) in &first.literal_args {
        let same = |c: &&CallFact| {
            c.literal_args
                .iter()
                .any(|l| l.0 == *position && l.1 == *literal)
        };
        if !calls.iter().all(same) {
            continue;
        }
        if !out.is_empty() {
            out.push_str(", ");
        }
        match position.checked_sub(receiver) {
            Some(index) => match func.args.get(index).and_then(|arg| arg.name.as_deref()) {
                Some(name) => {
                    let _ = write!(out, "`{literal}` as `{name}`");
                }
                None => {
                    let _ = write!(out, "`{literal}` as `argument {}`", position + 1);
                }
            },
            None => {
                let _ = write!(out, "`{literal}` as `self`");
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// `body-clone`: function bodies of [`CLONE_MIN_SHINGLES`] or more distinct
/// shingles whose shingle sets overlap by [`CLONE_PERCENT`] or more of
/// their union, joined into groups through the pairs that do.
fn body_clone(run: &AnalysisRun<'_>, all_bodies: &[(ItemId, &Body)], out: &mut Vec<Lead>) {
    let compared: Vec<Compared<'_>> = (all_bodies.iter())
        .filter(|(_, body)| {
            is_function(body) && body.facts.fingerprint.shingles.len() >= CLONE_MIN_SHINGLES
        })
        .map(|&(item, body)| Compared {
            item,
            shingles: &body.facts.fingerprint.shingles,
            tokens: body.facts.fingerprint.tokens,
        })
        .collect();
    let pairs = pairs(&compared);
    for group in groups(compared.len(), &pairs) {
        let mut evidence = format!(
            "{} function bodies, joined by token-shingle overlaps of {}%",
            group.compared.len(),
            group.low
        );
        if group.low != group.high {
            let _ = write!(evidence, " to {}%", group.high);
        }
        let mut lead = Lead::new("body-clone", Mode::DirectSyntax, evidence);
        for d in group.compared {
            lead = lead.item(run, compared[d].item);
        }
        out.push(lead);
    }
}

/// Tells whether two sizes are within [`CLONE_PERCENT`] of each other.
fn close(a: usize, b: usize) -> bool {
    100 * a.min(b) >= CLONE_PERCENT * a.max(b)
}

/// Returns how many of a set's rarest shingles to index: one more than a
/// set of `n` may lack and still overlap another by [`CLONE_PERCENT`].
fn prefix_len(n: usize) -> usize {
    n + 1 - (CLONE_PERCENT * n).div_ceil(100)
}

/// Counts the elements that two sorted sets share.
fn shared(left: &[u64], right: &[u64]) -> usize {
    let (mut l, mut r, mut both) = (0, 0, 0);
    while let (Some(x), Some(y)) = (left.get(l), right.get(r)) {
        match x.cmp(y) {
            Ordering::Less => l += 1,
            Ordering::Greater => r += 1,
            Ordering::Equal => {
                both += 1;
                l += 1;
                r += 1;
            }
        }
    }
    both
}

/// Returns the entries of a list sorted by key whose key is `key`.
fn keyed<T: Copy>(list: &[(u64, T)], key: u64) -> &[(u64, T)] {
    let start = list.partition_point(|&(k, _)| k < key);
    let end = list.partition_point(|&(k, _)| k <= key);
    &list[start..end]
}

/// Returns each pair of compared bodies whose shingle sets overlap by
/// [`CLONE_PERCENT`] or more, with that overlap in percent, first body
/// first. Each body's rarest shingles, its prefix, go in the index, and a
/// body's candidates are the later bodies of close size whose prefixes
/// share a shingle with its own.
fn pairs(compared: &[Compared<'_>]) -> Vec<(usize, usize, usize)> {
    let mut every: Vec<u64> = compared
        .iter()
        .flat_map(|d| d.shingles.iter().copied())
        .collect();
    every.sort_unstable();
    let mut bodies: Vec<(u64, usize)> = Vec::new();
    for s in every {
        match bodies.last_mut() {
            Some((last, n)) if *last == s => *n += 1,
            _ => bodies.push((s, 1)),
        }
    }
    let prefixes: Vec<Vec<u64>> = (compared.iter())
        .map(|doc| {
            let mut rare: Vec<(usize, u64)> = (doc.shingles.iter())
                .map(|&s| (keyed(&bodies, s).first().map_or(0, |&(_, n)| n), s))
                .collect();
            rare.sort_unstable();
            rare.truncate(prefix_len(doc.shingles.len()));
            (rare.into_iter())
                .filter(|&(n, _)| n <= COMMON_SHINGLE)
                .map(|(_, s)| s)
                .collect()
        })
        .collect();
    let mut index: Vec<(u64, usize)> = (prefixes.iter().enumerate())
        .flat_map(|(d, prefix)| prefix.iter().map(move |&s| (s, d)))
        .collect();
    index.sort_unstable();
    let mut out = Vec::new();
    let mut candidates = Vec::new();
    for (a, prefix) in prefixes.iter().enumerate() {
        let doc = &compared[a];
        candidates.clear();
        for &s in prefix {
            let later = (keyed(&index, s).iter())
                .map(|&(_, d)| d)
                .filter(|&d| d > a);
            candidates.extend(later.filter(|&b| {
                close(doc.shingles.len(), compared[b].shingles.len())
                    && close(doc.tokens, compared[b].tokens)
            }));
        }
        candidates.sort_unstable();
        candidates.dedup();
        for &b in &candidates {
            let both = shared(doc.shingles, compared[b].shingles);
            let union = doc.shingles.len() + compared[b].shingles.len() - both;
            if 100 * both >= CLONE_PERCENT * union {
                out.push((a, b, 100 * both / union));
            }
        }
    }
    out
}

/// Returns the root of a body's group, halving the path to it.
fn root(parent: &mut [usize], mut d: usize) -> usize {
    while parent[d] != d {
        parent[d] = parent[parent[d]];
        d = parent[d];
    }
    d
}

/// Joins `n` bodies into groups through the pairs, each group by its first
/// body, its bodies ascending.
fn groups(n: usize, pairs: &[(usize, usize, usize)]) -> Vec<Group> {
    let mut parent: Vec<usize> = (0..n).collect();
    for &(a, b, _) in pairs {
        let (x, y) = (root(&mut parent, a), root(&mut parent, b));
        parent[x.max(y)] = x.min(y);
    }
    let mut groups: BTreeMap<usize, Group> = BTreeMap::new();
    for &(a, _, percent) in pairs {
        let group = groups.entry(root(&mut parent, a)).or_insert(Group {
            compared: Vec::new(),
            low: percent,
            high: percent,
        });
        group.low = group.low.min(percent);
        group.high = group.high.max(percent);
    }
    for d in 0..n {
        let top = root(&mut parent, d);
        if let Some(group) = groups.get_mut(&top) {
            group.compared.push(d);
        }
    }
    groups.into_values().collect()
}

/// Returns, for each set of items whose bodies share literals, those
/// literals in order.
fn by_sites<'a>(
    sites: impl IntoIterator<Item = (&'a str, Sites)>,
) -> BTreeMap<Sites, Vec<&'a str>> {
    let mut out: BTreeMap<Sites, Vec<&'a str>> = BTreeMap::new();
    for (literal, items) in sites {
        out.entry(items).or_default().push(literal);
    }
    out
}

/// Builds a lead whose subjects are `items`, with evidence that names the
/// first of `literals`, each as `show` writes it, and the bodies.
fn shared_lead(
    run: &AnalysisRun<'_>,
    id: &'static str,
    literals: &[&str],
    items: &Sites,
    show: impl Fn(&mut String, &str),
) -> Lead {
    let mut listed = String::new();
    for (i, literal) in literals.iter().take(LITERALS_SHOWN).enumerate() {
        if i > 0 {
            listed.push_str(", ");
        }
        show(&mut listed, literal);
    }
    let more = literals.len().saturating_sub(LITERALS_SHOWN);
    if more > 0 {
        let _ = write!(listed, " and {more} more");
    }
    let targets: BTreeSet<usize> = items.iter().map(|item| item.target).collect();
    let place = match targets.len() {
        1 => format!("{} bodies", items.len()),
        n => format!("{} bodies of {n} targets", items.len()),
    };
    let evidence = match literals.len() {
        1 => format!("{listed} in {place}"),
        n => format!("{n} literals in {place}: {listed}"),
    };
    let mut lead = Lead::new(id, Mode::DirectSyntax, evidence);
    for &item in items {
        lead = lead.item(run, item);
    }
    lead
}

/// Counts the characters of a string outside its format placeholders: a
/// brace pair around nothing but a name and a format spec.
fn plain_chars(text: &str) -> usize {
    let spec = |c: char| c.is_alphanumeric() || "_.:?#<>^+-$".contains(c);
    let mut count = 0;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let placeholder = rest.strip_prefix('{').and_then(|inner| {
            let end = inner.find(|c: char| !spec(c))?;
            inner[end..].starts_with('}').then_some(end + 2)
        });
        if let Some(len) = placeholder {
            rest = &rest[len..];
        } else {
            count += 1;
            rest = &rest[c.len_utf8()..];
        }
    }
    count
}

/// Appends a string literal as Rust writes it, cut at [`LITERAL_SHOWN`]
/// characters.
fn push_string(out: &mut String, text: &str) {
    if let Some((end, _)) = text.char_indices().nth(LITERAL_SHOWN) {
        let mut shown = String::with_capacity(end + 3);
        shown.push_str(&text[..end]);
        shown.push_str("...");
        let _ = write!(out, "{shown:?}");
    } else {
        let _ = write!(out, "{text:?}");
    }
}

/// `repeated-literal`: a string literal of [`LITERAL_CHARS`] or more
/// characters outside its format placeholders that [`LITERAL_BODIES`] or
/// more bodies of items hold, or bodies in [`LITERAL_TARGETS`] or more
/// targets. Literals that the same bodies hold make one lead.
fn repeated_literal(run: &AnalysisRun<'_>, bodies: &[(ItemId, &Body)], out: &mut Vec<Lead>) {
    let mut sites: BTreeMap<&str, Sites> = BTreeMap::new();
    for &(item, body) in bodies {
        for text in &body.facts.strings {
            if plain_chars(text) >= LITERAL_CHARS {
                sites.entry(text).or_default().insert(item);
            }
        }
    }
    for (items, literals) in by_sites(sites) {
        let targets: BTreeSet<usize> = items.iter().map(|item| item.target).collect();
        if items.len() >= LITERAL_BODIES || targets.len() >= LITERAL_TARGETS {
            out.push(shared_lead(
                run,
                "repeated-literal",
                &literals,
                &items,
                push_string,
            ));
        }
    }
}

/// Returns a number's digits without a fraction of zeros, such as `2` for
/// `2.0`.
fn plain_value(digits: &str) -> &str {
    match digits.split_once('.') {
        Some((whole, fraction)) if fraction.bytes().all(|b| b == b'0') => whole,
        _ => digits,
    }
}

/// Tells whether `repeated-number` compares a number: one of magnitude
/// [`NUMBER_FROM`] or more that is none of [`ROUND_NUMBERS`].
fn telling(value: &str) -> bool {
    let large = value.parse::<f64>().is_ok_and(|n| n >= NUMBER_FROM);
    large && !ROUND_NUMBERS.contains(&value)
}

/// `repeated-number`: a number literal of magnitude [`NUMBER_FROM`] or
/// more, other than one of [`ROUND_NUMBERS`], whatever its sign, that
/// [`NUMBER_BODIES`] or more function bodies of one target hold. A
/// constant's initializer names its number, so it does not count, and one
/// number in several targets is mostly chance. Numbers that the same
/// bodies hold make one lead.
fn repeated_number(run: &AnalysisRun<'_>, bodies: &[(ItemId, &Body)], out: &mut Vec<Lead>) {
    let mut sites: BTreeMap<(usize, &str), Sites> = BTreeMap::new();
    for &(item, body) in bodies.iter().filter(|(_, body)| is_function(body)) {
        for digits in &body.facts.numbers {
            let value = plain_value(digits);
            if telling(value) {
                sites.entry((item.target, value)).or_default().insert(item);
            }
        }
    }
    for (items, numbers) in by_sites(sites.into_iter().map(|((_, value), items)| (value, items))) {
        if items.len() >= NUMBER_BODIES {
            let show = |out: &mut String, number: &str| {
                let _ = write!(out, "`{number}`");
            };
            out.push(shared_lead(run, "repeated-number", &numbers, &items, show));
        }
    }
}

/// Counts the words of a doc outside its fenced code blocks.
fn doc_words(doc: &str) -> usize {
    let mut fenced = false;
    let mut words = 0;
    for line in doc.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
        } else if !fenced {
            words += line.split_whitespace().count();
        }
    }
    words
}

/// `doc-outweighs-body`: a function whose doc has [`DOC_WORDS`] or more
/// words outside code blocks and boilerplate passages, more than
/// [`DOC_TIMES`] times its body's canonical tokens.
fn doc_outweighs_body(run: &AnalysisRun<'_>, bodies: &[(ItemId, &Body)], out: &mut Vec<Lead>) {
    for &(item, body) in bodies.iter().filter(|(_, body)| is_function(body)) {
        let Some(doc) = run.meta(item).and_then(|meta| meta.raw_doc.as_deref()) else {
            continue;
        };
        let doc = without(doc, &boilerplate(doc, &run.boilerplate));
        let (words, tokens) = (doc_words(&doc), body.facts.fingerprint.tokens);
        if words >= DOC_WORDS && words > DOC_TIMES * tokens {
            let evidence = format!("{words} doc words beside {tokens} body tokens");
            out.push(Lead::new("doc-outweighs-body", Mode::DirectSyntax, evidence).item(run, item));
        }
    }
}

#[cfg(test)]
#[path = "body-tests.rs"]
mod tests;
