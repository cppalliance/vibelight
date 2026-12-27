//! Render declarations from the same source file and owner as
//! a single Rust excerpt. The left margin refers to source, not report lines.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::markdown::supporting;
use super::prose::{code, comment, detail, documentation, fence, paragraph};
use super::{Entry, Node};

/// The path of the enclosing type, if any. The catalog groups methods under
/// their owner even for impls written outside the defining module.
fn owner<'a>(record: &'a Node, module: &str) -> Option<&'a str> {
    let path = record.required("path");
    match record.required("k") {
        "mod" | "use" => None,
        "struct" | "enum" | "union" | "trait" | "impl" => Some(path),
        _ => path
            .rsplit_once("::")
            .map(|(prefix, _)| prefix)
            .filter(|&prefix| prefix != module),
    }
}

fn source(r: &Node) -> (&str, &str) {
    r.field("loc")
        .or_else(|| r.list("locs").first().and_then(Node::text))
        .and_then(|loc| loc.rsplit_once(':'))
        .expect("catalog location with line number")
}

/// Gather split impls at their owner's first occurrence. Free items stay
/// in their original runs. Never move a method under another file's label.
fn batches<'a>(entries: &'a [Entry], module: &str, api: bool) -> Vec<Vec<&'a Entry>> {
    let mut groups: Vec<Vec<&Entry>> = Vec::new();
    let mut owners = BTreeMap::new();
    let mut free_file = None;
    for entry in entries.iter().filter(|e| e.public == api) {
        let r = &entry.records[0];
        let file = source(r).0;
        let index = if let Some(path) = owner(r, module) {
            free_file = None;
            *owners.entry((file, path)).or_insert(groups.len())
        } else if free_file == Some(file) {
            groups.len() - 1
        } else {
            free_file = Some(file);
            groups.len()
        };
        if index == groups.len() {
            groups.push(Vec::new());
        }
        groups[index].push(entry);
    }
    groups
}

pub(super) fn declarations(entries: &[Entry], module: &str, api: bool) -> String {
    let mut out = String::new();
    for batch in batches(entries, module, api) {
        let first = &batch[0].records[0];
        let file = source(first).0;
        let prefix = owner(first, module);
        if let Some(prefix) = prefix {
            let _ = write!(out, "**{}** · ", code(prefix));
        }
        let _ = writeln!(out, "{}\n", code(file));
        let width = batch
            .iter()
            .map(|e| source(&e.records[0]).1.len())
            .max()
            .unwrap_or_default();
        let mut snippet = String::new();
        let mut active_impl = None;
        let mut in_list = false;
        for entry in batch {
            let r = &entry.records[0];
            let header = r.field("impl");
            if let Some(header) = header.filter(|&h| Some(h) != active_impl) {
                if !snippet.is_empty() {
                    snippet.push('\n');
                }
                let _ = writeln!(snippet, "{:width$}  {header}", "");
            }
            active_impl = if r.field("k") == Some("impl") {
                r.field("rust")
            } else {
                header
            };
            let mut rust = String::new();
            let quoted = api && !(prefix.is_some() && r.field("k") == Some("fn"));
            let line = declaration(&mut rust, entry, quoted);
            let doc = entry
                .records
                .get(1)
                .and_then(|d| d.field("text"))
                .filter(|_| quoted);
            if api
                && matches!(r.field("k"), Some("field" | "variant"))
                && line.chars().count() < 200
                && rust.is_empty()
            {
                if let Some(prose) = doc
                    .and_then(paragraph)
                    .filter(|p| !p.contains("\n\n") && p.chars().count() < 400)
                {
                    flush(&mut out, &mut snippet);
                    let _ = writeln!(
                        out,
                        "- {} {} — {}",
                        source(r).1,
                        code(&line),
                        prose.replace('\n', " ")
                    );
                    in_list = true;
                    continue;
                }
            }
            if in_list {
                out.push('\n');
                in_list = false;
            }
            if !snippet.is_empty() && (!rust.is_empty() || r.field("k") == Some("impl")) {
                snippet.push('\n');
            }
            let indent = if prefix.is_some_and(|p| p != r.required("path")) {
                "    "
            } else {
                ""
            };
            for doc in rust.lines() {
                let _ = writeln!(snippet, "{:width$}  {indent}{doc}", "");
            }
            let _ = writeln!(snippet, "{:>width$}  {indent}{line}", source(r).1);
            if let Some(doc) = doc {
                flush(&mut out, &mut snippet);
                documentation(&mut out, doc, "");
                out.push('\n');
            }
        }
        flush(&mut out, &mut snippet);
        if in_list {
            out.push('\n');
        }
    }
    out
}

fn flush(out: &mut String, snippet: &mut String) {
    if !snippet.is_empty() {
        fence(out, "rust", snippet);
        snippet.clear();
    }
}

/// Keep method and private docs with their signatures inside the excerpt.
fn declaration(out: &mut String, entry: &Entry, quoted: bool) -> String {
    let r = &entry.records[0];
    let kind = r.required("k");
    if let Some(doc) = entry.records.get(1).filter(|_| !quoted) {
        comment(
            out,
            if kind == "mod" { "//!" } else { "///" },
            doc.required("text"),
        );
    }
    if let Some(text) = r.field("comment") {
        comment(out, "//", text);
    }
    for param in r.list("param_docs") {
        let _ = writeln!(out, "// Parameter {}", param.required("param"));
        comment(out, "//", param.required("doc"));
    }
    for cfg in r.list("cfgs").iter().filter_map(Node::text) {
        let _ = writeln!(out, "#[cfg({cfg})]");
    }
    for attr in r.list("attrs").iter().filter_map(Node::text) {
        let _ = writeln!(out, "#[{attr}]");
    }
    let names: Vec<_> = r.list("derives").iter().filter_map(Node::text).collect();
    if !names.is_empty() {
        let _ = writeln!(out, "#[derive({})]", names.join(", "));
    }
    let mut line = match kind {
        "mod" => format!("// module {}", r.required("path")),
        "unsupported" => format!(
            "// unsupported {} in {}",
            r.required("text"),
            r.required("path")
        ),
        "fn" => r.required("sig").to_owned(),
        _ => r.required("rust").to_owned(),
    };
    if let Some(value) = r.field("value") {
        let _ = write!(line, " = {value}");
    }
    match (r.field("trait_role"), kind) {
        (Some("provided"), "fn") => line.push_str(" { ... }"),
        (Some("provided"), "const") if r.field("value").is_none() => line.push_str(" = ...;"),
        (Some(_), _) => line.push(';'),
        _ => {}
    }
    let mut notes = Vec::new();
    if kind == "field" {
        if let Some((_, index)) = r.required("path").rsplit_once("::") {
            if index.parse::<usize>().is_ok() {
                notes.push(format!("field .{index}"));
            }
        }
    }
    for (key, value) in r.pairs() {
        if !supporting(key)
            && !matches!(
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
                    | "impl"
                    | "trait_role"
                    | "value"
            )
        {
            notes.push(detail(key, value));
        }
    }
    for loc in r.list("locs").iter().skip(1).filter_map(Node::text) {
        notes.push(format!("also {loc}"));
    }
    if !notes.is_empty() {
        let _ = write!(line, "  // {}", notes.join(" · "));
    }
    line
}
