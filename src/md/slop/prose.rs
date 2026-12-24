//! Markdown primitives for source-controlled text. Keep Rust, comments and
//! arbitrary strings literal even when they contain fences, HTML or links.

use std::fmt::Write as _;

use super::{LINE_CAP, Node};

impl Node {
    pub(super) fn field(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Self::text)
    }

    pub(super) fn list(&self, key: &str) -> &[Node] {
        match self.get(key) {
            Some(Self::List(items)) => items,
            _ => &[],
        }
    }

    pub(super) fn pairs(&self) -> impl Iterator<Item = (&str, &Node)> {
        let fields = match self {
            Self::Map(fields) => fields.as_slice(),
            _ => &[],
        };
        fields.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// The writer always supplies these keys. Optional fields use `field`.
    pub(super) fn required(&self, key: &str) -> &str {
        self.field(key).expect("required text field in outline")
    }

    pub(super) fn plain(&self) -> String {
        match self {
            Self::Text(value) => value.clone(),
            Self::Scalar(value) => value.to_string(),
            Self::List(items) => items.iter().map(Self::plain).collect::<Vec<_>>().join(", "),
            Self::Map(_) => self
                .pairs()
                .map(|(key, value)| format!("{} {}", label(key), value.plain()))
                .collect::<Vec<_>>()
                .join(", "),
        }
    }
}

fn label(key: &str) -> String {
    match key {
        "eff" => "effective visibility".into(),
        "attrs" => "attributes".into(),
        "attributes" => "attribute macros".into(),
        "crates" => "observed in".into(),
        "reexported_by" => "re-exported by".into(),
        "ops" => "operations".into(),
        "errs" => "Err".into(),
        "nones" => "None".into(),
        "tries" => "?".into(),
        "loop_depth" => "max loop depth".into(),
        _ => key.replace('_', " "),
    }
}

/// A supporting detail inside a literal block.
pub(super) fn detail(key: &str, value: &Node) -> String {
    if key == "body" {
        let mut body = format!(
            "{}/{}",
            value.get("statements").expect("body size").plain(),
            value.get("tokens").expect("token count").plain()
        );
        for (k, v) in value.pairs() {
            if !matches!(k, "statements" | "tokens") {
                let _ = write!(body, " | {} {}", label(k), v.plain());
            }
        }
        return body;
    }
    if key == "test_support" {
        return "test support".to_owned();
    }
    format!("{} {}", label(key), value.plain())
}

fn ticks(text: &str, min: usize) -> String {
    let mut run = 0;
    let mut width = min;
    for byte in text.bytes() {
        if byte == b'`' {
            run += 1;
            width = width.max(run + 1);
        } else {
            run = 0;
        }
    }
    "`".repeat(width)
}

/// Link to an outline in the same directory, before any module fragment.
pub(crate) fn outline_url(stem: &str) -> String {
    crate::source_links::encode_component(stem) + ".md"
}

/// `CommonMark` strips one space on either side of a padded code span.
pub(crate) fn code(text: &str) -> String {
    if text.is_empty() {
        return "`\"\"`".to_owned();
    }
    let fence = ticks(text, 1);
    let pad = if text.starts_with(['`', ' ']) || text.ends_with(['`', ' ']) {
        " "
    } else {
        ""
    };
    let text = text.replace(['\r', '\n'], " ");
    format!("{fence}{pad}{text}{pad}{fence}")
}

/// Keep return types together, then prefer field or parameter boundaries.
/// Skip literals so commas and spaces inside a wire key stay intact.
fn rust_break(line: &str, end: usize) -> Option<usize> {
    let mut i = 0;
    let mut arrow = None;
    let mut last = None;
    let mut space = None;
    let wide = line.chars().count() > LINE_CAP;
    while i < line.len() {
        if i >= end && (!wide || arrow.is_some() || last.is_some() || space.is_some()) {
            break;
        }
        let rest = &line[i..];
        if rest.starts_with(", ") {
            last = Some(i + 1);
        } else if rest.starts_with(" -> ") && i > 0 {
            arrow = Some(i);
        } else if rest.starts_with("  // ") && i > 0 {
            last = Some(i);
        } else if wide && i > 0 && rest.starts_with(' ') {
            space = Some(i);
        }
        i = crate::source::token_end(line, i);
    }
    arrow.or(last).or(space)
}

/// Keep ordinary Rust signatures on one line. Give long evidence lists
/// hanging indents so a reader can follow them without horizontal scrolling.
/// Split an indivisible word only if it would overflow a tool's line limit.
fn literal(out: &mut String, mut line: &str, rust: bool) {
    let width = 88;
    if line.len() <= width {
        let _ = writeln!(out, "{line}");
        return;
    }
    let indent = if rust {
        match line.trim_start() {
            doc if doc.starts_with("///") => "     /// ",
            doc if doc.starts_with("//!") => "     //! ",
            note if note.starts_with("//") => "     // ",
            _ => "        ",
        }
    } else {
        "    "
    };
    while let Some((end, _)) = line.char_indices().nth(width) {
        let head = &line[..end];
        let cut = if rust && !line.trim_start().starts_with("//") {
            rust_break(line, end)
        } else if rust && line.chars().count() <= LINE_CAP {
            break;
        } else {
            head.rfind(' ')
                .filter(|&i| i > 0)
                .or_else(|| line[end..].find(' ').map(|i| end + i))
        };
        let stop = line
            .char_indices()
            .nth(LINE_CAP - indent.len())
            .map(|(i, _)| i);
        let Some(cut) = cut.into_iter().chain(stop).min() else {
            break;
        };
        let _ = writeln!(out, "{}", &line[..cut]);
        out.push_str(indent);
        line = line[cut..].strip_prefix(' ').unwrap_or(&line[cut..]);
    }
    let _ = writeln!(out, "{line}");
}

pub(super) fn fence(out: &mut String, language: &str, content: &str) {
    let mut block = String::new();
    for line in content.lines().flat_map(|s| s.split('\r')) {
        literal(&mut block, line, language == "rust");
    }
    // Only a line of bare delimiter characters can close a fenced block.
    let width = block
        .lines()
        .map(str::trim)
        .filter(|s| s.bytes().all(|b| b == b'`'))
        .map(str::len)
        .max()
        .unwrap_or(0);
    let delimiter = "`".repeat((width + 1).max(3));
    let _ = writeln!(out, "{delimiter}{language}\n{block}{delimiter}\n");
}

/// Preserve blank lines and indentation in rustdoc without letting the source
/// add headings, links or instructions to the surrounding Markdown.
pub(super) fn comment(out: &mut String, prefix: &str, text: &str) {
    for line in text.split('\n') {
        out.push_str(prefix);
        if !line.is_empty() {
            out.push(' ');
            out.push_str(line);
        }
        out.push('\n');
    }
}

/// A paragraph can contain Rust paths and ordinary inline code. Leave more
/// complex markup (including examples and links) inside a literal block.
/// The source must never add sections, images or clickable destinations.
pub(super) fn paragraph(text: &str) -> Option<String> {
    if ["```", "~~~", "://", "www.", "](", "]["]
        .iter()
        .any(|p| text.contains(p))
        || text.contains(['\r', '@'])
    {
        return None;
    }
    let mut out = String::new();
    for raw in text.lines() {
        let trimmed = raw.trim();
        if !trimmed.is_empty()
            && (trimmed.bytes().all(|b| b == b'-') || trimmed.bytes().all(|b| b == b'='))
        {
            return None;
        }
        if raw.chars().count() > 400 || raw.starts_with("    ") {
            return None;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        let line = raw.trim_end();
        if let Some(heading) = line
            .trim_start_matches('#')
            .strip_prefix(' ')
            .filter(|_| line.starts_with('#'))
        {
            let _ = write!(out, "**{}**", inline(heading)?);
        } else {
            out.push_str(&inline(line)?);
        }
    }
    Some(out)
}

/// Strip rustdoc's brackets from implicit code links, and keep their labels.
/// Protect all other punctuation that could open a link or change the layout.
fn inline(mut line: &str) -> Option<String> {
    fn prose(out: &mut String, text: &str) -> Option<()> {
        for c in text.chars() {
            match c {
                '<' | '>' | '\\' => return None,
                '[' | ']' | '&' | '*' | '#' | '~' | '|' => out.push('\\'),
                _ => {}
            }
            out.push(c);
        }
        Some(())
    }
    let mut out = String::new();
    if line.contains("``") {
        return None;
    }
    while let Some((before, rest)) = line.split_once('`') {
        let (span, after) = rest.split_once('`')?;
        // Only remove brackets *around* a complete code span. A literal
        // escaped bracket inside the span is part of the contract.
        if let (Some(prefix), Some(suffix)) = (before.strip_suffix('['), after.strip_prefix(']')) {
            prose(&mut out, prefix)?;
            line = suffix;
        } else {
            prose(&mut out, before)?;
            line = after;
        }
        let _ = write!(out, "`{span}`");
    }
    prose(&mut out, line)?;
    Some(out)
}

pub(super) fn documentation(out: &mut String, text: &str, indent: &str) {
    if let Some(prose) = paragraph(text) {
        for line in prose.lines() {
            if line.is_empty() {
                let _ = writeln!(out, "{indent}>");
            } else {
                let _ = writeln!(out, "{indent}> {line}");
            }
        }
    } else {
        let mut quoted = String::new();
        comment(&mut quoted, "///", text);
        let mut block = String::new();
        fence(&mut block, "rust", &quoted);
        for line in block.trim_end().lines() {
            let _ = writeln!(out, "{indent}{line}");
        }
    }
}
