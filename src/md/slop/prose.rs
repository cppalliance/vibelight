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

/// `CommonMark` strips one space on either side of a padded code span.
pub(super) fn code(text: &str) -> String {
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

/// Keep ordinary Rust signatures on one line. Give long evidence lists
/// hanging indents so a reader can follow them without horizontal scrolling.
/// Split an indivisible word only if it would overflow a tool's line limit.
fn literal(out: &mut String, mut line: &str, rust: bool) {
    let width = 116;
    if line.len() <= width || (rust && line.chars().count() <= LINE_CAP) {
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
        let cut = head
            .rfind(' ')
            .filter(|&i| i > 0)
            .or_else(|| line[end..].find(' ').map(|i| end + i));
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
    for line in content.lines() {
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

/// Let a doc paragraph flow as text without activating links, block markup,
/// raw HTML or images. All link destinations must come from our own targets.
pub(super) fn quote(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if matches!(
            c,
            '\\' | '[' | ']' | '<' | '>' | '&' | '*' | '#' | '~' | '|'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
