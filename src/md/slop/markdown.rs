//! The review follows a caller's investigation. Public paths and contracts
//! come first. Keep private declarations and all supporting facts available
//! for verification, then offer the automated leads.

use std::fmt::Write as _;

use crate::root::TargetKind;
use crate::stamp;

use super::facts::module_path;
use super::prose::{code, comment, detail, fence};
use super::{Entry, MARKER, ModId, Node, REVIEW_PROMPT, RenderInput, reach};

pub(super) fn render(
    input: &RenderInput<'_>,
    target_name: &str,
    order: &[ModId],
    entries: &[Entry],
    records: &[Node],
) -> String {
    let target = input.analysis_target;
    let krate = &target.run.krates[target.target];
    let mut out = format!(
        "{}\n{MARKER}\n\n{}\n\n",
        stamp::markdown(input.stamp),
        REVIEW_PROMPT.trim()
    );
    let _ = writeln!(out, "## {} · {target_name}\n", code(&krate.name));
    let _ = write!(out, "Source root {}", code(&input.root));
    if input.shown_dir != "." {
        let _ = write!(out, " · directory {}", code(&input.shown_dir));
    }
    if input.quieted != 0 {
        let _ = write!(out, " · {} leads quieted", input.quieted);
    }
    out.push_str("\n\n");
    let api_title = match input.target_kind {
        TargetKind::Lib => "Public API",
        TargetKind::Bin | TargetKind::SingleFile => "Visible declarations",
    };
    if !matches!(input.target_kind, TargetKind::Lib) {
        out.push_str("Visibility is local to this target. No library exports were computed.\n\n");
    }
    out.push_str("Declarations use definition paths. Type shapes include private fields. Only `pub` fields of structs and unions are public.\n\n");
    out.push_str("| Module | Access | API | Other declarations | Evidence |\n| --- | --- | --- | --- | --- |\n");

    // One index row per module. Counting these rows first means ranges need
    // no fixpoint iteration, even when the prompt changes length.
    let mut next = out.lines().count() + order.len() + 2;
    let mut ranges = vec![[None; 3]; krate.modules.len()];
    let mut body = String::new();
    paths(&mut body, records);
    next += body.lines().count();
    for (section, title) in [api_title, "Other declarations", "Implementation and uses"]
        .into_iter()
        .enumerate()
    {
        let mut started = false;
        for group in entries.chunk_by(|a, b| a.module == b.module) {
            let module = group[0].module;
            let mut block = String::new();
            for entry in group {
                if section == 2 {
                    evidence(&mut block, &entry.records[0]);
                } else if entry.public == (section == 0) {
                    declaration(&mut block, entry);
                }
            }
            if block.is_empty() {
                continue;
            }
            if !started {
                let _ = writeln!(body, "## {title}\n");
                next += 2;
                started = true;
            }
            let path = module_path(krate, module);
            let heading = format!("### {}\n\n", code(&path));
            let from = next;
            next += 2 + block.lines().count();
            body.push_str(&heading);
            body.push_str(&block);
            if !body.ends_with("\n\n") {
                body.push('\n');
                next += 1;
            }
            let to = next - 2;
            ranges[module][section] = Some((from, to));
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
        for span in ranges[m] {
            if let Some((from, to)) = span {
                let _ = write!(out, " {from}–{to} |");
            } else {
                out.push_str(" — |");
            }
        }
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&body);
    references(&mut out, records);
    leads(&mut out, records);
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

fn paths(out: &mut String, records: &[Node]) {
    let mut first = true;
    for r in records.iter().filter(|r| r.field("k") == Some("surface")) {
        if first {
            out.push_str("## Public paths\n\n");
            first = false;
        }
        let _ = write!(out, "- {} {}", code(r.required("path")), r.required("kind"));
        if let Some(item) = r.field("item") {
            let _ = write!(out, " → {}", code(item));
        }
        if r.get("test_support").is_some() {
            out.push_str(" · test support");
        }
        out.push('\n');
    }
    if !first {
        out.push('\n');
    }
}

/// Separate declaration metadata from facts a caller should not have to know.
fn supporting(key: &str) -> bool {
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
            | "body"
            | "ops"
            | "comments"
            | "dangling"
    )
}

fn declaration(out: &mut String, entry: &Entry) {
    let r = &entry.records[0];
    let kind = r.required("k");
    let path = r.required("path");
    let location = r
        .get("loc")
        .or_else(|| r.get("locs"))
        .expect("declaration location");
    let _ = write!(out, "**{}** · {}", code(path), location.inline());
    for (key, value) in r.pairs() {
        if supporting(key)
            || matches!(
                key,
                "k" | "path"
                    | "rust"
                    | "sig"
                    | "loc"
                    | "locs"
                    | "text"
                    | "comment"
                    | "param_docs"
                    | "cfgs"
                    | "attrs"
                    | "derives"
            )
        {
            continue;
        }
        let _ = write!(out, " · {}", detail(key, value));
    }
    out.push_str("\n\n");
    let mut rust = String::new();
    if let Some(doc) = entry.records.get(1) {
        comment(
            &mut rust,
            if kind == "mod" { "//!" } else { "///" },
            doc.required("text"),
        );
    }
    if let Some(text) = r.field("comment") {
        comment(&mut rust, "//", text);
    }
    for cfg in r.list("cfgs").iter().filter_map(Node::text) {
        let _ = writeln!(rust, "#[cfg({cfg})]");
    }
    for attr in r.list("attrs").iter().filter_map(Node::text) {
        let _ = writeln!(rust, "#[{attr}]");
    }
    let derives = r.list("derives");
    if !derives.is_empty() {
        let names = derives
            .iter()
            .filter_map(Node::text)
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(rust, "#[derive({names})]");
    }
    if let Some(sig) = r.field("sig").or_else(|| r.field("rust")) {
        let _ = writeln!(rust, "{sig}");
    }
    if kind == "unsupported" {
        comment(&mut rust, "// Unsupported", r.required("text"));
    }
    for param in r.list("param_docs") {
        let _ = writeln!(rust, "// Parameter {}", param.required("param"));
        comment(&mut rust, "//", param.required("doc"));
    }
    if !rust.is_empty() {
        fence(out, "rust", &rust);
    }
}

fn evidence(out: &mut String, r: &Node) {
    let mut facts = r.pairs().filter(|(key, _)| supporting(key)).peekable();
    if facts.peek().is_none() {
        return;
    }
    let _ = write!(out, "- {}", code(r.required("path")));
    if let Some(header) = r.field("impl") {
        let _ = write!(out, " ({})", code(header));
    }
    if let Some(loc) = r.field("loc") {
        let _ = write!(out, " · {}", code(loc));
    }
    for (key, value) in facts {
        if matches!(key, "comments" | "dangling") {
            continue;
        }
        let _ = write!(out, " · {}", detail(key, value));
    }
    out.push('\n');
    for c in r.list("comments") {
        if let Some(line) = c.get("line") {
            let _ = writeln!(
                out,
                "  - Line {} · {}",
                line.inline(),
                code(c.required("text"))
            );
        }
    }
    if let Some(text) = r.field("dangling") {
        let _ = writeln!(out, "  - Unattached comment · {}", code(text));
    }
}

fn references(out: &mut String, records: &[Node]) {
    for (kind, title) in [
        ("deps", "Module dependencies"),
        ("external", "External references"),
        ("spelling", "Path spellings"),
        ("wire-keys", "Wire keys"),
    ] {
        let mut first = true;
        for r in records.iter().filter(|r| r.field("k") == Some(kind)) {
            if first {
                let _ = writeln!(out, "## {title}\n");
                first = false;
            }
            let _ = write!(out, "- {}", code(r.required("path")));
            for (key, value) in r.pairs() {
                if matches!(key, "k" | "path") {
                    continue;
                }
                let _ = write!(out, " · {}", detail(key, value));
            }
            out.push('\n');
        }
        if !first {
            out.push('\n');
        }
    }
}

fn leads(out: &mut String, records: &[Node]) {
    let mut last = None;
    for r in records.iter().filter(|r| r.field("k") == Some("lead")) {
        if last.is_none() {
            out.push_str("## Automated leads\n\nVerify each hypothesis against the contract and its callers.\n\n");
        }
        let id = r.required("id");
        if last != Some(id) {
            if last.is_some() {
                out.push('\n');
            }
            let _ = writeln!(out, "### {}\n", code(id));
            last = Some(id);
        }
        let _ = write!(
            out,
            "- {} · {}",
            r.get("subjects").expect("lead subjects").inline(),
            r.required("mode")
        );
        for (key, value) in r.pairs() {
            if matches!(key, "k" | "id" | "subjects" | "mode") {
                continue;
            }
            let _ = write!(out, " · {}", detail(key, value));
        }
        out.push('\n');
    }
}
