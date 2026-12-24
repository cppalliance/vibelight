//! Markdown primitives for source-controlled text. Keep Rust, comments and
//! arbitrary strings literal even when they contain fences, HTML or links.

use std::fmt::Write as _;

use super::Node;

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

    pub(super) fn inline(&self) -> String {
        match self {
            Self::Text(value) => code(value),
            Self::Scalar(value) => value.to_string(),
            Self::List(items) => items
                .iter()
                .map(Self::inline)
                .collect::<Vec<_>>()
                .join(", "),
            Self::Map(_) => self
                .pairs()
                .map(|(key, value)| format!("{} {}", label(key), value.inline()))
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

/// A line of supporting details. All strings supplied by the crate are code spans.
pub(super) fn detail(key: &str, value: &Node) -> String {
    if key == "test_support" {
        return "test support".to_owned();
    }
    format!("{} {}", label(key), value.inline())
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

pub(super) fn fence(out: &mut String, language: &str, content: &str) {
    let delimiter = ticks(content, 3);
    let _ = writeln!(out, "{delimiter}{language}");
    out.push_str(content);
    if !content.ends_with('\n') {
        out.push('\n');
    }
    let _ = writeln!(out, "{delimiter}\n");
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
