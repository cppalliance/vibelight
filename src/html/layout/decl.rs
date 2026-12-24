//! Lays out declaration blocks: headers, base lists, special members,
//! variants, fields, and methods.

use std::{array, mem};

use super::{
    Block, Entry, Label, Labels, Line, Marker, Repeat, Sections, Span, above, add, attributes_end,
    cfg_attr_lines, code, const_line, fn_lines, join_sections, key, label, mark_line, note_lines,
    pack, packed, plain, reaches_line, sort_entries, spaced, span_text, vis_spans, where_parts,
    width,
};
use crate::access::{Access, Stamp};
use crate::html::wrap::{self, MAX_WIDTH};
use crate::model::{
    Base, Crate, Decl, DeclId, DeclKind, Member, MemberKind, Meta, Note, Param, Seg, Shape,
    Special, SpecialKind, Text, TypeRef, Variant, VariantFields, name_order,
};

/// The column a base's name starts on, after the `: ` or `, ` that opens
/// its line, which the comment of its impl starts on too.
const BASE_NAME_INDENT: usize = 6;

/// How a declaration's header opens.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Head {
    /// With the type's visibility as written.
    Written,
    /// Without `pub`, as a public surface shows a type: every type there is
    /// `pub`, so the word tells its reader nothing. Any other visibility
    /// stays as written.
    Surface,
}

/// Builds the block of one declaration, its functions ordered by name.
pub(crate) fn decl_block(krate: &Crate, id: DeclId) -> Block {
    block_of(krate, &krate.decls[id], Head::Written)
}

/// The label of the data that a user of a public surface cannot name. The
/// surface shows that data dim, whatever visibility the source gives it.
const PRIVATE: &str = "private";

/// Builds the block of one declaration as a user of a public surface sees
/// it, under the name that user writes: its header without `pub`, its `pub`
/// members, none hidden from the docs, and no word of how far anything
/// reaches. Its other fields show too, dim and with no comment, so a
/// reader can see what a value holds; its other functions do not.
pub(crate) fn public_block(krate: &Crate, id: DeclId, name: &str) -> Block {
    block_of(krate, &public_decl(krate, id, name), Head::Surface)
}

/// Returns a declaration as a user of a public surface sees it, under the
/// name that user writes. A field that such a user cannot name stays, with
/// no visibility, comment, or attribute left on it, which marks it as
/// private data of the surface.
fn public_decl(krate: &Crate, id: DeclId, name: &str) -> Decl {
    let shown = |meta: &Meta| meta.vis == "pub" && !meta.attrs.iter().any(|a| a == "doc(hidden)");
    let mut decl = krate.decls[id].clone();
    name.clone_into(&mut decl.name);
    if !matches!(decl.shape, Shape::Trait { .. }) {
        decl.members
            .retain(|m| shown(&m.meta) || matches!(m.kind, MemberKind::Field(_)));
        for member in decl.members.iter_mut().filter(|m| !shown(&m.meta)) {
            member.meta = Meta::default();
        }
    }
    decl.meta.access = None;
    for member in &mut decl.members {
        member.meta.access = None;
    }
    if let Shape::Tuple(fields) = &mut decl.shape {
        for field in fields.iter_mut().filter(|f| !shown(&f.meta)) {
            field.meta = Meta::default();
        }
    }
    decl.end_marks.clear();
    decl.dangling.clear();
    decl
}

/// Builds a declaration's block, its header opened as `head` says. A comment
/// above one of its impls goes with what the impl adds: above the trait in
/// the base list, or, for an inherent impl, at the top of the body.
fn block_of(krate: &Crate, decl: &Decl, head: Head) -> Block {
    let refs = &krate.refs;
    let mut block = Block::default();
    block
        .lines
        .extend(note_lines(&decl.meta.notes, 0, Marker::DOC));
    let inherent = spaced(
        (decl.impl_notes.iter())
            .filter(|group| group.base.is_none())
            .map(|group| note_lines(&group.notes, 4, Marker::DOC)),
    );
    block
        .lines
        .extend(cfg_attr_lines(&decl.meta.cfgs, &decl.meta.attrs, 0));
    block.lines.extend(reaches_line(&decl.meta, 0, None));
    if let Shape::Alias(target) = &decl.shape {
        block.lines.push(alias_line(decl, target, head));
        return block;
    }
    let has_body = !matches!(decl.shape, Shape::Unit | Shape::Tuple(_))
        || !decl.members.is_empty()
        || !decl.special.is_empty()
        || !decl.end_marks.is_empty()
        || !decl.dangling.is_empty()
        || !inherent.is_empty();
    let variants = match &decl.shape {
        Shape::Enum(variants) => Some(variants.as_slice()),
        Shape::Named | Shape::Unit | Shape::Tuple(_) | Shape::Alias(_) | Shape::Trait { .. } => {
            None
        }
    };
    // The body's parts are sorted before the header is laid out, because
    // the header's keyword comes from the first member the body shows.
    let surface = head == Head::Surface;
    let parts = BodyParts {
        members: &decl.members,
        variants,
        unlabeled: matches!(decl.shape, Shape::Trait { .. }),
        dangling: &decl.dangling,
        end_marks: &decl.end_marks,
        special: &decl.special,
        name: &decl.name,
        own: label(&decl.meta),
        shown: decl.meta.access.as_ref().and_then(Stamp::note),
        surface,
    };
    let sorted = Sorted::of(krate, &parts);
    let keyword = keyword(decl, sorted.first_label());
    let header = head_spans(decl, head, keyword);
    block
        .lines
        .extend(header_lines(decl, header, (has_body, surface), refs));
    if !has_body {
        return block;
    }
    // A class starts at what its page calls private.
    let in_force = match keyword {
        "struct" => Some("pub"),
        "class" if surface => Some(PRIVATE),
        "class" => Some("pub(self)"),
        _ => None,
    };
    let body = sorted.join(Labels::Changes(in_force), &decl.dangling);
    block.lines.push(brace("{"));
    let parts = [inherent, body.lines];
    block
        .lines
        .extend(spaced(parts.into_iter().filter(|lines| !lines.is_empty())));
    block.repeats.extend(body.repeats);
    block.lines.push(brace("}"));
    block
}

fn brace(text: &str) -> Line {
    Line {
        indent: 0,
        spans: vec![plain(text)],
        trailing: None,
    }
}

fn line(indent: usize, spans: Vec<Span>) -> Line {
    Line {
        indent,
        spans,
        trailing: None,
    }
}

/// Returns the visibility a header opens with, and the space after it.
fn head_vis(decl: &Decl, head: Head) -> Vec<Span> {
    if head == Head::Surface && decl.meta.vis == "pub" {
        Vec::new()
    } else {
        vis_spans(&decl.meta.vis)
    }
}

/// Returns a type alias or trait alias as one line, after its visibility.
fn alias_line(decl: &Decl, target: &Text, head: Head) -> Line {
    let keyword = if decl.kind == DeclKind::TraitAlias {
        "trait"
    } else {
        "using"
    };
    let mut spans = head_vis(decl, head);
    spans.extend([key(keyword), Span::Code(format!(" {}", decl.name))]);
    spans.extend(code(&decl.generics));
    spans.push(plain(" = "));
    spans.extend(code(target));
    if let Some(clause) = &decl.where_clause {
        spans.push(plain(" "));
        spans.extend(where_parts(clause).one);
    }
    Line {
        indent: 0,
        spans,
        trailing: decl.meta.trailing.clone(),
    }
}

/// Returns the keyword of a declaration's header: Rust's own for a trait,
/// an enum, and a union, and for a struct the C++ keyword that fits the
/// first member shown, `struct` when that is `pub` and `class` when it is
/// not. The first member shown is a tuple struct's first field, or else
/// what the body's first section holds, labeled `first`; a struct that
/// shows no member is a `struct`. The keyword sets the visibility in force
/// at the opening brace, as in C++, so a body's first label prints only
/// when it says something else.
fn keyword(decl: &Decl, first: Option<&str>) -> &'static str {
    let public = match (&decl.shape, decl.kind) {
        (Shape::Trait { .. }, _) => return "trait",
        (_, DeclKind::Enum) => return "enum",
        (_, DeclKind::Union) => return "union",
        (Shape::Tuple(fields), _) if !fields.is_empty() => fields[0].meta.vis == "pub",
        _ => first.is_none_or(|label| label == "pub"),
    };
    if public { "struct" } else { "class" }
}

/// Returns the start of a header: the visibility `head` asks for, any
/// trait prefix, the keyword, the name, and the generics.
fn head_spans(decl: &Decl, head: Head, keyword: &str) -> Vec<Span> {
    let mut spans = head_vis(decl, head);
    if let Shape::Trait { prefix, .. } = &decl.shape {
        if !prefix.is_empty() {
            spans.extend([key(prefix.trim_end()), plain(" ")]);
        }
    }
    spans.push(key(keyword));
    spans.push(Span::Code(format!(" {}", decl.name)));
    spans.extend(code(&decl.generics));
    spans
}

/// A base that takes a line of its own: its entry, and the comment lines of
/// its impl, which go above it.
struct Own {
    spans: Vec<Span>,
    notes: Vec<Line>,
}

/// Finishes a header with any tuple fields, the base list, and the `where`
/// clause; a type with no body ends in `;`. The base list stays on the head
/// line while it holds only short entries, no impl of theirs has a comment,
/// and the line fits. Otherwise each base line starts with `: ` or `, `:
/// the short names first, wrapping to fit, then each base whose impl has a
/// comment, under that comment, then one long path per line, then the
/// `where` clause on its own line. On a public surface, `surface`, a tuple
/// field that is not `pub` prints dim.
fn header_lines(
    decl: &Decl,
    header: Vec<Span>,
    (has_body, surface): (bool, bool),
    refs: &[TypeRef],
) -> Vec<Line> {
    let mut lines = head_lines(decl, header, surface);
    let (short, own) = lists(decl, refs);
    let where_clause = decl.where_clause.as_ref().map(where_parts);
    let last = lines.pop().unwrap_or_default();
    let short_width = if short.is_empty() {
        0
    } else {
        3 + short
            .iter()
            .map(|entry| width(0, entry, refs))
            .sum::<usize>()
            + 2 * (short.len() - 1)
    };
    if own.is_empty() && width(last.indent, &last.spans, refs) + short_width <= MAX_WIDTH {
        let mut one = last.spans;
        if !short.is_empty() {
            one.push(plain(" : "));
            for (i, entry) in short.into_iter().enumerate() {
                if i > 0 {
                    one.push(plain(", "));
                }
                one.extend(entry);
            }
        }
        match &where_clause {
            Some(clause) if has_body && last.indent == 0 => {
                lines.extend(wrap::header(one, Some(clause), refs));
            }
            Some(clause) if has_body => {
                lines.push(line(last.indent, one));
                lines.extend(wrap::where_lines(clause, &[], 4, refs));
            }
            Some(clause) => {
                one.push(plain(" "));
                one.extend_from_slice(&clause.one);
                lines.push(line(last.indent, one));
            }
            None => lines.push(line(last.indent, one)),
        }
    } else {
        lines.push(last);
        lines.extend(comma_lines(short, own, refs));
        if let Some(clause) = &where_clause {
            lines.extend(wrap::where_lines(clause, &[], 4, refs));
        }
    }
    if !has_body {
        if let Some(end) = lines.last_mut() {
            end.trailing.clone_from(&decl.meta.trailing);
        }
    }
    lines
}

/// Returns the head without its base list: the header line, with a tuple
/// struct's fields on it, or one field per line when any field has a
/// comment. On a public surface, `surface`, a field that is not `pub`
/// prints dim.
fn head_lines(decl: &Decl, mut header: Vec<Span>, surface: bool) -> Vec<Line> {
    let Shape::Tuple(fields) = &decl.shape else {
        return vec![line(0, header)];
    };
    header.push(plain("("));
    if fields.iter().any(|f| !f.meta.notes.is_empty()) {
        let mut lines = vec![line(0, header)];
        let mut fields = param_lines(fields, 4, surface);
        let mut last = fields.pop().unwrap_or_default();
        last.spans.push(plain(")"));
        lines.extend(fields);
        lines.push(last);
        return lines;
    }
    for (i, field) in fields.iter().enumerate() {
        if i > 0 {
            header.push(plain(", "));
        }
        header.extend(field_spans(field, surface));
    }
    header.push(plain(")"));
    vec![line(0, header)]
}

/// Returns the bases in print order: the short entries that share lines,
/// sorted by name, and then the entries that each take a line, the short
/// ones whose impl has a comment, sorted by name, before the long ones,
/// sorted by path. A trait's bases are its supertraits, which no impl
/// writes, so none has a comment.
fn lists(decl: &Decl, refs: &[TypeRef]) -> (Vec<Vec<Span>>, Vec<Own>) {
    let (bases, of_impls) = match &decl.shape {
        Shape::Trait { supertraits, .. } => (supertraits.as_slice(), false),
        Shape::Named | Shape::Unit | Shape::Tuple(_) | Shape::Enum(_) | Shape::Alias(_) => {
            (decl.bases.as_slice(), true)
        }
    };
    let comment = |index: usize| -> Vec<Line> {
        (decl.impl_notes.iter())
            .filter(|group| of_impls && group.base == Some(index))
            .flat_map(|group| note_lines(&group.notes, BASE_NAME_INDENT, Marker::DOC))
            .collect()
    };
    let by_name = |a: &&Base, b: &&Base| {
        name_order(&a.name, &b.name).then_with(|| a.text.visible(refs).cmp(&b.text.visible(refs)))
    };
    let by_path = |a: &&Base, b: &&Base| name_order(&a.text.visible(refs), &b.text.visible(refs));
    let mut short = Vec::new();
    let mut marked = Vec::new();
    let mut long = Vec::new();
    for (index, base) in bases.iter().enumerate() {
        let lines = comment(index);
        match (base.long, lines.is_empty()) {
            (false, true) => short.push(base),
            (false, false) => marked.push((base, lines)),
            (true, _) => long.push((base, lines)),
        }
    }
    short.sort_by(by_name);
    marked.sort_by(|a, b| by_name(&a.0, &b.0));
    long.sort_by(|a, b| by_path(&a.0, &b.0));
    let own = (marked.into_iter().chain(long))
        .map(|(base, notes)| Own {
            spans: code(&base.text),
            notes,
        })
        .collect();
    (short.into_iter().map(|b| code(&b.text)).collect(), own)
}

/// Returns the base lines of the leading-comma form.
fn comma_lines(short: Vec<Vec<Span>>, own: Vec<Own>, refs: &[TypeRef]) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut current: Vec<Span> = Vec::new();
    for entry in short {
        if current.is_empty() {
            current.push(plain(": "));
        } else if width(4, &current, refs) + 2 + width(0, &entry, refs) <= MAX_WIDTH {
            current.push(plain(", "));
        } else {
            lines.push(line(4, mem::take(&mut current)));
            current.push(plain(", "));
        }
        current.extend(entry);
    }
    if !current.is_empty() {
        lines.push(line(4, current));
    }
    let mut first = lines.is_empty();
    for entry in own {
        lines.extend(entry.notes);
        let mut spans = vec![plain(if first { ": " } else { ", " })];
        spans.extend(entry.spans);
        lines.push(line(4, spans));
        first = false;
    }
    lines
}

/// What goes between a type's braces.
pub(super) struct BodyParts<'b> {
    pub(super) members: &'b [Member],
    /// An enum's variants, which print first, unlabeled, in declared order.
    pub(super) variants: Option<&'b [Variant]>,
    /// Every member of a trait is as visible as the trait, so a trait's
    /// members print unlabeled.
    pub(super) unlabeled: bool,
    pub(super) dangling: &'b [Note],
    pub(super) end_marks: &'b [String],
    /// The special members, printed as one packed group under the type's
    /// own label.
    pub(super) special: &'b [Special],
    /// The type's name, which the special members spell.
    pub(super) name: &'b str,
    /// The type's own label.
    pub(super) own: Label,
    /// The access the type's `reaches` note shows, if it shows one.
    pub(super) shown: Option<Access>,
    /// Whether the body is on a public surface, where a field with no
    /// visibility is private data: dim, packed, under `private:`.
    pub(super) surface: bool,
}

/// Builds the lines between the braces of a block that has no keyword of
/// its own to put a visibility in force, such as an impl with no declared
/// type: what `Sorted` holds, each section opened by its label, then the
/// comments with nothing after them.
pub(super) fn body(krate: &Crate, parts: &BodyParts<'_>) -> Block {
    Sorted::of(krate, parts).join(Labels::Changes(None), parts.dangling)
}

/// What goes between a type's braces, sorted and not yet joined: first what
/// has no label of its own, an enum's variants or a trait's members, then
/// macro marks and unsupported lines; then the data, a struct's fields, and
/// then every other member, each set in sections by visibility. Variants
/// and fields that are one line each are packed, so they print with no
/// blank line between them.
struct Sorted {
    first: [Vec<Entry>; 7],
    data: Sections<6>,
    members: Sections<6>,
}

impl Sorted {
    fn of(krate: &Crate, parts: &BodyParts<'_>) -> Self {
        let refs = &krate.refs;
        let mut first: [Vec<Entry>; 7] = array::from_fn(|_| Vec::new());
        let mut data = Sections::new();
        let mut members = Sections::new();
        let mut private = Vec::new();
        for member in parts.members {
            let group = match &member.kind {
                MemberKind::Type(_) => 0,
                MemberKind::Const { .. } => 1,
                MemberKind::Field(_) => 2,
                MemberKind::Fn(_) if member.kind.is_static_fn() => 4,
                MemberKind::Fn(_) => 5,
                MemberKind::Mark(_) | MemberKind::Unsupported(_) => continue,
            };
            if parts.surface && group == 2 && member.meta.vis != "pub" {
                private.push(member);
                continue;
            }
            let entry = member_entry(krate, member, parts.shown);
            match (parts.unlabeled, group) {
                (true, _) => first[group].push(entry),
                (false, 2) => add(&mut data, label(&member.meta), group, entry),
                (false, _) => add(&mut members, label(&member.meta), group, entry),
            }
        }
        for group in first[..6].iter_mut().chain(members.values_mut().flatten()) {
            sort_entries(group, refs);
        }
        // The data prints as a table where nothing sits above it: fields
        // and variants of one line each follow one another.
        if let Some(variants) = parts.variants {
            first[2] = pack(variants.iter().map(|v| variant_entry(v, refs)).collect());
        }
        for groups in data.values_mut() {
            groups[2] = pack(mem::take(&mut groups[2]));
        }
        if let Some(entry) = special_entry(parts.special, parts.name, refs) {
            add(&mut members, parts.own.clone(), 3, entry);
        }
        if !private.is_empty() {
            let after_pub = (usize::MAX, PRIVATE.to_owned());
            add(&mut data, after_pub, 2, private_fields(&private));
        }
        first[6] = marks(parts);
        Self {
            first,
            data,
            members,
        }
    }

    /// Returns the label of the first section: the data's first, or else
    /// the other members' first. It is the visibility of the first member
    /// the body shows.
    fn first_label(&self) -> Option<&str> {
        let (_, spelling) = self.data.keys().chain(self.members.keys()).next()?;
        Some(spelling)
    }

    /// Joins the parts into the body's lines, the sections opened by their
    /// labels as `labels` says, then the comments with nothing after them,
    /// `dangling`.
    fn join(self, labels: Labels<'_>, dangling: &[Note]) -> Block {
        let mut block = Block::default();
        join_sections(self.first, [self.data, self.members], labels, &mut block);
        let dangling = note_lines(dangling, 4, Marker::DOC);
        if !dangling.is_empty() {
            if !block.lines.is_empty() {
                block.lines.push(Line::default());
            }
            block.lines.extend(dangling);
        }
        block
    }
}

/// Returns a body's macro marks, sorted, then its unsupported lines, as
/// one packed entry each.
fn marks(parts: &BodyParts<'_>) -> Vec<Entry> {
    let mut texts: Vec<&str> = parts.end_marks.iter().map(String::as_str).collect();
    texts.extend(parts.members.iter().filter_map(|m| {
        let MemberKind::Mark(text) = &m.kind else {
            return None;
        };
        Some(text.as_str())
    }));
    texts.sort_by(|a, b| name_order(a, b));
    texts.dedup();
    let marks = pack_marks(
        texts
            .into_iter()
            .map(|text| mark_line("MACRO", text, 4, None)),
    );
    let unsupported = pack_marks(parts.members.iter().filter_map(|member| {
        let MemberKind::Unsupported(kind) = &member.kind else {
            return None;
        };
        Some(mark_line("UNSUPPORTED:", kind, 4, Some(member.loc)))
    }));
    marks.into_iter().chain(unsupported).collect()
}

fn pack_marks(iter: impl Iterator<Item = (Line, Repeat)>) -> Option<Entry> {
    let (lines, repeats): (Vec<Line>, Vec<_>) = iter.unzip();
    (!lines.is_empty()).then(|| Entry {
        name: String::new(),
        lines,
        repeats,
    })
}

/// Builds the special members of a type named `name` as one entry. No blank
/// line separates two members, except around a member with comment lines
/// above it, so a comment stays with its own line.
fn special_entry(specials: &[Special], name: &str, refs: &[TypeRef]) -> Option<Entry> {
    if specials.is_empty() {
        return None;
    }
    let mut sorted: Vec<&Special> = specials.iter().collect();
    let argument = |s: &Special| s.arg.as_ref().map(|a| a.visible(refs)).unwrap_or_default();
    sorted.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| name_order(&argument(a), &argument(b)))
    });
    let mut lines = Vec::new();
    let mut previous: Option<bool> = None;
    for special in sorted {
        let mut member = note_lines(&special.notes, 4, Marker::DOC);
        let commented = !member.is_empty();
        if previous.is_some_and(|was| was || commented) {
            lines.push(Line::default());
        }
        previous = Some(commented);
        member.push(special_line(special, name));
        lines.extend(member);
    }
    Some(Entry {
        name: String::new(),
        lines,
        repeats: Vec::new(),
    })
}

/// Returns one member line, such as `Type() = default;`.
fn special_line(special: &Special, name: &str) -> Line {
    let named = |text: String| Span::Name(text, special.loc);
    let mut spans = match special.kind {
        SpecialKind::Default => vec![named(name.to_owned()), plain("()")],
        SpecialKind::From => {
            let mut spans = vec![named(name.to_owned()), plain("(")];
            spans.extend(special.arg.iter().flat_map(code));
            spans.push(plain(")"));
            spans
        }
        SpecialKind::Drop => vec![named(format!("~{name}")), plain("()")],
    };
    if special.derived {
        spans.extend([plain(" = "), key("default")]);
    }
    line(4, spans)
}

/// Returns a member's entry, with a `reaches` line above it when it reaches
/// less than its visibility gives and its type's note, `shown`, says
/// otherwise.
pub(in crate::html) fn member_entry(
    krate: &Crate,
    member: &Member,
    shown: Option<Access>,
) -> Entry {
    let refs = &krate.refs;
    let attrs_above = matches!(member.kind, MemberKind::Type(_) | MemberKind::Const { .. });
    let (mut lines, repeats) = above(&member.meta, 4, member.loc, attrs_above);
    lines.extend(reaches_line(&member.meta, 4, shown));
    let name = Span::Name(member.name.clone(), member.loc);
    match &member.kind {
        MemberKind::Type(text) => {
            let mut spans = vec![key("using"), plain(" ")];
            let mut rest = code(text);
            if let Some(Span::Code(first)) = rest.first_mut() {
                let split = first
                    .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '#'))
                    .unwrap_or(first.len());
                let after = first.split_off(split);
                let ident = mem::replace(first, after);
                spans.push(Span::Name(ident, member.loc));
            }
            spans.extend(rest);
            lines.push(Line {
                indent: 4,
                spans,
                trailing: member.meta.trailing.clone(),
            });
        }
        MemberKind::Const { ty, value } => {
            let mut spans = vec![
                key("static"),
                plain(" "),
                key("constexpr"),
                plain(" "),
                name,
                plain(": "),
            ];
            spans.extend(code(ty));
            lines.push(const_line(
                spans,
                value.as_deref(),
                4,
                member.meta.trailing.clone(),
                refs,
            ));
        }
        MemberKind::Field(ty) => {
            let mut spans = vec![name, plain(": ")];
            spans.extend(code(ty));
            spans.push(plain(","));
            spans.extend(attributes_end(&member.meta.attrs));
            lines.push(Line {
                indent: 4,
                spans,
                trailing: member.meta.trailing.clone(),
            });
        }
        MemberKind::Fn(sig) => {
            let trailing = member.meta.trailing.clone();
            lines.extend(fn_lines(
                krate,
                sig,
                Span::Fn(sig.name.clone(), member.loc, None),
                trailing,
                4,
                member.kind.is_static_fn(),
                &member.meta.attrs,
            ));
        }
        MemberKind::Mark(_) | MemberKind::Unsupported(_) => {}
    }
    Entry {
        name: member.name.clone(),
        lines,
        repeats,
    }
}

pub(in crate::html) fn variant_entry(variant: &Variant, refs: &[TypeRef]) -> Entry {
    let (mut lines, repeats) = above(&variant.meta, 4, variant.loc, true);
    let name = Span::Name(variant.name.clone(), variant.loc);
    let discriminant = variant
        .discriminant
        .as_ref()
        .map(|d| Span::Code(format!(" = {d}")));
    let trailing = variant.meta.trailing.clone();
    match &variant.fields {
        VariantFields::Unit => {
            let mut spans = vec![name];
            spans.extend(discriminant);
            spans.push(plain(","));
            lines.push(Line {
                indent: 4,
                spans,
                trailing,
            });
        }
        VariantFields::Tuple(fields) if fields.iter().any(|f| !f.meta.notes.is_empty()) => {
            lines.push(line(4, vec![name, plain("(")]));
            let mut fields = param_lines(fields, 8, false);
            let mut last = fields.pop().unwrap_or_default();
            last.spans.push(plain(")"));
            last.spans.extend(discriminant);
            last.spans.push(plain(","));
            last.trailing = trailing;
            lines.extend(fields);
            lines.push(last);
        }
        VariantFields::Tuple(fields) => {
            let mut spans = vec![name, plain("(")];
            for (i, field) in fields.iter().enumerate() {
                if i > 0 {
                    spans.push(plain(", "));
                }
                spans.extend(code(&field.text));
            }
            spans.push(plain(")"));
            spans.extend(discriminant);
            spans.push(plain(","));
            lines.push(Line {
                indent: 4,
                spans,
                trailing,
            });
        }
        VariantFields::Named(fields) => {
            let commented = fields.iter().any(|f| !f.meta.notes.is_empty());
            let one_width = 4
                + span_text(&name, refs).chars().count()
                + 3
                + fields
                    .iter()
                    .map(|f| text_width(&f.text, refs))
                    .sum::<usize>()
                + if fields.len() > 1 {
                    2 * (fields.len() - 1)
                } else {
                    0
                }
                + 2
                + discriminant
                    .as_ref()
                    .map_or(0, |d| span_text(d, refs).chars().count())
                + 1;
            if !commented && one_width <= MAX_WIDTH {
                let mut one = vec![name, plain(" { ")];
                for (i, field) in fields.iter().enumerate() {
                    if i > 0 {
                        one.push(plain(", "));
                    }
                    one.extend(code(&field.text));
                }
                one.push(plain(" }"));
                one.extend(discriminant);
                one.push(plain(","));
                lines.push(Line {
                    indent: 4,
                    spans: one,
                    trailing,
                });
            } else {
                lines.push(line(4, vec![name]));
                lines.push(line(4, vec![plain("{")]));
                lines.extend(packed(fields.iter().map(|field| {
                    let mut field_lines = note_lines(&field.meta.notes, 8, Marker::DOC);
                    let mut spans = code(&field.text);
                    spans.push(plain(","));
                    field_lines.push(line(8, spans));
                    field_lines
                })));
                let mut close = vec![plain("}")];
                close.extend(discriminant);
                close.push(plain(","));
                lines.push(Line {
                    indent: 4,
                    spans: close,
                    trailing,
                });
            }
        }
    }
    Entry {
        name: variant.name.clone(),
        lines,
        repeats,
    }
}

/// Returns the character width of `text` with references resolved against `refs`.
fn text_width(text: &Text, refs: &[TypeRef]) -> usize {
    text.0
        .iter()
        .map(|seg| match seg {
            Seg::Plain(s) => s.chars().count(),
            Seg::Ref(id) => refs[*id].text.chars().count(),
        })
        .sum()
}

/// Returns one line per parameter, comments above each, every line but
/// the last ending in a comma; a tuple field starts with its visibility.
/// Two fields with no comment have no blank line between them. On a public
/// surface, `surface`, a field that is not `pub` prints dim.
fn param_lines(fields: &[Param], indent: usize, surface: bool) -> Vec<Line> {
    packed(fields.iter().enumerate().map(|(i, field)| {
        let mut lines = note_lines(&field.meta.notes, indent, Marker::DOC);
        let mut spans = field_spans(field, surface);
        if i + 1 < fields.len() {
            spans.push(plain(","));
        }
        lines.push(line(indent, spans));
        lines
    }))
}

/// Returns a tuple field: its visibility and its type. On a public
/// surface, `surface`, a field that is not `pub` is a dim run, since a
/// user of the surface cannot name it.
fn field_spans(field: &Param, surface: bool) -> Vec<Span> {
    let mut spans = vis_spans(&field.meta.vis);
    spans.extend(code(&field.text));
    if surface && field.meta.vis != "pub" {
        spans.insert(0, Span::DimOpen);
        spans.push(Span::DimClose);
    }
    spans
}

/// Returns the private fields of a type on a public surface as one entry:
/// each field's name and type on a line of its own, dim, with no comment,
/// `cfg` line, or attribute, and no blank line between two fields. They
/// are there to show what a value holds, not to be read as API.
fn private_fields(fields: &[&Member]) -> Entry {
    let lines = (fields.iter())
        .filter_map(|member| {
            let MemberKind::Field(ty) = &member.kind else {
                return None;
            };
            let mut spans = vec![
                Span::DimOpen,
                Span::Name(member.name.clone(), member.loc),
                plain(": "),
            ];
            spans.extend(code(ty));
            spans.extend([plain(","), Span::DimClose]);
            Some(line(4, spans))
        })
        .collect();
    Entry {
        name: String::new(),
        lines,
        repeats: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::tests::{block_lines, test_crate};

    /// Returns the lines of the declaration `name` in a one-file crate.
    fn block(source: &str, name: &str) -> Vec<String> {
        let krate = test_crate(source);
        let id = krate.decls.iter().position(|d| d.name == name).unwrap();
        block_lines(&krate, &decl_block(&krate, id))
    }

    /// Returns the head of the declaration `name` in a one-file crate: its
    /// lines before the opening brace.
    fn head(source: &str, name: &str) -> Vec<String> {
        block(source, name)
            .into_iter()
            .take_while(|l| l != "{")
            .collect()
    }

    /// `(label, head_only, source, name, expected_joined)`
    const DECL_CASES: &[(&str, bool, &str, &str, &str)] = &[
        (
            "standard traits stay on head line",
            true,
            "pub struct Run;\nimpl std::fmt::Display for Run {}\nimpl std::fmt::Debug for Run {}\n",
            "Run",
            "pub struct Run : Debug, Display",
        ),
        (
            "long entry puts each base on its own line before where clause",
            true,
            "pub trait Named {}\npub struct Holder<T> where T: Copy { pub value: T }\n\
             impl<T> Named for Holder<T> where T: Copy {}\nimpl<T: Copy> std::fmt::Debug for Holder<T> {}\n",
            "Holder",
            "pub struct Holder<T>\n    : Debug\n    , Named\n    where T: Copy",
        ),
        (
            "commented base impl takes its own line under comment",
            false,
            "pub struct Run;\nimpl std::fmt::Display for Run {}\n/// Shows the run\n/// for a log.\n\
             impl std::fmt::Debug for Run {}\nimpl std::fmt::Binary for Run {}\n",
            "Run",
            "pub struct Run\n    : Binary, Display\n      /// Shows the run\n      /// for a log.\n    , Debug",
        ),
        (
            "first base opens list even with comment",
            true,
            "pub trait Named {}\npub struct Run;\n// Shows the run.\nimpl std::fmt::Debug for Run {}\n\
             // Names the run.\nimpl Named for Run {}\n",
            "Run",
            "pub struct Run\n      // Shows the run.\n    : Debug\n      // Names the run.\n    , Named",
        ),
        (
            "inherent impl comments open body",
            false,
            "pub struct Run;\n// Starting.\nimpl Run { pub fn start(&self) {} }\n\
             // Stopping.\nimpl Run { pub fn halt(&self) {} }\n",
            "Run",
            "pub struct Run\n{\n    // Stopping.\n\n    // Starting.\n\n    halt()\n\n    start()\n}",
        ),
        (
            "struct with first pub member drops initial pub label",
            false,
            "pub struct Point { hidden: u8, pub x: i32 }\n\
             impl Point { fn check(&self) {} pub fn new() -> Self { todo!() } }\n",
            "Point",
            "pub struct Point\n{\n    x: i32,\n\npub(self):\n    hidden: u8,\n\npub:\n    static new() -> Self\n\npub(self):\n    check()\n}",
        ),
        (
            "all-public struct prints no visibility labels",
            false,
            "pub struct Plain { pub x: i32 }\nimpl Plain { pub fn get(&self) -> i32 { self.x } }\n",
            "Plain",
            "pub struct Plain\n{\n    x: i32,\n\n    get() -> i32\n}",
        ),
        (
            "unit struct stays struct",
            false,
            "pub struct Unit;\n",
            "Unit",
            "pub struct Unit",
        ),
        (
            "struct with private first member becomes class",
            false,
            "pub struct Counter { count: u32 }\nimpl Counter { pub fn count(&self) -> u32 { self.count } }\n",
            "Counter",
            "pub class Counter\n{\n    count: u32,\n\npub:\n    count() -> u32\n}",
        ),
        (
            "struct starting with pub(crate) member becomes class keeping label",
            false,
            "pub struct Gauge;\nimpl Gauge { pub(crate) fn level(&self) -> u8 { 0 } fn private_level(&self) -> u8 { 0 } }\n",
            "Gauge",
            "pub class Gauge\n{\npub(crate):\n    level() -> u8\n\npub(self):\n    private_level() -> u8\n}",
        ),
        (
            "tuple struct with private first field becomes class",
            false,
            "pub struct Id(i64);\nimpl Id { pub fn get(self) -> i64 { self.0 } }\n",
            "Id",
            "pub class Id(i64)\n{\npub:\n    get(self) -> i64\n}",
        ),
        (
            "tuple struct with pub first field stays struct",
            false,
            "pub struct Pair(pub u8, u16);\nimpl Pair { pub fn first(&self) -> u8 { self.0 } }\n",
            "Pair",
            "pub struct Pair(pub u8, u16)\n{\n    first() -> u8\n}",
        ),
        (
            "tuple struct with pub(crate) first field becomes class",
            true,
            "pub struct Scoped(pub(crate) u8, pub u16);\n",
            "Scoped",
            "pub class Scoped(pub(crate) u8, pub u16)",
        ),
        (
            "enum keeps keyword and prints pub label for methods",
            false,
            "pub enum Mode { On }\nimpl Mode { pub fn is_on(&self) -> bool { true } }\n",
            "Mode",
            "pub enum Mode\n{\n    On,\n\npub:\n    is_on() -> bool\n}",
        ),
        (
            "union keeps keyword and shares pub label across fields and methods",
            false,
            "pub union Bits { pub word: u32 }\nimpl Bits { pub fn zero() -> Self { Bits { word: 0 } } }\n",
            "Bits",
            "pub union Bits\n{\npub:\n    word: u32,\n\n    static zero() -> Self\n}",
        ),
        (
            "trait keeps keyword and prints methods without visibility label",
            false,
            "pub trait Speak { fn say(&self); }\n",
            "Speak",
            "pub trait Speak\n{\n    say()\n}",
        ),
        (
            "type whose only body is an inherent impl comment opens body",
            false,
            "pub struct Run;\n// Nothing yet.\nimpl Run {}\n",
            "Run",
            "pub struct Run\n{\n    // Nothing yet.\n}",
        ),
    ];

    #[test]
    fn declaration_heads_and_blocks_follow_layout_rules() {
        for &(label, head_only, source, name, expected) in DECL_CASES {
            let actual = if head_only {
                head(source, name)
            } else {
                block(source, name)
            };
            assert_eq!(actual.join("\n"), expected, "{label}");
        }
    }

    #[test]
    fn a_short_list_past_the_width_wraps_with_a_leading_comma() {
        let traits = [
            "Binary", "Debug", "Display", "LowerExp", "LowerHex", "Octal", "Pointer", "UpperExp",
            "UpperHex", "Write",
        ];
        let mut source = String::from("pub struct Wide;\n");
        for name in traits {
            source.push_str("impl std::fmt::");
            source.push_str(name);
            source.push_str(" for Wide {}\n");
        }
        let lines = head(&source, "Wide");
        assert_eq!(
            lines,
            [
                "pub struct Wide",
                "    : Binary, Debug, Display, LowerExp, LowerHex, Octal, Pointer, UpperExp",
                "    , UpperHex, Write"
            ]
        );
        assert!(lines.iter().all(|l| l.chars().count() <= MAX_WIDTH));
    }

    #[test]
    fn a_tuple_struct_with_commented_fields_keeps_its_where_clause() {
        let source = "pub struct Pair<T>(\n    /// The first.\n    pub T,\n    pub T,\n)\n\
                      where\n    T: Copy;\n";
        let lines = head(source, "Pair");
        assert!(
            lines.last().unwrap().ends_with("where T: Copy"),
            "{lines:?}"
        );
    }
}
