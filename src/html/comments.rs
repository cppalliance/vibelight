//! Render rustdoc as passive Markdown. Source text cannot add HTML, fetch
//! images or navigate the report. Only references resolved by `VibeLight` link.

use std::fmt::Write as _;
use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use super::layout::{Line, Span, span_text};
use super::render_html::{Page, escape};

/// Keep offsets into the parser's input, so two occurrences of the same
/// word can have different targets (or only one can be a reference).
struct Comment<'a> {
    text: String,
    references: Vec<(usize, &'a Span)>,
}

impl<'a> Comment<'a> {
    fn new(page: &Page<'_>, lines: &'a [Line]) -> Self {
        let mut text = String::new();
        let mut references = Vec::new();
        for line in lines {
            let start = text.len();
            for span in &line.spans {
                if matches!(span, Span::Marker(_)) {
                    continue;
                }
                if matches!(span, Span::DocRef(_) | Span::Ref(_)) {
                    references.push((text.len(), span));
                }
                let part = span_text(span, &page.doc.refs);
                // One space separates the marker and text. Extra indentation
                // belongs to Markdown (nested lists and code examples).
                text.push_str(if text.len() == start {
                    part.strip_prefix(' ').unwrap_or(part)
                } else {
                    part
                });
            }
            text.push('\n');
        }
        Self { text, references }
    }

    fn inline(
        &self,
        out: &mut String,
        page: &Page<'_>,
        range: Range<usize>,
        value: &str,
        code: bool,
    ) {
        let first = self.references.partition_point(|(at, _)| *at < range.start);
        // Most events are verbatim slices. Inline code can also include
        // delimiters in the range, and Markdown can normalize whitespace.
        let base = self.text[range.clone()]
            .find(value)
            .map(|n| range.start + n);
        let mut used = 0;
        for &(at, span) in &self.references[first..] {
            if at >= range.end {
                break;
            }
            let label = span_text(span, &page.doc.refs);
            let index = match base {
                Some(start) => at.checked_sub(start),
                None => value[used..].find(label).map(|n| used + n),
            };
            let Some(index) = index
                .filter(|&n| n >= used && value.get(n..).is_some_and(|s| s.starts_with(label)))
            else {
                continue;
            };
            Self::piece(out, &value[used..index], code);
            page.spans(out, std::slice::from_ref(span), true);
            used = index + label.len();
        }
        Self::piece(out, &value[used..], code);
    }

    fn piece(out: &mut String, value: &str, code: bool) {
        if code {
            out.push_str(&escape(value));
        } else if !value.is_empty() {
            let _ = write!(out, "<span class=\"c\">{}</span>", escape(value));
        }
    }
}

/// Only the tags below enter the document. Markdown references and images keep
/// their labels. All headings stay below the report's navigation hierarchy.
pub(super) fn render(page: &Page<'_>, lines: &[Line], member: bool) -> String {
    let comment = Comment::new(page, lines);
    let mut out = String::new();
    let mut header = false;
    let mut example = false;
    let mut heading = false;
    let parser = Parser::new_ext(
        &comment.text,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH,
    );
    for (event, range) in parser.into_offset_iter() {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { .. } => {
                    heading = true;
                    out.push_str("<h4>");
                }
                Tag::CodeBlock(_) => {
                    example = true;
                    out.push_str("<pre><code>");
                }
                Tag::Paragraph => out.push_str("<p>"),
                Tag::Strong => out.push_str("<strong>"),
                Tag::Emphasis => out.push_str("<em>"),
                Tag::Strikethrough => out.push_str("<del>"),
                Tag::BlockQuote(_) => out.push_str("<blockquote>\n"),
                Tag::List(None) => out.push_str("<ul>\n"),
                Tag::List(Some(1)) => out.push_str("<ol>\n"),
                Tag::List(Some(n)) => {
                    let _ = writeln!(out, "<ol start=\"{n}\">");
                }
                Tag::Item => out.push_str("<li>"),
                Tag::Table(_) => out.push_str("<table>"),
                Tag::TableHead => {
                    header = true;
                    out.push_str("<thead><tr>");
                }
                Tag::TableRow => out.push_str("<tr>"),
                Tag::TableCell => out.push_str(if header { "<th>" } else { "<td>" }),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_) => {
                    heading = false;
                    out.push_str("</h4>\n");
                }
                TagEnd::CodeBlock => {
                    example = false;
                    out.push_str("</code></pre>\n");
                }
                TagEnd::Paragraph => out.push_str("</p>\n"),
                TagEnd::Strong => out.push_str("</strong>"),
                TagEnd::Emphasis => out.push_str("</em>"),
                TagEnd::Strikethrough => out.push_str("</del>"),
                TagEnd::BlockQuote(_) => out.push_str("</blockquote>\n"),
                TagEnd::List(false) => out.push_str("</ul>\n"),
                TagEnd::List(true) => out.push_str("</ol>\n"),
                TagEnd::Item => out.push_str("</li>\n"),
                TagEnd::Table => out.push_str("</tbody></table>\n"),
                TagEnd::TableHead => {
                    header = false;
                    out.push_str("</tr></thead><tbody>");
                }
                TagEnd::TableRow => out.push_str("</tr>"),
                TagEnd::TableCell => out.push_str(if header { "</th>" } else { "</td>" }),
                _ => {}
            },
            Event::Text(text) => comment.inline(&mut out, page, range, &text, example || heading),
            Event::Code(text) => {
                out.push_str("<code>");
                comment.inline(&mut out, page, range, &text, true);
                out.push_str("</code>");
            }
            Event::Html(text) | Event::InlineHtml(text) => out.push_str(&escape(&text)),
            Event::SoftBreak => out.push(' '),
            Event::HardBreak => out.push_str("<br>"),
            Event::Rule => out.push_str("<hr>"),
            _ => {}
        }
    }
    if member {
        let inner = out.trim_end();
        if let Some(p) = inner
            .strip_prefix("<p>")
            .and_then(|p| p.strip_suffix("</p>"))
        {
            if !p.contains("</p>") {
                return p.to_owned();
            }
        }
    }
    out
}
