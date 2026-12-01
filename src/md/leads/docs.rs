//! The detectors of doc text: what docs say about state, history,
//! visibility, and errors, what they echo or repeat, the names they write
//! that nothing reaches, and the claims that the written declarations
//! contradict.

use std::array;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{Arguments, Write};
use std::ops::Range;

use crate::analysis::{AnalysisRun, ItemId, ItemRef};
use crate::census::{PATH_KEYWORDS, is_keyword};
use crate::md::leads::comments::{self, prose_line};
use crate::md::leads::doc_text::{
    Kind, Phrase, Prose, START, boilerplate, identifiers, quote, read_except,
};
use crate::md::leads::items::{Catalog, Func, handles_err, is_wire};
use crate::md::leads::types::{Tok, Ty, backticked, item_name, join_fmt, leaf};
use crate::md::leads::words::words;
use crate::md::leads::{Lead, Mode};
use crate::model::{
    Crate, DeclId, DeclKind, Foreign, ItemKind, Loc, MemberKind, Meta, ModId, Note, Param, RefId,
    Shape, Text, TypeRef, ValueRef, VariantFields, Vis,
};
use crate::prelude::prelude_path;
use crate::typerefs::strip_raw;

/// The group's lead ids, in glossary order.
pub(crate) const IDS: &[&str] = &[
    "conditional-field",
    "partial-doc-list",
    "history-words",
    "visibility-excuse",
    "doc-echo",
    "repeated-doc-text",
    "doc-unresolved-link",
    "doc-unresolved-backtick",
    "doc-unknown-param",
    "doc-signature-mismatch",
    "doc-count-mismatch",
    "doc-const-mismatch",
    "container-invariant-claim",
    "impossible-error",
];

/// The ids whose leads rest on what the run does not observe.
pub(crate) const ABSENT: &[&str] = &["doc-unresolved-link", "doc-unresolved-backtick"];

/// The subject path segment that stands for a crate's root module.
const ROOT: &str = "crate";

/// What a doc documents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Node {
    Module,
    Decl(DeclId),
    /// A field, as an index into the catalog's fields.
    Field(usize),
    Variant(DeclId, usize),
    /// A function, as an index into the catalog's functions.
    Func(usize),
    /// A constant, a static, an extern item other than a function's, or
    /// an associated constant or type.
    Value,
}

impl Node {
    /// Returns the kind of node as a number, which tells apart two nodes of
    /// one path, such as a field and its getter.
    fn rank(self) -> u8 {
        match self {
            Node::Module => 0,
            Node::Decl(_) => 1,
            Node::Field(_) => 2,
            Node::Variant(..) => 3,
            Node::Func(_) => 4,
            Node::Value => 5,
        }
    }
}

/// One doc text of the run, with what it documents.
struct Doc<'a> {
    item: ItemId,
    /// What the subject path adds to the item's: a field's variant and
    /// name, or [`ROOT`] for a crate's root module.
    part: Vec<String>,
    loc: Loc,
    node: Node,
    /// The module that holds the documented node.
    module: ModId,
    vis: Vis,
    /// The node's flattened notes, whose names resolve.
    notes: &'a [Note],
    prose: Prose<'a>,
}

impl Doc<'_> {
    /// Adds the documented node to a lead as a subject, located where it
    /// is written.
    fn add(&self, run: &AnalysisRun<'_>, lead: Lead) -> Lead {
        lead.part(run, self.item, &self.part)
            .at(self.item.target, self.loc)
    }

    /// Returns the subject path of the documented node.
    fn path(&self, run: &AnalysisRun<'_>) -> Vec<String> {
        let mut path = run.path(self.item);
        path.extend(self.part.iter().cloned());
        path
    }

    /// Returns the names that the doc's flattened notes resolve.
    fn refs(&self) -> impl Iterator<Item = RefId> + '_ {
        let lines = self.notes.iter().flat_map(|note| match note {
            Note::Doc(lines) => lines.as_slice(),
            Note::Plain(_) => &[],
        });
        lines.flat_map(Text::refs)
    }
}

/// Every doc of a run, and the catalog its detectors share.
pub(crate) struct Docs<'c, 'a> {
    catalog: &'c Catalog<'a>,
    /// Every doc text of the run: each target's modules', values',
    /// declarations', variants', and associated items', then the catalog's
    /// fields' and functions'.
    all: Vec<Doc<'a>>,
    /// Each declaration of the run, by its name as [`Tok::Name`] holds it,
    /// such as `#3::parse::Args`.
    decls: BTreeMap<String, (usize, DeclId)>,
}

impl<'c, 'a> Docs<'c, 'a> {
    fn new(run: &AnalysisRun<'a>, catalog: &'c Catalog<'a>) -> Docs<'c, 'a> {
        let mut docs = Vec::new();
        let mut decls = BTreeMap::new();
        let krates: &'a [Crate] = run.krates;
        for (t, krate) in krates.iter().enumerate() {
            nodes(run, t, krate, &mut docs);
            for d in 0..krate.decls.len() {
                let at = ItemId::decl(t, d);
                decls.insert(item_name(run, at), (t, d));
            }
        }
        for (f, field) in catalog.fields.iter().enumerate() {
            let module = match field.decl.item {
                ItemRef::Decl(d) => run.krates[field.decl.target].decls[d].module,
                _ => 0,
            };
            let place = (field.decl, field.part(run), field.loc);
            docs.extend(doc(
                run,
                place,
                Node::Field(f),
                (module, field.vis),
                field.meta,
            ));
        }
        for (f, func) in catalog.funcs.iter().enumerate() {
            if let (Some(meta), Some(loc)) = (run.meta(func.item), run.loc(func.item)) {
                let place = (func.item, Vec::new(), loc);
                docs.extend(doc(
                    run,
                    place,
                    Node::Func(f),
                    (func.module, func.vis),
                    meta,
                ));
            }
        }
        Docs {
            catalog,
            all: docs,
            decls,
        }
    }

    /// Yields each doc's prose and subject location for doc-comment checks.
    pub(crate) fn doc_entries(&self) -> impl Iterator<Item = (&Prose<'_>, ItemId, &[String], Loc)> {
        self.all
            .iter()
            .map(|doc| (&doc.prose, doc.item, doc.part.as_slice(), doc.loc))
    }

    /// Returns the declaration that a name of a compared type reaches.
    fn decl(&self, name: &str) -> Option<(usize, DeclId)> {
        self.decls.get(name).copied()
    }

    /// Tells whether a compared type may hold what one of `heads` names:
    /// it is opaque or generic, names a type alias of the run, or names a
    /// type whose last segment holds one of `heads`.
    fn may_hold(&self, run: &AnalysisRun<'_>, ty: &Ty, heads: &[&str]) -> bool {
        let alias = |name: &str| {
            self.decl(name)
                .is_some_and(|(t, d)| run.krates[t].decls[d].kind == DeclKind::Alias)
        };
        ty.is_opaque()
            || ty.is_generic()
            || ty.names().any(|name| {
                let last = leaf(name);
                alias(name) || heads.iter().any(|head| last.contains(head))
            })
    }
}

/// Builds the doc of a node, at its item, subject part, and location, in
/// its module and with its visibility, when it has doc text.
fn doc<'a>(
    run: &AnalysisRun<'_>,
    (item, part, loc): (ItemId, Vec<String>, Loc),
    node: Node,
    (module, vis): (ModId, Vis),
    meta: &'a Meta,
) -> Option<Doc<'a>> {
    Some(Doc {
        item,
        part,
        loc,
        node,
        module,
        vis,
        notes: &meta.notes,
        prose: prose(run, meta.raw_doc.as_deref()?),
    })
}

/// Reads a raw doc text's prose outside its boilerplate passages.
fn prose<'d>(run: &AnalysisRun<'_>, raw: &'d str) -> Prose<'d> {
    read_except(raw, boilerplate(raw, &run.boilerplate))
}

/// Adds the docs of a crate's modules, declarations, variants, and values
/// that the catalog does not hold.
fn nodes<'a>(run: &AnalysisRun<'a>, t: usize, krate: &'a Crate, docs: &mut Vec<Doc<'a>>) {
    let at = |item| ItemId { target: t, item };
    for (m, module) in krate.modules.iter().enumerate() {
        let item = at(ItemRef::Module(m));
        let part = if m == 0 {
            vec![ROOT.to_owned()]
        } else {
            Vec::new()
        };
        if let (Some(raw), Some(loc)) = (&module.raw_doc, run.loc(item)) {
            docs.push(Doc {
                item,
                part,
                loc,
                node: Node::Module,
                module: m,
                vis: module.vis,
                notes: &module.docs,
                prose: prose(run, raw),
            });
        }
        for (k, value) in module.items.iter().enumerate() {
            if matches!(
                value.kind,
                ItemKind::Const { .. } | ItemKind::Static { .. } | ItemKind::Foreign { .. }
            ) {
                let item = at(ItemRef::Value(ValueRef { module: m, item: k }));
                let place = (item, Vec::new(), value.loc);
                docs.extend(doc(run, place, Node::Value, (m, value.vis), &value.meta));
            }
        }
    }
    let valued = |kind: &MemberKind| matches!(kind, MemberKind::Const { .. } | MemberKind::Type(_));
    for (d, decl) in krate.decls.iter().enumerate() {
        let place = (at(ItemRef::Decl(d)), Vec::new(), decl.loc);
        let held = (decl.module, decl.vis);
        docs.extend(doc(run, place, Node::Decl(d), held, &decl.meta));
        if decl.kind == DeclKind::Trait {
            for (k, member) in decl.members.iter().enumerate() {
                if valued(&member.kind) {
                    let place = (at(ItemRef::Own(d, k)), Vec::new(), member.loc);
                    docs.extend(doc(run, place, Node::Value, held, &member.meta));
                }
            }
        }
        if let Shape::Enum(variants) = &decl.shape {
            for (v, variant) in variants.iter().enumerate() {
                let place = (at(ItemRef::Variant(d, v)), Vec::new(), variant.loc);
                let node = Node::Variant(d, v);
                docs.extend(doc(run, place, node, held, &variant.meta));
            }
        }
    }
    for (i, imp) in krate.impls.iter().enumerate() {
        let module = run.impl_home(t, i);
        let inherent = (imp.members.iter().enumerate()).map(|(k, m)| (ItemRef::Inherent(i, k), m));
        let traited =
            (imp.trait_members.iter().enumerate()).map(|(k, m)| (ItemRef::TraitImpl(i, k), m));
        for (item, member) in inherent.chain(traited) {
            if valued(&member.kind) {
                let place = (at(item), Vec::new(), member.loc);
                docs.extend(doc(
                    run,
                    place,
                    Node::Value,
                    (module, member.vis),
                    &member.meta,
                ));
            }
        }
    }
}

/// Returns the type of a value: a constant's, a static's, or an
/// associated constant's or type's.
fn value_type<'a>(run: &AnalysisRun<'a>, item: ItemId) -> Option<&'a Text> {
    let krate: &'a Crate = run.krates.get(item.target)?;
    match item.item {
        ItemRef::Value(at) => match &krate.modules.get(at.module)?.items.get(at.item)?.kind {
            ItemKind::Const { ty, .. }
            | ItemKind::Static { ty, .. }
            | ItemKind::Foreign {
                item: Foreign::Static { ty, .. },
                ..
            } => Some(ty),
            _ => None,
        },
        _ => match &run.member(item.target, item.item)?.kind {
            MemberKind::Const { ty, .. } | MemberKind::Type(ty) => Some(ty),
            _ => None,
        },
    }
}

/// Finds the group's leads.
pub(crate) fn find<'a>(run: &AnalysisRun<'a>, catalog: &Catalog<'a>, out: &mut Vec<Lead>) {
    let docs = Docs::new(run, catalog);
    let mut conditions: BTreeMap<Owner, Vec<(&Doc<'_>, String)>> = BTreeMap::new();
    for doc in &docs.all {
        history_words(run, doc, out);
        visibility_excuse(run, doc, out);
        if let Node::Field(f) = doc.node {
            let field = &docs.catalog.fields[f];
            if let Some((sibling, evidence)) = conditional_field(&docs, f, doc) {
                let owner = (field.decl, field.variant, sibling);
                conditions.entry(owner).or_default().push((doc, evidence));
            }
            container_invariant_claim(run, &docs, f, doc, out);
        }
    }
    for found in conditions.into_values() {
        let evidence = join_fmt(&found, "; ", |out, (_, evidence)| out.push_str(evidence));
        let mut lead = Lead::new("conditional-field", Mode::DirectSyntax, evidence);
        for (doc, _) in &found {
            lead = doc.add(run, lead);
        }
        out.push(lead);
    }
    impossible_error(run, &docs, out);
    for doc in &docs.all {
        partial_doc_list(run, &docs, doc, out);
        if let Node::Decl(d) = doc.node {
            doc_count_mismatch(run, &docs, d, doc, out);
        }
    }
    for doc in &docs.all {
        doc_echo(run, &docs, doc, out);
    }
    repeated_doc_text(run, &docs, out);
    let known = Known::new(run);
    for doc in &docs.all {
        let linked = unresolved_links(run, &known, doc, out);
        unresolved_backticks(run, (&known, &docs), doc, &linked, out);
    }
    let consts = constants(run);
    for doc in &docs.all {
        if let Node::Func(f) = doc.node {
            let func = &docs.catalog.funcs[f];
            doc_unknown_param(run, func, doc, out);
            doc_signature_mismatch(run, &docs, func, doc, out);
        }
        doc_const_mismatch(run, &consts, doc, out);
    }
    comments::find_docs(run, &docs, out);
}

/// The fields of one declaration or variant that hang on one sibling,
/// named by the sibling.
type Owner = (ItemId, Option<usize>, String);

/// Version 1 of the history words: phrases that tell an earlier design.
/// `no longer` counts only before a word that tells use, and `legacy` only
/// after `for`, or before `callers`, `code`, `shim`, or `support`, since both
/// also tell runtime state or an outside system's history.
const HISTORY: [Phrase; 9] = [
    &[&["formerly"]],
    &[&["was", "were"], &["renamed"]],
    &[&["replaces", "replaced"], &["the"], &["old"]],
    &[&["used"], &["to"], &["be"]],
    &[&["no"], &["longer"], &NO_LONGER],
    &[START, &["previously"]],
    &[&["was", "were", "had", "has", "have"], &["previously"]],
    &[&["for"], &["legacy"]],
    &[&["legacy"], &["callers", "code", "shim", "support"]],
];

/// The words after `no longer` that tell an item's use.
const NO_LONGER: [&str; 9] = [
    "called",
    "emitted",
    "needed",
    "produced",
    "read",
    "required",
    "supported",
    "used",
    "written",
];

/// The words that name a visibility.
const VISIBILITY_WORDS: [&str; 6] = [
    "exported",
    "exposed",
    "pub",
    "public",
    "re-exported",
    "visible",
];

/// Version 1 of the visibility excuses.
const EXCUSES: [Phrase; 8] = [
    &[&VISIBILITY_WORDS, &["only"], &["so", "for", "because"]],
    &[&["only"], &VISIBILITY_WORDS, &["so", "for", "because"]],
    &[&VISIBILITY_WORDS, &["so"], &["that"]],
    &[
        &VISIBILITY_WORDS,
        &["for"],
        &["test", "tests", "testing", "benches"],
    ],
    &[&["only"], &["for"], &["test", "tests", "testing"]],
    &[&["for"], &["internal"], &["use"]],
    &[&["internal"], &["use"], &["only"]],
    &[
        &["not"],
        &["part"],
        &["of"],
        &["the"],
        &["public"],
        &["api", "surface"],
    ],
];

/// Version 2 of the phrases that call an error impossible. A word such as
/// `invariant` names the condition an error reports, not its absence, so
/// it is none of them.
const IMPOSSIBLE: [Phrase; 6] = [
    &[&["cannot", "can't"], &["occur", "happen"]],
    &[
        &["should", "must", "will"],
        &["never"],
        &["occur", "happen"],
    ],
    &[&["never"], &["occurs", "happens"]],
    &[&["should"], &["not"], &["occur", "happen"]],
    &[&["unreachable"]],
    &[&["impossible"]],
];

/// Version 1 of the words that give a field's state a condition.
const CONDITIONS: [Phrase; 4] = [
    &[&["when"]],
    &[&["only"]],
    &[&["unless"]],
    &[&["empty"], &["for"]],
];

/// The most tokens between a condition and a sibling field's name written
/// as a plain word, as in "Local kind only".
const SIBLING_REACH: usize = 3;

/// Version 1 of the container claims: sorted, unique, FIFO, and keyed.
const CLAIMS: [(&str, &[Phrase]); 4] = [
    (
        "sorted",
        &[
            &[&["sorted", "ascending", "descending"]],
            &[&["ordered"], &["by"]],
        ],
    ),
    (
        "unique",
        &[
            &[&["unique", "deduplicated"]],
            &[&["no"], &["duplicates"]],
            &[&["at"], &["most"], &["once"]],
            &[&["each"], &["once"]],
        ],
    ),
    (
        "FIFO",
        &[&[&["fifo"]], &[&["first"], &["in"], &["first"], &["out"]]],
    ),
    ("keyed", &[&[&["keyed", "indexed"], &["by", "on"]]]),
];

/// `history-words`: a doc that says a phrase of [`HISTORY`].
fn history_words(run: &AnalysisRun<'_>, doc: &Doc<'_>, out: &mut Vec<Lead>) {
    if let Some(found) = doc.prose.first(&HISTORY) {
        let lead = Lead::new("history-words", Mode::DirectSyntax, doc.prose.said(found));
        out.push(doc.add(run, lead));
    }
}

/// `visibility-excuse`: the doc of a node that is not private says a
/// phrase of [`EXCUSES`].
fn visibility_excuse(run: &AnalysisRun<'_>, doc: &Doc<'_>, out: &mut Vec<Lead>) {
    if doc.vis == Vis::Private {
        return;
    }
    if let Some(found) = doc.prose.first(&EXCUSES) {
        let evidence = format!(
            "{} on a `{}` node",
            doc.prose.said(found),
            vis_word(doc.vis)
        );
        let lead = Lead::new("visibility-excuse", Mode::DirectSyntax, evidence);
        out.push(doc.add(run, lead));
    }
}

/// Returns how a visibility reads.
fn vis_word(vis: Vis) -> &'static str {
    match vis {
        Vis::Public => "pub",
        Vis::Crate | Vis::Super | Vis::In(_) => "pub(crate)",
        Vis::Private => "private",
    }
}

/// `impossible-error`: a function that returns a `Result` and says that
/// its error cannot occur, by a phrase of [`IMPOSSIBLE`] in its doc's
/// `# Errors` section, or else in a comment of its body when the body
/// builds no `Err` and matches no `Err` arm; a comment beside an `Err` is
/// `infallible-comment-in-fallible-body`'s. The doc of an error type or
/// variant describes a failure, not a function's contract, and is left
/// out.
fn impossible_error(run: &AnalysisRun<'_>, docs: &Docs<'_, '_>, out: &mut Vec<Lead>) {
    let mut documented: BTreeMap<usize, &Doc<'_>> = BTreeMap::new();
    for doc in &docs.all {
        if let Node::Func(f) = doc.node {
            documented.entry(f).or_insert(doc);
        }
    }
    let first = |prose: &Prose<'_>, errors_only: bool| {
        (IMPOSSIBLE.iter())
            .flat_map(|phrase| prose.matches(phrase))
            .filter(|m| !errors_only || prose.section(m.start) == Some("errors"))
            .min_by_key(|m| (m.start, m.end))
            .map(|found| prose.said(found))
    };
    for (f, func) in docs.catalog.funcs.iter().enumerate() {
        if !func.ret.as_ref().is_some_and(Ty::is_result) {
            continue;
        }
        let lead = |evidence| Lead::new("impossible-error", Mode::DirectSyntax, evidence);
        if let Some(said) = documented.get(&f).and_then(|doc| first(&doc.prose, true)) {
            out.push(lead(said).item(run, func.item));
            continue;
        }
        let t = func.item.target;
        let Some(body) = run.body_of(func.item).map(|b| &run.krates[t].bodies[b]) else {
            continue;
        };
        if handles_err(&body.facts) {
            continue;
        }
        for comment in &body.facts.comments {
            let text = join_fmt(
                comment.text.iter().map(|line| prose_line(line)),
                " ",
                String::push_str,
            );
            if let Some(said) = first(&read_except(&text, Vec::new()), false) {
                let at = Loc {
                    file: body.loc.file,
                    line: comment.line,
                };
                let found = lead(format!("{said} in a body comment"));
                out.push(found.item(run, func.item).at(t, at));
                break;
            }
        }
    }
}

/// `conditional-field`: an `Option`, `bool`, or collection field whose doc
/// says a phrase of [`CONDITIONS`] in a sentence that names a sibling
/// field, in a code span or as a word within [`SIBLING_REACH`] tokens of
/// the phrase, so that the field's state hangs on another field's. A
/// condition on outside input alone, such as "`None` when the user gave
/// none", is how an optional value is documented. Returns the sibling and
/// the evidence; the fields of one owner that hang on one sibling make one
/// lead.
fn conditional_field(docs: &Docs<'_, '_>, f: usize, doc: &Doc<'_>) -> Option<(String, String)> {
    let field = &docs.catalog.fields[f];
    let held = field.ty.deref();
    if held.option().is_none() && !held.is_bool() && !held.is_collection() {
        return None;
    }
    let siblings: Vec<&str> = (docs.catalog.fields_of(field.decl, field.variant))
        .filter(|other| other.named && other.name != field.name)
        .map(|other| other.name.as_str())
        .collect();
    let prose = &doc.prose;
    let sibling = |found: &Range<usize>| {
        let sentence = prose.toks[found.start].sentence;
        let near = found.start.saturating_sub(SIBLING_REACH)..found.end + SIBLING_REACH;
        (prose.toks.iter().enumerate())
            .filter(|(_, tok)| tok.sentence == sentence)
            .find_map(|(i, tok)| match tok.kind {
                Kind::Word if near.contains(&i) => siblings
                    .contains(&tok.text.as_str())
                    .then_some(tok.text.as_str()),
                Kind::Code => identifiers(&tok.text).find(|name| siblings.contains(name)),
                Kind::Word | Kind::Punct => None,
            })
    };
    let found = (CONDITIONS.iter())
        .flat_map(|phrase| prose.matches(phrase))
        .filter_map(|found| Some((sibling(&found)?, found)))
        .min_by_key(|(_, found)| (found.start, found.end));
    let (name, found) = found?;
    let evidence = format!(
        "{}: {}, which names `{name}`",
        field.ty.typed(&field.name),
        prose.said(found)
    );
    Some((name.to_owned(), evidence))
}

/// `container-invariant-claim`: a collection field whose doc claims an
/// order, uniqueness, FIFO, or keys that its type does not keep by itself.
fn container_invariant_claim(
    run: &AnalysisRun<'_>,
    docs: &Docs<'_, '_>,
    f: usize,
    doc: &Doc<'_>,
    out: &mut Vec<Lead>,
) {
    let field = &docs.catalog.fields[f];
    let Some(kept) = keeps(&field.ty) else {
        return;
    };
    let mut claims = String::new();
    for ((claim, phrases), kept) in CLAIMS.iter().zip(kept) {
        if let Some(found) = doc.prose.first(phrases).filter(|_| !kept) {
            if !claims.is_empty() {
                claims.push_str(", ");
            }
            let _ = write!(claims, "{claim} (\"{}\")", doc.prose.words(found));
        }
    }
    if !claims.is_empty() {
        let evidence = format!("{} claims {claims}", field.ty.typed(&field.name));
        let lead = Lead::new("container-invariant-claim", Mode::DirectSyntax, evidence);
        out.push(doc.add(run, lead));
    }
}

/// Returns, for a collection type, which of the claims of [`CLAIMS`] it
/// keeps by itself; `None` for a type that is no collection.
fn keeps(ty: &Ty) -> Option<[bool; 4]> {
    let core = ty.core();
    if !core.is_collection() {
        return None;
    }
    let head = core.generic().map_or("Vec", |(head, _)| leaf(head));
    Some(match head {
        "BTreeMap" => [true, true, false, true],
        "HashMap" | "IndexMap" => [false, true, false, true],
        "BTreeSet" => [true, true, false, false],
        "HashSet" | "IndexSet" => [false, true, false, false],
        "BinaryHeap" => [true, false, false, false],
        "VecDeque" => [false, false, true, false],
        _ => [false; 4],
    })
}

/// The fewest variants an enum has for `partial-doc-list`.
const MIN_VARIANTS: usize = 3;

/// The fewest variants one sentence names to be a list, after a word of
/// [`COMPLETE_CUES`].
const MIN_LISTED: usize = 2;

/// The fewest variants one sentence names to be a list without such a
/// word.
const MIN_LISTED_BARE: usize = 3;

/// Version 1 of the phrases that make a sentence's names a whole list.
const COMPLETE_CUES: [Phrase; 3] = [
    &[&["either", "only"]],
    &[&["one", "any", "each", "all"], &["of"]],
    &[&["is", "are"], &["one"]],
];

/// Version 1 of the words that make a sentence's names examples or
/// exceptions rather than a list.
const EXAMPLE_CUES: [&str; 12] = [
    "besides",
    "e.g",
    "eg",
    "example",
    "except",
    "including",
    "includes",
    "instance",
    "like",
    "other",
    "such",
    "unlike",
];

/// The number words a count may be written as, from two.
const NUMBER_WORDS: [&str; 19] = [
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
    "twenty",
];

/// The largest count written in digits that a count claim reads.
const MAX_COUNT: usize = 99;

/// Version 1 of the nouns that count an enum's variants.
const VARIANT_NOUNS: [&str; 17] = [
    "cases",
    "categories",
    "classes",
    "flavors",
    "flavours",
    "forms",
    "kinds",
    "levels",
    "modes",
    "options",
    "outcomes",
    "shapes",
    "sorts",
    "states",
    "types",
    "values",
    "variants",
];

/// Version 1 of the nouns that count a struct's fields.
const FIELD_NOUNS: [&str; 4] = ["components", "fields", "members", "parts"];

/// The words that may stand between a count and its noun.
const COUNT_ADJECTIVES: [&str; 6] = [
    "different",
    "distinct",
    "known",
    "possible",
    "supported",
    "valid",
];

/// The most words that stand between a count and its noun.
const COUNT_GAP: usize = 2;

/// The words before a number that make it no exact count.
const HEDGES: [&str; 13] = [
    "about", "around", "first", "last", "least", "most", "nearly", "next", "other", "over", "than",
    "to", "under",
];

/// Tells whether sentence `s` holds a word of [`EXAMPLE_CUES`].
fn cued(prose: &Prose<'_>, s: usize) -> bool {
    (prose.toks.iter())
        .any(|t| t.sentence == s && t.kind == Kind::Word && EXAMPLE_CUES.contains(&t.text.as_str()))
}

/// `partial-doc-list`: a sentence of an enum's own doc, or of the doc of a
/// field whose type names the enum, that lists its variants: [`MIN_LISTED`]
/// or more after a word of [`COMPLETE_CUES`], or [`MIN_LISTED_BARE`] or
/// more, with no example or exception cue, when the doc names at least
/// half of the enum's variants but not all. A code span names a variant
/// as `Enum::Variant`, as `Self::Variant` in the enum's own doc, or bare.
/// A function's doc that names some variants is left out, since it most
/// often names the ones that the function returns or handles.
fn partial_doc_list(
    run: &AnalysisRun<'_>,
    docs: &Docs<'_, '_>,
    doc: &Doc<'_>,
    out: &mut Vec<Lead>,
) {
    let t = doc.item.target;
    let krate = &run.krates[t];
    let variants = |d: DeclId| match &krate.decls[d].shape {
        Shape::Enum(variants) if variants.len() >= MIN_VARIANTS => Some(variants),
        _ => None,
    };
    let mut context: Vec<DeclId> = Vec::new();
    let add = |ty: &Ty, context: &mut Vec<DeclId>| {
        for name in ty.names() {
            let found = docs
                .decl(name)
                .filter(|&(at, d)| at == t && variants(d).is_some());
            if let Some((_, d)) = found.filter(|(_, d)| !context.contains(d)) {
                context.push(d);
            }
        }
    };
    let owner = match doc.node {
        Node::Decl(d) => Some(d).filter(|&d| variants(d).is_some()),
        Node::Field(f) => {
            add(&docs.catalog.fields[f].ty, &mut context);
            None
        }
        Node::Module | Node::Variant(..) | Node::Func(_) | Node::Value => return,
    };
    context.extend(owner);
    let mut mentions: BTreeMap<DeclId, BTreeMap<usize, BTreeSet<usize>>> = BTreeMap::new();
    for tok in doc.prose.toks.iter().filter(|t| t.kind == Kind::Code) {
        let Some(path) = intra_path(&tok.text) else {
            continue;
        };
        let name = &path[path.len() - 1];
        let mut record = |d: DeclId| {
            let listed =
                variants(d).and_then(|vs| vs.iter().position(|v| strip_raw(&v.name) == *name));
            if let Some(v) = listed {
                let sentences = mentions.entry(d).or_default();
                sentences.entry(tok.sentence).or_default().insert(v);
            }
        };
        match path.len().checked_sub(2).map(|k| path[k].as_str()) {
            Some("Self") => {
                if let Some(d) = owner {
                    record(d);
                }
            }
            Some(enum_name) => {
                for (d, decl) in krate.decls.iter().enumerate() {
                    if strip_raw(&decl.name) == enum_name && variants(d).is_some() {
                        record(d);
                    }
                }
            }
            None => {
                for &d in &context {
                    record(d);
                }
            }
        }
    }
    for (d, sentences) in mentions {
        let Some(all) = variants(d) else {
            continue;
        };
        let seen: BTreeSet<usize> = sentences.values().flatten().copied().collect();
        let listed = sentences.iter().find(|&(&s, set)| {
            let whole = COMPLETE_CUES.iter().any(|cue| {
                doc.prose
                    .matches(cue)
                    .any(|m| doc.prose.toks[m.start].sentence == s)
            });
            set.len() >= MIN_LISTED
                && (set.len() >= MIN_LISTED_BARE || whole)
                && !cued(&doc.prose, s)
        });
        let most = seen.len() * 2 >= all.len();
        let Some((&s, _)) = listed.filter(|_| most && seen.len() < all.len()) else {
            continue;
        };
        let named = backticked(
            (0..all.len())
                .filter(|v| seen.contains(v))
                .map(|v| all[v].name.as_str()),
        );
        let omitted = backticked(
            (0..all.len())
                .filter(|v| !seen.contains(v))
                .map(|v| all[v].name.as_str()),
        );
        let evidence = format!(
            "\"{}\" names {named} of the {} variants of `{}`, leaving out {omitted}",
            doc.prose.sentence(s),
            all.len(),
            krate.decls[d].name,
        );
        let at = ItemId::decl(t, d);
        let lead = Lead::new("partial-doc-list", Mode::DirectSyntax, evidence).item(run, at);
        out.push(doc.add(run, lead));
    }
}

/// Returns the count a word writes: a number word from two, or digits
/// from 2 to [`MAX_COUNT`].
fn count_of(word: &str) -> Option<usize> {
    let spelled = NUMBER_WORDS.iter().position(|w| *w == word).map(|p| p + 2);
    spelled.or_else(|| (word.parse::<usize>().ok()).filter(|n| (2..=MAX_COUNT).contains(n)))
}

/// `doc-count-mismatch`: an enum's or a struct's own doc that writes a
/// count before a noun that counts its variants or fields, such as "the
/// three kinds", which differs from the declared count. Adjectives such
/// as "possible" and the words of the type's name may stand between, and
/// a count after a hedge such as "at least" is no claim.
fn doc_count_mismatch(
    run: &AnalysisRun<'_>,
    docs: &Docs<'_, '_>,
    d: DeclId,
    doc: &Doc<'_>,
    out: &mut Vec<Lead>,
) {
    let t = doc.item.target;
    let decl = &run.krates[t].decls[d];
    let name: Vec<String> = words(strip_raw(&decl.name));
    let at = ItemId::decl(t, d);
    let (nouns, extra, count, what): (&[&str], Option<String>, usize, &str) = match &decl.shape {
        Shape::Enum(variants) => (
            &VARIANT_NOUNS,
            name.last().map(|head| format!("{head}s")),
            variants.len(),
            "variants",
        ),
        Shape::Named | Shape::Tuple(_) => (
            &FIELD_NOUNS,
            None,
            docs.catalog.fields_of(at, None).count(),
            "fields",
        ),
        Shape::Unit | Shape::Trait { .. } | Shape::Alias(_) => return,
    };
    let toks = &doc.prose.toks;
    for (i, tok) in toks.iter().enumerate() {
        let Some(n) = (tok.kind == Kind::Word)
            .then(|| count_of(&tok.text))
            .flatten()
        else {
            continue;
        };
        let word =
            |k: usize| (toks.get(k)).filter(|t| t.kind == Kind::Word && t.sentence == tok.sentence);
        let hedged =
            (i.checked_sub(1).and_then(word)).is_some_and(|t| HEDGES.contains(&t.text.as_str()));
        let mut k = i + 1;
        while k - i <= COUNT_GAP
            && word(k).is_some_and(|t| {
                COUNT_ADJECTIVES.contains(&t.text.as_str()) || name.contains(&t.text)
            })
        {
            k += 1;
        }
        let matches_noun = word(k).is_some_and(|t| {
            nouns.contains(&t.text.as_str()) || extra.as_deref() == Some(t.text.as_str())
        });
        if hedged || n == count || !matches_noun {
            continue;
        }
        let said = doc.prose.words(i..k + 1);
        let evidence = format!(
            "\"{said}\" in \"{}\", but it declares {count} {what}",
            doc.prose.sentence(tok.sentence)
        );
        out.push(doc.add(
            run,
            Lead::new("doc-count-mismatch", Mode::DirectSyntax, evidence),
        ));
        return;
    }
}

/// How many normalized words one shingle of `repeated-doc-text` holds.
const SHINGLE_WORDS: usize = 8;

/// The fewest content words a doc has for `doc-echo`.
const ECHO_MIN_TERMS: usize = 3;

/// The offset and prime of 64-bit FNV-1a, which hashes shingles.
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Returns the content words of a doc for `doc-echo`: each word, and each
/// identifier of a code span, as its lowercase singular words, without
/// stopwords.
fn echo_terms(prose: &Prose<'_>) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |part: &str| {
        for word in words(part) {
            if !is_stopword(&word) {
                out.push(singular(&word).to_owned());
            }
        }
    };
    for tok in &prose.toks {
        match tok.kind {
            Kind::Word if !is_stopword(&tok.text) => push(&prose.doc[tok.span.clone()]),
            Kind::Code => identifiers(&tok.text).for_each(&mut push),
            Kind::Word | Kind::Punct => {}
        }
    }
    out
}

/// Adds the lowercase singular words of a name.
fn add_name(vocab: &mut BTreeSet<String>, name: &str) {
    for word in identifiers(name).flat_map(words) {
        let s = singular(&word);
        if !vocab.contains(s) {
            vocab.insert(s.to_owned());
        }
    }
}

/// Adds the words of each name and keyword in a type.
fn add_ty(vocab: &mut BTreeSet<String>, ty: &Ty) {
    for tok in &ty.0 {
        match tok {
            Tok::Name(name) => add_name(vocab, leaf(name)),
            Tok::Code(code) => add_name(vocab, code),
        }
    }
}

/// Returns the words a doc may echo: those of its node's path, signature,
/// fields, variants, members, and types.
fn vocabulary(run: &AnalysisRun<'_>, docs: &Docs<'_, '_>, doc: &Doc<'_>) -> BTreeSet<String> {
    let mut vocab = BTreeSet::new();
    for segment in doc.path(run) {
        add_name(&mut vocab, &segment);
    }
    let t = doc.item.target;
    if doc.item.item == ItemRef::Module(0) {
        add_name(&mut vocab, &run.targets[t].crate_name);
    }
    let catalog = &docs.catalog;
    let fields = |decl: ItemId, variant: Option<usize>, vocab: &mut BTreeSet<String>| {
        for field in catalog.fields_of(decl, variant) {
            add_name(vocab, &field.name);
            add_ty(vocab, &field.ty);
        }
    };
    match doc.node {
        Node::Func(f) => {
            let func = &catalog.funcs[f];
            if func.has_receiver() {
                vocab.insert("self".to_owned());
            }
            for arg in &func.args {
                add_name(&mut vocab, arg.name.as_deref().unwrap_or_default());
                add_ty(&mut vocab, &arg.ty);
            }
            if let Some(ret) = &func.ret {
                add_ty(&mut vocab, ret);
            }
            add_ty(&mut vocab, &Ty::of(run, t, &func.sig.generics, None));
        }
        Node::Field(f) => add_ty(&mut vocab, &catalog.fields[f].ty),
        Node::Decl(d) => {
            let decl = &run.krates[t].decls[d];
            let at = ItemId::decl(t, d);
            fields(at, None, &mut vocab);
            match &decl.shape {
                Shape::Enum(variants) => {
                    for (v, variant) in variants.iter().enumerate() {
                        add_name(&mut vocab, &variant.name);
                        fields(at, Some(v), &mut vocab);
                    }
                }
                Shape::Alias(target) => add_ty(&mut vocab, &Ty::of(run, t, target, None)),
                _ => {}
            }
            for member in &decl.members {
                add_name(&mut vocab, &member.name);
            }
        }
        Node::Variant(d, v) => {
            let at = ItemId::decl(t, d);
            fields(at, Some(v), &mut vocab);
        }
        Node::Value => {
            if let Some(ty) = value_type(run, doc.item) {
                add_ty(&mut vocab, &Ty::of(run, t, ty, None));
            }
        }
        Node::Module => {}
    }
    vocab
}

/// `doc-echo`: a doc of prose alone, with no code block, code span, or
/// link, and at least [`ECHO_MIN_TERMS`] content words, every one of them
/// a word of its node's path, signature, fields, variants, or types. A
/// code span or a link names something beside the node, such as the value
/// a field holds.
fn doc_echo(run: &AnalysisRun<'_>, docs: &Docs<'_, '_>, doc: &Doc<'_>, out: &mut Vec<Lead>) {
    let coded = doc.prose.toks.iter().any(|tok| tok.kind == Kind::Code);
    if coded || !doc.prose.blocks.is_empty() || !doc.prose.links.is_empty() {
        return;
    }
    let terms = echo_terms(&doc.prose);
    if terms.len() < ECHO_MIN_TERMS {
        return;
    }
    let vocab = vocabulary(run, docs, doc);
    if terms.iter().all(|term| vocab.contains(term)) {
        let evidence = format!(
            "every content word of \"{}\" is in its name, signature, or types",
            quote(&doc.prose.kept())
        );
        out.push(doc.add(run, Lead::new("doc-echo", Mode::DirectSyntax, evidence)));
    }
}

/// Returns the normalized words of a doc for shingles: each word, and
/// each identifier of a code span, in lowercase without stopwords, with
/// the index of the token it comes from.
fn shingle_terms<'p>(prose: &'p Prose<'_>) -> Vec<(Cow<'p, str>, usize)> {
    let mut out = Vec::new();
    for (i, tok) in prose.toks.iter().enumerate() {
        match tok.kind {
            Kind::Word if !is_stopword(&tok.text) => {
                out.push((Cow::Borrowed(tok.text.as_str()), i));
            }
            Kind::Code => {
                for ident in identifiers(&tok.text) {
                    let lower = ident.to_lowercase();
                    if !is_stopword(&lower) {
                        out.push((Cow::Owned(lower), i));
                    }
                }
            }
            Kind::Word | Kind::Punct => {}
        }
    }
    out
}

/// Hashes the words of one shingle with FNV-1a 64, a separator after each.
fn hash(window: &[(Cow<'_, str>, usize)]) -> u64 {
    let mut h = FNV_OFFSET;
    for (word, _) in window {
        for b in word.bytes().chain([0xff]) {
            h ^= u64::from(b);
            h = h.wrapping_mul(FNV_PRIME);
        }
    }
    h
}

/// Returns the root of a doc's set, flattening the path to it.
fn root(roots: &mut [usize], d: usize) -> usize {
    let mut r = d;
    while roots[r] != r {
        r = roots[r];
    }
    let mut at = d;
    while roots[at] != r {
        let next = roots[at];
        roots[at] = r;
        at = next;
    }
    r
}

/// `repeated-doc-text`: one normalized shingle of [`SHINGLE_WORDS`] words
/// in the docs of two or more nodes; the docs of one path and kind of node,
/// such as one function under two `cfg`s, are one site, and so are the
/// identical docs that one expansion writes. Docs linked by shared
/// shingles form one lead with every site; its evidence is the longest
/// passage that the shingle shared by the most sites extends to.
fn repeated_doc_text(run: &AnalysisRun<'_>, docs: &Docs<'_, '_>, out: &mut Vec<Lead>) {
    let terms: Vec<Vec<(Cow<'_, str>, usize)>> = (docs.all.iter())
        .map(|doc| shingle_terms(&doc.prose))
        .collect();
    let sites: Vec<(usize, Vec<String>, u8)> = (docs.all.iter().zip(&terms))
        .map(|(doc, terms)| {
            let file = &run.krates[doc.item.target].files[doc.loc.file];
            if file.origin.is_some() {
                let words = join_fmt(terms, " ", |out, (word, _)| out.push_str(word));
                let stamp = vec![format!("#{}", doc.loc.file), words];
                return (doc.item.target, stamp, doc.node.rank());
            }
            (doc.item.target, doc.path(run), doc.node.rank())
        })
        .collect();
    let mut index: BTreeMap<u64, Vec<(usize, usize)>> = BTreeMap::new();
    for (d, list) in terms.iter().enumerate() {
        for (i, window) in list.windows(SHINGLE_WORDS).enumerate() {
            let places = index.entry(hash(window)).or_default();
            if places.last().is_none_or(|&(last, _)| last != d) {
                places.push((d, i));
            }
        }
    }
    index.retain(|_, places| places.len() > 1);
    let same = |a: (usize, usize), b: (usize, usize)| {
        let words = |(d, i): (usize, usize)| terms[d][i..i + SHINGLE_WORDS].iter().map(|t| &t.0);
        words(a).eq(words(b))
    };
    let mut roots: Vec<usize> = (0..docs.all.len()).collect();
    let mut shared: Vec<(usize, Vec<(usize, usize)>)> = Vec::new();
    for places in index.values() {
        let places: Vec<(usize, usize)> = (places.iter().copied())
            .filter(|&p| same(p, places[0]))
            .collect();
        let distinct: BTreeSet<&(usize, Vec<String>, u8)> =
            places.iter().map(|&(d, _)| &sites[d]).collect();
        if distinct.len() < 2 {
            continue;
        }
        for &(d, _) in &places[1..] {
            let (a, b) = (root(&mut roots, places[0].0), root(&mut roots, d));
            roots[a.max(b)] = a.min(b);
        }
        shared.push((distinct.len(), places));
    }
    let mut best: BTreeMap<usize, (usize, Vec<(usize, usize)>)> = BTreeMap::new();
    for (count, places) in shared {
        let r = root(&mut roots, places[0].0);
        let wider = (best.get(&r))
            .is_none_or(|(most, at)| count > *most || (count == *most && places[0] < at[0]));
        if wider {
            best.insert(r, (count, places));
        }
    }
    let mut members: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for d in 0..docs.all.len() {
        members.entry(root(&mut roots, d)).or_default().push(d);
    }
    for (r, (count, places)) in best {
        let evidence = format!("\"{}\" in {count} docs", passage(docs, &terms, places));
        let mut lead = Lead::new("repeated-doc-text", Mode::DirectSyntax, evidence);
        for &d in &members[&r] {
            lead = docs.all[d].add(run, lead);
        }
        out.push(lead);
    }
}

/// Returns the passage that one shingle at each of `starts` extends to
/// while the words before and after it stay the same at every place, as
/// the first place writes it.
fn passage(
    docs: &Docs<'_, '_>,
    terms: &[Vec<(Cow<'_, str>, usize)>],
    mut starts: Vec<(usize, usize)>,
) -> String {
    fn agree(
        terms: &[Vec<(Cow<'_, str>, usize)>],
        starts: &[(usize, usize)],
        step: impl Fn(usize) -> Option<usize>,
    ) -> bool {
        let mut found =
            (starts.iter()).map(|&(d, i)| step(i).and_then(|k| terms[d].get(k)).map(|t| &t.0));
        let first = found.next().flatten();
        first.is_some() && found.all(|word| word == first)
    }
    let mut len = SHINGLE_WORDS;
    while agree(terms, &starts, |i| i.checked_sub(1)) {
        for start in &mut starts {
            start.1 -= 1;
        }
        len += 1;
    }
    while agree(terms, &starts, |i| Some(i + len)) {
        len += 1;
    }
    let (d, i) = starts[0];
    let prose = &docs.all[d].prose;
    let first = &prose.toks[terms[d][i].1];
    let last = &prose.toks[terms[d][i + len - 1].1];
    quote(&prose.doc[first.span.start..last.span.end])
}

/// What the leads of both ref detectors cannot see.
const LIMITS: &[&str] = &["macros"];

/// Version 1 of the words that make a sentence's names examples, such as
/// "an output stem, such as `foo_bar`".
const EXAMPLE_WORDS: [&str; 5] = ["e.g", "example", "instance", "like", "such"];

/// The names that the run writes outside its docs.
struct Known<'r, 'a> {
    run: &'r AnalysisRun<'a>,
    /// The identifiers of every body's string literals and of every
    /// attribute, and the names of every target, package, feature, and
    /// dependency.
    written: BTreeSet<String>,
    /// The crate names that a path may start with: every target's, and
    /// every dependency's.
    crates: BTreeSet<String>,
}

impl<'r, 'a> Known<'r, 'a> {
    fn new(run: &'r AnalysisRun<'a>) -> Known<'r, 'a> {
        let mut written = BTreeSet::new();
        let mut add =
            |text: &str| written.extend(identifiers(text).map(|s| strip_raw(s).to_owned()));
        for krate in run.krates {
            for body in &krate.bodies {
                body.facts.strings.iter().for_each(|s| add(s));
            }
            for meta in metas(krate) {
                meta.attrs.iter().for_each(|attr| add(attr));
            }
        }
        let mut crates: BTreeSet<String> = ["alloc", "core", "proc_macro", "std", "test"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        for target in run.targets {
            crates.insert(target.crate_name.clone());
        }
        for package in run.packages {
            let facts = &package.facts;
            for feature in &facts.features {
                add(&feature.name);
            }
            for dep in &facts.deps {
                crates.insert(dep.name.replace('-', "_"));
                crates.extend(dep.package.iter().map(|p| p.replace('-', "_")));
                dep.features.iter().for_each(|feature| add(feature));
            }
            facts.name.iter().for_each(|name| add(name));
        }
        written.extend(crates.iter().cloned());
        Known {
            run,
            written,
            crates,
        }
    }

    /// Tells whether a name is a keyword, a primitive, a prelude or `std`
    /// name, or shaped like a generic parameter, such as `T` or `K2`.
    fn standard(name: &str) -> bool {
        let mut chars = name.chars();
        let generic = chars.next().is_some_and(|c| c.is_ascii_uppercase())
            && chars.all(|c| c.is_ascii_digit());
        generic || is_keyword(name) || prelude_path(name).is_some() || is_std_name(name)
    }

    /// Tells whether an item of the run or a crate has a name, or the name
    /// is standard.
    fn declared(&self, name: &str) -> bool {
        Known::standard(name) || self.run.census.declared(name) > 0 || self.crates.contains(name)
    }

    /// Tells whether the run writes a name anywhere outside its docs, or
    /// declares a name of the same words in `CamelCase`, as a wire spelling
    /// such as `step_failed` for `StepFailed` is.
    fn observed(&self, name: &str) -> bool {
        if self.declared(name)
            || !self.run.census.token_hits(name).is_empty()
            || self.written.contains(name)
        {
            return true;
        }
        if !name.contains('_') {
            return false;
        }
        let mut camel = String::with_capacity(name.len());
        for word in name.split('_') {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                camel.push(first.to_ascii_uppercase());
                camel.push_str(chars.as_str());
            }
        }
        self.run.census.declared(&camel) > 0
    }
}

/// Tells whether a backticked path is shaped like a Rust path to an item:
/// two or more segments, a call or a macro, or a `snake_case` name with an
/// underscore inside. A lone `CamelCase`, `camelCase`, or `SCREAMING_CASE`
/// name or a lone lowercase word is as often the name of something outside
/// the code, such as a type of another system or a key of a format.
fn rust_shaped(reference: &TypeRef) -> bool {
    let called = reference.text.ends_with("()") || reference.text.ends_with('!');
    match reference.path.as_slice() {
        [one] => {
            let snake = one.contains('_')
                && !one.starts_with('_')
                && !one.ends_with('_')
                && (one.chars()).all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            called || snake
        }
        _ => true,
    }
}

/// Tells whether a doc describes an outside format: the doc of a wire
/// type, of an item with a `repr` attribute, or of an alias of an
/// `extern` type, of a field or a variant of one, of an `extern` function,
/// or of a node in a module that declares an extern item, or the doc of a
/// module that declares a wire type.
fn outside_format(run: &AnalysisRun<'_>, docs: &Docs<'_, '_>, doc: &Doc<'_>) -> bool {
    let t = doc.item.target;
    let krate = &run.krates[t];
    let outside = |d: DeclId| {
        let at = ItemId::decl(t, d);
        let decl = &krate.decls[d];
        let foreign = match &decl.shape {
            Shape::Alias(target) => target.visible(&krate.refs).contains("extern"),
            _ => false,
        };
        foreign || is_wire(run, at) || decl.meta.attrs.iter().any(|a| a.starts_with("repr"))
    };
    let owner = match doc.node {
        Node::Decl(d) | Node::Variant(d, _) => Some(d),
        Node::Field(f) => match docs.catalog.fields[f].decl.item {
            ItemRef::Decl(d) => Some(d),
            _ => None,
        },
        Node::Func(f) => {
            let quals = &docs.catalog.funcs[f].sig.quals;
            if quals.iter().any(|q| q.starts_with("extern")) {
                return true;
            }
            None
        }
        Node::Value | Node::Module => None,
    };
    let module = krate.modules.get(doc.module);
    let externs = module.is_some_and(|m| {
        (m.items.iter()).any(|item| matches!(item.kind, ItemKind::Foreign { .. }))
    });
    let wired = (0..krate.decls.len()).any(|d| krate.decls[d].module == doc.module && outside(d));
    owner.is_some_and(outside) || externs || (doc.node == Node::Module && wired)
}

/// Returns every node's meta of a crate.
fn metas(krate: &Crate) -> impl Iterator<Item = &Meta> {
    fn params(params: &[Param]) -> impl Iterator<Item = &Meta> {
        params.iter().map(|p| &p.meta)
    }
    let decls = krate.decls.iter().flat_map(|decl| {
        let mut found = vec![&decl.meta];
        found.extend(decl.members.iter().map(|m| &m.meta));
        match &decl.shape {
            Shape::Tuple(fields) => found.extend(params(fields)),
            Shape::Enum(variants) => {
                for variant in variants {
                    found.push(&variant.meta);
                    if let VariantFields::Tuple(fields) | VariantFields::Named(fields) =
                        &variant.fields
                    {
                        found.extend(params(fields));
                    }
                }
            }
            _ => {}
        }
        found
    });
    let items = (krate.modules.iter()).flat_map(|m| m.items.iter().map(|item| &item.meta));
    let impls = (krate.impls.iter())
        .flat_map(|i| i.members.iter().chain(&i.trait_members).map(|m| &m.meta));
    decls.chain(items).chain(impls)
}

/// Returns the path a link destination or a code span names, without a
/// disambiguator such as `struct@`, a trailing `()` or `!`, or a leading
/// `::`, and without `r#`; `None` when it is no path, such as a URL.
fn intra_path(dest: &str) -> Option<Vec<String>> {
    let dest = dest.trim().trim_matches('`');
    let dest = match dest.split_once('@') {
        Some((kind, rest)) if !kind.is_empty() && kind.chars().all(|c| c.is_ascii_lowercase()) => {
            rest
        }
        _ => dest,
    };
    let dest = (dest.strip_suffix("()"))
        .or_else(|| dest.strip_suffix('!'))
        .unwrap_or(dest);
    let body = dest.strip_prefix("::").unwrap_or(dest);
    let valid = !body.is_empty()
        && body.split("::").all(|segment| {
            let segment = segment.strip_prefix("r#").unwrap_or(segment);
            segment.starts_with(|c: char| c.is_alphabetic() || c == '_')
                && segment.chars().all(|c| c.is_alphanumeric() || c == '_')
        });
    valid.then(|| body.split("::").map(|s| strip_raw(s).to_owned()).collect())
}

/// Tells whether a doc's reference of target `t` reaches something: an
/// item of the run, a path outside the crate, or a generic parameter.
fn reached(run: &AnalysisRun<'_>, t: usize, r: RefId) -> bool {
    let reference = &run.krates[t].refs[r];
    let generic = (reference.path.first()).is_some_and(|first| reference.generics.contains(first));
    generic || reference.outside().is_some() || run.item_of_ref(t, r).is_some()
}

/// `doc-unresolved-link`: explicit intra-doc links of a doc whose path
/// resolves to nothing, whose last name no item of the run and no
/// standard name has, and whose first name, for a path of two or more,
/// is a path keyword or a name the run declares. A bare `[word]` in
/// lowercase is prose, and a one-name link in a module with a glob import
/// may reach through the glob. Returns the paths of every link the doc
/// writes.
fn unresolved_links(
    run: &AnalysisRun<'_>,
    known: &Known<'_, '_>,
    doc: &Doc<'_>,
    out: &mut Vec<Lead>,
) -> Vec<Vec<String>> {
    let t = doc.item.target;
    let krate = &run.krates[t];
    let mut linked = Vec::new();
    let mut missing = Vec::new();
    for link in &doc.prose.links {
        let Some(path) = intra_path(&link.dest) else {
            continue;
        };
        let missing_link = || {
            let label = &doc.prose.toks[link.label.clone()];
            let coded = matches!(label, [tok] if tok.kind == Kind::Code);
            let capital = path[0].starts_with(char::is_uppercase);
            if link.shortcut && !coded && path.len() == 1 && !capital {
                return false;
            }
            let found = doc.refs().find(|&r| krate.refs[r].path == path);
            if found.is_some_and(|r| reached(run, t, r)) {
                return false;
            }
            let module = found.map_or(doc.module, |r| krate.refs[r].module);
            let globbed = (krate.modules.get(module))
                .is_some_and(|m| m.uses.iter().any(|u| u.name.is_none()));
            let local =
                |name: &String| PATH_KEYWORDS.contains(&name.as_str()) || known.declared(name);
            let outside = path.len() > 1 && found.is_none() && !local(&path[0]);
            let last = &path[path.len() - 1];
            !(known.declared(last) || outside || (path.len() == 1 && globbed))
        };
        if missing_link() {
            missing.push(quote(&doc.prose.doc[link.span.clone()]));
        }
        linked.push(path);
    }
    if !missing.is_empty() {
        missing.dedup();
        let evidence = format!(
            "{} reach no item, and no item of the run has the last name",
            missing.join(", ")
        );
        let lead = Lead::new("doc-unresolved-link", Mode::Resolved, evidence).limits(LIMITS);
        out.push(doc.add(run, lead));
    }
    linked
}

/// `doc-unresolved-backtick`: backticked paths of a doc, outside its
/// explicit links and outside the docs of outside formats, that are shaped
/// like Rust paths, resolve to nothing, and have a name that the run's
/// code, string literals, attributes, manifests, and the doc's own code
/// blocks never write and that no standard name has. A path written only
/// in sentences of examples, or with a one-letter word that marks a
/// placeholder, such as `get_x`, is left out.
fn unresolved_backticks(
    run: &AnalysisRun<'_>,
    (known, docs): (&Known<'_, '_>, &Docs<'_, '_>),
    doc: &Doc<'_>,
    linked: &[Vec<String>],
    out: &mut Vec<Lead>,
) {
    let t = doc.item.target;
    let krate = &run.krates[t];
    if outside_format(run, docs, doc) {
        return;
    }
    let blocks: BTreeSet<&str> = (doc.prose.blocks.iter())
        .flat_map(|block| identifiers(&doc.prose.doc[block.clone()]))
        .collect();
    let prose = &doc.prose;
    let example = |path: &[String]| {
        let mut sentences = (prose.toks.iter())
            .filter(|tok| tok.kind == Kind::Code && intra_path(&tok.text).as_deref() == Some(path))
            .map(|tok| tok.sentence)
            .peekable();
        let cued = |s: usize| {
            (prose.toks.iter()).any(|tok| {
                tok.sentence == s
                    && tok.kind == Kind::Word
                    && EXAMPLE_WORDS.contains(&tok.text.as_str())
            })
        };
        sentences.peek().is_some() && sentences.all(cued)
    };
    let placeholder = |path: &[String]| {
        (path.iter()).any(|name| name.split('_').any(|word| word.chars().count() == 1))
    };
    let mut unseen: Vec<String> = Vec::new();
    for r in doc.refs() {
        let reference = &krate.refs[r];
        let skipped = linked.contains(&reference.path)
            || !rust_shaped(reference)
            || placeholder(&reference.path)
            || example(&reference.path);
        if skipped || reached(run, t, r) {
            continue;
        }
        let mut names = (reference.path.iter()).filter(|n| !PATH_KEYWORDS.contains(&n.as_str()));
        if names.any(|n| !known.observed(n) && !blocks.contains(n.as_str())) {
            let shown = format!("`{}`", reference.path.join("::"));
            if !unseen.contains(&shown) {
                unseen.push(shown);
            }
        }
    }
    if !unseen.is_empty() {
        let evidence = format!(
            "{} name nothing that the run's code, strings, or manifests write",
            unseen.join(", ")
        );
        let lead = Lead::new("doc-unresolved-backtick", Mode::Lexical, evidence).limits(LIMITS);
        out.push(doc.add(run, lead));
    }
}

/// The headings of the sections that list a function's parameters.
const PARAM_SECTIONS: [&str; 4] = ["args", "arguments", "params", "parameters"];

/// The words that open a sentence about what a function returns.
const RETURN_VERBS: [&str; 3] = ["return", "returns", "yields"];

/// The most tokens after a return verb that the returned literal may be,
/// as in "Returns either `true` or `false`".
const RETURN_REACH: usize = 3;

/// The words after a literal that open a sentence about when a function
/// returns it, as in "`None` if the key is missing".
const CONDITION_WORDS: [&str; 6] = ["for", "if", "on", "otherwise", "unless", "when"];

/// The literals a return claim names, each with the names of the types
/// that may hold it.
const LITERALS: [(&str, &[&str]); 4] = [
    ("None", &["Option"]),
    ("Err", &FALLIBLE),
    ("true", &["bool"]),
    ("false", &["bool"]),
];

/// What the names of a type that may carry an error hold.
const FALLIBLE: [&str; 3] = ["Error", "Fallible", "Result"];

/// The words that may stand between a constant's name and the number a
/// doc ties to it, as in "`LIMIT` is 5".
const TIE_WORDS: [&str; 7] = ["at", "currently", "default", "defaults", "is", "set", "to"];

/// The most tokens after a constant's name that the tied number may be.
const TIE_STEPS: usize = 4;

/// The units that scale a number, so that it may state a constant in
/// another unit than the constant's own.
const UNITS: [&str; 30] = [
    "b",
    "billion",
    "bytes",
    "day",
    "days",
    "gb",
    "gib",
    "h",
    "hour",
    "hours",
    "k",
    "kb",
    "kib",
    "m",
    "mb",
    "mib",
    "million",
    "millisecond",
    "milliseconds",
    "min",
    "minute",
    "minutes",
    "ms",
    "ns",
    "s",
    "sec",
    "second",
    "seconds",
    "thousand",
    "us",
];

/// The suffixes a number literal may carry.
const NUMBER_SUFFIXES: [&str; 14] = [
    "f32", "f64", "i128", "i16", "i32", "i64", "i8", "isize", "u128", "u16", "u32", "u64", "u8",
    "usize",
];

/// `doc-unknown-param`: code spans that open a list item or a sentence of
/// a function's `# Arguments`, `# Args`, `# Parameters`, or `# Params`
/// section and name no parameter it writes, a leading underscore aside. A
/// function with a parameter whose pattern binds several names is left out.
fn doc_unknown_param(run: &AnalysisRun<'_>, func: &Func<'_>, doc: &Doc<'_>, out: &mut Vec<Lead>) {
    fn bare(name: &str) -> &str {
        name.trim_start_matches('_')
    }
    if func.args.iter().any(|arg| arg.name.is_none()) {
        return;
    }
    let mut params: Vec<&str> = func
        .args
        .iter()
        .filter_map(|arg| arg.name.as_deref())
        .collect();
    if func.has_receiver() {
        params.push("self");
    }
    let prose = &doc.prose;
    let mut unknown: Vec<&str> = Vec::new();
    for (i, tok) in prose.toks.iter().enumerate() {
        let listed = tok.kind == Kind::Code
            && prose.starts(i)
            && prose
                .section(i)
                .is_some_and(|s| PARAM_SECTIONS.contains(&s));
        let name = tok.text.trim();
        let ident = name.starts_with(|c: char| c.is_lowercase() || c == '_')
            && name.chars().all(|c| c.is_alphanumeric() || c == '_');
        let named = params.iter().any(|param| bare(param) == bare(name));
        if listed && ident && !named && !unknown.contains(&name) {
            unknown.push(name);
        }
    }
    if !unknown.is_empty() {
        let evidence = format!(
            "the parameter section names {}, but `{}` takes `{}`",
            backticked(&unknown),
            func.name,
            func.shown()
        );
        let lead = Lead::new("doc-unknown-param", Mode::DirectSyntax, evidence);
        out.push(doc.add(run, lead));
    }
}

/// Returns the literal of [`LITERALS`] that token `i` names, as a code span
/// or as a word; `None` and `Err` count as words only as written.
fn literal(prose: &Prose<'_>, i: usize) -> Option<(&'static str, &'static [&'static str])> {
    let tok = &prose.toks[i];
    let text = match tok.kind {
        Kind::Code => tok.text.as_str(),
        Kind::Word => &prose.doc[tok.span.clone()],
        Kind::Punct => return None,
    };
    let lowered = tok.kind == Kind::Word && text.starts_with(char::is_lowercase);
    LITERALS.iter().copied().find(|(lit, _)| {
        let bool_word = lowered && text == *lit;
        bool_word || (!lowered && identifiers(text).any(|id| id == *lit))
    })
}

/// `doc-signature-mismatch`: an `# Errors` section on a function whose
/// return type cannot carry an error, a sentence that names `None`, `Err`,
/// `true`, or `false` that the return type cannot hold, within
/// [`RETURN_REACH`] tokens after an opening "Return", "Returns", or "Yields",
/// or as its opening token before a condition, and a parameter said to be
/// `None` whose type cannot hold it. Opaque and generic types and type
/// aliases may hold anything.
fn doc_signature_mismatch(
    run: &AnalysisRun<'_>,
    docs: &Docs<'_, '_>,
    func: &Func<'_>,
    doc: &Doc<'_>,
    out: &mut Vec<Lead>,
) {
    let prose = &doc.prose;
    let ret = func.ret.as_ref();
    let shown = ret.map_or(Cow::Borrowed("nothing"), |ret| {
        Cow::Owned(format!("`{}`", ret.shown()))
    });
    let holds = |heads: &[&str]| ret.is_some_and(|ret| docs.may_hold(run, ret, heads));
    let mut evidence = String::new();
    let mut push = |text: Arguments<'_>| {
        if !evidence.is_empty() {
            evidence.push_str("; ");
        }
        let _ = evidence.write_fmt(text);
    };
    if prose.headings.iter().any(|h| h == "errors") && !holds(&FALLIBLE) {
        push(format_args!(
            "an `# Errors` section, but it returns {shown}"
        ));
    }
    let mut start = 0;
    while start < prose.toks.len() {
        let sentence = prose.toks[start].sentence;
        let end = start
            + (prose.toks[start..].iter())
                .take_while(|t| t.sentence == sentence)
                .count();
        let first = &prose.toks[start];
        let next = prose.toks.get(start + 1).filter(|t| t.sentence == sentence);
        let verb = first.kind == Kind::Word && RETURN_VERBS.contains(&first.text.as_str());
        let led = literal(prose, start).is_some()
            && next.is_some_and(|t| CONDITION_WORDS.contains(&t.text.as_str()));
        let claimed = if verb {
            start + 1..(start + 1 + RETURN_REACH).min(end)
        } else if led {
            start..start + 1
        } else {
            start..start
        };
        let impossible = claimed
            .filter_map(|i| literal(prose, i))
            .find(|(_, heads)| !holds(heads));
        if let Some((lit, _)) = impossible {
            let quoted = prose.sentence(sentence);
            push(format_args!(
                "\"{quoted}\" names `{lit}`, but it returns {shown}"
            ));
        }
        start = end;
    }
    for (i, tok) in prose.toks.iter().enumerate() {
        let arg = (tok.kind == Kind::Code)
            .then(|| {
                func.args
                    .iter()
                    .find(|a| a.name.as_deref() == Some(tok.text.as_str()))
            })
            .flatten();
        let Some(arg) = arg.filter(|arg| !docs.may_hold(run, &arg.ty, &["Option"])) else {
            continue;
        };
        let mut next = prose.toks[i + 1..]
            .iter()
            .take_while(|t| t.sentence == tok.sentence)
            .map(|t| t.text.as_str());
        let after: [Option<&str>; 3] = array::from_fn(|_| next.next());
        let none = |k: usize| literal(prose, i + 1 + k).is_some_and(|(lit, _)| lit == "None");
        let said = match after {
            [Some("is" | "being"), Some(_), _] => none(1),
            [Some("may" | "can" | "might"), Some("be"), Some(_)] => none(2),
            _ => false,
        };
        if said {
            push(format_args!(
                "`{}` is said to be `None`, but it is `{}`",
                tok.text,
                arg.ty.shown()
            ));
        }
    }
    if !evidence.is_empty() {
        let lead = Lead::new("doc-signature-mismatch", Mode::DirectSyntax, evidence);
        out.push(doc.add(run, lead));
    }
}

/// Returns a number literal as base 10 digits, without separators or a
/// suffix; `None` for text that is not one number literal.
fn number(text: &str) -> Option<String> {
    let text: String = text.trim().chars().filter(|&c| c != '_').collect();
    let text = text.to_ascii_lowercase();
    let hex = text.starts_with("0x");
    let body = (NUMBER_SUFFIXES.iter())
        .filter(|suffix| !(hex && suffix.starts_with('f')))
        .find_map(|suffix| {
            let rest = text.strip_suffix(suffix)?;
            rest.ends_with(|c: char| c.is_ascii_hexdigit())
                .then_some(rest)
        })
        .unwrap_or(&text);
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(digits) = body.strip_prefix(prefix) {
            return u128::from_str_radix(digits, radix)
                .ok()
                .map(|n| n.to_string());
        }
    }
    if !body.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    if let Ok(n) = body.parse::<u128>() {
        return Some(n.to_string());
    }
    let float = body.parse::<f64>().ok().filter(|f| f.is_finite())?;
    Some(float.to_string())
}

/// Returns each constant and static of the run whose initializer is one
/// number literal, indexed by target and name, with that number.
fn constants(run: &AnalysisRun<'_>) -> Vec<BTreeMap<String, Vec<(ItemId, String)>>> {
    let mut out: Vec<BTreeMap<String, Vec<(ItemId, String)>>> =
        vec![BTreeMap::new(); run.krates.len()];
    for (t, krate) in run.krates.iter().enumerate() {
        let mut add = |item, name: &str, value: &Option<String>| {
            if let Some(n) = value.as_deref().and_then(number) {
                let at = ItemId { target: t, item };
                out[t]
                    .entry(strip_raw(name).to_owned())
                    .or_default()
                    .push((at, n));
            }
        };
        for (m, module) in krate.modules.iter().enumerate() {
            for (k, item) in module.items.iter().enumerate() {
                if let ItemKind::Const { value, .. } | ItemKind::Static { value, .. } = &item.kind {
                    add(
                        ItemRef::Value(ValueRef { module: m, item: k }),
                        &item.name,
                        value,
                    );
                }
            }
        }
        for (d, decl) in krate.decls.iter().enumerate() {
            for (k, member) in decl.members.iter().enumerate() {
                if let MemberKind::Const { value, .. } = &member.kind {
                    add(ItemRef::Own(d, k), &member.name, value);
                }
            }
        }
        for (i, imp) in krate.impls.iter().enumerate() {
            for (k, member) in imp.members.iter().enumerate() {
                if let MemberKind::Const { value, .. } = &member.kind {
                    add(ItemRef::Inherent(i, k), &member.name, value);
                }
            }
        }
    }
    out
}

/// Returns the number a doc ties to the code span at `i` that names the
/// constant `name`: one after it past connectors, as in "`LIMIT` (5)",
/// "`LIMIT` = 5", or "`LIMIT` is 5", or one just before it, as in "5
/// (`LIMIT`)". A number before a unit that the constant's name does not
/// have is no tie.
fn tied(prose: &Prose<'_>, i: usize, name: &str) -> Option<String> {
    let toks = &prose.toks;
    let sentence = toks[i].sentence;
    let is_number = |k: usize| {
        (toks.get(k)).is_some_and(|t| {
            t.kind == Kind::Word && t.sentence == sentence && number(&t.text).is_some()
        })
    };
    let mut at = None;
    for (k, tok) in toks.iter().enumerate().skip(i + 1).take(TIE_STEPS) {
        if is_number(k) {
            at = Some(k);
            break;
        }
        let connector = match tok.kind {
            Kind::Punct => matches!(tok.text.as_str(), "(" | "=" | ":"),
            Kind::Word => TIE_WORDS.contains(&tok.text.as_str()),
            Kind::Code => false,
        };
        if !connector || tok.sentence != sentence {
            break;
        }
    }
    if at.is_none() && i >= 2 && toks[i - 1].text == "(" && is_number(i - 2) {
        at = Some(i - 2);
    }
    let k = at?;
    let unit = (toks.get(k + 1).filter(|t| t.sentence == sentence)).and_then(|t| match t.kind {
        Kind::Word if UNITS.contains(&t.text.as_str()) => Some(t.text.as_str()),
        Kind::Punct if t.text == "%" => Some(t.text.as_str()),
        _ => None,
    });
    if unit.is_some_and(|unit| !words(name).iter().any(|w| w == unit)) {
        return None;
    }
    number(&toks[k].text)
}

/// `doc-const-mismatch`: a number that a doc ties to a constant of its
/// target, by a code span of the constant's path, that differs from the
/// one number literal every constant of that name is initialized to.
fn doc_const_mismatch(
    run: &AnalysisRun<'_>,
    consts: &[BTreeMap<String, Vec<(ItemId, String)>>],
    doc: &Doc<'_>,
    out: &mut Vec<Lead>,
) {
    let t = doc.item.target;
    let prose = &doc.prose;
    let mut evidence = String::new();
    let mut named = Vec::new();
    for (i, tok) in prose.toks.iter().enumerate() {
        let path = (tok.kind == Kind::Code)
            .then(|| intra_path(&tok.text))
            .flatten();
        let Some(path) = path else {
            continue;
        };
        let Some(list) = path.last().and_then(|name| consts[t].get(name)) else {
            continue;
        };
        let (item, value) = &list[0];
        if list.iter().any(|(_, v)| v != value) {
            continue;
        }
        let Some(said) = tied(prose, i, &path[path.len() - 1]) else {
            continue;
        };
        if said != *value {
            if !evidence.is_empty() {
                evidence.push_str("; ");
            }
            let shown = path.join("::");
            let _ = write!(evidence, "`{shown}` ({said}), but it is {value}");
            named.push(*item);
        }
    }
    if !evidence.is_empty() {
        let mut lead = Lead::new("doc-const-mismatch", Mode::DirectSyntax, evidence);
        for item in named {
            lead = lead.item(run, item);
        }
        out.push(doc.add(run, lead));
    }
}

/// Version 1 of the English stopwords: words that carry no content of
/// their own, and the verbs that docs open with, such as `returns`. Sorted
/// for a binary search.
const STOPWORDS: [&str; 174] = [
    "a",
    "about",
    "above",
    "across",
    "after",
    "again",
    "against",
    "all",
    "also",
    "although",
    "always",
    "among",
    "an",
    "and",
    "another",
    "any",
    "are",
    "aren't",
    "around",
    "as",
    "at",
    "be",
    "because",
    "been",
    "before",
    "behind",
    "being",
    "below",
    "beside",
    "besides",
    "between",
    "both",
    "but",
    "by",
    "can",
    "can't",
    "cannot",
    "could",
    "create",
    "creates",
    "did",
    "do",
    "does",
    "doesn't",
    "doing",
    "don't",
    "done",
    "down",
    "during",
    "each",
    "either",
    "else",
    "even",
    "ever",
    "every",
    "for",
    "from",
    "further",
    "get",
    "gets",
    "give",
    "given",
    "gives",
    "had",
    "has",
    "have",
    "having",
    "here",
    "hold",
    "holds",
    "how",
    "however",
    "i",
    "if",
    "in",
    "into",
    "is",
    "isn't",
    "it",
    "it's",
    "its",
    "itself",
    "just",
    "make",
    "makes",
    "may",
    "might",
    "more",
    "most",
    "must",
    "never",
    "no",
    "nor",
    "not",
    "of",
    "off",
    "often",
    "on",
    "once",
    "only",
    "onto",
    "or",
    "other",
    "otherwise",
    "our",
    "out",
    "over",
    "own",
    "per",
    "provide",
    "provides",
    "rather",
    "represent",
    "represents",
    "return",
    "returned",
    "returns",
    "same",
    "shall",
    "should",
    "since",
    "so",
    "some",
    "still",
    "store",
    "stores",
    "such",
    "than",
    "that",
    "the",
    "their",
    "them",
    "then",
    "there",
    "these",
    "they",
    "this",
    "those",
    "though",
    "through",
    "thus",
    "to",
    "too",
    "under",
    "until",
    "up",
    "upon",
    "us",
    "very",
    "via",
    "was",
    "wasn't",
    "we",
    "were",
    "what",
    "when",
    "whenever",
    "where",
    "whether",
    "which",
    "while",
    "who",
    "whom",
    "whose",
    "why",
    "will",
    "with",
    "within",
    "without",
    "won't",
    "would",
    "yet",
    "you",
    "your",
];

/// Tells whether a lowercase word is a stopword.
fn is_stopword(word: &str) -> bool {
    STOPWORDS.binary_search(&word).is_ok()
}

/// Returns a lowercase word without a plural `s`, so that `args` and
/// `arg` compare equal; a word of three letters or fewer, or one that ends
/// in `ss`, stays as it is.
fn singular(word: &str) -> &str {
    let plural = word.len() > 3 && word.ends_with('s') && !word.ends_with("ss");
    if plural {
        &word[..word.len() - 1]
    } else {
        word
    }
}

/// Version 1 of the `std` names that docs write without a path, beyond
/// the prelude: types, traits, variants, macros, modules, common free
/// functions, the common methods of `std` types and traits, and the
/// primitive kinds rustdoc links to. Sorted for a binary search.
const STD_NAMES: [&str; 308] = [
    "Add",
    "AddAssign",
    "Any",
    "Arc",
    "Arguments",
    "AsMut",
    "AsRef",
    "BTreeMap",
    "BTreeSet",
    "BinaryHeap",
    "BitAnd",
    "BitOr",
    "Borrow",
    "BorrowMut",
    "Box",
    "BufRead",
    "BufReader",
    "BufWriter",
    "Cell",
    "Child",
    "Clone",
    "Command",
    "Condvar",
    "Copy",
    "Cow",
    "Cursor",
    "Debug",
    "Default",
    "Deref",
    "DerefMut",
    "Display",
    "Div",
    "DoubleEndedIterator",
    "Drop",
    "Duration",
    "Entry",
    "Eq",
    "Err",
    "Error",
    "ExactSizeIterator",
    "ExitCode",
    "ExitStatus",
    "Extend",
    "File",
    "Fn",
    "FnMut",
    "FnOnce",
    "Formatter",
    "From",
    "FromIterator",
    "FromStr",
    "Future",
    "Hash",
    "HashMap",
    "HashSet",
    "Hasher",
    "Index",
    "IndexMut",
    "Infallible",
    "Instant",
    "Into",
    "IntoIterator",
    "IpAddr",
    "Ipv4Addr",
    "Ipv6Addr",
    "Iterator",
    "JoinHandle",
    "LazyLock",
    "LinkedList",
    "ManuallyDrop",
    "MaybeUninit",
    "Mul",
    "Mutex",
    "Neg",
    "NonNull",
    "None",
    "Not",
    "Ok",
    "OnceCell",
    "OnceLock",
    "Option",
    "Ord",
    "Ordering",
    "OsStr",
    "OsString",
    "PartialEq",
    "PartialOrd",
    "Path",
    "PathBuf",
    "PhantomData",
    "Pin",
    "Poll",
    "Range",
    "RangeInclusive",
    "Rc",
    "Read",
    "Receiver",
    "Ref",
    "RefCell",
    "RefMut",
    "Rem",
    "Result",
    "RwLock",
    "Seek",
    "Send",
    "Sender",
    "Shl",
    "Shr",
    "Sized",
    "SocketAddr",
    "Some",
    "Stderr",
    "Stdin",
    "Stdio",
    "Stdout",
    "String",
    "Sub",
    "Sync",
    "SystemTime",
    "TcpListener",
    "TcpStream",
    "ToOwned",
    "ToString",
    "TryFrom",
    "TryInto",
    "TypeId",
    "UdpSocket",
    "Unpin",
    "Vec",
    "VecDeque",
    "Waker",
    "Weak",
    "Write",
    "align_of",
    "alloc",
    "and_then",
    "any",
    "args",
    "array",
    "as_bytes",
    "as_deref",
    "as_mut",
    "as_ref",
    "as_str",
    "assert",
    "assert_eq",
    "assert_ne",
    "borrow",
    "borrow_mut",
    "bytes",
    "canonicalize",
    "catch_unwind",
    "cfg",
    "chars",
    "clone",
    "cloned",
    "cmp",
    "collect",
    "collections",
    "column",
    "concat",
    "contains",
    "convert",
    "core",
    "create_dir_all",
    "current_dir",
    "dbg",
    "debug_assert",
    "debug_assert_eq",
    "dedup",
    "default",
    "deref",
    "deref_mut",
    "drain",
    "drop",
    "ends_with",
    "env",
    "eprint",
    "eprintln",
    "eq",
    "error",
    "expect",
    "extend",
    "ffi",
    "file",
    "filter",
    "find",
    "flush",
    "fmt",
    "fn",
    "format",
    "format_args",
    "from",
    "from_iter",
    "from_str",
    "fs",
    "get",
    "hash",
    "include",
    "include_bytes",
    "include_str",
    "insert",
    "into",
    "into_iter",
    "io",
    "is_empty",
    "is_none",
    "is_some",
    "iter",
    "iter_mut",
    "join",
    "len",
    "line",
    "lines",
    "lock",
    "main",
    "map",
    "map_err",
    "marker",
    "matches",
    "mem",
    "metadata",
    "module_path",
    "ne",
    "net",
    "never",
    "new",
    "next",
    "num",
    "ok",
    "ok_or",
    "ops",
    "option",
    "or_else",
    "os",
    "panic",
    "panic_any",
    "parse",
    "partial_cmp",
    "path",
    "pointer",
    "print",
    "println",
    "proc_macro",
    "process",
    "ptr",
    "push",
    "read",
    "read_to_string",
    "reference",
    "remove",
    "remove_var",
    "replace",
    "result",
    "resume_unwind",
    "retain",
    "set_hook",
    "set_var",
    "size_of",
    "sleep",
    "slice",
    "sort",
    "sort_by",
    "sort_unstable",
    "spawn",
    "split",
    "starts_with",
    "std",
    "stderr",
    "stdin",
    "stdout",
    "str",
    "string",
    "stringify",
    "strip_prefix",
    "strip_suffix",
    "swap",
    "sync",
    "take",
    "take_hook",
    "test",
    "thread",
    "time",
    "to_lowercase",
    "to_owned",
    "to_string",
    "to_uppercase",
    "todo",
    "transmute",
    "trim",
    "try_from",
    "try_into",
    "tuple",
    "type_name",
    "unimplemented",
    "unit",
    "unreachable",
    "unwrap",
    "unwrap_err",
    "unwrap_or",
    "unwrap_or_default",
    "unwrap_or_else",
    "var",
    "var_os",
    "vec",
    "write",
    "write_all",
    "writeln",
];

/// Tells whether a name is one of the `std` names that docs write.
fn is_std_name(name: &str) -> bool {
    STD_NAMES.binary_search(&name).is_ok()
}

#[cfg(test)]
#[path = "docs-tests.rs"]
mod tests;
