//! Styled lines, blocks, markers, visibility-labeled groups, function anchor
//! ids, and the helpers every layout step shares.

pub(crate) mod decl;
pub(super) mod items;

use std::array;
use std::collections::BTreeMap;

use crate::access::Access;
use crate::html::wrap::{self, FnParts, MAX_WIDTH, ParamParts, WhereParts};
use crate::model::{
    Crate, Loc, Meta, Note, Receiver, RefId, Seg, Sig, Text, TypeRef, ValueRef, Where, name_order,
};
use crate::typerefs::MUT;

/// The text that opens each line of a comment, in the two forms a line's
/// own text can call for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Marker {
    /// Before a line whose text starts a word.
    pub(super) spaced: &'static str,
    /// Before a line that already starts with whitespace, and before a
    /// continuation line of a block comment.
    pub(super) bare: &'static str,
}

impl Marker {
    /// A doc comment, `///`.
    pub(super) const DOC: Marker = Marker {
        spaced: "/// ",
        bare: "///",
    };

    /// A module's doc comment, `//!`.
    pub(super) const MODULE: Marker = Marker {
        spaced: "//! ",
        bare: "//!",
    };

    /// An ordinary comment, `//`.
    pub(super) const PLAIN: Marker = Marker {
        spaced: "// ",
        bare: "//",
    };

    /// The `// cfg:` line that opens a node's configuration.
    pub(super) const CFG: Marker = Marker {
        spaced: "// cfg: ",
        bare: "// cfg:",
    };

    /// Returns the text to print: `spaced` when the line's own text starts a
    /// word, `bare` when it already starts with whitespace.
    fn text(self, already_indented: bool) -> &'static str {
        if already_indented {
            self.bare
        } else {
            self.spaced
        }
    }
}

/// One styled run of a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Span {
    /// A keyword the outline prints, such as `struct` or `static`.
    Key(String),
    /// Code text.
    Code(String),
    /// A type name in code, which counts for naming and links in HTML.
    Ref(RefId),
    /// Comment text, including `// cfg:` lines.
    Comment(String),
    /// The text that opens a comment line, which the HTML drops.
    Marker(&'static str),
    /// An attribute shown at the end of a signature, printed at half the
    /// contrast of the code around it.
    Dim(String),
    /// A type name in a comment, which links in HTML but never counts.
    DocRef(RefId),
    /// A bold label: `MACRO` or `UNSUPPORTED:`.
    Label(&'static str),
    /// A member or item name, which HTML links to its source line.
    Name(String, Loc),
    /// The name of a module-level function, constant, or static, which HTML
    /// links to its source line and gives an id.
    Value(String, Loc, ValueRef),
    /// A member function's name, which HTML links to its source line, with
    /// the id the name takes on the page when it has one.
    Fn(String, Loc, Option<String>),
    /// Opens a run that prints at half the contrast of the code around it,
    /// as the private data on a facade's page does. The run closes on the
    /// same line, and a type name in it counts for nothing.
    DimOpen,
    /// Closes the run that `DimOpen` opened.
    DimClose,
}

/// One line of a block.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) indent: usize,
    pub(crate) spans: Vec<Span>,
    /// An ordinary comment at the end of the line, outside the width rule.
    pub(crate) trailing: Option<String>,
}

/// A mark inside a block, which the HTML repeats as a bold line under it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Repeat {
    pub(crate) label: &'static str,
    pub(crate) text: String,
    pub(crate) loc: Option<Loc>,
}

/// A fenced block of code lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Block {
    pub(crate) lines: Vec<Line>,
    pub(crate) repeats: Vec<Repeat>,
}

/// Returns the printed text of a span.
pub(crate) fn span_text<'a>(span: &'a Span, refs: &'a [TypeRef]) -> &'a str {
    match span {
        Span::Key(s)
        | Span::Code(s)
        | Span::Comment(s)
        | Span::Dim(s)
        | Span::Name(s, _)
        | Span::Value(s, ..)
        | Span::Fn(s, ..) => s,
        Span::Marker(s) => s,
        Span::Ref(id) | Span::DocRef(id) => &refs[*id].text,
        Span::Label(label) => label,
        Span::DimOpen | Span::DimClose => "",
    }
}

/// Returns the printed text of `lines`, joined with `\n`.
pub(super) fn lines_text(lines: &[Line], refs: &[TypeRef]) -> String {
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        for span in &line.spans {
            out.push_str(span_text(span, refs));
        }
    }
    out
}

/// Returns a line's width: its indent and its text, in characters.
pub(crate) fn width(indent: usize, spans: &[Span], refs: &[TypeRef]) -> usize {
    indent
        + spans
            .iter()
            .map(|s| span_text(s, refs).chars().count())
            .sum::<usize>()
}

/// Turns text into code spans.
pub(crate) fn code(text: &Text) -> Vec<Span> {
    text.0
        .iter()
        .map(|seg| match seg {
            Seg::Plain(s) => Span::Code(s.clone()),
            Seg::Ref(id) => Span::Ref(*id),
        })
        .collect()
}

/// Turns a `where` clause into spans with `where` as a keyword.
pub(crate) fn where_parts(clause: &Where) -> WhereParts {
    let mut one = code(&clause.joined());
    if let Some(Span::Code(first)) = one.first_mut() {
        if first.starts_with("where") {
            first.drain(..5);
            one.insert(0, key("where"));
        }
    }
    WhereParts {
        one,
        predicates: clause.0.iter().map(code).collect(),
    }
}

pub(crate) fn key(text: &str) -> Span {
    Span::Key(text.to_owned())
}

pub(crate) fn plain(text: &str) -> Span {
    Span::Code(text.to_owned())
}

/// Returns a visibility as written and the space after it, or nothing for
/// a node with no visibility keyword.
fn vis_spans(vis: &str) -> Vec<Span> {
    if vis.is_empty() {
        Vec::new()
    } else {
        vec![key(vis), plain(" ")]
    }
}

/// Returns the lines of notes at an indent; `marker` opens each doc line.
fn note_lines(notes: &[Note], indent: usize, marker: Marker) -> Vec<Line> {
    let mut out = Vec::new();
    for note in notes {
        match note {
            Note::Doc(lines) => {
                for text in lines {
                    let mut spans = Vec::new();
                    // A line with no segments prints the bare marker, while
                    // an empty first segment keeps the space, so a `///` line
                    // whose attribute held only whitespace prints as it did.
                    let already_indented = match text.0.first() {
                        Some(Seg::Plain(s)) => s.starts_with(char::is_whitespace),
                        Some(Seg::Ref(_)) => false,
                        None => true,
                    };
                    spans.push(Span::Marker(marker.text(already_indented)));
                    for seg in &text.0 {
                        spans.push(match seg {
                            Seg::Plain(s) => Span::Comment(s.clone()),
                            Seg::Ref(id) => Span::DocRef(*id),
                        });
                    }
                    out.push(Line {
                        indent,
                        spans,
                        trailing: None,
                    });
                }
            }
            Note::Plain(lines) => {
                out.extend(lines.iter().map(|line| plain_marker_line(line, indent)));
            }
        }
    }
    out
}

/// Returns one ordinary comment line, its `//` kept in a marker span so the
/// HTML can drop it. The line's own leading spaces stay in its text, and
/// its indent alone is the layout indent, so the line keeps the shape the
/// source gives it.
fn plain_marker_line(line: &str, indent: usize) -> Line {
    let trimmed = line.trim_start();
    let lead = &line[..line.len() - trimmed.len()];
    let mut spans = Vec::new();
    if !lead.is_empty() {
        spans.push(Span::Comment(lead.to_owned()));
    }
    match trimmed.strip_prefix("//") {
        Some(rest) => {
            spans.push(Span::Marker(Marker::PLAIN.bare));
            spans.push(Span::Comment(rest.to_owned()));
        }
        None => spans.push(Span::Comment(trimmed.to_owned())),
    }
    Line {
        indent,
        spans,
        trailing: None,
    }
}

/// Returns a mark line, `// MACRO text`, and its repeat.
fn mark_line(label: &'static str, text: &str, indent: usize, loc: Option<Loc>) -> (Line, Repeat) {
    let line = Line {
        indent,
        spans: vec![
            Span::Marker(Marker::PLAIN.spaced),
            Span::Label(label),
            Span::Comment(format!(" {text}")),
        ],
        trailing: None,
    };
    let repeat = Repeat {
        label,
        text: text.to_owned(),
        loc,
    };
    (line, repeat)
}

/// Returns `// cfg:` lines and dimmed `[[attr]]` lines at `indent`.
fn cfg_attr_lines(cfgs: &[String], attrs: &[String], indent: usize) -> Vec<Line> {
    let mut lines = Vec::with_capacity(cfgs.len() + attrs.len());
    for cfg in cfgs {
        lines.push(Line {
            indent,
            spans: vec![Span::Marker(Marker::CFG.spaced), Span::Comment(cfg.clone())],
            trailing: None,
        });
    }
    for attr in attrs {
        lines.push(Line {
            indent,
            spans: vec![Span::Dim(format!("[[{attr}]]"))],
            trailing: None,
        });
    }
    lines
}

/// Returns the lines printed above a node: its notes, `cfg` lines, its
/// attributes when `with_attrs` is set, each dimmed, and marks, with the marks'
/// repeats. A function and a field set it off: their attributes close the
/// line they belong to.
fn above(meta: &Meta, indent: usize, loc: Loc, with_attrs: bool) -> (Vec<Line>, Vec<Repeat>) {
    let mut lines = note_lines(&meta.notes, indent, Marker::DOC);
    let attrs = if with_attrs {
        meta.attrs.as_slice()
    } else {
        &[]
    };
    lines.extend(cfg_attr_lines(&meta.cfgs, attrs, indent));
    let mut repeats = Vec::new();
    for mark in &meta.marks {
        let (line, repeat) = mark_line("MACRO", mark, indent, Some(loc));
        lines.push(line);
        repeats.push(repeat);
    }
    (lines, repeats)
}

/// Builds a function's lines, with `static` first when `is_static`. `name`
/// is the span that prints the function's name. The function's attributes
/// close the signature, in place of the semicolon, so `[[must_use]]` reads as
/// a note on the line rather than a line of its own.
fn fn_lines(
    krate: &Crate,
    sig: &Sig,
    name: Span,
    trailing: Option<String>,
    indent: usize,
    is_static: bool,
    attrs: &[String],
) -> Vec<Line> {
    let mut head = Vec::new();
    if is_static {
        head.push(key("static"));
        head.push(plain(" "));
    }
    for qual in &sig.quals {
        head.push(key(qual));
        head.push(plain(" "));
    }
    head.push(name);
    head.extend(code(&sig.generics));
    let params = sig
        .params
        .iter()
        .map(|p| ParamParts {
            notes: note_lines(&p.meta.notes, 0, Marker::DOC),
            text: code(&p.text),
        })
        .collect();
    let after = if matches!(sig.receiver, Receiver::Mutable(_)) {
        vec![plain(" "), key(MUT)]
    } else {
        Vec::new()
    };
    let parts = FnParts {
        head,
        params,
        after,
        ret: sig.ret.as_ref().map(code),
        where_clause: sig.where_clause.as_ref().map(where_parts),
        // An attribute closes the signature. The page needs no semicolon, so
        // a function without one ends at its return type.
        end: attributes_end(attrs),
    };
    wrap::function(parts, indent, trailing, &krate.refs)
}

/// Returns the spans that close a signature or a field: its attributes, each
/// dimmed, or nothing when it has none. Each attribute is separated from
/// what comes before by one space.
fn attributes_end(attrs: &[String]) -> Vec<Span> {
    attrs
        .iter()
        .flat_map(|attr| [plain(" "), Span::Dim(format!("[[{attr}]]"))])
        .collect()
}

/// Returns a constant's line, showing its value only when the whole line
/// fits.
fn const_line(
    mut spans: Vec<Span>,
    value: Option<&str>,
    indent: usize,
    trailing: Option<String>,
    refs: &[TypeRef],
) -> Line {
    if let Some(value) = value {
        if width(indent, &spans, refs) + 3 + value.chars().count() <= MAX_WIDTH {
            spans.push(Span::Code(format!(" = {value}")));
        }
    }
    Line {
        indent,
        spans,
        trailing,
    }
}

/// Gives each function name of a declaration's block the id it has on the
/// page, `<prefix>.<name>`, with `-2`, `-3`, and so on for a name that
/// repeats in the block.
pub(super) fn anchored(lines: &[Line], prefix: &str) -> Vec<Line> {
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    lines
        .iter()
        .map(|line| Line {
            indent: line.indent,
            spans: (line.spans.iter())
                .map(|span| match span {
                    Span::Fn(text, loc, _) => {
                        let count = seen.entry(text.as_str()).or_insert(0);
                        *count += 1;
                        let id = match *count {
                            1 => format!("{prefix}.{text}"),
                            n => format!("{prefix}.{text}-{n}"),
                        };
                        Span::Fn(text.clone(), *loc, Some(id))
                    }
                    other => other.clone(),
                })
                .collect(),
            trailing: line.trailing.clone(),
        })
        .collect()
}

/// Returns the prefix of a declaration's function ids from the id of its
/// heading: `type.a.m.T` gives `fn.a.m.T`, and any other id stays as it is.
pub(super) fn fn_prefix(heading: &str) -> String {
    heading
        .strip_prefix("type.")
        .map_or_else(|| heading.to_owned(), |rest| format!("fn.{rest}"))
}

/// One sortable entry of a group: a member, a variant, or an item.
pub(super) struct Entry {
    pub(super) name: String,
    pub(super) lines: Vec<Line>,
    pub(super) repeats: Vec<Repeat>,
}

/// Iterates the bytes of `lines` joined with `\n`, matching `join("\n")`
/// byte-for-byte with zero allocations.
fn lines_bytes<'a>(lines: &'a [Line], refs: &'a [TypeRef]) -> impl Iterator<Item = u8> + 'a {
    lines.iter().enumerate().flat_map(move |(i, line)| {
        (i > 0).then_some(b'\n').into_iter().chain(
            line.spans
                .iter()
                .flat_map(move |s| span_text(s, refs).bytes()),
        )
    })
}

/// Sorts entries by name, then by their printed text.
fn sort_entries(entries: &mut [Entry], refs: &[TypeRef]) {
    entries.sort_by(|a, b| {
        name_order(&a.name, &b.name)
            .then_with(|| lines_bytes(&a.lines, refs).cmp(lines_bytes(&b.lines, refs)))
    });
}

/// Joins the groups of a type body or a module block in order, with one
/// blank line between every two entries.
fn join_groups(groups: impl IntoIterator<Item = Vec<Entry>>, block: &mut Block) {
    join_entries(groups.into_iter().flatten(), block);
}

fn join_entries(entries: impl IntoIterator<Item = Entry>, block: &mut Block) {
    let mut members = Vec::new();
    for entry in entries {
        block.repeats.extend(entry.repeats);
        members.push(entry.lines);
    }
    block.lines.extend(spaced(members));
}

/// A section's label: the rank its written visibility sorts by, wider
/// first, then the spelling it prints, such as `pub(crate)`.
type Label = (usize, String);

/// The labeled sections of a type body or a module block, in print order,
/// each holding its fixed `N` groups.
pub(super) type Sections<const N: usize> = BTreeMap<Label, [Vec<Entry>; N]>;

/// Returns a node's label: the rank its stamp gives, and its visibility as
/// written, `pub(self)` for none. A node analysis did not stamp ranks by
/// its spelling alone.
fn label(meta: &Meta) -> Label {
    let spelling = if meta.vis.is_empty() {
        "pub(self)"
    } else {
        meta.vis.as_str()
    };
    let guess = || match spelling {
        "pub" => 0,
        "pub(crate)" => 1,
        "pub(self)" => usize::MAX,
        _ => 2,
    };
    let rank = meta.access.as_ref().map_or_else(guess, |stamp| stamp.rank);
    (rank, spelling.to_owned())
}

/// Adds an entry to group `group` of the section `label`.
pub(super) fn add<const N: usize>(
    sections: &mut Sections<N>,
    label: Label,
    group: usize,
    entry: Entry,
) {
    let groups = sections
        .entry(label)
        .or_insert_with(|| array::from_fn(|_| Vec::new()));
    groups[group].push(entry);
}

/// Returns the dim line that says how far a node reaches when that is less
/// than its visibility gives, unless its container's note, `shown`, says
/// the same.
fn reaches_line(meta: &Meta, indent: usize, shown: Option<Access>) -> Option<Line> {
    let stamp = meta.access.as_ref()?;
    let reach = stamp.reaches.as_ref().filter(|_| stamp.note() != shown)?;
    Some(Line {
        indent,
        spans: vec![Span::Dim(format!("reaches {reach}"))],
        trailing: None,
    })
}

/// Which of its sections' labels a block prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Labels<'a> {
    /// Every section opens with its label, as in a module's block.
    Every,
    /// A section opens with its label only where its visibility differs
    /// from the one in force, as in the body of a C++ class. The value is
    /// the visibility in force at the opening brace: `pub` in a `struct`,
    /// `pub(self)` in a `class`, and none in any other body, whose first
    /// label then prints.
    Changes(Option<&'a str>),
}

/// Joins a type body's or a module block's groups: the unlabeled groups
/// `first`, then each set of labeled sections, data first and then
/// members, with a blank line before each section. `labels` says which
/// sections open with their label, such as `pub(crate):`.
pub(super) fn join_sections<const N: usize>(
    first: impl IntoIterator<Item = Vec<Entry>>,
    sets: [Sections<N>; 2],
    labels: Labels<'_>,
    block: &mut Block,
) {
    let mut first = first.into_iter().flatten().peekable();
    if first.peek().is_some() {
        if !block.lines.is_empty() {
            block.lines.push(Line::default());
        }
        join_entries(first, block);
    }
    let mut in_force = match labels {
        Labels::Every => None,
        Labels::Changes(start) => start.map(str::to_owned),
    };
    for set in sets {
        for ((_, spelling), groups) in set {
            if groups.iter().all(Vec::is_empty) {
                continue;
            }
            if !block.lines.is_empty() {
                block.lines.push(Line::default());
            }
            let changes = in_force.as_deref() != Some(spelling.as_str());
            if labels == Labels::Every || changes {
                block.lines.push(label_line(&spelling));
            }
            in_force = Some(spelling);
            join_groups(groups, block);
        }
    }
}

/// Returns the line that opens a section: its label, such as `pub(crate):`.
fn label_line(spelling: &str) -> Line {
    Line {
        spans: vec![Span::Key(format!("{spelling}:"))],
        ..Line::default()
    }
}

/// Whether a line is a section's label, as `label_line` writes it: one
/// keyword that ends in a colon. No other line of a block is that.
pub(super) fn is_label(line: &Line) -> bool {
    matches!(line.spans.as_slice(), [Span::Key(text)] if text.ends_with(':'))
}

/// Whether a line is the brace that opens a block's body: `{` alone, at no
/// indent. The first member of a `struct` or a `class` follows it with no
/// label between.
pub(super) fn is_open(line: &Line) -> bool {
    line.indent == 0 && matches!(line.spans.as_slice(), [Span::Code(text)] if text == "{")
}

/// Joins the lines of each member of a list, one blank line between every
/// two members.
fn spaced(members: impl IntoIterator<Item = Vec<Line>>) -> Vec<Line> {
    let mut out = Vec::new();
    for lines in members {
        if !out.is_empty() {
            out.push(Line::default());
        }
        out.extend(lines);
    }
    out
}

/// Joins the lines of each field of a list: one blank line between two
/// fields, but none between two that are one line each. So fields with
/// nothing above them print as a table, and a field with a comment keeps a
/// blank line on each side, which sets its comment apart.
fn packed(fields: impl IntoIterator<Item = Vec<Line>>) -> Vec<Line> {
    let mut out = Vec::new();
    let mut bare = false;
    for lines in fields {
        let one = lines.len() == 1;
        let together = bare && one;
        if !(out.is_empty() || together) {
            out.push(Line::default());
        }
        bare = one;
        out.extend(lines);
    }
    out
}

/// Packs the data entries of a type, its fields or an enum's variants, in
/// the order given: each run of entries that are one line each becomes one
/// entry, so the blank line that goes between two entries parts no two of
/// them, as in `packed`. An entry of more lines stays as it is.
fn pack(entries: Vec<Entry>) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    let mut bare = false;
    for entry in entries {
        let one = entry.lines.len() == 1;
        match out.last_mut() {
            Some(run) if bare && one => {
                run.lines.extend(entry.lines);
                run.repeats.extend(entry.repeats);
            }
            _ => out.push(entry),
        }
        bare = one;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::tests::line_text;

    #[test]
    fn a_function_takes_its_id_and_a_repeated_name_the_next_number() {
        let loc = Loc { file: 0, line: 1 };
        let function = |name: &str| Line {
            indent: 4,
            spans: vec![Span::Fn(name.to_owned(), loc, None)],
            trailing: None,
        };
        let lines = vec![function("new"), function("len"), function("new")];
        let ids: Vec<Option<String>> = anchored(&lines, "fn.a.T")
            .into_iter()
            .map(|line| match &line.spans[0] {
                Span::Fn(_, _, id) => id.clone(),
                other => panic!("not a function name: {other:?}"),
            })
            .collect();
        assert_eq!(
            ids,
            ["fn.a.T.new", "fn.a.T.len", "fn.a.T.new-2"].map(|id| Some(id.to_owned()))
        );
        assert_eq!(fn_prefix("type.a.m.T"), "fn.a.m.T");
        assert_eq!(fn_prefix("api.T"), "api.T");
    }

    fn lines(texts: &[&str]) -> Vec<Line> {
        texts
            .iter()
            .map(|text| Line {
                indent: 4,
                spans: vec![plain(text)],
                trailing: None,
            })
            .collect()
    }

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| line_text(l, &[])).collect()
    }

    #[test]
    fn every_member_of_a_list_gets_one_blank_line_between() {
        let members = vec![
            lines(&["/// Horizontal position.", "x: i32,"]),
            lines(&["/// Vertical position.", "y: i32,"]),
            lines(&["z: i32,"]),
            lines(&["w: i32,"]),
        ];
        let expected = [
            "/// Horizontal position.",
            "x: i32,",
            "",
            "/// Vertical position.",
            "y: i32,",
            "",
            "z: i32,",
            "",
            "w: i32,",
        ];
        assert_eq!(text(&spaced(members)), expected);
    }

    #[test]
    fn fields_of_one_line_each_follow_one_another_and_a_comment_keeps_its_blank_lines() {
        let fields = || {
            vec![
                lines(&["a: u8,"]),
                lines(&["b: u8,"]),
                lines(&["/// Counts the reads.", "c: u8,"]),
                lines(&["d: u8,"]),
                lines(&["e: u8,"]),
                lines(&["[[serde(skip)]]", "f: u8,"]),
                lines(&["/// The last one.", "g: u8,"]),
            ]
        };
        let expected = [
            "a: u8,",
            "b: u8,",
            "",
            "/// Counts the reads.",
            "c: u8,",
            "",
            "d: u8,",
            "e: u8,",
            "",
            "[[serde(skip)]]",
            "f: u8,",
            "",
            "/// The last one.",
            "g: u8,",
        ];
        assert_eq!(
            text(&packed(fields())),
            expected,
            "a field with a line above it has a blank line on each side"
        );
        let entries: Vec<Entry> = (fields().into_iter())
            .map(|lines| Entry {
                name: String::new(),
                lines,
                repeats: Vec::new(),
            })
            .collect();
        let packed_entries = pack(entries);
        let sizes: Vec<usize> = packed_entries.iter().map(|e| e.lines.len()).collect();
        assert_eq!(
            sizes,
            [2, 2, 2, 2, 2],
            "each run of bare fields is one entry"
        );
        let mut block = Block::default();
        join_groups(vec![packed_entries], &mut block);
        assert_eq!(
            text(&block.lines),
            expected,
            "packed entries join to what `packed` gives"
        );
        assert_eq!(text(&packed(vec![lines(&["a: u8,"])])), ["a: u8,"]);
        assert!(pack(Vec::new()).is_empty());
    }

    #[test]
    fn only_the_line_that_opens_a_section_is_a_label() {
        let entry = Entry {
            name: String::new(),
            lines: lines(&["x: u8,"]),
            repeats: Vec::new(),
        };
        let mut sections = Sections::<1>::new();
        add(&mut sections, (1, "pub(crate)".to_owned()), 0, entry);
        let mut block = Block::default();
        let sets = [sections, Sections::new()];
        join_sections([], sets, Labels::Every, &mut block);
        assert_eq!(text(&block.lines), ["pub(crate):", "x: u8,"]);
        assert!(is_label(&block.lines[0]));
        assert!(!is_label(&block.lines[1]));
        let keyword_then_text = Line {
            spans: vec![key("implements:"), plain(" Named for Run")],
            ..Line::default()
        };
        assert!(!is_label(&keyword_then_text));
        let keyword_alone = Line {
            spans: vec![key("where")],
            ..Line::default()
        };
        assert!(!is_label(&keyword_alone));
        assert!(!is_label(&Line::default()), "a blank line is no label");
    }

    /// Joins a body's data, `pub` and then any `rest`, and its members,
    /// `pub` and then private, as `labels` says.
    fn joined(rest: &[&str], labels: Labels<'_>) -> Vec<String> {
        let entry = |text: &str| Entry {
            name: String::new(),
            lines: lines(&[text]),
            repeats: Vec::new(),
        };
        let private = || (usize::MAX, "pub(self)".to_owned());
        let public = || (0, "pub".to_owned());
        let mut data = Sections::<1>::new();
        add(&mut data, public(), 0, entry("x: u8,"));
        for field in rest {
            add(&mut data, private(), 0, entry(field));
        }
        let mut members = Sections::<1>::new();
        add(&mut members, public(), 0, entry("get()"));
        add(&mut members, private(), 0, entry("check()"));
        let mut block = Block::default();
        join_sections([], [data, members], labels, &mut block);
        text(&block.lines)
    }

    #[test]
    fn a_label_prints_only_where_the_visibility_changes() {
        let with = |head: &[&'static str]| [head, &["get()", "", "pub(self):", "check()"]].concat();
        assert_eq!(
            joined(&[], Labels::Changes(Some("pub"))),
            with(&["x: u8,", ""]),
            "`pub` is in force at the brace and still in force at the first member"
        );
        assert_eq!(
            joined(&[], Labels::Changes(None)),
            with(&["pub:", "x: u8,", ""]),
            "with nothing in force the first label prints"
        );
        assert_eq!(
            joined(&[], Labels::Changes(Some("pub(self)"))),
            with(&["pub:", "x: u8,", ""])
        );
        assert_eq!(
            joined(&["y: u8,"], Labels::Changes(Some("pub"))),
            with(&["x: u8,", "", "pub(self):", "y: u8,", "", "pub:"]),
            "the members' `pub` follows private data, so its label prints"
        );
    }

    #[test]
    fn a_block_that_prints_every_label_repeats_one() {
        assert_eq!(
            joined(&[], Labels::Every),
            [
                "pub:",
                "x: u8,",
                "",
                "pub:",
                "get()",
                "",
                "pub(self):",
                "check()"
            ]
        );
    }

    #[test]
    fn only_a_brace_alone_at_no_indent_opens_a_body() {
        let brace = |indent| Line {
            indent,
            spans: vec![plain("{")],
            trailing: None,
        };
        assert!(is_open(&brace(0)));
        assert!(!is_open(&brace(4)), "a struct-like variant's brace");
        let closing = Line {
            spans: vec![plain("}")],
            ..Line::default()
        };
        assert!(!is_open(&closing));
        assert!(!is_open(&Line::default()));
    }

    #[test]
    fn a_module_block_gets_one_blank_line_between_entries_in_and_across_groups() {
        let entry = |texts: &[&str]| Entry {
            name: String::new(),
            lines: lines(texts),
            repeats: Vec::new(),
        };
        let groups = vec![
            vec![entry(&["using a::B;"]), entry(&["using a::C;"])],
            Vec::new(),
            vec![entry(&["constexpr LIMIT: u8 = 4;"])],
            vec![
                entry(&["run(", "input: &str) -> bool;"]),
                entry(&["stop();"]),
            ],
        ];
        let mut block = Block::default();
        join_groups(groups, &mut block);
        let expected = [
            "using a::B;",
            "",
            "using a::C;",
            "",
            "constexpr LIMIT: u8 = 4;",
            "",
            "run(",
            "input: &str) -> bool;",
            "",
            "stop();",
        ];
        assert_eq!(text(&block.lines), expected);
    }
}
