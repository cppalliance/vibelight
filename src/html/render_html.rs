//! Prints the document as one page of the HTML file, with every type
//! linked: the sidebar and the page's content, which the file holds packed
//! (see `browse`). A code block prints its leading doc lines as prose, then
//! its code lines, each run of member comment lines in its own box, with a
//! code span for each matched pair of backticks, a link for each type name,
//! and a link to the source line for each member name.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::slice;

use crate::html::document::{Document, Inline, Item, Link, Node};
use crate::html::layout::{Block, Line, Marker, Span, is_label, is_open, span_text};
use crate::model::{CrossRef, Loc, Reach, TypeRef, ValueRef};
use crate::stamp;

/// The least indentation a comment line needs to be the comment of a member,
/// or of a base's impl, and so go in a box: a comment at indent 0 states the
/// type's own contract, such as `// internal`, and stays visible.
const MEMBER_COMMENT_INDENT: usize = 4;

/// The box's left and right padding, which its margin subtracts so the
/// comment's text starts on the member's column. It matches the `padding` in
/// the box's rule in `render_style`.
const BOX_PADDING: &str = ".9rem";

/// A page of the run that other pages link into: its file name, the anchor
/// id of each of its declarations, and the id of each of its functions,
/// constants, and statics.
#[derive(Debug, Clone)]
pub(crate) struct Anchors {
    pub(crate) file: String,
    pub(crate) ids: Vec<String>,
    pub(crate) values: BTreeMap<ValueRef, String>,
}

/// Renders the page's content, with `stamp` at the top of `<main>`. Member
/// names link to their source lines when `member_links` is given, and a name
/// that reaches another crate of the run links into that crate's page in
/// `run`.
pub(crate) fn fragment(
    doc: &Document,
    member_links: Option<&dyn Fn(Loc) -> String>,
    run: &[Anchors],
    stamp: &str,
) -> String {
    let page = Page {
        doc,
        member_links,
        run,
        foreign: None,
        ids: true,
        api: None,
    };
    let mut out = String::from("<nav>\n");
    page.list(&mut out, &doc.contents, "");
    if !doc.symbols.is_empty() {
        out.push_str("<hr>\n");
        page.list(&mut out, &doc.symbols, "modules");
    }
    out.push_str("</nav>\n<main>\n");
    page.head(&mut out, stamp);
    let _ = writeln!(
        out,
        "<p class=\"kill\"><b class=\"m\">MACROS:</b> {}</p>",
        escape(&doc.kill_summary)
    );
    if !doc.kill.is_empty() {
        page.list(&mut out, &doc.kill, "kill");
    }
    for node in &doc.sections {
        page.node(&mut out, node);
    }
    out.push_str("</main>\n");
    out
}

/// One page's renderer: its document, its member links, and the other pages
/// of the run.
pub(crate) struct Page<'a> {
    pub(crate) doc: &'a Document,
    pub(crate) member_links: Option<&'a dyn Fn(Loc) -> String>,
    pub(crate) run: &'a [Anchors],
    /// The file of the document's own page when another page shows its
    /// blocks, as a facade's page does: a link inside the document then
    /// goes to that file.
    pub(crate) foreign: Option<&'a str>,
    /// Whether names take their ids, which a facade's page puts on its
    /// headings instead.
    pub(crate) ids: bool,
    /// On a facade's page, the headings of what the page shows, with the
    /// index of the document's own target: a link to an item the page
    /// shows goes to its heading.
    pub(crate) api: Option<(&'a ApiIds, usize)>,
}

/// The heading id of each item of the run that a facade's page shows, by
/// the index of the target that defines it and the item.
pub(crate) type ApiIds = BTreeMap<(usize, Reach), String>;

impl Page<'_> {
    /// Writes the top of the page: the stamp, the title, and the crate docs.
    /// The overview holds the legend, once for every page.
    fn head(&self, out: &mut String, stamp: &str) {
        let _ = writeln!(out, "{}", stamp::html_paragraph(stamp));
        let _ = writeln!(
            out,
            "<h1 id=\"{}\">{}</h1>",
            attr(&self.doc.id),
            escape(&self.doc.title)
        );
        if let Some(docs) = &self.doc.crate_docs {
            self.crate_docs(out, docs);
        }
    }

    /// Writes one node of the page's sections.
    fn node(&self, out: &mut String, node: &Node) {
        match node {
            Node::Heading {
                level,
                id,
                crumb,
                text,
            } => {
                let _ = write!(out, "<h{level} id=\"{}\">", attr(id));
                if !crumb.is_empty() {
                    let _ = write!(out, "<span class=\"dim\">{}</span>", escape(crumb));
                }
                let _ = writeln!(out, "{}</h{level}>", escape(text));
            }
            Node::Note { class, text } => {
                let _ = writeln!(out, "<p class=\"{class}\">{}</p>", escape(text));
            }
            Node::Line { class, inlines } => {
                let _ = write!(out, "<p class=\"{class}\">");
                self.inlines(out, inlines);
                out.push_str("</p>\n");
            }
            Node::Code(block) => self.pre(out, block),
            Node::Source(links) => {
                out.push_str("<p class=\"source\">Source: ");
                for (i, source) in links.iter().enumerate() {
                    if i == 1 {
                        out.push_str(", impl ");
                    } else if i > 1 {
                        out.push_str(", ");
                    }
                    write_source_link(out, &source.link);
                    if !source.members.is_empty() {
                        out.push_str(" (");
                        for (j, member) in source.members.iter().enumerate() {
                            if j > 0 {
                                out.push_str(", ");
                            }
                            out.push_str(&escape(member));
                        }
                        out.push(')');
                    }
                    if let Some(via) = &source.via {
                        let _ = write!(out, " written by <code>{}</code>", escape(via));
                    }
                }
                out.push_str("</p>\n");
            }
            Node::Mark {
                label,
                text,
                source,
                id,
            } => {
                match id {
                    Some(id) => {
                        let _ = write!(out, "<p class=\"mark\" id=\"{}\">", attr(id));
                    }
                    None => out.push_str("<p class=\"mark\">"),
                }
                let _ = write!(out, "<b class=\"m\">{}</b> {}", escape(label), escape(text));
                if let Some(link) = source {
                    out.push_str(" <span class=\"src\">(source: ");
                    write_source_link(out, link);
                    out.push_str(")</span>");
                }
                out.push_str("</p>\n");
            }
            Node::List { class, items } => self.list(out, items, class),
        }
    }

    /// Writes the crate's own docs as prose, which introduces the page.
    pub(crate) fn crate_docs(&self, out: &mut String, block: &Block) {
        let doc = leading_doc(&block.lines);
        if doc == 0 {
            return;
        }
        self.prose(out, &block.lines[..doc], true);
    }

    fn list(&self, out: &mut String, items: &[Item], class: &str) {
        if class.is_empty() {
            out.push_str("<ul>\n");
        } else {
            let _ = writeln!(out, "<ul class=\"{class}\">");
        }
        for item in items {
            out.push_str("<li>");
            self.inlines(out, &item.inlines);
            if item.children.is_empty() {
                out.push_str("</li>\n");
            } else {
                out.push('\n');
                self.list(out, &item.children, "");
                out.push_str("</li>\n");
            }
        }
        out.push_str("</ul>\n");
    }

    fn inlines(&self, out: &mut String, inlines: &[Inline]) {
        for inline in inlines {
            match inline {
                Inline::Text(text) => out.push_str(&escape(text)),
                Inline::Bold(text) => {
                    let _ = write!(out, "<b class=\"m\">{}</b>", escape(text));
                }
                Inline::Dim(text) => {
                    let _ = write!(out, "<span class=\"dim\">{}</span>", escape(text));
                }
                Inline::Code(spans) => {
                    out.push_str("<code>");
                    self.spans(out, spans, false);
                    out.push_str("</code>");
                }
                Inline::Anchor { text, id, strong } => {
                    let (open, close) = if *strong { ("<b>", "</b>") } else { ("", "") };
                    let text = escape(text);
                    let _ = write!(out, "<a href=\"#{}\">{open}{text}{close}</a>", attr(id));
                }
                Inline::Cross { text, to } => self.cross(out, text, *to),
                Inline::Kill {
                    text,
                    heading_id,
                    mark,
                } => {
                    let target = mark.as_ref().unwrap_or(heading_id);
                    let _ = write!(out, "<a href=\"#{}\">{}</a>", attr(target), escape(text));
                }
                Inline::Source(links) => {
                    out.push_str(" <span class=\"src\">(source: ");
                    for (i, link) in links.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        write_source_link(out, link);
                    }
                    out.push_str(")</span>");
                }
                Inline::Break => out.push_str("<br>"),
            }
        }
    }

    pub(crate) fn pre(&self, out: &mut String, block: &Block) {
        let doc = leading_doc(&block.lines);
        if doc > 0 {
            // The prose path uses the same tick scan as a code line, so a
            // backticked name in a doc comment prints in the code font.
            self.prose(out, &block.lines[..doc], false);
        }
        let rest = &block.lines[doc..];
        if rest.is_empty() {
            return;
        }
        out.push_str("<pre><code>");
        self.code_lines(out, rest);
        out.push_str("</code></pre>\n");
    }

    /// Writes `lines` as prose: paragraphs, bullets, subheadings, and fenced
    /// code. The lines arrive as [`Span`]s so type names inside comments still
    /// link. When `strip_fence_markers` is set, comment markers inside fenced
    /// code are omitted.
    fn prose(&self, out: &mut String, lines: &[Line], strip_fence_markers: bool) {
        let refs = &self.doc.refs;
        let mut paragraph: Vec<Vec<Span>> = Vec::new();
        let mut bullets: Vec<Vec<Vec<Span>>> = Vec::new();
        let mut fence: Option<(char, usize)> = None;
        let mut in_bullet = false;
        out.push_str("<div class=\"doc\">\n");

        for line in lines {
            let text = plain_text(line, refs);
            let trimmed = text.trim();

            if let Some(mark) = fence {
                if closes(trimmed, mark) {
                    out.push_str("</code></pre>\n");
                    fence = None;
                } else {
                    self.ticked(out, &line.spans, strip_fence_markers);
                    out.push('\n');
                }
                continue;
            }

            if let Some(opening) = fence_open(trimmed) {
                self.flush_prose(out, &mut paragraph, &mut bullets);
                in_bullet = false;
                out.push_str("<pre><code>");
                fence = Some(opening);
                continue;
            }

            if trimmed.is_empty() {
                self.flush_prose(out, &mut paragraph, &mut bullets);
                in_bullet = false;
                continue;
            }

            if let Some(words) = trimmed
                .strip_prefix("## ")
                .or_else(|| trimmed.strip_prefix("# "))
            {
                self.flush_prose(out, &mut paragraph, &mut bullets);
                in_bullet = false;
                subheading(out, words);
                continue;
            }

            let lead = text.chars().count() - text.trim_start().chars().count();
            let bullet = trimmed.starts_with("- ") || trimmed.starts_with("* ");
            let mut left = if bullet { lead + 2 } else { lead };
            let mut body: Vec<Span> = Vec::new();
            for span in &line.spans {
                match span {
                    Span::Marker(_) => {}
                    Span::DocRef(_) | Span::Ref(_) => {
                        if left == 0 {
                            body.push(span.clone());
                        }
                    }
                    other => {
                        let text = span_text(other, refs);
                        let count = text.chars().count();
                        if left >= count {
                            left -= count;
                            continue;
                        }
                        let kept: String = text.chars().skip(left).collect();
                        left = 0;
                        if !kept.is_empty() {
                            body.push(Span::Comment(kept));
                        }
                    }
                }
            }
            if bullet {
                self.flush_paragraph(out, &mut paragraph);
                bullets.push(vec![body]);
                in_bullet = true;
                continue;
            }
            if in_bullet {
                if let Some(last) = bullets.last_mut() {
                    last.push(body);
                    continue;
                }
            }
            paragraph.push(body);
        }

        self.flush_prose(out, &mut paragraph, &mut bullets);
        if fence.is_some() {
            out.push_str("</code></pre>\n");
        }
        out.push_str("</div>\n");
    }

    /// Ends a paragraph and a bullet list.
    fn flush_prose(
        &self,
        out: &mut String,
        paragraph: &mut Vec<Vec<Span>>,
        bullets: &mut Vec<Vec<Vec<Span>>>,
    ) {
        self.flush_paragraph(out, paragraph);
        self.flush_bullets(out, bullets);
    }

    /// Writes the paragraph being built, if any.
    fn flush_paragraph(&self, out: &mut String, paragraph: &mut Vec<Vec<Span>>) {
        if paragraph.is_empty() {
            return;
        }
        out.push_str("<p>");
        for (index, line) in paragraph.drain(..).enumerate() {
            if index > 0 {
                out.push(' ');
            }
            self.ticked(out, &line, false);
        }
        out.push_str("</p>\n");
    }

    /// Writes the bullet list being built, if any.
    fn flush_bullets(&self, out: &mut String, bullets: &mut Vec<Vec<Vec<Span>>>) {
        if bullets.is_empty() {
            return;
        }
        out.push_str("<ul>\n");
        for bullet in bullets.drain(..) {
            out.push_str("<li>");
            for (index, line) in bullet.iter().enumerate() {
                if index > 0 {
                    out.push(' ');
                }
                self.ticked(out, line, false);
            }
            out.push_str("</li>\n");
        }
        out.push_str("</ul>\n");
    }

    /// Writes a block's code lines, each run of member comment lines in its
    /// own box.
    ///
    /// A blank line is never written into the flow as its own text. The one
    /// the layout puts between members becomes a gap, an empty block as tall
    /// as the blank line. A gap before a comment box is empty, since the
    /// box's own margin already spaces it. A newline is written before a box
    /// and never after it, because a box is a block and ends its own line.
    ///
    /// A box right under a section's label, such as `pub:`, or right under
    /// the brace that opens a body, is the comment of the first member
    /// there. The layout puts no blank line there, so that box has the
    /// class that takes the space above it away, and the comment sits on
    /// the line after the label or the brace.
    fn code_lines(&self, out: &mut String, lines: &[Line]) {
        let mut first = true;
        let mut open_box = false;
        // True once a box closed: the block ended that line, so the next line
        // needs no newline of its own.
        let mut after_box = false;
        // Blank lines seen since the last line written.
        let mut blanks = 0usize;
        // True while the last line written is a section's label or the
        // brace that opens a body.
        let mut under_label = false;
        for line in lines {
            let blank = line.spans.is_empty() && line.trailing.is_none();
            let boxed = !blank
                && line.indent >= MEMBER_COMMENT_INDENT
                && matches!(line.spans.first(), Some(Span::Marker(_)));
            if boxed {
                if open_box {
                    // Inside a box the lines are one text run, so a newline
                    // joins them, and the box's `white-space: normal` turns
                    // that newline, and any blank comment line, into one
                    // space: the comment reflows as one paragraph.
                    out.push('\n');
                } else {
                    if !first && !after_box {
                        out.push('\n');
                    }
                    gaps(out, blanks, "gap gap-box");
                    // The box's left edge sits one padding-width left of the
                    // member's column, so the comment's text starts exactly
                    // where the declaration's text does. `ch` is the code
                    // font's own character width, which is the unit the
                    // layout indents in, so the box names the code font and
                    // never the page's proportional one.
                    let class = if under_label && blanks == 0 {
                        "mc first"
                    } else {
                        "mc"
                    };
                    let _ = write!(
                        out,
                        "<div class=\"{class}\" style=\"margin-left:calc({}ch - {})\">",
                        line.indent, BOX_PADDING
                    );
                    open_box = true;
                }
                let mut started = false;
                let mut trimmed: Vec<Span> = Vec::with_capacity(line.spans.len());
                for span in &line.spans {
                    if started {
                        trimmed.push(span.clone());
                        continue;
                    }
                    match span {
                        Span::Marker(_) => {}
                        Span::Comment(text) => match text.trim_start() {
                            "" => {}
                            rest => {
                                started = true;
                                trimmed.push(Span::Comment(rest.to_owned()));
                            }
                        },
                        Span::Key(_)
                        | Span::Code(_)
                        | Span::Ref(_)
                        | Span::Dim(_)
                        | Span::DocRef(_)
                        | Span::Label(_)
                        | Span::Name(..)
                        | Span::Value(..)
                        | Span::Fn(..)
                        | Span::DimOpen
                        | Span::DimClose => {
                            started = true;
                            trimmed.push(span.clone());
                        }
                    }
                }
                // A `cfg` line is a condition and a `# Errors` line is a heading, so
                // neither runs into the prose: each keeps its own line inside the
                // reflowed paragraph.
                let cfg =
                    matches!(line.spans.first(), Some(Span::Marker(m)) if *m == Marker::CFG.spaced);
                let heading =
                    matches!(trimmed.first(), Some(Span::Comment(text)) if is_heading(text));
                let class = if cfg {
                    "cfg"
                } else if heading {
                    "sec"
                } else {
                    ""
                };
                if !class.is_empty() {
                    let _ = write!(out, "<span class=\"{class}\">");
                }
                self.ticked(out, &trimmed, false);
                if !class.is_empty() {
                    out.push_str("</span>");
                }
                blanks = 0;
                after_box = false;
                under_label = false;
                first = false;
                continue;
            }
            if open_box {
                out.push_str("</div>");
                open_box = false;
                after_box = true;
            }
            if blank {
                blanks += 1;
                continue;
            }
            if !first && !after_box {
                out.push('\n');
            }
            gaps(out, blanks, "gap");
            blanks = 0;
            after_box = false;
            under_label = is_label(line) || is_open(line);
            self.line(out, line);
            first = false;
        }
        if open_box {
            out.push_str("</div>");
        }
    }

    /// Writes one line of a block: its indent, its spans, and its trailing
    /// comment.
    pub(crate) fn line(&self, out: &mut String, line: &Line) {
        if !line.spans.is_empty() {
            for _ in 0..line.indent {
                out.push(' ');
            }
        }
        // The marker's own text carried the space between it and the
        // comment, and the marker is not printed, so that one space is added
        // back here.
        if let Some(Span::Marker(marker)) = line.spans.first() {
            if marker.ends_with(' ') {
                out.push(' ');
            }
        }
        self.ticked(out, &line.spans, false);
        if let Some(trailing) = &line.trailing {
            let _ = write!(out, " <span class=\"c\">{}</span>", escape(trailing));
        }
    }

    /// Writes a line's spans, turning each matched pair of backticks in a
    /// comment into a code span. A run of ticks opens one only when none is
    /// open, and closes it only when its length equals the open run's, as a
    /// code span in a doc comment does. A line with no comment spans takes
    /// the plain path.
    fn ticked(&self, out: &mut String, spans: &[Span], strip_markers: bool) {
        if !spans
            .iter()
            .any(|span| matches!(span, Span::Comment(_) | Span::DocRef(_)))
        {
            self.spans(out, spans, strip_markers);
            return;
        }
        let mut open: Option<usize> = None;
        let mut buf = String::new();
        for span in spans {
            match span {
                Span::Marker(_) if strip_markers => {}
                Span::Marker(marker) => Self::piece(out, false, &escape(marker_word(marker))),
                Span::Comment(text) => {
                    let mut rest = text.as_str();
                    while let Some(at) = rest.find('`') {
                        let run = rest[at..].chars().take_while(|&c| c == '`').count();
                        Self::piece(out, open.is_some(), &escape(&rest[..at]));
                        match open {
                            None => open = Some(run),
                            Some(length) if length == run => open = None,
                            Some(_) => {
                                out.push_str("<code>");
                                for _ in 0..run {
                                    out.push('`');
                                }
                                out.push_str("</code>");
                            }
                        }
                        rest = &rest[at + run..];
                    }
                    Self::piece(out, open.is_some(), &escape(rest));
                }
                other => {
                    buf.clear();
                    self.spans(&mut buf, slice::from_ref(other), strip_markers);
                    Self::piece(out, open.is_some(), &buf);
                }
            }
        }
    }

    /// Writes one piece of a comment line, inside a code span when `code` is
    /// set and inside the comment color otherwise.
    fn piece(out: &mut String, code: bool, html: &str) {
        if html.is_empty() {
            return;
        }
        if code {
            let _ = write!(out, "<code>{html}</code>");
        } else {
            let _ = write!(out, "<span class=\"c\">{html}</span>");
        }
    }

    /// Writes a run of spans a span at a time, each comment run wrapped in
    /// the comment color.
    fn spans(&self, out: &mut String, spans: &[Span], strip_markers: bool) {
        let mut in_comment = false;
        // True inside a dim run, where a type name links only to a heading
        // of the page.
        let mut dim = false;
        for span in spans {
            if strip_markers && matches!(span, Span::Marker(_)) {
                continue;
            }
            let comment = matches!(span, Span::Comment(_) | Span::DocRef(_));
            if comment && !in_comment {
                out.push_str("<span class=\"c\">");
            } else if !comment && in_comment {
                out.push_str("</span>");
            }
            in_comment = comment;
            match span {
                Span::Key(text) => {
                    let _ = write!(out, "<span class=\"k\">{}</span>", escape(text));
                }
                Span::Marker(marker) => {
                    let word = marker_word(marker);
                    if !word.is_empty() {
                        let _ = write!(out, "<span class=\"c\">{}</span>", escape(word));
                    }
                }
                Span::Dim(text) => {
                    let _ = write!(out, "<span class=\"dim\">{}</span>", escape(text));
                }
                Span::Code(text) | Span::Comment(text) => out.push_str(&escape(text)),
                Span::DimOpen => {
                    dim = true;
                    out.push_str("<span class=\"dim\">");
                }
                Span::DimClose => {
                    dim = false;
                    out.push_str("</span>");
                }
                Span::Ref(id) if dim => self.quiet_reference(out, *id),
                Span::Ref(id) | Span::DocRef(id) => {
                    let reference = &self.doc.refs[*id];
                    let reach = local_reach(reference);
                    if let (Some(reach), Some((_, own))) = (reach, self.api) {
                        if self.api_link(out, &reference.text, own, reach) {
                            continue;
                        }
                    }
                    // Public pages have their own set of reachable anchors. A
                    // reference into a private type must stay plain text.
                    let (decls, values) = self
                        .api
                        .and_then(|(_, own)| self.run.get(own))
                        .map_or((&self.doc.decl_ids, &self.doc.value_ids), |page| {
                            (&page.ids, &page.values)
                        });
                    let local = match reach {
                        Some(Reach::Decl(target)) => decls.get(target),
                        Some(Reach::Value(value)) => values.get(&value),
                        None => None,
                    };
                    match (local, reference.foreign) {
                        (Some(href), _) if href.is_empty() => {
                            out.push_str(&escape(&reference.text));
                        }
                        (Some(href), _) => match self.foreign {
                            Some(file) => {
                                let _ = write!(
                                    out,
                                    "<a class=\"cross\" href=\"{}#{}\">{}</a>",
                                    attr(file),
                                    attr(href),
                                    escape(&reference.text)
                                );
                            }
                            None => {
                                let _ = write!(
                                    out,
                                    "<a href=\"#{}\">{}</a>",
                                    attr(href),
                                    escape(&reference.text)
                                );
                            }
                        },
                        (None, Some(to)) => self.cross(out, &reference.text, to),
                        (None, None) => out.push_str(&escape(&reference.text)),
                    }
                }
                Span::Label(label) => {
                    let _ = write!(out, "<b class=\"m\">{}</b>", escape(label));
                }
                Span::Name(text, loc) => self.name(out, text, *loc, None),
                Span::Value(text, loc, value) => {
                    let id =
                        (self.doc.value_ids.get(value).map(String::as_str)).filter(|_| self.ids);
                    self.name(out, text, *loc, id);
                }
                Span::Fn(text, loc, id) => self.name(out, text, *loc, id.as_deref()),
            }
        }
        if in_comment {
            out.push_str("</span>");
        }
    }

    /// Writes a member or item name: a link to its source line when links
    /// are on, otherwise a span, with its id when it has one.
    fn name(&self, out: &mut String, text: &str, loc: Loc, id: Option<&str>) {
        let id = id.filter(|id| !id.is_empty());
        let tag = if let Some(link) = self.member_links {
            let _ = write!(out, "<a class=\"src\" href=\"{}\"", attr(&link(loc)));
            "a"
        } else {
            out.push_str("<span class=\"src\"");
            "span"
        };
        if let Some(id) = id {
            let _ = write!(out, " id=\"{}\"", attr(id));
        }
        let _ = write!(out, ">{}</{tag}>", escape(text));
    }

    /// Writes a type name of a dim run, as the private data of a facade's
    /// page holds: a link to the item's heading when the page shows the
    /// item, and plain text otherwise, since a user of the facade can name
    /// nothing else.
    fn quiet_reference(&self, out: &mut String, id: usize) {
        let reference = &self.doc.refs[id];
        let linked = match (local_reach(reference), self.api, reference.foreign) {
            (Some(reach), Some((_, krate)), _) => self.api_link(out, &reference.text, krate, reach),
            (None, _, Some(to)) => self.api_link(out, &reference.text, to.krate, to.reach),
            _ => false,
        };
        if !linked {
            out.push_str(&escape(&reference.text));
        }
    }

    /// Writes `text` as a link to the heading of an item a facade's page
    /// shows, when this is that page and it shows the item, and says
    /// whether it did.
    fn api_link(&self, out: &mut String, text: &str, krate: usize, reach: Reach) -> bool {
        let Some(id) = self.api.and_then(|(api, _)| api.get(&(krate, reach))) else {
            return false;
        };
        let _ = write!(out, "<a href=\"#{}\">{}</a>", attr(id), escape(text));
        true
    }

    /// Writes `text` as a link into the page of the other crate of the run
    /// that holds `to`, or as plain text when the run holds no page or
    /// anchor for it.
    fn cross(&self, out: &mut String, text: &str, to: CrossRef) {
        if self.api_link(out, text, to.krate, to.reach) {
            return;
        }
        let target = self.run.get(to.krate).and_then(|page| {
            let anchor = match to.reach {
                Reach::Decl(decl) => page.ids.get(decl)?,
                Reach::Value(value) => page.values.get(&value)?,
            };
            (!anchor.is_empty()).then_some((&page.file, anchor))
        });
        match target {
            Some((file, anchor)) => {
                let _ = write!(
                    out,
                    "<a class=\"cross\" href=\"{}#{}\">{}</a>",
                    attr(file),
                    attr(anchor),
                    escape(text)
                );
            }
            None => out.push_str(&escape(text)),
        }
    }
}

/// Returns the local item a reference resolves to, if any.
fn local_reach(reference: &TypeRef) -> Option<Reach> {
    match (reference.decl(), reference.value()) {
        (Some(target), _) => Some(Reach::Decl(target)),
        (None, Some(value)) => Some(Reach::Value(value)),
        (None, None) => None,
    }
}

/// Writes a markdown heading as the page's smallest heading.
fn subheading(out: &mut String, words: &str) {
    out.push_str("<h4>");
    out.push_str(&escape(words.trim()));
    out.push_str("</h4>\n");
}

/// Returns a line's printed text with its markers dropped, which is what
/// decides how the line classifies.
fn plain_text(line: &Line, refs: &[TypeRef]) -> String {
    line.spans
        .iter()
        .filter(|span| !matches!(span, Span::Marker(_)))
        .map(|span| span_text(span, refs))
        .collect()
}

/// Tells whether a line closes the fence `(mark, count)`.
fn closes(trimmed: &str, (mark, count): (char, usize)) -> bool {
    !trimmed.is_empty() && trimmed.chars().all(|c| c == mark) && trimmed.len() >= count
}

/// Returns the fence a line opens, when it opens one: three or more
/// backticks or tildes and nothing after them.
fn fence_open(trimmed: &str) -> Option<(char, usize)> {
    let mark = trimmed.chars().next().filter(|&c| c == '`' || c == '~')?;
    let count = trimmed.chars().take_while(|&c| c == mark).count();
    (count >= 3 && trimmed[count..].trim().is_empty()).then_some((mark, count))
}

/// Returns the word a comment marker carries, which the page prints:
/// `cfg: ` for `// cfg: `, and nothing for the bare `//`, `///`, and `//!`,
/// whose slashes the page leaves out.
fn marker_word(marker: &str) -> &str {
    marker.trim_start_matches(['/', '!']).trim_start()
}

fn write_source_link(out: &mut String, link: &Link) {
    let _ = write!(
        out,
        "<a href=\"{}\">{}</a>",
        attr(&link.target),
        escape(&link.text)
    );
}

/// Escapes text for HTML content.
pub(crate) fn escape(text: &str) -> Cow<'_, str> {
    if !text.bytes().any(|b| matches!(b, b'&' | b'<' | b'>')) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// Escapes text for an attribute value in double quotes.
pub(crate) fn attr(text: &str) -> Cow<'_, str> {
    if !text.bytes().any(|b| matches!(b, b'&' | b'<' | b'>' | b'"')) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// Tells whether a comment line is a heading such as `# Errors`: one to six
/// `#` and then a space.
fn is_heading(text: &str) -> bool {
    let rest = text.trim_start_matches('#');
    let hashes = text.len() - rest.len();
    (1..=6).contains(&hashes) && rest.starts_with(' ')
}

/// Writes `count` gaps of one class: the empty blocks that stand for the
/// blank lines of a block, so the style sheet sets their height.
fn gaps(out: &mut String, count: usize, class: &str) {
    for _ in 0..count {
        let _ = write!(out, "<span class=\"{class}\"></span>");
    }
}

/// Returns how many of a block's leading lines are doc comment lines, the
/// run the page renders as prose. A block that opens with anything else, a
/// mark or code, has no prose run.
fn leading_doc(lines: &[Line]) -> usize {
    lines
        .iter()
        .take_while(|line| {
            matches!(
                line.spans.first(),
                Some(Span::Marker(mark)) if mark.starts_with("///") || mark.starts_with("//!")
            )
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::layout::{Entry, Labels, Sections, add, join_sections, plain};
    use crate::html::render_style::STYLE;
    use crate::model::Res;

    #[test]
    fn escapes_markup() {
        assert_eq!(escape("Vec<&'a T>"), "Vec&lt;&amp;'a T&gt;");
        assert_eq!(attr("a\"b"), "a&quot;b");
    }

    #[test]
    fn a_heading_escapes_markup() {
        let mut out = String::new();
        subheading(&mut out, " Vec<&T> ");
        assert_eq!(out, "<h4>Vec&lt;&amp;T&gt;</h4>\n");
    }

    #[test]
    fn style_padding_matches_box_padding() {
        assert!(STYLE.contains(&format!("padding:.2rem {BOX_PADDING} 0")));
    }

    /// Renders code lines on a page that has nothing to link to.
    fn code(lines: &[Line]) -> String {
        let doc = Document::default();
        let page = Page {
            doc: &doc,
            member_links: None,
            run: &[],
            foreign: None,
            ids: true,
            api: None,
        };
        let mut out = String::new();
        page.code_lines(&mut out, lines);
        out
    }

    /// Returns a member's comment box as the page writes it.
    fn boxed(class: &str, doc: &str) -> String {
        format!(
            "<div class=\"{class}\" style=\"margin-left:calc(4ch - {BOX_PADDING})\">\
             <span class=\"c\">{doc}</span></div>"
        )
    }

    #[test]
    fn a_comment_box_right_under_a_label_takes_no_space_above_it() {
        let member = |doc: &str, text: &str| Entry {
            name: text.to_owned(),
            lines: vec![
                Line {
                    indent: 4,
                    spans: vec![
                        Span::Marker(Marker::DOC.spaced),
                        Span::Comment(doc.to_owned()),
                    ],
                    trailing: None,
                },
                Line {
                    indent: 4,
                    spans: vec![plain(text)],
                    trailing: None,
                },
            ],
            repeats: Vec::new(),
        };
        let label = (0, "pub".to_owned());
        let mut sections = Sections::<1>::new();
        add(
            &mut sections,
            label.clone(),
            0,
            member("The first.", "first()"),
        );
        add(&mut sections, label, 0, member("The second.", "second()"));
        let mut block = Block::default();
        let sets = [sections, Sections::new()];
        join_sections([], sets, Labels::Every, &mut block);
        assert_eq!(
            code(&block.lines),
            format!(
                "<span class=\"k\">pub:</span>\n{}    first()\n\
                 <span class=\"gap gap-box\"></span>{}    second()",
                boxed("mc first", "The first."),
                boxed("mc", "The second."),
            ),
            "only the box of the section's first member is `first`"
        );
        assert!(
            STYLE.contains("\n.mc.first{margin-top:0;padding-top:0}\n"),
            "the class has the rule that removes the space"
        );
    }

    #[test]
    fn a_comment_box_right_under_the_brace_that_opens_a_body_takes_no_space_above_it() {
        let line = |indent: usize, spans: Vec<Span>| Line {
            indent,
            spans,
            trailing: None,
        };
        let comment = |doc: &str| {
            vec![
                Span::Marker(Marker::DOC.spaced),
                Span::Comment(doc.to_owned()),
            ]
        };
        let lines = [
            line(0, vec![plain("{")]),
            line(4, comment("The first.")),
            line(4, vec![plain("first: u8,")]),
            Line::default(),
            line(4, comment("The second.")),
            line(4, vec![plain("second: u8,")]),
        ];
        assert_eq!(
            code(&lines),
            format!(
                "{{\n{}    first: u8,\n<span class=\"gap gap-box\"></span>{}    second: u8,",
                boxed("mc first", "The first."),
                boxed("mc", "The second."),
            ),
            "a struct's first member has no label above it, so its comment sits under the brace"
        );
    }

    /// A page holding one function name with an id, one name that links to
    /// that function, and one that links to a constant of crate 1.
    fn value_page() -> (Document, [Anchors; 2]) {
        let run_fn = ValueRef { module: 0, item: 0 };
        let limit = ValueRef { module: 0, item: 1 };
        let name = |text: &str, value: Option<ValueRef>, foreign: Option<CrossRef>| TypeRef {
            text: text.into(),
            path: vec![text.into()],
            global: false,
            module: 0,
            generics: Vec::new(),
            comment: true,
            may_be_value: true,
            res: value.map(Res::Value),
            written: None,
            foreign,
        };
        let reach = CrossRef {
            krate: 1,
            reach: Reach::Value(limit),
        };
        let line = Line {
            indent: 0,
            spans: vec![
                Span::Value("run".into(), Loc { file: 0, line: 1 }, run_fn),
                Span::Code("(); ".into()),
                Span::Ref(0),
                Span::Code(" ".into()),
                Span::Ref(1),
            ],
            trailing: None,
        };
        let doc = Document {
            title: "a".into(),
            id: "crate.a".into(),
            kill_summary: "none".into(),
            sections: vec![Node::Code(Block {
                lines: vec![line],
                repeats: Vec::new(),
            })],
            refs: vec![
                name("run", Some(run_fn), None),
                name("LIMIT", None, Some(reach)),
            ],
            value_ids: BTreeMap::from([(run_fn, "fn.a.run".to_owned())]),
            ..Document::default()
        };
        let page = |file: &str, values: BTreeMap<ValueRef, String>| Anchors {
            file: file.into(),
            ids: Vec::new(),
            values,
        };
        let other = BTreeMap::from([(limit, "const.b.LIMIT".to_owned())]);
        (
            doc,
            [page("a.html", BTreeMap::new()), page("b.html", other)],
        )
    }

    #[test]
    fn a_function_name_has_an_id_and_value_names_link_to_ids_in_either_crate() {
        let (doc, run) = value_page();
        let html = fragment(&doc, None, &run, stamp::PLACEHOLDER);
        assert!(
            html.contains(
                "<span class=\"src\" id=\"fn.a.run\">run</span>(); \
                 <a href=\"#fn.a.run\">run</a> \
                 <a class=\"cross\" href=\"b.html#const.b.LIMIT\">LIMIT</a>"
            ),
            "{html}"
        );
    }

    #[test]
    fn with_source_links_on_the_id_sits_on_the_link_around_the_name() {
        let (doc, run) = value_page();
        let to = |loc: Loc| format!("src/lib.rs#L{}", loc.line);
        let html = fragment(&doc, Some(&to), &run, stamp::PLACEHOLDER);
        assert!(
            html.contains("<a class=\"src\" href=\"src/lib.rs#L1\" id=\"fn.a.run\">run</a>"),
            "{html}"
        );
    }
}
