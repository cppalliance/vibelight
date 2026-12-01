//! The detectors of body comments: a comment whose words its statement
//! already writes, a comment that names identifiers its next statements do
//! not write, a comment that ties code to code elsewhere, a comment that
//! claims an invariant or a cost, a comment that calls an error path
//! impossible, and a papercut in a comment or a doc. The two that compare
//! a comment with its code compare words, never meaning.

use std::borrow::Cow;
use std::collections::BTreeSet;

use proc_macro2::LineColumn;

use crate::analysis::{AnalysisRun, ItemId, ItemRef};
use crate::census::is_keyword;
use crate::md::leads::docs::Docs;
use crate::md::leads::items::{Catalog, handles_err};
use crate::md::leads::types::{backticked, join_fmt};
use crate::md::leads::words::words;
use crate::md::leads::{Lead, Mode};
use crate::model::Loc;
use crate::model_body::{BodyCommentFact, Owner, Placement};
use crate::source::SourceFile;

/// The group's lead ids, in glossary order.
pub(crate) const IDS: &[&str] = &[
    "comment-statement-overlap",
    "comment-name-absent-next-statement",
    "sync-comment",
    "claim-comment",
    "infallible-comment-in-fallible-body",
    "papercut",
];

/// The ids whose leads rest on what the run does not observe: none, since
/// each lead here rests on the words a comment and its code write.
pub(crate) const ABSENT: &[&str] = &[];

/// The fewest content words a narrating comment has.
const NARRATION_MIN_WORDS: usize = 2;

/// The most content words a narrating comment has; a longer one explains.
const NARRATION_MAX_WORDS: usize = 8;

/// The share of a comment's content words, in percent, that its
/// statements write when the comment narrates them.
const NARRATION_PERCENT: usize = 80;

/// The phrases of a comment that ties code to code elsewhere.
const SYNC_PHRASES: [&str; 4] = ["in sync", "mirror of", "mirrors", "must match"];

/// The words and phrases of a comment that claims an invariant or a
/// safety argument, beside a cost such as `O(1)`.
const CLAIM_PHRASES: [&str; 4] = ["fifo", "safe because", "sorted", "unique"];

/// For each claim word, the starts of the statement words that make the
/// claim where the comment stands, so that the comment narrates it.
const CLAIM_MADE: [(&str, &[&str]); 2] = [
    ("sorted", &["binaryheap", "btreemap", "btreeset", "sort"]),
    ("unique", &["btreeset", "dedup", "hashset", "unique"]),
];

/// The most characters inside the parentheses of a cost such as `O(n)`.
const COST_CHARS: usize = 12;

/// The words and phrases of a comment that calls its code infallible.
const INFALLIBLE_PHRASES: [&str; 7] = [
    "can't fail",
    "can't happen",
    "cannot fail",
    "cannot happen",
    "infallible",
    "never fails",
    "unreachable",
];

/// The words and phrases of a papercut.
const PAPERCUT_PHRASES: [&str; 8] = [
    "fixme",
    "for now",
    "hack",
    "hacky",
    "todo",
    "work around",
    "workaround",
    "workarounds",
];

/// The stopwords of version 1, sorted: English words that name nothing a
/// statement writes.
const STOPWORDS_V1: [&str; 106] = [
    "a", "about", "above", "after", "again", "all", "also", "am", "an", "and", "any", "are", "as",
    "at", "be", "been", "before", "being", "below", "between", "both", "but", "by", "can", "did",
    "do", "does", "doing", "done", "down", "during", "each", "either", "etc", "every", "few",
    "for", "from", "had", "has", "have", "having", "he", "her", "here", "his", "how", "i", "if",
    "in", "into", "is", "it", "its", "just", "me", "more", "most", "my", "now", "of", "off", "on",
    "once", "one", "only", "onto", "or", "our", "out", "over", "own", "per", "she", "some", "such",
    "than", "that", "the", "their", "them", "then", "there", "these", "they", "this", "those",
    "through", "to", "too", "under", "up", "us", "very", "via", "was", "we", "were", "what",
    "when", "where", "which", "will", "with", "you", "your",
];

/// The reason words of version 1, sorted: prose that holds one gives a
/// reason, a condition, a contrast, or a negation, which no statement
/// narrates. A word that ends in `n't` is one too.
const REASONS_V1: [&str; 33] = [
    "already",
    "although",
    "assume",
    "assumes",
    "avoid",
    "avoids",
    "because",
    "cannot",
    "could",
    "ensure",
    "ensures",
    "however",
    "instead",
    "invariant",
    "may",
    "might",
    "must",
    "never",
    "no",
    "not",
    "otherwise",
    "rather",
    "safety",
    "should",
    "since",
    "so",
    "though",
    "unless",
    "until",
    "why",
    "without",
    "would",
    "yet",
];

/// The fewest letters a stem keeps; a plain plural keeps one fewer.
const STEM_MIN: usize = 4;

/// The most characters of a comment or doc line that evidence shows.
const SHOWN_CHARS: usize = 72;

/// One comment of a body as the detectors read it: one block comment, or
/// line comments on consecutive lines that go with one statement in one
/// place.
struct Remark<'a> {
    /// The item whose body holds it; an anonymous `const _` is its module.
    item: ItemId,
    /// Where its first line is.
    loc: Loc,
    /// Its lines as written.
    lines: Vec<&'a str>,
    placement: Placement,
    /// The words of the statement it goes with, and of the next two for a
    /// comment above one.
    fingerprint: &'a [String],
    /// The values of its body's string literals, sorted, each once.
    strings: &'a [String],
    /// Whether its body builds an `Err` or matches an `Err` arm.
    fallible: bool,
}

impl Remark<'_> {
    /// Returns its prose: its lines without their markers, joined by
    /// spaces.
    fn prose(&self) -> String {
        join_fmt(
            self.lines
                .iter()
                .map(|line| prose_line(line))
                .filter(|line| !line.is_empty()),
            " ",
            String::push_str,
        )
    }

    /// Starts a lead on the comment: its item, located where the item and
    /// the comment are written.
    fn lead(&self, run: &AnalysisRun<'_>, id: &'static str, mode: Mode, evidence: String) -> Lead {
        (Lead::new(id, mode, evidence).item(run, self.item)).at(self.item.target, self.loc)
    }

    /// Returns as evidence shows it the first of its lines whose prose
    /// passes `test`, or its first line when none does.
    fn shown_where(&self, test: impl Fn(&str) -> bool) -> Cow<'_, str> {
        let first = self.lines.first().copied().unwrap_or_default();
        let line = (self.lines.iter().copied()).find(|line| test(prose_line(line)));
        shown(line.unwrap_or(first))
    }

    /// Returns as evidence shows it the first of its lines that holds one
    /// of `phrases` outside its code spans.
    fn shown_with(&self, phrases: &[&str]) -> Cow<'_, str> {
        self.shown_where(|prose| !hits(&prose_words(&without_code(prose)), phrases).is_empty())
    }
}

/// Returns a line as evidence shows it: trimmed, and cut after
/// [`SHOWN_CHARS`] characters with `...`.
fn shown(line: &str) -> Cow<'_, str> {
    let line = line.trim();
    let Some((cut, _)) = line.char_indices().nth(SHOWN_CHARS) else {
        return Cow::Borrowed(line);
    };
    Cow::Owned(format!("{}...", line[..cut].trim_end()))
}

/// Formats matched phrases wrapped in double quotes, separated by `, `.
fn quoted(phrases: &[&str]) -> String {
    join_fmt(phrases, ", ", |out, p| {
        out.push('"');
        out.push_str(p);
        out.push('"');
    })
}

/// Returns every body comment of the run, in target, body, and source
/// order. A comment in the root module's anonymous `const _` has no item
/// to name and is left out.
fn remarks<'a>(run: &AnalysisRun<'a>) -> Vec<Remark<'a>> {
    let mut out: Vec<Remark<'a>> = Vec::new();
    for (t, krate) in run.krates.iter().enumerate() {
        for (b, body) in krate.bodies.iter().enumerate() {
            let item = match (run.body_items[t][b], &body.owner) {
                (Some(item), _) => item,
                (None, Owner::Anon(m)) if !krate.modules[*m].path.is_empty() => ItemRef::Module(*m),
                (None, _) => continue,
            };
            let item = ItemId { target: t, item };
            let file = &krate.files[body.loc.file];
            let mut previous: Option<&BodyCommentFact> = None;
            for fact in &body.facts.comments {
                let joins = previous.is_some_and(|before| continues(file, before, fact));
                match out.last_mut().filter(|_| joins) {
                    Some(remark) => remark.lines.extend(fact.text.iter().map(String::as_str)),
                    None => out.push(Remark {
                        item,
                        loc: Loc {
                            file: body.loc.file,
                            line: fact.line,
                        },
                        lines: fact.text.iter().map(String::as_str).collect(),
                        placement: fact.placement,
                        fingerprint: &fact.fingerprint,
                        strings: &body.facts.strings,
                        fallible: handles_err(&body.facts),
                    }),
                }
                previous = Some(fact);
            }
        }
    }
    out
}

/// Tells whether a body comment continues the line comment before it: a
/// line comment alone on the next line that goes with the same statement
/// in the same place, after one alone on its line.
fn continues(file: &SourceFile, before: &BodyCommentFact, fact: &BodyCommentFact) -> bool {
    let alone = |f: &BodyCommentFact| {
        let line = usize::try_from(f.line).unwrap_or(usize::MAX);
        let start = file.offset(LineColumn { line, column: 0 });
        let text = file.text[start..].split('\n').next().unwrap_or_default();
        let first = f.text.first().map_or("", String::as_str);
        f.text.len() == 1 && first.starts_with("//") && text.trim_start().starts_with(first)
    };
    fact.line == before.line + 1
        && (fact.placement, fact.stmt) == (before.placement, before.stmt)
        && alone(before)
        && alone(fact)
}

/// Finds the group's leads.
pub(crate) fn find(run: &AnalysisRun<'_>, _catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    for remark in remarks(run) {
        let prose = remark.prose();
        let words = prose_words(&without_code(&prose));
        narration(run, &remark, &prose, out);
        absent_names(run, &remark, &prose, out);
        let sync = hits(&words, &SYNC_PHRASES);
        if !sync.is_empty() {
            let line = remark.shown_with(&sync);
            let evidence = format!("{} in \"{line}\"", quoted(&sync));
            out.push(remark.lead(run, "sync-comment", Mode::DirectSyntax, evidence));
        }
        claims(run, &remark, &prose, &words, out);
        infallible(run, &remark, &prose, &words, out);
        let papercuts = hits(&words, &PAPERCUT_PHRASES);
        if !papercuts.is_empty() {
            let line = remark.shown_with(&papercuts);
            let evidence = format!("{} in \"{line}\"", quoted(&papercuts));
            out.push(remark.lead(run, "papercut", Mode::DirectSyntax, evidence));
        }
    }
}

/// `papercut` in docs: a node's doc that holds a papercut word or phrase
/// outside its code spans, shown by the first line that holds one.
pub(crate) fn find_docs(run: &AnalysisRun<'_>, docs: &Docs<'_, '_>, out: &mut Vec<Lead>) {
    for (prose, item, part, loc) in docs.doc_entries() {
        let text = prose.kept();
        let mut found: Vec<&str> = Vec::new();
        let mut first = None;
        for line in text.lines() {
            for phrase in hits(&prose_words(&without_code(line)), &PAPERCUT_PHRASES) {
                if !found.contains(&phrase) {
                    found.push(phrase);
                    first.get_or_insert(line);
                }
            }
        }
        let Some(line) = first else {
            continue;
        };
        let evidence = format!("{} in the doc line \"{}\"", quoted(&found), shown(line));
        let lead = Lead::new("papercut", Mode::DirectSyntax, evidence)
            .part(run, item, part)
            .at(item.target, loc);
        out.push(lead);
    }
}

/// Returns the phrases that words hold, in list order.
fn hits<'p>(words: &[String], phrases: &[&'p str]) -> Vec<&'p str> {
    (phrases.iter().copied())
        .filter(|phrase| holds(words, phrase))
        .collect()
}

/// `comment-statement-overlap`: a comment above or after a statement,
/// with no reason word and not code that is commented out, whose content
/// words its statements write, by identifier or by stem: at least
/// [`NARRATION_PERCENT`] percent of at least [`NARRATION_MIN_WORDS`] and at
/// most [`NARRATION_MAX_WORDS`] words.
fn narration(run: &AnalysisRun<'_>, remark: &Remark<'_>, prose: &str, out: &mut Vec<Lead>) {
    let placed = matches!(remark.placement, Placement::Leading | Placement::Trailing);
    if !placed || looks_like_code(prose) {
        return;
    }
    let Some(words) = content(prose) else {
        return;
    };
    if !(NARRATION_MIN_WORDS..=NARRATION_MAX_WORDS).contains(&words.len()) {
        return;
    }
    let written = Written::new(remark.fingerprint);
    let shared: Vec<&str> = (words.iter())
        .filter(|word| written.says(word))
        .map(String::as_str)
        .collect();
    if shared.len() * 100 < NARRATION_PERCENT * words.len() {
        return;
    }
    let evidence = format!(
        "{} of {} words of \"{}\" are in its statement: {}",
        shared.len(),
        words.len(),
        remark.shown_where(|_| true),
        shared.join(", ")
    );
    out.push(remark.lead(run, "comment-statement-overlap", Mode::Lexical, evidence));
}

/// `comment-name-absent-next-statement`: a comment above a statement of
/// at most [`NARRATION_MAX_WORDS`] content words, with no reason word and
/// not code that is commented out, that names identifiers explicitly,
/// none of which that statement or the next two write, and none of which
/// is a string literal of the body, such as a JSON key. A comment that
/// gives a reason, or a longer one, explains what lies elsewhere.
fn absent_names(run: &AnalysisRun<'_>, remark: &Remark<'_>, prose: &str, out: &mut Vec<Lead>) {
    let short = content(prose).is_some_and(|words| words.len() <= NARRATION_MAX_WORDS);
    if remark.placement != Placement::Leading || !short || looks_like_code(prose) {
        return;
    }
    let names = named(prose);
    let written = Written::new(remark.fingerprint);
    let literal = |name: &String| remark.strings.binary_search(name).is_ok();
    if names.is_empty()
        || names
            .iter()
            .any(|name| written.names(name) || literal(name))
    {
        return;
    }
    let line = remark.shown_where(|prose| !named(prose).is_empty());
    let evidence = format!(
        "\"{line}\" names {}, which its next statements do not write",
        backticked(&names)
    );
    out.push(remark.lead(
        run,
        "comment-name-absent-next-statement",
        Mode::Lexical,
        evidence,
    ));
}

/// `claim-comment`: a comment that claims a cost such as `O(1)`, or holds
/// a claim word or phrase that its statements do not make where it
/// stands, such as `sorted` above no sort.
fn claims(
    run: &AnalysisRun<'_>,
    remark: &Remark<'_>,
    prose: &str,
    words: &[String],
    out: &mut Vec<Lead>,
) {
    let mut claimed: Vec<&str> = Vec::new();
    for phrase in hits(words, &CLAIM_PHRASES) {
        let made = (CLAIM_MADE.iter().find(|(word, _)| *word == phrase)).is_some_and(|(_, by)| {
            (remark.fingerprint.iter()).any(|entry| by.iter().any(|start| entry.starts_with(start)))
        });
        if !made {
            claimed.push(phrase);
        }
    }
    let costs = cost(prose);
    let mut found: Vec<&str> = costs.as_deref().into_iter().collect();
    found.extend(&claimed);
    if found.is_empty() {
        return;
    }
    let line = remark.shown_where(|line| {
        (costs.is_some() && cost(line).is_some())
            || !hits(&prose_words(&without_code(line)), &claimed).is_empty()
    });
    let evidence = format!("{} in \"{line}\"", quoted(&found));
    out.push(remark.lead(run, "claim-comment", Mode::DirectSyntax, evidence));
}

/// `infallible-comment-in-fallible-body`: a comment that holds a phrase of
/// [`INFALLIBLE_PHRASES`] outside its code spans, in a body that builds an
/// `Err` or matches an `Err` arm, so that the comment and the error path
/// disagree. `unreachable` counts as the word, not the macro, and a phrase
/// of two words only where it ends its clause, since "never fails boot"
/// says something else.
fn infallible(
    run: &AnalysisRun<'_>,
    remark: &Remark<'_>,
    prose: &str,
    words: &[String],
    out: &mut Vec<Lead>,
) {
    if !remark.fallible {
        return;
    }
    let plain = without_code(prose).to_lowercase().replace('\u{2019}', "'");
    let word = |phrase: &&str| {
        (plain.match_indices(*phrase)).any(|(at, found)| {
            let after = plain[at + found.len()..].trim_start();
            if phrase.contains(' ') {
                after.chars().next().is_none_or(|c| ".,;:!?)".contains(c))
            } else {
                *phrase != "unreachable" || !after.starts_with('!')
            }
        })
    };
    let found: Vec<&str> = (hits(words, &INFALLIBLE_PHRASES).into_iter())
        .filter(word)
        .collect();
    if found.is_empty() {
        return;
    }
    let line = remark.shown_with(&found);
    let evidence = format!(
        "{} in \"{line}\" in a body that builds or matches `Err`",
        quoted(&found)
    );
    let id = "infallible-comment-in-fallible-body";
    out.push(remark.lead(run, id, Mode::Lexical, evidence));
}

/// Returns the first cost a text claims, backticks ignored: a capital `O`
/// after no letter, digit, or underscore, then parentheses around at most
/// [`COST_CHARS`] characters with a letter or digit among them, such as
/// `O(1)` or `O(n log n)`.
fn cost(text: &str) -> Option<String> {
    let text = text.replace('`', "");
    for (i, _) in text.match_indices("O(") {
        let before = text[..i].chars().next_back();
        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let rest = &text[i + 2..];
        let Some(close) = rest.find([')', '(']) else {
            continue;
        };
        let inside = &rest[..close];
        let fits = rest[close..].starts_with(')') && inside.chars().count() <= COST_CHARS;
        if fits && inside.chars().any(char::is_alphanumeric) {
            return Some(format!("O({inside})"));
        }
    }
    None
}

/// Returns the prose of one comment line: without its `//`, `/*`, `*/`,
/// or leading `*` markers, trimmed.
pub(crate) fn prose_line(line: &str) -> &str {
    let text = line.trim();
    let text = text.strip_suffix("*/").unwrap_or(text);
    let text = match text.strip_prefix("//") {
        Some(rest) => rest.trim_start_matches(['/', '!']),
        None => match text.strip_prefix("/*") {
            Some(rest) => rest.trim_start_matches(['*', '!']),
            None => text.trim_start_matches('*'),
        },
    };
    text.trim()
}

/// Splits text at its backticks into code spans and the prose around
/// them, each with whether it is code; an unclosed backtick opens no span.
fn spans(text: &str) -> impl Iterator<Item = (bool, &str)> {
    let count = text.split('`').count();
    (text.split('`').enumerate()).map(move |(i, part)| (i % 2 == 1 && i + 1 < count, part))
}

/// Returns text with each code span in backticks removed.
fn without_code(text: &str) -> String {
    join_fmt(
        spans(text).filter(|(code, _)| !code).map(|(_, part)| part),
        " ",
        String::push_str,
    )
}

/// Tells whether a comment's prose reads as code that is commented out:
/// outside its code spans it starts like an item or a binding, ends with
/// `;`, `{`, or `}`, or holds `=>`.
fn looks_like_code(text: &str) -> bool {
    let prose = without_code(text);
    let prose = prose.trim();
    let starts =
        (["let ", "fn ", "use ", "pub ", "#["].iter()).any(|start| prose.starts_with(start));
    starts || prose.ends_with([';', '{', '}']) || prose.contains("=>")
}

/// Returns the lowercase words of prose, in order: each run of letters,
/// digits, underscores, and apostrophes, without quotes around it or a
/// possessive `'s`.
fn prose_words(text: &str) -> Vec<String> {
    let text = text.replace('\u{2019}', "'");
    text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '\''))
        .map(|word| word.trim_matches('\''))
        .filter(|word| !word.is_empty())
        .map(|word| {
            let word = word.to_lowercase();
            match word.strip_suffix("'s") {
                Some(base) => base.to_owned(),
                None => word,
            }
        })
        .collect()
}

/// Tells whether words hold a phrase: its words, one after another.
fn holds(words: &[String], phrase: &str) -> bool {
    let len = phrase.split(' ').count();
    words
        .windows(len)
        .any(|run| run.iter().map(String::as_str).eq(phrase.split(' ')))
}

/// Tells whether a lowercase word gives a reason, a condition, a
/// contrast, or a negation.
fn is_reason(word: &str) -> bool {
    REASONS_V1.binary_search(&word).is_ok() || word.ends_with("n't")
}

/// Returns the content words of a comment's prose, each once, in order:
/// its words that are no stopword, no number, and longer than one letter.
/// `None` when a word of the prose gives a reason, a condition, a
/// contrast, or a negation, which no statement narrates.
fn content(prose: &str) -> Option<Vec<String>> {
    let all = prose_words(prose);
    if all.iter().any(|word| is_reason(word)) {
        return None;
    }
    let mut out: Vec<String> = Vec::new();
    for word in all {
        let number = word.chars().all(|c| c.is_ascii_digit());
        let short = word.chars().count() < 2;
        let stop = STOPWORDS_V1.binary_search(&word.as_str()).is_ok();
        if !number && !short && !stop && !out.contains(&word) {
            out.push(word);
        }
    }
    Some(out)
}

/// Returns the stem a lowercase word compares by: an `ing`, `ed`, or `es`
/// ending removed, `ies` turned into `y`, a plain plural `s` removed, then a
/// final `e` removed. Each removal needs [`STEM_MIN`] letters to stay, except
/// the plural `s`, which needs one fewer and is left on a word that ends in
/// `ss`, so `parse`, `parses`, `parsed`, and `parsing` share one stem.
fn stem(word: &str) -> Cow<'_, str> {
    let long = |base: &&str| base.chars().count() >= STEM_MIN;
    if let Some(base) = word.strip_suffix("ies").filter(long) {
        return Cow::Owned(format!("{base}y"));
    }
    let plural = |base: &&str| base.chars().count() + 1 >= STEM_MIN && !base.ends_with('s');
    let base = (word.strip_suffix("ing").filter(long))
        .or_else(|| word.strip_suffix("ed").filter(long))
        .or_else(|| word.strip_suffix("es").filter(long))
        .or_else(|| word.strip_suffix('s').filter(plural))
        .unwrap_or(word);
    Cow::Borrowed(base.strip_suffix('e').filter(long).unwrap_or(base))
}

/// Tells whether a code span reads as Rust that names items: a path, a
/// type, a call, or a field chain, such as `self.items.len()` or
/// `Option<&str>`, with no space, quote, slash, or single colon, and no
/// leading bracket, which a protocol token such as `[DONE]` has.
fn rusty(span: &str) -> bool {
    let shaped = (span.chars()).all(|c| c.is_alphanumeric() || "_:.()<>&*!?,".contains(c));
    let starts = span.starts_with(|c: char| c.is_alphabetic() || "_&*".contains(c));
    shaped && starts && !span.split("::").any(|part| part.contains(':'))
}

/// Returns the identifiers a comment's prose names explicitly, each once
/// ignoring case, in order: every name inside a code span that reads as
/// Rust, and outside code spans every word with an underscore inside it,
/// every path, and every word with a capital right after a lowercase
/// letter, such as `HashMap`. A path counts by its last segment; a keyword,
/// a number, and a name of one letter are no names.
fn named(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (code, part) in spans(text) {
        if code && !rusty(part) {
            continue;
        }
        let paths = part.replace("::", "\u{0}");
        let runs = paths.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '\u{0}'));
        for run in runs.map(|run| run.trim_matches('\u{0}')) {
            let path = run.contains('\u{0}');
            let name = run.rsplit('\u{0}').next().unwrap_or(run);
            let bare = name.trim_matches('_');
            let explicit = code || path || bare.contains('_') || has_hump(bare);
            let word = name.starts_with(|c: char| c.is_alphabetic() || c == '_')
                && name.chars().count() > 1
                && name.chars().any(char::is_alphabetic);
            let lower = name.to_lowercase();
            let seen = out.iter().any(|known| known.to_lowercase() == lower);
            if explicit && word && !seen && !is_keyword(name) {
                out.push(name.to_owned());
            }
        }
    }
    out
}

/// Tells whether a word has a capital right after a lowercase letter.
fn has_hump(word: &str) -> bool {
    word.chars()
        .zip(word.chars().skip(1))
        .any(|(a, b)| a.is_lowercase() && b.is_uppercase())
}

/// The words of a statement fingerprint, as the comment detectors compare
/// them.
struct Written<'a> {
    /// The fingerprint: lowercase identifiers and operators, sorted, each
    /// once.
    idents: &'a [String],
    /// The words of its identifiers, split at underscores.
    words: BTreeSet<&'a str>,
    /// The stems of those words.
    stems: BTreeSet<String>,
}

impl<'a> Written<'a> {
    fn new(fingerprint: &'a [String]) -> Written<'a> {
        let identifiers = (fingerprint.iter())
            .filter(|entry| entry.starts_with(|c: char| c.is_alphanumeric() || c == '_'));
        let words: BTreeSet<&'a str> = identifiers
            .flat_map(|ident| ident.split('_').filter(|w| !w.is_empty()))
            .collect();
        let stems = words.iter().map(|word| stem(word).into_owned()).collect();
        Written {
            idents: fingerprint,
            words,
            stems,
        }
    }

    /// Tells whether the fingerprint holds a lowercase identifier.
    fn holds(&self, lower: &str) -> bool {
        (self.idents)
            .binary_search_by(|entry| entry.as_str().cmp(lower))
            .is_ok()
    }

    /// Tells whether the statements write an identifier a comment names:
    /// as one identifier, or as identifiers that hold each of its words, so
    /// that `items_len` matches `items.len()`.
    fn names(&self, name: &str) -> bool {
        let parts = words(name);
        self.holds(&name.to_lowercase())
            || (!parts.is_empty() && parts.iter().all(|part| self.words.contains(part.as_str())))
    }

    /// Tells whether the statements write a content word of a comment: as
    /// an identifier, or as a word of one with the same stem, each word of
    /// a snake case word alike.
    fn says(&self, word: &str) -> bool {
        let mut parts = word.split('_').filter(|w| !w.is_empty()).peekable();
        self.holds(word)
            || (parts.peek().is_some()
                && parts.all(|part| self.stems.contains(stem(part).as_ref())))
    }
}

#[cfg(test)]
#[path = "comments-tests.rs"]
mod tests;
