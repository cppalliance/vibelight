//! The records an outline prints before its catalog: the target's leads,
//! its public surface, which modules use which others, the outside items
//! its declarations name, and the outside items they write in more than
//! one way.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use crate::analysis::{AnalysisRun, ItemId, ItemRef};
use crate::md::leads::{Lead, Mode};
use crate::md::slop::facts::{module_path, sort_paths, subject, texts_by_decl};
use crate::md::slop::items::under;
use crate::md::slop::split::Node;
use crate::md::slop::{AnalysisTarget, Loc, Obj, Outline};
use crate::model::{self, Crate, DeclKind, ModId, Text, ValueRef, item_texts, path_order};
use crate::prelude::is_standard;
use crate::spellings;
use crate::surface::Kind;
use crate::typerefs::strip_raw;

/// Returns a record for each lead of the run that names this target, in
/// lead order: by id in glossary order, then by subjects.
pub(crate) fn leads(outline: &Outline<'_>, leads: &[Lead]) -> Vec<Node> {
    let AnalysisTarget { run, target: t } = outline.target;
    leads
        .iter()
        .filter(|lead| lead.target_files.contains(&t))
        .map(|lead| {
            let locs: Vec<Loc> = lead
                .locs
                .iter()
                .map(|at| {
                    let loc = model::Loc {
                        file: at.file,
                        line: at.line,
                    };
                    outline.loc(at.target, loc)
                })
                .collect();
            let mode = match lead.mode {
                Mode::Resolved => "resolved",
                Mode::DirectSyntax => "direct-syntax",
                Mode::Lexical => "lexical",
            };
            let mut obj = Obj::new("lead");
            obj.str("id", lead.id)
                .str("mode", mode)
                .strs(
                    "subjects",
                    (lead.subjects.iter()).map(|s| subject(run, t, s.target, &s.path)),
                )
                .str("evidence", &lead.evidence)
                .opt_locs("locs", &locs)
                .opt_strs("limits", lead.limits.iter().copied())
                .opt_str(
                    "module",
                    (lead.summary)
                        .map(|summary| module_path(&run.krates[summary.target], summary.module)),
                )
                .opt_num("count", lead.summary.map(|summary| summary.count));
            obj.build()
        })
        .collect()
}

/// Returns a record for each path a user of the library can name, in path
/// order, with one record for the `cfg` twins a path names alike; a target
/// that is no library has none.
pub(crate) fn surface(outline: &Outline<'_>) -> Vec<Node> {
    let krate = outline.krate();
    let AnalysisTarget { run, target: t } = outline.target;
    let mut records: Vec<Node> = run.surfaces[t]
        .iter()
        .map(|entry| {
            let path = entry.path.join("::");
            let name = entry.path.last().map_or("", String::as_str);
            let (kind, item) = match &entry.kind {
                Kind::Module(m) => ("mod", module_path(krate, *m)),
                Kind::Decl(d) => {
                    let kind = match krate.decls[*d].kind {
                        DeclKind::Struct => "struct",
                        DeclKind::Enum => "enum",
                        DeclKind::Union => "union",
                        DeclKind::Trait => "trait",
                        DeclKind::TraitAlias | DeclKind::Alias => "alias",
                    };
                    (kind, Cow::Owned(krate.decl_path(*d).join("::")))
                }
                Kind::Function(at) => ("fn", Cow::Owned(value_path(krate, *at))),
                Kind::Value(at) => ("value", Cow::Owned(value_path(krate, *at))),
                Kind::Macro(m) => ("macro", Cow::Owned(under(&krate.modules[*m].path, name))),
                Kind::Cross(text, _) | Kind::Unlinked(text) => {
                    ("external", Cow::Borrowed(text.as_str()))
                }
            };
            let mut obj = Obj::new("surface");
            obj.str("path", &path)
                .str("kind", kind)
                .opt_str("item", (item != path).then_some(item))
                .flag("test_support", entry.test_support);
            if let (crate::md::Format::Markdown, Kind::Cross(_, cross)) =
                (outline.format, &entry.kind)
            {
                let target = cross.krate;
                let item = match cross.reach {
                    model::Reach::Decl(d) => ItemRef::Decl(d),
                    model::Reach::Value(at) => ItemRef::Value(at),
                };
                let id = ItemId { target, item };
                obj.str("stem", &run.targets[target].stem)
                    .str("definition", run.path(id).join("::"))
                    .opt_str("summary", run.summary(id));
                if run.on_surface(id) {
                    let module = match cross.reach {
                        model::Reach::Decl(d) => run.krates[target].decls[d].module,
                        model::Reach::Value(at) => at.module,
                    };
                    obj.num("module", module);
                }
                if let Some(loc) = run.loc(id) {
                    let mut loc = outline.loc(target, loc);
                    loc.stem = None;
                    obj.loc("loc", &loc);
                }
            }
            obj.build()
        })
        .collect();
    records.dedup();
    records
}

/// Returns the path of a module value below the crate root, by the name its
/// own module declares it under.
fn value_path(krate: &Crate, at: ValueRef) -> String {
    let module = &krate.modules[at.module];
    under(&module.path, &module.items[at.item].name)
}

/// Returns a record for each module of the target, in `order`, that uses
/// items of another module, as the module graph holds them.
pub(crate) fn deps(outline: &Outline<'_>, order: &[ModId]) -> Vec<Node> {
    let AnalysisTarget { run, target: t } = outline.target;
    let krate = outline.krate();
    let modules = &krate.modules;
    let mut out = Vec::new();
    for &m in order {
        let mut edges: Vec<(ModId, usize)> = (run.graph[t][m].iter())
            .map(|(&to, edge)| (to, edge.items))
            .collect();
        if edges.is_empty() {
            continue;
        }
        edges.sort_by(|a, b| path_order(&modules[a.0].path, &modules[b.0].path));
        let uses = (edges.into_iter())
            .map(|(to, n)| {
                let mut dep = Obj::empty();
                dep.str("path", module_path(krate, to)).num("n", n);
                dep.build()
            })
            .collect();
        let mut obj = Obj::new("deps");
        obj.str("path", module_path(krate, m)).list("uses", uses);
        out.push(obj.build());
    }
    out
}

/// What the declarations do with one outside item.
#[derive(Default)]
struct Named {
    uses: usize,
    users: BTreeSet<String>,
    summary: Option<String>,
}

/// Returns a record for each item of another crate that the declarations
/// and module items name, in path order: how often, by what, and the
/// summary of its doc when it is an item of the run.
pub(crate) fn external(outline: &Outline<'_>) -> Vec<Node> {
    let AnalysisTarget { run, target: t } = outline.target;
    let krate = outline.krate();
    let mut items: BTreeMap<Vec<String>, Named> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut note = |r: usize, user: &str| {
        let reference = &krate.refs[r];
        let Some(path) = reference.outside().filter(|_| !reference.comment) else {
            return;
        };
        let first = path.first().map_or("", String::as_str);
        if path.len() < 2 || is_standard(path) || ["crate", "self", "super"].contains(&first) {
            return;
        }
        let named = if let Some(named) = items.get_mut(path) {
            named
        } else {
            items.entry(path.to_vec()).or_default()
        };
        named.uses += 1;
        if !named.users.contains(user) {
            named.users.insert(user.to_owned());
        }
        if let Some(item) = run.item_of_ref(t, r).filter(|item| item.target != t) {
            named.summary = run.summary(item).map(str::to_owned);
        }
    };
    for (user, texts) in texts_by_decl(run, t) {
        for r in texts.into_iter().flat_map(Text::refs) {
            if seen.insert(r) {
                note(r, &user);
            }
        }
    }
    for (m, module) in krate.modules.iter().enumerate() {
        let user = module_path(krate, m);
        for text in module.items.iter().flat_map(|item| item_texts(&item.kind)) {
            for r in text.refs() {
                if seen.insert(r) {
                    note(r, &user);
                }
            }
        }
    }
    let mut sorted: Vec<(Vec<String>, Named)> = items.into_iter().collect();
    sorted.sort_by(|a, b| path_order(&a.0, &b.0));
    sorted
        .into_iter()
        .map(|(path, named)| {
            let mut named_by: Vec<String> = named.users.into_iter().collect();
            sort_paths(&mut named_by);
            let mut obj = Obj::new("external");
            obj.str("path", path.join("::"))
                .num("uses", named.uses)
                .strs("named_by", named_by)
                .opt_str("summary", named.summary);
            obj.build()
        })
        .collect()
}

/// Returns the outside items that target `t`'s declarations write in more
/// than one way, each with the spellings that count. A bare spelling of a
/// name that a declaration of the crate also has does not count: where that
/// declaration is in scope, the item must be written with its path, so the
/// two spellings are no choice.
pub(crate) fn spelled<'r>(
    run: &'r AnalysisRun<'_>,
    t: usize,
) -> Vec<(&'r spellings::Entry, Vec<&'r spellings::Spelling>)> {
    let declared: BTreeSet<&str> = (run.krates[t].decls.iter())
        .map(|decl| strip_raw(&decl.name))
        .collect();
    run.spellings[t]
        .iter()
        .filter_map(|entry| {
            let kept: Vec<&spellings::Spelling> = (entry.spellings.iter())
                .filter(|s| s.text.contains("::") || !declared.contains(s.text.as_str()))
                .collect();
            (kept.len() > 1).then_some((entry, kept))
        })
        .collect()
}

/// Returns a record for each outside item the declarations write in more
/// than one way, as [`spelled`] finds them.
pub(crate) fn spellings(outline: &Outline<'_>) -> Vec<Node> {
    spelled(outline.target.run, outline.target.target)
        .into_iter()
        .map(|(entry, kept)| {
            let spellings = (kept.into_iter())
                .map(|s| {
                    let locs: Vec<Loc> = s.locs.iter().map(|&loc| outline.own(loc)).collect();
                    let mut item = Obj::empty();
                    item.str("text", &s.text)
                        .num("count", s.count)
                        .locs("locs", &locs);
                    item.build()
                })
                .collect();
            let mut obj = Obj::new("spelling");
            obj.str("path", &entry.item)
                .opt_str("preferred", entry.preferred.as_deref())
                .list("spellings", spellings);
            obj.build()
        })
        .collect()
}
