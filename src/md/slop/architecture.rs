//! Dependency examples for modules and comparisons for the workspace index.
//! Group by definition so a re-export never creates a second owner.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::analysis::{AnalysisRun, ItemId, ItemRef};
use crate::md::leads::Lead;
use crate::model::{ModId, Reach};
use crate::module_graph::Users;
use crate::surface::Kind;

use super::AnalysisTarget;
use super::prose::code;

/// Show the item beside the caller's evidence. The compact dependency list
/// still gives the count of all items on the edge.
pub(super) fn dependency_examples(out: &mut String, target: AnalysisTarget<'_>, module: ModId) {
    let AnalysisTarget { run, target } = target;
    for edge in run.graph[target][module].values() {
        let id = ItemId {
            target,
            item: edge.example,
        };
        let _ = write!(out, "  → {}", run.path(id).join("::"));
        if let Some(loc) = definition(run, id) {
            let _ = write!(out, "  {loc}");
        }
        if !edge.resolved {
            out.push_str("  [lexical]");
        }
        out.push('\n');
    }
}

/// Bound the opening survey even when hundreds of targets share a library.
/// Each detailed outline remains available independently.
const ROWS: usize = 24;
const SITES: usize = 8;

pub(crate) fn workspace_evidence(run: &AnalysisRun<'_>, users: &Users, leads: &[Lead]) -> String {
    let mut out = String::new();
    let mut shared = Vec::new();
    for (&(target, reach), consumers) in users {
        if consumers.len() < 2 {
            continue;
        }
        let item = match reach {
            Reach::Decl(d) => ItemRef::Decl(d),
            Reach::Value(at) => ItemRef::Value(at),
        };
        let label = site(run, ItemId { target, item });
        let names = consumers.iter().map(|&t| code(&run.targets[t].stem));
        shared.push((
            consumers.len(),
            format!("{label} used by {}", sample(names)),
        ));
    }
    section(&mut out, "Items used by multiple targets", shared);

    let mut names: BTreeMap<&str, BTreeSet<ItemId>> = BTreeMap::new();
    for (target, surface) in run.surfaces.iter().enumerate() {
        for entry in surface.iter().filter(|e| !e.test_support) {
            let item = match entry.kind {
                Kind::Decl(d) => ItemRef::Decl(d),
                Kind::Function(at) | Kind::Value(at) => ItemRef::Value(at),
                _ => continue,
            };
            if let Some(name) = entry.path.last() {
                names
                    .entry(name)
                    .or_default()
                    .insert(ItemId { target, item });
            }
        }
    }
    let mut matches = Vec::new();
    for (name, ids) in names {
        let owners = ids.iter().map(|id| id.target).collect::<BTreeSet<_>>();
        if owners.len() > 1 {
            let sites = ids.iter().map(|&id| site(run, id));
            matches.push((owners.len(), format!("{} — {}", code(name), sample(sites))));
        }
    }
    section(
        &mut out,
        "Public names defined in multiple targets",
        matches,
    );

    let mut cycles = Vec::new();
    for lead in leads.iter().filter(|l| l.id == "module-cycle") {
        if let Some(first) = lead.subjects.first() {
            let target = code(&run.targets[first.target].stem);
            let mode = lead.mode.label();
            let members = lead.subjects.iter().map(|s| code(&s.path.join("::")));
            cycles.push((
                lead.subjects.len(),
                format!("{target} ({mode}) — {}", sample(members)),
            ));
        }
    }
    section(&mut out, "Module cycle leads", cycles);
    out
}

fn site(run: &AnalysisRun<'_>, id: ItemId) -> String {
    let stem = &run.targets[id.target].stem;
    let mut label = code(&format!("{stem}::{}", run.path(id).join("::")));
    if let Some(loc) = definition(run, id) {
        let _ = write!(label, " ({})", code(&loc));
    }
    label
}

fn definition(run: &AnalysisRun<'_>, id: ItemId) -> Option<String> {
    let krate = &run.krates[id.target];
    let loc = krate.real_loc(run.loc(id)?);
    let path = krate.files[loc.file].rel.replace('\\', "/");
    Some(format!("{path}:{}", loc.line))
}

fn sample(sites: impl ExactSizeIterator<Item = String>) -> String {
    let omitted = sites.len().saturating_sub(SITES);
    let mut text = sites.take(SITES).collect::<Vec<_>>().join(", ");
    if omitted > 0 {
        let _ = write!(text, " and {omitted} more");
    }
    text
}

fn section(out: &mut String, title: &str, mut rows: Vec<(usize, String)>) {
    if rows.is_empty() {
        return;
    }
    if out.is_empty() {
        out.push_str("\n## Architecture\n\nCompare responsibilities before proposing a change. Paths identify definitions within each target. Production uses include re-exports and member uses. A shared name or dependency alone cannot establish duplication. Check cycle edges in the target outline.\n");
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let _ = writeln!(out, "\n### {title}\n");
    let omitted = rows.len().saturating_sub(ROWS);
    for (_, row) in rows.into_iter().take(ROWS) {
        let _ = writeln!(out, "- {row}");
    }
    if omitted > 0 {
        let noun = if omitted == 1 { "row" } else { "rows" };
        let _ = writeln!(
            out,
            "\n{omitted} more {noun} omitted. Consult the individual outlines."
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_index_states_what_the_reader_cannot_see() {
        let sites = sample((0..SITES + 2).map(|n| n.to_string()));
        assert_eq!(sites, "0, 1, 2, 3, 4, 5, 6, 7 and 2 more");
        let rows = (0..=ROWS).map(|i| (i, format!("item {i}"))).collect();
        let mut out = String::new();
        section(&mut out, "Examples", rows);
        assert!(out.contains("- item 24\n- item 23\n"));
        assert!(!out.contains("- item 0\n"));
        assert!(out.contains("1 more row omitted"));
    }
}
