//! The leads of a run: what the detector groups find in the analysis view,
//! for an analyst to confirm or extinguish in the source. A lead is never a
//! finding. It says how its evidence was found and, when it rests on
//! something the run does not observe, what the run cannot see. A location
//! that an expansion wrote moves to its invocation, and the evidence names
//! the macro. A twin or repeat lead inside one expansion is dropped. Each
//! distinct lead counts once. The config's `quiet` entries drop leads,
//! then more than [`SUMMARY_ABOVE`] leads of one id in one module become
//! one summary lead.

mod api;
mod body;
mod census;
mod comments;
mod containers;
mod contracts;
mod doc_text;
mod docs;
mod idioms;
mod items;
mod names;
mod project;
mod shapes;
mod traits;
mod types;
pub(super) mod words;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use crate::analysis::{AnalysisRun, ItemId, ItemRef};
use crate::glob;
use crate::md::leads::items::Catalog;
use crate::model::{FileId, Loc, ModId, path_order};

/// How a lead's evidence was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Mode {
    /// Through observed uses, call edges, or a library's public surface.
    Resolved,
    /// From the syntax of declarations, signatures, and bodies, with the
    /// names in them resolved.
    DirectSyntax,
    /// From name hits in the lexical census.
    Lexical,
}

impl Mode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Resolved => "resolved",
            Self::DirectSyntax => "direct-syntax",
            Self::Lexical => "lexical",
        }
    }
}

/// The blind spots a lead may name, sorted.
const LIMITS: [&str; 7] = [
    "cfg-selection",
    "dynamic-dispatch",
    "external-consumers",
    "external-impls",
    "generated-code",
    "macros",
    "method-calls",
];

/// The most leads of one id in one module that print one by one.
const SUMMARY_ABOVE: usize = 5;

/// One thing a lead names: an item of the run, or a part of one such as a
/// parameter or a variant's field, by its path below its crate's root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Subject {
    pub(crate) target: usize,
    /// The module that declares it: a member's or a part's is its
    /// declaration's, and a module's is its parent's.
    pub(crate) module: ModId,
    pub(crate) path: Vec<String>,
}

/// A line of a target's source file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SourceLoc {
    pub(crate) target: usize,
    pub(crate) file: FileId,
    pub(crate) line: u32,
}

/// What a summary lead stands for: the leads of its id in one module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Summary {
    pub(crate) target: usize,
    pub(crate) module: ModId,
    /// How many leads it stands for.
    pub(crate) count: usize,
}

/// One lead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Lead {
    pub(crate) id: &'static str,
    pub(crate) mode: Mode,
    /// Sorted by package, target, and path, each once.
    pub(crate) subjects: Vec<Subject>,
    /// What the detector saw, on one line.
    pub(crate) evidence: String,
    /// Where the subjects are written, sorted, each once.
    pub(crate) locs: Vec<SourceLoc>,
    /// The blind spots of a lead that rests on absence, sorted, each once.
    pub(crate) limits: Vec<&'static str>,
    /// The targets whose outlines print it, ascending: every target its
    /// subjects and locations are in.
    pub(crate) target_files: Vec<usize>,
    pub(crate) summary: Option<Summary>,
    /// The one expansion, by target and virtual file, that wrote every
    /// location of the lead; `None` when a real file holds one, or when
    /// the locations come from more than one expansion.
    expansion: Option<(usize, FileId)>,
}

/// The leads that find twins or repeats, which one expansion's uniform
/// output makes by design, so a lead of them whose every location one
/// expansion wrote is dropped.
const TWINS: [&str; 11] = [
    "same-shape",
    "contained-shape",
    "generic-twin",
    "mirror-enum",
    "contained-enum",
    "near-mirror-enum",
    "spelling-table",
    "param-clump",
    "body-clone",
    "repeated-literal",
    "repeated-number",
];

impl Lead {
    /// Starts a lead with no subject.
    pub(crate) fn new(id: &'static str, mode: Mode, evidence: impl Into<String>) -> Lead {
        Lead {
            id,
            mode,
            subjects: Vec::new(),
            evidence: evidence.into(),
            locs: Vec::new(),
            limits: Vec::new(),
            target_files: Vec::new(),
            summary: None,
            expansion: None,
        }
    }

    /// Adds an item as a subject, located where it is written.
    pub(crate) fn item(self, run: &AnalysisRun<'_>, item: ItemId) -> Lead {
        let loc = run.loc(item);
        let lead = self.part(run, item, &[]);
        match loc {
            Some(loc) => lead.at(item.target, loc),
            None => lead,
        }
    }

    /// Adds a part of an item as a subject, such as a parameter or a
    /// variant's field: its path is the item's, then `part`.
    pub(crate) fn part(mut self, run: &AnalysisRun<'_>, item: ItemId, part: &[String]) -> Lead {
        let mut path = run.path(item);
        path.extend(part.iter().cloned());
        self.subjects.push(Subject {
            target: item.target,
            module: module_of(run, item),
            path,
        });
        self
    }

    /// Adds a location in target `t`.
    pub(crate) fn at(mut self, t: usize, loc: Loc) -> Lead {
        self.locs.push(SourceLoc {
            target: t,
            file: loc.file,
            line: loc.line,
        });
        self
    }

    /// Names the blind spots of a lead that rests on absence.
    pub(crate) fn limits(mut self, limits: &[&'static str]) -> Lead {
        self.limits.extend_from_slice(limits);
        self
    }

    /// Returns the one module that holds every subject, with its target,
    /// when the lead prints in that target alone.
    pub(crate) fn home(&self) -> Option<(usize, ModId)> {
        let first = self.subjects.first()?;
        let alone = self.target_files == [first.target];
        let shared =
            (self.subjects.iter()).all(|s| (s.target, s.module) == (first.target, first.module));
        (alone && shared).then_some((first.target, first.module))
    }

    /// Moves each location an expansion wrote to its invocation, naming the
    /// macro once in the evidence, sorts the lead's lists, drops repeats,
    /// and names the targets it prints in.
    fn settle(&mut self, run: &AnalysisRun<'_>) {
        let mut expanded = BTreeSet::new();
        let mut vias: BTreeSet<&str> = BTreeSet::new();
        let mut real = false;
        for loc in &mut self.locs {
            match &run.krates[loc.target].files[loc.file].origin {
                Some(origin) => {
                    expanded.insert((loc.target, loc.file));
                    vias.insert(origin.via.as_str());
                    loc.file = origin.loc.file;
                    loc.line = origin.loc.line;
                }
                None => real = true,
            }
        }
        if !real && expanded.len() == 1 {
            self.expansion = expanded.first().copied();
        }
        for via in vias {
            self.evidence += "; written by `";
            self.evidence += via;
            self.evidence.push('`');
        }
        self.subjects.sort_by(|a, b| subject_order(run, a, b));
        self.subjects
            .dedup_by(|a, b| (a.target, &a.path) == (b.target, &b.path));
        self.locs.sort();
        self.locs.dedup();
        self.limits.sort_unstable();
        self.limits.dedup();
        let targets: BTreeSet<usize> = (self.subjects.iter().map(|s| s.target))
            .chain(self.locs.iter().map(|l| l.target))
            .collect();
        self.target_files = targets.into_iter().collect();
    }
}

/// Returns the item's home for [`Subject::module`]. Leads on a submodule
/// belong to the parent where the `mod` is declared.
pub(crate) fn module_of(run: &AnalysisRun<'_>, item: ItemId) -> ModId {
    match item.item {
        ItemRef::Module(m) => run.krates[item.target].parent_module(m).unwrap_or(m),
        _ => run.home(item),
    }
}

/// A detector group: its lead ids in glossary order, those among them that
/// rest on absence, and what finds them.
struct Group {
    ids: &'static [&'static str],
    absent: &'static [&'static str],
    find: for<'a> fn(&AnalysisRun<'a>, &Catalog<'a>, &mut Vec<Lead>),
}

const GROUPS: [Group; 7] = [
    Group {
        ids: shapes::IDS,
        absent: shapes::ABSENT,
        find: shapes::find,
    },
    Group {
        ids: names::IDS,
        absent: names::ABSENT,
        find: names::find,
    },
    Group {
        ids: docs::IDS,
        absent: docs::ABSENT,
        find: docs::find,
    },
    Group {
        ids: census::IDS,
        absent: census::ABSENT,
        find: census::find,
    },
    Group {
        ids: body::IDS,
        absent: body::ABSENT,
        find: body::find,
    },
    Group {
        ids: containers::IDS,
        absent: containers::ABSENT,
        find: containers::find,
    },
    Group {
        ids: comments::IDS,
        absent: comments::ABSENT,
        find: comments::find,
    },
];

/// The readable review adds rulebook checks. Keep the schema 2 record
/// stream and its quiet counts reproducible for existing consumers.
const REVIEW_GROUPS: [Group; 5] = [
    Group {
        ids: api::IDS,
        absent: api::ABSENT,
        find: api::find,
    },
    Group {
        ids: contracts::IDS,
        absent: contracts::ABSENT,
        find: contracts::find,
    },
    Group {
        ids: idioms::IDS,
        absent: idioms::ABSENT,
        find: idioms::find,
    },
    Group {
        ids: traits::IDS,
        absent: traits::ABSENT,
        find: traits::find,
    },
    Group {
        ids: project::IDS,
        absent: project::ABSENT,
        find: project::find,
    },
];

fn groups(format: super::Format) -> impl Iterator<Item = &'static Group> {
    let extra = match format {
        super::Format::Markdown => &REVIEW_GROUPS[..],
        super::Format::Jsonl => &[],
    };
    GROUPS.iter().chain(extra)
}

/// Returns every registered lead id, group by group, in glossary order.
pub(super) fn ids() -> impl Iterator<Item = &'static str> {
    groups(super::Format::Markdown).flat_map(|group| group.ids.iter().copied())
}

/// Tells whether the leads of an id rest on absence, so that each names
/// its limits.
fn rests_on_absence(id: &str) -> bool {
    groups(super::Format::Markdown).any(|group| group.absent.contains(&id))
}

/// The leads of a run, and what the config's `quiet` entries dropped.
#[derive(Debug)]
pub(crate) struct Found {
    /// In lead order.
    pub(crate) leads: Vec<Lead>,
    /// For each target of the run, how many dropped leads its outline
    /// would print.
    pub(crate) quieted: Vec<usize>,
    /// A note for each `quiet` entry that drops no lead, in config order.
    pub(crate) notes: Vec<String>,
}

/// Runs every detector group and returns the run's leads, each with its
/// lists sorted, those that a `quiet` entry names dropped, more than
/// [`SUMMARY_ABOVE`] leads of one id in one module summarized, in lead
/// order.
#[cfg(test)]
pub(crate) fn find(run: &AnalysisRun<'_>, quiet: &[String]) -> Found {
    find_for(run, quiet, super::Format::Markdown)
}

pub(crate) fn find_for(run: &AnalysisRun<'_>, quiet: &[String], format: super::Format) -> Found {
    let catalog = Catalog::new(run);
    let mut found = Vec::new();
    for group in groups(format) {
        (group.find)(run, &catalog, &mut found);
    }
    for lead in &mut found {
        lead.settle(run);
    }
    found.retain(|lead| lead.expansion.is_none() || !TWINS.contains(&lead.id));
    fold(&mut found);
    let (quieted, notes) = apply_quiet(&mut found, quiet, run.krates.len());
    let mut leads = summarize(run, found);
    leads.sort_by(|a, b| lead_order(run, a, b));
    Found {
        leads,
        quieted,
        notes,
    }
}

/// One `quiet` entry, read: a lead id, or a lead id, `:`, and a glob
/// matching a subject's path below its crate's root.
struct QuietEntry<'q> {
    text: &'q str,
    id: &'q str,
    /// The glob with `/` between its segments, as [`glob::matches`] reads
    /// it.
    glob: Option<String>,
}

impl QuietEntry<'_> {
    fn matches(&self, lead: &Lead) -> bool {
        lead.id == self.id
            && self.glob.as_ref().is_none_or(|glob| {
                (lead.subjects.iter()).any(|s| glob::matches(glob, &s.path.join("/")))
            })
    }
}

/// Drops from `leads` each lead that an entry of `quiet` names. Returns,
/// for each of the run's `targets`, how many dropped leads its outline
/// would print, and a note for each entry that drops no lead, in the order
/// the entries are given.
fn apply_quiet(
    leads: &mut Vec<Lead>,
    quiet: &[String],
    targets: usize,
) -> (Vec<usize>, Vec<String>) {
    let entries: Vec<QuietEntry<'_>> = (quiet.iter())
        .map(|text| match text.split_once(':') {
            Some((id, glob)) => QuietEntry {
                text,
                id: id.trim(),
                glob: Some(glob.trim().replace("::", "/")),
            },
            None => QuietEntry {
                text,
                id: text.trim(),
                glob: None,
            },
        })
        .collect();
    let mut used = vec![false; entries.len()];
    let mut counts = vec![0; targets];
    leads.retain(|lead| {
        let mut dropped = false;
        for (entry, used) in entries.iter().zip(&mut used) {
            if entry.matches(lead) {
                *used = true;
                dropped = true;
            }
        }
        if dropped {
            for &t in &lead.target_files {
                if let Some(count) = counts.get_mut(t) {
                    *count += 1;
                }
            }
        }
        !dropped
    });
    let notes = (entries.iter().zip(&used))
        .filter(|&(_, &used)| !used)
        .map(|(entry, _)| format!("quiet entry {} matches no lead", entry.text))
        .collect();
    (counts, notes)
}

/// Keeps the first of each set of leads equal under [`lead_order`] before
/// summarizing. Conditional definitions can share a line, including after
/// moving macro output to its invocation. Compare the settled paths and
/// locations, not the internal module or expansion ids.
///
/// Also drops each `repeated-literal` lead whose every subject is a subject
/// of one `spelling-table` lead: that lead already names the spellings.
fn fold(found: &mut Vec<Lead>) {
    let mut seen = BTreeSet::new();
    let drop: Vec<bool> = found
        .iter()
        .map(|lead| {
            let subjects: Vec<_> = lead.subjects.iter().map(|s| (s.target, &s.path)).collect();
            if !seen.insert((lead.id, &lead.locs, &lead.evidence, subjects)) {
                return true;
            }
            lead.id == "repeated-literal"
                && found.iter().any(|table| {
                    table.id == "spelling-table"
                        && lead.subjects.iter().all(|s| {
                            table
                                .subjects
                                .iter()
                                .any(|t| (t.target, &t.path) == (s.target, &s.path))
                        })
                })
        })
        .collect();
    let mut i = 0;
    found.retain(|_| {
        let keep = !drop[i];
        i += 1;
        keep
    });
}

/// Collapses each set of more than [`SUMMARY_ABOVE`] leads that share an id
/// and a home module into one summary lead: their subjects, locations, and
/// limits, their evidence in lead order, and their weakest mode.
fn summarize(run: &AnalysisRun<'_>, leads: Vec<Lead>) -> Vec<Lead> {
    let mut homes: BTreeMap<(&'static str, usize, ModId), Vec<Lead>> = BTreeMap::new();
    let mut out = Vec::new();
    for lead in leads {
        match lead.home() {
            Some((t, m)) => homes.entry((lead.id, t, m)).or_default().push(lead),
            None => out.push(lead),
        }
    }
    for ((id, target, module), mut group) in homes {
        if group.len() <= SUMMARY_ABOVE {
            out.extend(group);
            continue;
        }
        group.sort_by(|a, b| lead_order(run, a, b));
        let count = group.len();
        let mut summary = Lead::new(id, Mode::Resolved, String::new());
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for lead in group {
            summary.mode = summary.mode.max(lead.mode);
            if !seen.contains(&lead.evidence) {
                if !summary.evidence.is_empty() {
                    summary.evidence.push_str("; ");
                }
                summary.evidence.push_str(&lead.evidence);
                seen.insert(lead.evidence);
            }
            summary.subjects.extend(lead.subjects);
            summary.locs.extend(lead.locs);
            summary.limits.extend(lead.limits);
        }
        summary.settle(run);
        summary.summary = Some(Summary {
            target,
            module,
            count,
        });
        out.push(summary);
    }
    out
}

/// Orders subjects by package, target, and path.
fn subject_order(run: &AnalysisRun<'_>, a: &Subject, b: &Subject) -> Ordering {
    let package = |s: &Subject| run.targets[s.target].package;
    (package(a).cmp(&package(b)))
        .then(a.target.cmp(&b.target))
        .then_with(|| path_order(&a.path, &b.path))
}

/// Orders leads by id in registry order, then by subjects, evidence, and
/// locations; a summary follows the lead with the same lists.
fn lead_order(run: &AnalysisRun<'_>, a: &Lead, b: &Lead) -> Ordering {
    let rank = |id: &str| ids().position(|known| known == id).unwrap_or(usize::MAX);
    let subjects = || {
        for (x, y) in a.subjects.iter().zip(&b.subjects) {
            let order = subject_order(run, x, y);
            if order != Ordering::Equal {
                return order;
            }
        }
        a.subjects.len().cmp(&b.subjects.len())
    };
    (rank(a.id).cmp(&rank(b.id)))
        .then_with(subjects)
        .then_with(|| a.evidence.cmp(&b.evidence))
        .then_with(|| a.locs.cmp(&b.locs))
        .then_with(|| a.summary.is_some().cmp(&b.summary.is_some()))
}

/// Checks the leads of a run against the run.
///
/// # Errors
/// Returns a message that names the first invariant that fails.
pub(crate) fn validate(leads: &[Lead], run: &AnalysisRun<'_>) -> Result<(), String> {
    let registry: Vec<&str> = ids().collect();
    let unique: BTreeSet<&str> = registry.iter().copied().collect();
    let kebab = |id: &str| {
        !id.is_empty()
            && !id.starts_with('-')
            && !id.ends_with('-')
            && !id.contains("--")
            && id.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
    };
    if unique.len() != registry.len() || !registry.iter().all(|id| kebab(id)) {
        return Err("the registry repeats an id or holds one that is not kebab-case".to_owned());
    }
    let mut homes: BTreeMap<(&str, usize, ModId), (usize, bool)> = BTreeMap::new();
    for (n, lead) in leads.iter().enumerate() {
        check_lead(lead, run).map_err(|why| format!("a {} lead {why}", lead.id))?;
        let previous = n.checked_sub(1).and_then(|p| leads.get(p));
        if previous.is_some_and(|p| lead_order(run, p, lead) != Ordering::Less) {
            return Err(format!("the leads are not in order at a {} lead", lead.id));
        }
        if let Some((t, m)) = lead.home() {
            let home = homes.entry((lead.id, t, m)).or_default();
            home.0 += 1;
            home.1 |= lead.summary.is_some();
        }
    }
    for ((id, ..), (count, summarized)) in homes {
        if (summarized && count > 1) || (!summarized && count > SUMMARY_ABOVE) {
            return Err(format!("the {id} leads of one module are not summarized"));
        }
    }
    Ok(())
}

/// Checks one lead's fields.
fn check_lead(lead: &Lead, run: &AnalysisRun<'_>) -> Result<(), String> {
    if !ids().any(|id| id == lead.id) {
        return Err("has an id the registry does not hold".to_owned());
    }
    let absent = rests_on_absence(lead.id);
    let moded = match lead.mode {
        Mode::Resolved | Mode::Lexical => true,
        Mode::DirectSyntax => !absent,
    };
    if !moded || (absent && lead.limits.is_empty()) {
        return Err("rests on absence without observed evidence or limits".to_owned());
    }
    let one_line = !lead.evidence.trim().is_empty() && !lead.evidence.contains('\n');
    if lead.subjects.is_empty() || !one_line {
        return Err("has no subject or no evidence on one line".to_owned());
    }
    for subject in &lead.subjects {
        let placed = run
            .krates
            .get(subject.target)
            .is_some_and(|krate| subject.module < krate.modules.len());
        if !placed || subject.path.is_empty() || subject.path.iter().any(String::is_empty) {
            return Err(format!("names {} out of place", subject.path.join("::")));
        }
    }
    let ordered = (lead.subjects.windows(2)).all(|w| subject_order(run, &w[0], &w[1]).is_lt());
    if !ordered || !lead.locs.windows(2).all(|w| w[0] < w[1]) {
        return Err("has subjects or locations out of order".to_owned());
    }
    for loc in &lead.locs {
        let file = run
            .krates
            .get(loc.target)
            .and_then(|krate| krate.files.get(loc.file));
        if !file.is_some_and(|f| loc.line >= 1 && loc.line <= f.line_of(f.text.len())) {
            return Err(format!(
                "has a location out of its file at line {}",
                loc.line
            ));
        }
    }
    let known = lead.limits.iter().all(|limit| LIMITS.contains(limit));
    if !known || !lead.limits.windows(2).all(|w| w[0] < w[1]) {
        return Err("names a limit that is unknown or out of order".to_owned());
    }
    let targets: BTreeSet<usize> = (lead.subjects.iter().map(|s| s.target))
        .chain(lead.locs.iter().map(|l| l.target))
        .collect();
    if !lead.target_files.iter().copied().eq(targets) {
        return Err("prints in other targets than its subjects and locations".to_owned());
    }
    if let Some(summary) = &lead.summary {
        let home = lead.home() == Some((summary.target, summary.module));
        if !home || summary.count <= SUMMARY_ABOVE {
            return Err(format!("summarizes {} leads out of place", summary.count));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "leads-tests.rs"]
mod tests;
