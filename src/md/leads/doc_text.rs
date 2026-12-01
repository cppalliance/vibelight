//! The prose of a doc text as the doc detectors read it: its words and
//! code spans in written order, each with its sentence and the heading
//! above it, outside code blocks, headings, and reference definitions, and
//! the explicit links it writes, each with its destination, and how a
//! detector matches phrases in it and quotes it. A passage, a run of lines
//! up to a blank line, that holds one of the config's boilerplate texts is
//! left unread by every doc detector.

use std::borrow::Cow;
use std::ops::Range;

use crate::census::fence;
use crate::md::leads::types::join_fmt;

/// The most characters a quote of prose keeps.
const QUOTE_CHARS: usize = 160;

/// The words after which a dot ends no sentence.
const ABBREVIATIONS: [&str; 6] = ["cf", "e.g", "etc", "i.e", "vs", "viz"];

/// What one token of prose is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Letters, digits, and underscores, with an apostrophe, a hyphen, or
    /// a dot kept between two of them, such as `can't` or `2.5`.
    Word,
    /// A code span.
    Code,
    /// One character that is neither of those nor white space.
    Punct,
}

/// One token of prose.
#[derive(Clone, Debug)]
pub(crate) struct Tok {
    pub(crate) kind: Kind,
    /// A word in lowercase, a code span's content, or the character.
    pub(crate) text: String,
    /// The bytes of the doc text it is written at, a code span's
    /// backticks included.
    pub(crate) span: Range<usize>,
    /// Its sentence: a paragraph, a list item, and a heading each start a
    /// new one.
    pub(crate) sentence: usize,
    /// The heading above it, as an index into [`Prose::headings`].
    section: Option<usize>,
}

/// An explicit link: `[label](dest)`, `[label][name]`, `[label][]`, or
/// `[label]`.
#[derive(Clone, Debug)]
pub(crate) struct Link {
    /// The bytes of the whole link.
    pub(crate) span: Range<usize>,
    /// The label's tokens, as indexes into [`Prose::toks`].
    pub(crate) label: Range<usize>,
    /// The destination as written: inline, from the reference definition
    /// the link names, or else that name or the label itself.
    pub(crate) dest: String,
    /// Whether the link is `[label]` alone.
    pub(crate) shortcut: bool,
}

/// The prose of one doc text.
#[derive(Clone, Debug)]
pub(crate) struct Prose<'a> {
    pub(crate) doc: &'a str,
    pub(crate) toks: Vec<Tok>,
    /// Each heading's text, in lowercase.
    pub(crate) headings: Vec<String>,
    pub(crate) links: Vec<Link>,
    /// The bytes of each code block between its fences.
    pub(crate) blocks: Vec<Range<usize>>,
    /// The bytes of each boilerplate passage, left unread.
    ignored: Vec<Range<usize>>,
}

/// A phrase: its words in order, each a set of the lowercase words that
/// may stand there. A phrase whose first word is [`START`] matches only
/// where a sentence starts.
pub(crate) type Phrase = &'static [&'static [&'static str]];

/// The mark of a phrase that matches only where a sentence starts.
pub(crate) const START: &[&str] = &["^"];

impl Prose<'_> {
    /// Tells whether token `i` starts its sentence.
    pub(crate) fn starts(&self, i: usize) -> bool {
        i == 0 || self.toks[i - 1].sentence != self.toks[i].sentence
    }

    /// Returns the heading above token `i`.
    pub(crate) fn section(&self, i: usize) -> Option<&str> {
        let heading = self.toks.get(i)?.section?;
        self.headings.get(heading).map(String::as_str)
    }

    /// Returns each match of `phrase`: its words one after another in one
    /// sentence, with commas between them skipped, as the range of its
    /// tokens.
    pub(crate) fn matches(&self, phrase: Phrase) -> impl Iterator<Item = Range<usize>> + '_ {
        let (anchored, words) = match phrase.split_first() {
            Some((first, rest)) if *first == START => (true, rest),
            _ => (false, phrase),
        };
        (0..self.toks.len())
            .filter(move |&s| !anchored || self.starts(s))
            .filter_map(move |s| Some(s..self.match_at(s, words)?))
    }

    fn match_at(&self, s: usize, words: &[&[&str]]) -> Option<usize> {
        let sentence = self.toks.get(s)?.sentence;
        let mut k = s;
        for (n, set) in words.iter().enumerate() {
            while n > 0 && self.toks.get(k).is_some_and(|t| t.text == ",") {
                k += 1;
            }
            let tok = self.toks.get(k)?;
            let fits = tok.kind == Kind::Word && tok.sentence == sentence;
            if !fits || !set.contains(&tok.text.as_str()) {
                return None;
            }
            k += 1;
        }
        Some(k)
    }

    /// Returns the first match of any of `phrases`, by where it starts.
    pub(crate) fn first(&self, phrases: &[Phrase]) -> Option<Range<usize>> {
        let found = phrases
            .iter()
            .filter_map(|phrase| self.matches(phrase).next());
        found.min_by_key(|m| (m.start, m.end))
    }

    /// Returns the words of a match, joined by spaces.
    pub(crate) fn words(&self, found: Range<usize>) -> String {
        join_fmt(
            self.toks[found]
                .iter()
                .filter(|t| t.kind == Kind::Word)
                .map(|t| t.text.as_str()),
            " ",
            String::push_str,
        )
    }

    /// Returns a quote of sentence `s`.
    pub(crate) fn sentence(&self, s: usize) -> String {
        let mut toks = self.toks.iter().filter(|t| t.sentence == s);
        let Some(first) = toks.next() else {
            return String::new();
        };
        let last = toks.next_back().unwrap_or(first);
        quote(&self.doc[first.span.start..last.span.end])
    }

    /// Returns a match's words and a quote of its sentence, as evidence.
    pub(crate) fn said(&self, found: Range<usize>) -> String {
        let sentence = self.toks[found.start].sentence;
        format!(
            "\"{}\" in \"{}\"",
            self.words(found),
            self.sentence(sentence)
        )
    }

    /// Returns the doc text without its boilerplate passages.
    pub(crate) fn kept(&self) -> Cow<'_, str> {
        without(self.doc, &self.ignored)
    }
}

/// Collapses runs of white space in `text` to single spaces.
fn collapse(text: &str) -> String {
    join_fmt(text.split_whitespace(), " ", String::push_str)
}

/// Returns the bytes of each passage of a doc text, a run of lines up to a
/// blank line, that holds one of `texts`, with runs of white space
/// compared as one space, in order.
pub(crate) fn boilerplate(doc: &str, texts: &[String]) -> Vec<Range<usize>> {
    let wanted: Vec<String> = (texts.iter().map(|text| collapse(text)))
        .filter(|text| !text.is_empty())
        .collect();
    let mut passages = Vec::new();
    let (mut from, mut at): (Option<usize>, usize) = (None, 0);
    for line in doc.split('\n') {
        if line.trim().is_empty() {
            passages.extend(from.take().map(|start| start..at.saturating_sub(1)));
        } else {
            from.get_or_insert(at);
        }
        at += line.len() + 1;
    }
    passages.extend(from.map(|start| start..doc.len()));
    passages.retain(|passage| {
        let text = collapse(&doc[passage.clone()]);
        wanted.iter().any(|wanted| text.contains(wanted.as_str()))
    });
    passages
}

/// Returns a doc text without the bytes of `passages`, which are sorted.
pub(crate) fn without<'d>(doc: &'d str, passages: &[Range<usize>]) -> Cow<'d, str> {
    if passages.is_empty() {
        return Cow::Borrowed(doc);
    }
    let mut out = String::new();
    let mut at = 0;
    for passage in passages {
        out.push_str(&doc[at..passage.start]);
        at = passage.end;
    }
    out.push_str(&doc[at..]);
    Cow::Owned(out)
}

/// Returns text with its white space collapsed, cut at [`QUOTE_CHARS`].
pub(crate) fn quote(text: &str) -> String {
    let mut collapsed = collapse(text);
    if let Some((cut, _)) = collapsed.char_indices().nth(QUOTE_CHARS) {
        collapsed.truncate(cut);
        collapsed.truncate(collapsed.trim_end().len());
        collapsed.push_str("...");
    }
    collapsed
}

/// Returns the runs of letters, digits, and underscores in a text.
pub(crate) fn identifiers(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|s| !s.is_empty())
}

/// Reads a doc text's prose outside the `ignored` passages, given as
/// sorted byte ranges.
pub(crate) fn read_except(doc: &str, ignored: Vec<Range<usize>>) -> Prose<'_> {
    let inside = |range: &Range<usize>| {
        (ignored.iter()).any(|skip| skip.start <= range.start && range.end <= skip.end)
    };
    let mut reader = Reader {
        prose: Prose {
            doc,
            toks: Vec::new(),
            headings: Vec::new(),
            links: Vec::new(),
            blocks: Vec::new(),
            ignored: Vec::new(),
        },
        sentence: 0,
        started: false,
        section: None,
        names: Vec::new(),
    };
    let mut definitions: Vec<(String, String)> = Vec::new();
    let mut open: Option<(char, usize, usize)> = None;
    let mut paragraph: Option<usize> = None;
    let mut start = 0;
    for line in doc.split('\n') {
        let next = start + line.len() + 1;
        if let Some((mark, count, from)) = open {
            let closes =
                fence(line).is_some_and(|(m, n, info)| m == mark && n >= count && info.is_empty());
            if closes {
                let block = from..start.saturating_sub(1).max(from);
                if !inside(&block) {
                    reader.prose.blocks.push(block);
                }
                open = None;
            }
            start = next;
            continue;
        }
        let opened = fence(line);
        let heading = heading(line);
        let definition = definition(line).filter(|_| paragraph.is_none());
        if opened.is_none() && heading.is_none() && definition.is_none() && !line.trim().is_empty()
        {
            paragraph.get_or_insert(start);
            start = next;
            continue;
        }
        if let Some(from) = paragraph.take() {
            let range = from..start.saturating_sub(1);
            if !inside(&range) {
                reader.paragraph(range);
            }
        }
        if let Some((mark, count, _)) = opened {
            open = Some((mark, count, next.min(doc.len())));
        } else if let Some(title) = heading {
            reader.stop();
            reader.prose.headings.push(title.to_lowercase());
            reader.section = Some(reader.prose.headings.len() - 1);
        } else if let Some((name, dest)) = definition {
            definitions.push((name.to_lowercase(), dest.to_owned()));
        }
        start = next;
    }
    if let Some(range) = paragraph.map(|from| from..doc.len()) {
        if !inside(&range) {
            reader.paragraph(range);
        }
    }
    if let Some(block) = open.map(|(_, _, from)| from..doc.len()) {
        if !inside(&block) {
            reader.prose.blocks.push(block);
        }
    }
    let mut prose = reader.prose;
    prose.ignored = ignored;
    for (link, name) in prose.links.iter_mut().zip(reader.names) {
        if let Some(name) = name {
            let defined = definitions.iter().find(|(n, _)| *n == name.to_lowercase());
            link.dest = defined.map_or(name, |(_, dest)| dest.clone());
        }
    }
    prose
}

/// Returns a heading line's text.
fn heading(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let hashes = trimmed.chars().take_while(|&c| c == '#').count();
    let rest = &trimmed[hashes..];
    let shaped = (1..=6).contains(&hashes) && (rest.is_empty() || rest.starts_with([' ', '\t']));
    shaped.then(|| rest.trim().trim_end_matches('#').trim())
}

/// Returns a reference definition's name and destination, as in
/// `[name]: dest` or `[name]: dest "title"`; a line where words follow the
/// destination is prose. A definition never interrupts a paragraph.
fn definition(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    if line.len() - trimmed.len() > 3 || !trimmed.starts_with('[') {
        return None;
    }
    let close = trimmed.find("]:")?;
    let name = &trimmed[1..close];
    let rest = trimmed[close + 2..].trim_start();
    let dest = rest.split_whitespace().next()?;
    let title = rest[dest.len()..].trim_start();
    let titled = title.is_empty() || title.starts_with(['"', '\'', '(']);
    let dest = dest.trim_start_matches('<').trim_end_matches('>');
    (titled && !name.is_empty() && !name.contains(['[', ']'])).then_some((name, dest))
}

/// Returns how many bytes a list item's or a quote's marker takes at the
/// start of a line, and whether a list item starts there.
fn marker(text: &str) -> (usize, bool) {
    let line = text.split('\n').next().unwrap_or_default();
    let indent = line.len() - line.trim_start().len();
    let rest = &line[indent..];
    if rest.starts_with('>') {
        return (indent + 1, false);
    }
    let spaced = |at: usize| rest[at..].starts_with([' ', '\t']);
    if rest.starts_with(['-', '*', '+']) && spaced(1) {
        return (indent + 2, true);
    }
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if (1..=3).contains(&digits) && rest[digits..].starts_with(['.', ')']) && spaced(digits + 1) {
        return (indent + digits + 2, true);
    }
    (indent, false)
}

/// Counts the backticks at and after `at`, before `end`.
fn backtick_run(doc: &str, at: usize, end: usize) -> usize {
    doc.as_bytes()[at..end]
        .iter()
        .take_while(|&&c| c == b'`')
        .count()
}

/// Finds the next run of exactly `n` backticks at or after `from`.
fn close_run(doc: &str, from: usize, end: usize, n: usize) -> Option<usize> {
    let mut i = from;
    while i < end {
        if doc.as_bytes()[i] == b'`' {
            let len = backtick_run(doc, i, end);
            if len == n {
                return Some(i);
            }
            i += len;
        } else {
            i += 1;
        }
    }
    None
}

/// Finds the byte that closes the bracket at `open`, skipping code spans
/// and escaped characters.
fn matching(doc: &str, open: usize, end: usize, left: u8, right: u8) -> Option<usize> {
    let bytes = doc.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    while i < end {
        match bytes[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b'`' => {
                let n = backtick_run(doc, i, end);
                i = close_run(doc, i + n, end, n).map_or(i + n, |close| close + n);
                continue;
            }
            b if b == left => depth += 1,
            b if b == right => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Reads prose token by token.
struct Reader<'a> {
    prose: Prose<'a>,
    sentence: usize,
    /// Whether the current sentence has a token.
    started: bool,
    section: Option<usize>,
    /// For each link, the reference it names when it has no inline
    /// destination.
    names: Vec<Option<String>>,
}

impl Reader<'_> {
    fn push(&mut self, kind: Kind, text: String, span: Range<usize>) {
        self.prose.toks.push(Tok {
            kind,
            text,
            span,
            sentence: self.sentence,
            section: self.section,
        });
        self.started = true;
    }

    /// Ends the current sentence.
    fn stop(&mut self) {
        if self.started {
            self.sentence += 1;
            self.started = false;
        }
    }

    fn paragraph(&mut self, range: Range<usize>) {
        self.stop();
        self.scan(range, true);
        self.stop();
    }

    fn scan(&mut self, range: Range<usize>, mut line_start: bool) {
        let doc = self.prose.doc;
        let mut i = range.start;
        while i < range.end {
            if line_start {
                line_start = false;
                let (skip, item) = marker(&doc[i..range.end]);
                if item {
                    self.stop();
                }
                i += skip;
                continue;
            }
            let Some(c) = doc[i..range.end].chars().next() else {
                break;
            };
            let len = c.len_utf8();
            match c {
                '\n' => {
                    line_start = true;
                    i += 1;
                }
                c if c.is_whitespace() => i += len,
                '`' => i = self.code(i, range.end),
                '[' => i = self.link(i, range.end),
                c if c.is_alphanumeric() || c == '_' => i = self.word(i, range.end),
                '\\' => {
                    let escaped = doc[i + 1..range.end].chars().next();
                    let skip = escaped
                        .filter(char::is_ascii_punctuation)
                        .map_or(0, char::len_utf8);
                    let text = doc[i + 1..i + 1 + skip].to_owned();
                    self.push(Kind::Punct, text, i..i + 1 + skip);
                    i += 1 + skip;
                }
                _ => {
                    self.push(Kind::Punct, c.to_string(), i..i + len);
                    i += len;
                    let spaced = doc[i..range.end]
                        .chars()
                        .next()
                        .is_none_or(char::is_whitespace);
                    if matches!(c, '.' | '!' | '?') && spaced && !self.abbreviated() {
                        self.stop();
                    }
                }
            }
        }
    }

    /// Tells whether the dot just read ends an abbreviation.
    fn abbreviated(&self) -> bool {
        let toks = &self.prose.toks;
        let before = toks.len().checked_sub(2).and_then(|i| toks.get(i));
        before.is_some_and(|t| t.kind == Kind::Word && ABBREVIATIONS.contains(&t.text.as_str()))
    }

    fn code(&mut self, i: usize, end: usize) -> usize {
        let doc = self.prose.doc;
        let n = backtick_run(doc, i, end);
        let Some(close) = close_run(doc, i + n, end, n) else {
            self.push(Kind::Punct, "`".repeat(n), i..i + n);
            return i + n;
        };
        let mut content = doc[i + n..close].replace('\n', " ");
        let padded = content.len() >= 2
            && content.starts_with(' ')
            && content.ends_with(' ')
            && !content.trim().is_empty();
        if padded {
            content.pop();
            content.remove(0);
        }
        self.push(Kind::Code, content, i..close + n);
        close + n
    }

    fn word(&mut self, i: usize, end: usize) -> usize {
        let doc = self.prose.doc;
        let mut stop = i;
        let mut chars = doc[i..end].char_indices().peekable();
        while let Some((at, c)) = chars.next() {
            let inner = matches!(c, '\'' | '\u{2019}' | '-' | '.')
                && chars.peek().is_some_and(|&(_, n)| n.is_alphanumeric());
            if !(c.is_alphanumeric() || c == '_' || inner) {
                break;
            }
            stop = i + at + c.len_utf8();
        }
        self.push(Kind::Word, doc[i..stop].to_lowercase(), i..stop);
        stop
    }

    fn link(&mut self, i: usize, end: usize) -> usize {
        let doc = self.prose.doc;
        let close = matching(doc, i, end, b'[', b']');
        let label_text = close.map(|close| &doc[i + 1..close]);
        let Some((close, label_text)) = close
            .zip(label_text)
            .filter(|(_, text)| !text.starts_with('^') && !text.trim().is_empty())
        else {
            self.push(Kind::Punct, "[".to_owned(), i..i + 1);
            return i + 1;
        };
        let first = self.prose.toks.len();
        self.scan(i + 1..close, false);
        let label = first..self.prose.toks.len();
        let after = close + 1;
        let next = (after < end).then(|| doc.as_bytes()[after]);
        let inline = (next == Some(b'(')).then(|| matching(doc, after, end, b'(', b')'));
        let named = (next == Some(b'[')).then(|| matching(doc, after, end, b'[', b']'));
        let (stop, dest, name, shortcut) = match (inline.flatten(), named.flatten()) {
            (Some(paren), _) => {
                let inner = doc[after + 1..paren].split_whitespace().next();
                let dest = inner.unwrap_or_default();
                let dest = dest.trim_start_matches('<').trim_end_matches('>');
                (paren + 1, dest.to_owned(), None, false)
            }
            (None, Some(bracket)) => {
                let name = doc[after + 1..bracket].trim();
                let name = if name.is_empty() { label_text } else { name };
                (bracket + 1, String::new(), Some(name), false)
            }
            (None, None) => (after, String::new(), Some(label_text), true),
        };
        self.prose.links.push(Link {
            span: i..stop,
            label,
            dest,
            shortcut,
        });
        self.names.push(name.map(|n| n.trim().to_owned()));
        stop
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads a doc text's prose.
    fn read(doc: &str) -> Prose<'_> {
        read_except(doc, Vec::new())
    }

    fn shown<'p>(prose: &'p Prose<'_>) -> Vec<(usize, Option<&'p str>, String)> {
        (prose.toks.iter().enumerate())
            .map(|(i, t)| {
                let text = match t.kind {
                    Kind::Code => format!("`{}`", t.text),
                    _ => t.text.clone(),
                };
                (t.sentence, prose.section(i), text)
            })
            .collect()
    }

    #[test]
    fn prose_splits_into_sentences_and_sections_outside_code_blocks() {
        let doc = "Reads `a`, e.g. the file. Then\nstops.\n\n```\nlet x = 1;\n```\n\
                   # Errors\n\n- `path` is gone\n- it can't be read";
        let prose = read(doc);
        let s = |n: usize, section: Option<&'static str>, text: &str| (n, section, text.to_owned());
        assert_eq!(
            shown(&prose),
            [
                s(0, None, "reads"),
                s(0, None, "`a`"),
                s(0, None, ","),
                s(0, None, "e.g"),
                s(0, None, "."),
                s(0, None, "the"),
                s(0, None, "file"),
                s(0, None, "."),
                s(1, None, "then"),
                s(1, None, "stops"),
                s(1, None, "."),
                s(2, Some("errors"), "`path`"),
                s(2, Some("errors"), "is"),
                s(2, Some("errors"), "gone"),
                s(3, Some("errors"), "it"),
                s(3, Some("errors"), "can't"),
                s(3, Some("errors"), "be"),
                s(3, Some("errors"), "read"),
            ]
        );
        assert_eq!(&doc[prose.blocks[0].clone()], "let x = 1;");
        assert_eq!(prose.sentence(1), "Then stops.");
    }

    #[test]
    fn links_keep_their_labels_as_prose_and_find_their_destinations() {
        let doc = "See [`Parser`], [the docs](https://x.org \"t\"), [run][r], and\n\
                   [`a` b][]. [^1] and [ ] are no links.\n\n[r]: crate::run\n[`a` b]: Z";
        let prose = read(doc);
        let links: Vec<(&str, &str, bool)> = (prose.links.iter())
            .map(|l| (&doc[l.span.clone()], l.dest.as_str(), l.shortcut))
            .collect();
        assert_eq!(
            links,
            [
                ("[`Parser`]", "`Parser`", true),
                ("[the docs](https://x.org \"t\")", "https://x.org", false),
                ("[run][r]", "crate::run", false),
                ("[`a` b][]", "Z", false),
            ]
        );
        assert_eq!(prose.words(prose.links[1].label.clone()), "the docs");
        let found = |phrase: Phrase| -> Vec<(usize, usize)> {
            prose.matches(phrase).map(|m| (m.start, m.end)).collect()
        };
        assert_eq!(found(&[START, &["see"]]), [(0, 1)]);
        assert_eq!(found(&[START, &["and"]]), []);
        assert_eq!(found(&[&["docs"], &["run"]]), [(4, 7)], "commas skip");
    }
}
