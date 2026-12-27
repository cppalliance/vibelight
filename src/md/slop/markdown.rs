//! The review follows a caller's investigation. Public paths and contracts
//! come first. Keep private declarations and all supporting facts available
//! for verification, then offer the automated leads.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use anyhow::Result;

use crate::root::TargetKind;
use crate::stamp;

use super::contract::declarations;
use super::facts::module_path;
use super::prose::{code, detail, fence, outline_url};
use super::{Entry, MARKER, ModId, Node, REVIEW_PROMPT, RenderInput, reach};

/// Use numeric module IDs so duplicate module names, punctuation and raw
/// identifiers never depend on a particular viewer's heading slug rules.
const SECTIONS: [&str; 3] = ["api", "internal", "evidence"];

pub(super) fn render(
    input: &RenderInput<'_>,
    order: &[ModId],
    entries: &[Entry],
    records: &[Node],
) -> Result<String> {
    let target = input.analysis_target;
    let krate = &target.run.krates[target.target];
    let mut out = format!(
        "{}\n{MARKER}\n\n{}\n\n",
        stamp::markdown(input.stamp),
        REVIEW_PROMPT.trim()
    );
    let _ = writeln!(
        out,
        "<!-- vibelight-markdown version=\"1\" glossary=\"{}\" -->\n",
        super::SCHEMA
    );
    let (kind, api_title) = match input.target_kind {
        TargetKind::Lib => ("Library crate", "Public API"),
        TargetKind::Bin => ("Binary target", "Visible declarations"),
        TargetKind::SingleFile => ("Rust source file", "Visible declarations"),
    };
    let _ = writeln!(out, "## {kind} {}\n", code(&krate.name));
    let _ = write!(out, "Source root {}", code(&input.root));
    if input.shown_dir != "." {
        let _ = write!(out, " · directory {}", code(&input.shown_dir));
    }
    if input.quieted != 0 {
        let _ = write!(out, " · {} leads quieted", input.quieted);
    }
    out.push_str("\n\n");
    if !matches!(input.target_kind, TargetKind::Lib) {
        out.push_str("Visibility is local to this target. No library exports were computed.\n\n");
    }
    let guide_at = out.len();
    out.push_str("\n\n");
    out.push_str(
        "| Module | Access | API | Internal | Evidence |\n| --- | --- | --- | --- | --- |\n",
    );

    // One index row per module. Counting these rows first means ranges need
    // no fixpoint iteration, even when the prompt changes length.
    let mut next = out.lines().count() + order.len() + 2;
    let mut ranges = vec![[None; 3]; krate.modules.len()];
    let mut body = String::new();
    paths(&mut body, records);
    next += body.lines().count();
    // The table and any public paths still form a caller view for a target
    // with no visible declarations. Exclude the blank line after the view.
    let mut caller_end = next - 2;
    for (section, title) in [
        api_title,
        "Internal declarations",
        "Implementation and uses",
    ]
    .into_iter()
    .enumerate()
    {
        let mut started = false;
        for group in entries.chunk_by(|a, b| a.module == b.module) {
            let module = group[0].module;
            let path = module_path(krate, module);
            let block = if section == 2 {
                evidence(group, target)
            } else {
                declarations(group, &path, section == 0)
            };
            if block.is_empty() {
                continue;
            }
            if !started {
                let start = body.len();
                let _ = writeln!(body, "## {title}\n");
                if section == 2 {
                    if target.run.graph[target.target]
                        .iter()
                        .any(|edges| !edges.is_empty())
                    {
                        body.push_str("Each arrow shows one example used from another module and its definition site. A lexical edge relies on path matches alone.\n\n");
                    }
                    body.push_str("Body sizes count statements and tokens. For example, `3/40` means three statements and forty tokens. Direct callers can omit method calls and indirect uses.\n\n");
                }
                next += body[start..].lines().count();
                started = true;
            }
            let from = next;
            let start = body.len();
            let _ = writeln!(
                body,
                "### {} <a id=\"{}-{module}\"></a>\n\n{}\n",
                code(&path),
                SECTIONS[section],
                block.trim_end()
            );
            next += body[start..].lines().count();
            let to = next - 2; // Last nonblank line before the following section.
            ranges[module][section] = Some((from, to));
            if section == 0 {
                caller_end = to;
            }
        }
    }
    for &m in order {
        let path = module_path(krate, m);
        let (vis, eff) = reach(krate, &target.run.accesses[target.target], m);
        let mut access = vis
            .as_deref()
            .map_or_else(|| if m == 0 { "root" } else { "private" }.to_owned(), code);
        if let Some(eff) = eff {
            let _ = write!(access, " → {}", code(&eff));
        }
        let _ = write!(out, "| {} | {access} |", code(&path));
        for (section, span) in SECTIONS.iter().zip(ranges[m]) {
            if let Some((from, to)) = span {
                let _ = write!(out, " [{from}–{to}](#{section}-{m}) |");
            } else {
                out.push_str(" — |");
            }
        }
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&body);
    // Record the sections as we emit them. Comments and strings may contain
    // apparent headings, so never infer navigation from rendered source.
    let mut sections = references(&mut out, records);
    let start = out.len();
    leads(&mut out, records)?;
    if out.len() > start {
        sections.push(("Automated leads", out[start..].lines().count()));
    }
    let mut guide = format!(
        "Caller view: lines 1 to {caller_end}. Table links use outline lines. Access describes the module. Rust margins show source lines. Shapes include private fields."
    );
    for (title, lines) in sections {
        let slug = title.to_ascii_lowercase().replace(' ', "-");
        let end = next + lines - 2;
        let _ = write!(guide, " · [{title} {next}–{end}](#{slug})");
        next += lines;
    }
    out.insert_str(guide_at, &guide);
    out.truncate(out.trim_end().len());
    out.push('\n');
    Ok(out)
}

fn paths(out: &mut String, records: &[Node]) {
    let mut first = true;
    for r in records.iter().filter(|r| r.field("k") == Some("surface")) {
        if first {
            out.push_str("## Public paths\n\n");
            if records.iter().any(|r| r.get("stem").is_some()) {
                out.push_str("Use the names on the left. Arrows point to definitions. Linked paths and their source locations belong to the linked crate.\n\n");
            }
            first = false;
        }
        let _ = write!(out, "- {}", code(r.required("path")));
        if let Some(stem) = r.field("stem") {
            // The Rust re-export below keeps the path as written, which may
            // itself be an alias. Link straight to the defining target here.
            let definition = format!("{stem}::{}", r.required("definition"));
            let label = code(&definition);
            let fragment = r
                .get("module")
                .map_or_else(String::new, |m| format!("#api-{}", m.plain()));
            let _ = write!(out, " → [{label}]({}{fragment})", outline_url(stem));
            if let Some(loc) = r.field("loc") {
                let _ = write!(out, " · {}", code(loc));
            }
        } else {
            let _ = write!(out, " {}", r.required("kind"));
            if let Some(item) = r.field("item") {
                let _ = write!(out, " → {}", code(item));
            }
        }
        if r.get("test_support").is_some() {
            out.push_str(" · test support");
        }
        out.push('\n');
        if let Some(summary) = r.field("summary") {
            super::prose::documentation(out, summary, "  ");
        }
    }
    if !first {
        out.push('\n');
    }
}

/// Separate declaration metadata from facts a caller should not have to know.
pub(super) fn supporting(key: &str) -> bool {
    matches!(
        key,
        "types"
            | "functions"
            | "values"
            | "reexports"
            | "mix"
            | "fan_in"
            | "fan_out"
            | "crates"
            | "tests"
            | "named_by"
            | "reexported_by"
            | "direct_callers"
            | "used_as_value_by"
            | "body"
            | "ops"
            | "comments"
            | "dangling"
    )
}

fn evidence(group: &[Entry], target: super::AnalysisTarget<'_>) -> String {
    let mut text = String::new();
    for entry in group {
        let r = &entry.records[0];
        let facts: Vec<_> = r.pairs().filter(|(key, _)| supporting(key)).collect();
        if facts.is_empty() {
            continue;
        }
        text.push_str(r.required("path"));
        let header = if r.field("k") == Some("impl") {
            r.field("rust")
        } else {
            r.field("impl")
        };
        if let Some(header) = header {
            let _ = write!(text, " ({header})");
        }
        if let Some(loc) = r.field("loc") {
            let _ = write!(text, "  {loc}");
        } else if let Some(locs) = r.get("locs") {
            let _ = write!(text, "  {}", locs.plain());
        }
        for (key, value) in facts {
            if matches!(key, "comments" | "dangling") {
                continue;
            }
            let _ = write!(text, " | {}", detail(key, value));
        }
        text.push('\n');
        if r.field("k") == Some("mod") {
            super::architecture::dependency_examples(&mut text, target, entry.module);
        }
        for c in r.list("comments") {
            if let Some(line) = c.get("line") {
                let _ = writeln!(text, "  line {}  {}", line.plain(), c.required("text"));
            }
        }
        if let Some(text1) = r.field("dangling") {
            let _ = writeln!(text, "  unattached comment  {text1}");
        }
    }
    let mut out = String::new();
    if !text.is_empty() {
        fence(&mut out, "text", &text);
    }
    out
}

fn references(out: &mut String, records: &[Node]) -> Vec<(&'static str, usize)> {
    let mut sections = Vec::new();
    for (kind, title) in [
        ("deps", "Module dependencies"),
        ("external", "External references"),
        ("spelling", "Path spellings"),
        ("wire-keys", "Wire keys"),
    ] {
        let mut block = String::new();
        for r in records.iter().filter(|r| r.field("k") == Some(kind)) {
            block.push_str(r.required("path"));
            for (key, value) in r.pairs() {
                match key {
                    "k" | "path" => {}
                    "loc" => {
                        let _ = write!(block, "  {}", value.plain());
                    }
                    "uses" if kind == "deps" => {
                        let deps = r
                            .list("uses")
                            .iter()
                            .map(|d| {
                                format!(
                                    "{} ({}){}",
                                    d.required("path"),
                                    d.get("n").expect("edge count").plain(),
                                    if d.get("lexical").is_some() {
                                        " [lexical]"
                                    } else {
                                        ""
                                    }
                                )
                            })
                            .collect::<Vec<_>>();
                        let _ = write!(block, " uses {}", deps.join(", "));
                    }
                    "spellings" => {
                        for spelling in r.list("spellings") {
                            let _ = write!(
                                block,
                                "\n  {}  {} uses  {}",
                                spelling.required("text"),
                                spelling.get("count").expect("spelling count").plain(),
                                spelling.get("locs").expect("spelling locations").plain()
                            );
                        }
                    }
                    _ => {
                        let _ = write!(block, " | {}", detail(key, value));
                    }
                }
            }
            block.push('\n');
        }
        if !block.is_empty() {
            let start = out.len();
            let _ = writeln!(out, "## {title}\n");
            fence(out, "text", &block);
            sections.push((title, out[start..].lines().count()));
        }
    }
    sections
}

fn leads(out: &mut String, records: &[Node]) -> Result<()> {
    let mut first = true;
    let mut quoted = BTreeMap::new();
    // Some detectors (including module-cycle) use several kinds of evidence.
    for group in records
        .chunk_by(|a, b| a.field("id") == b.field("id") && a.field("mode") == b.field("mode"))
    {
        let r = &group[0];
        if r.field("k") != Some("lead") {
            continue;
        }
        if first {
            out.push_str("## Automated leads\n\nVerify each hypothesis against the contract and its callers.\n\n");
            first = false;
        }
        let id = r.required("id");
        let _ = writeln!(out, "### {} · {}\n", code(id), r.required("mode"));
        for hint in super::rulebook::hints(id)? {
            if let Some(previous) = quoted.get(hint.text) {
                let _ = writeln!(out, "See the rulebook check under `{previous}` above.\n");
            } else {
                let _ = writeln!(out, "**Rust rulebook §{}:** {}\n", hint.section, hint.text);
                quoted.insert(hint.text, id);
            }
        }
        let cycle = id == "module-cycle";
        if cycle {
            out.push_str("Follow the counts in [Module dependencies](#module-dependencies), then check the example symbols in each module’s Evidence column.\n\n");
        }
        let mut block = String::new();
        for r in group {
            let _ = writeln!(
                block,
                "{}",
                r.get("subjects").expect("lead subjects").plain()
            );
            if !cycle || r.get("count").is_some() {
                let _ = writeln!(block, "  {}", r.required("evidence"));
            }
            if let Some(locs) = r.get("locs") {
                let _ = writeln!(block, "  {}", locs.plain());
            }
            for key in ["module", "count", "limits"] {
                if let Some(value) = r.get(key) {
                    let _ = writeln!(block, "  {}", detail(key, value));
                }
            }
        }
        fence(out, "text", &block);
    }
    Ok(())
}

#[cfg(test)]
#[path = "markdown-tests.rs"]
mod tests;
