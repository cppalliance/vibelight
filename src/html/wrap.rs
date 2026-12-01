//! The long-line rule: breaks a declaration that does not fit in `MAX_WIDTH`.

use std::mem;

use crate::html::layout::{Line, Span, width};
use crate::model::TypeRef;

/// The widest a line may be, counting its indent and visible text.
pub(crate) const MAX_WIDTH: usize = 80;

/// A function declaration split where the long-line rule may break it.
pub(crate) struct FnParts {
    /// Qualifiers, name, and generics.
    pub(crate) head: Vec<Span>,
    pub(crate) params: Vec<ParamParts>,
    /// What follows the closing parenthesis, such as ` const`.
    pub(crate) after: Vec<Span>,
    /// The return type, without the arrow.
    pub(crate) ret: Option<Vec<Span>>,
    pub(crate) where_clause: Option<WhereParts>,
    /// The closing punctuation, `;`.
    pub(crate) end: Vec<Span>,
}

/// A `where` clause laid out both ways the long-line rule prints it.
pub(crate) struct WhereParts {
    /// `where` and the predicates joined by `, `.
    pub(crate) one: Vec<Span>,
    pub(crate) predicates: Vec<Vec<Span>>,
}

/// One parameter: the comment lines above it, at indent 0, and its text.
pub(crate) struct ParamParts {
    pub(crate) notes: Vec<Line>,
    pub(crate) text: Vec<Span>,
}

fn s(text: &str) -> Span {
    Span::Code(text.to_owned())
}

fn line(indent: usize, spans: Vec<Span>) -> Line {
    Line {
        indent,
        spans,
        trailing: None,
    }
}

/// Lays out a function declaration at `indent` under the long-line rule. A
/// parameter with a comment forces one parameter per line.
pub(crate) fn function(
    parts: FnParts,
    indent: usize,
    trailing: Option<String>,
    refs: &[TypeRef],
) -> Vec<Line> {
    let fits = |l: &Line| width(l.indent, &l.spans, refs) <= MAX_WIDTH;
    let forced = parts.params.iter().any(|p| !p.notes.is_empty());
    let mut pieces = Pieces::new(parts);

    let (mut current, first_fits) = if pieces.has_ret {
        let whole = line(
            indent,
            concat(&[&pieces.one, &[s(" -> ")], &pieces.ret, &pieces.finish]),
        );
        if !forced && fits(&whole) {
            return finished(vec![whole], trailing);
        }
        let split = vec![
            line(indent, concat(&[&pieces.one, &[s(" ->")]])),
            line(indent + 4, concat(&[&pieces.ret, &pieces.finish])),
        ];
        let first_fits = fits(&split[0]);
        if !forced && split.iter().all(fits) {
            return finished(split, trailing);
        }
        (split, first_fits)
    } else {
        let one = vec![line(indent, concat(&[&pieces.one, &pieces.finish]))];
        if !forced && fits(&one[0]) {
            return finished(one, trailing);
        }
        (one, false)
    };
    if (forced || !first_fits) && !pieces.params.is_empty() {
        current = one_per_line(&mut pieces, indent, &fits);
        if current.iter().all(fits) {
            return finished(current, trailing);
        }
    }
    if let Some(clause) = &pieces.where_clause {
        let mut last = current.pop().unwrap_or_default();
        if fits(&last) {
            current.push(last);
        } else {
            let keep = last.spans.len().saturating_sub(pieces.finish.len());
            last.spans.truncate(keep);
            current.push(last);
            current.extend(where_lines(clause, &pieces.end, indent + 4, refs));
        }
    }
    finished(current, trailing)
}

/// Lays out a `where` clause at `indent`, followed by `end`: on one line
/// when it fits, else `where` alone and one predicate per line, indented 4
/// more, every one but the last ending in a comma.
pub(crate) fn where_lines(
    clause: &WhereParts,
    end: &[Span],
    indent: usize,
    refs: &[TypeRef],
) -> Vec<Line> {
    let whole = line(indent, concat(&[&clause.one, end]));
    if width(indent, &whole.spans, refs) <= MAX_WIDTH {
        return vec![whole];
    }
    let mut lines = Vec::with_capacity(1 + clause.predicates.len());
    lines.push(line(indent, vec![Span::Key("where".to_owned())]));
    let count = clause.predicates.len();
    let comma = [s(",")];
    for (i, predicate) in clause.predicates.iter().enumerate() {
        let after = if i + 1 < count { &comma[..] } else { end };
        lines.push(line(indent + 4, concat(&[predicate, after])));
    }
    lines
}

/// The runs a function declaration is assembled from.
struct Pieces {
    head: Vec<Span>,
    params: Vec<ParamParts>,
    /// The head and parameters on one line, through the closing parenthesis
    /// and anything after it.
    one: Vec<Span>,
    /// The closing parenthesis and anything after it.
    tail: Vec<Span>,
    has_ret: bool,
    /// The return type.
    ret: Vec<Span>,
    where_clause: Option<WhereParts>,
    end: Vec<Span>,
    /// The `where` clause, if any, and the closing punctuation.
    finish: Vec<Span>,
}

impl Pieces {
    fn new(parts: FnParts) -> Pieces {
        let FnParts {
            head,
            params,
            after,
            ret,
            where_clause,
            end,
        } = parts;
        let mut tail = Vec::with_capacity(1 + after.len());
        tail.push(s(")"));
        tail.extend(after);
        let mut finish =
            Vec::with_capacity(where_clause.as_ref().map_or(0, |c| 1 + c.one.len()) + end.len());
        if let Some(clause) = &where_clause {
            finish.push(s(" "));
            finish.extend_from_slice(&clause.one);
        }
        finish.extend_from_slice(&end);
        let mut one = head.clone();
        one.push(s("("));
        for (i, param) in params.iter().enumerate() {
            if i > 0 {
                one.push(s(", "));
            }
            one.extend_from_slice(&param.text);
        }
        one.extend_from_slice(&tail);
        let has_ret = ret.is_some();
        Pieces {
            head,
            params,
            one,
            tail,
            has_ret,
            ret: ret.unwrap_or_default(),
            where_clause,
            end,
            finish,
        }
    }
}

/// Lays out one parameter per line, comments above each, with the tail on
/// the last parameter when it fits and broken after `->` when not.
fn one_per_line(pieces: &mut Pieces, indent: usize, fits: &impl Fn(&Line) -> bool) -> Vec<Line> {
    let mut head = mem::take(&mut pieces.head);
    head.push(s("("));
    let params = mem::take(&mut pieces.params);
    let count = params.len();
    let mut lines = Vec::with_capacity(1 + count);
    lines.push(line(indent, head));
    for (i, param) in params.into_iter().enumerate() {
        for note in param.notes {
            lines.push(line(indent + 4 + note.indent, note.spans));
        }
        let mut spans = param.text;
        if i + 1 < count {
            spans.push(s(","));
        }
        lines.push(line(indent + 4, spans));
    }
    let last = lines.pop().unwrap_or_default();
    let joined = if pieces.has_ret {
        line(
            indent + 4,
            concat(&[
                &last.spans,
                &pieces.tail,
                &[s(" -> ")],
                &pieces.ret,
                &pieces.finish,
            ]),
        )
    } else {
        line(
            indent + 4,
            concat(&[&last.spans, &pieces.tail, &pieces.finish]),
        )
    };
    if fits(&joined) || !pieces.has_ret {
        lines.push(joined);
    } else {
        lines.push(line(
            indent + 4,
            concat(&[&last.spans, &pieces.tail, &[s(" ->")]]),
        ));
        lines.push(line(indent + 4, concat(&[&pieces.ret, &pieces.finish])));
    }
    lines
}

fn concat(parts: &[&[Span]]) -> Vec<Span> {
    let len = parts.iter().map(|p| p.len()).sum();
    let mut out = Vec::with_capacity(len);
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

/// Lays out a type header: a `where` clause that makes it too long moves to
/// its own lines, indented 4 more.
pub(crate) fn header(
    mut spans: Vec<Span>,
    where_clause: Option<&WhereParts>,
    refs: &[TypeRef],
) -> Vec<Line> {
    let Some(clause) = where_clause else {
        return vec![line(0, spans)];
    };
    if width(0, &spans, refs) + 1 + width(0, &clause.one, refs) <= MAX_WIDTH {
        spans.push(s(" "));
        spans.extend_from_slice(&clause.one);
        return vec![line(0, spans)];
    }
    let mut lines = vec![line(0, spans)];
    lines.extend(where_lines(clause, &[], 4, refs));
    lines
}

fn finished(mut lines: Vec<Line>, trailing: Option<String>) -> Vec<Line> {
    if let Some(last) = lines.last_mut() {
        last.trailing = trailing;
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::tests::line_text;

    fn text(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| format!("{}{}", " ".repeat(l.indent), line_text(l, &[])))
            .collect()
    }

    fn parts(name: &str, params: &[&str], after: &str, ret: &str, clause: &str) -> FnParts {
        let opt = |t: &str| (!t.is_empty()).then(|| vec![s(t)]);
        FnParts {
            head: vec![s(name)],
            params: params
                .iter()
                .map(|p| ParamParts {
                    notes: Vec::new(),
                    text: vec![s(p)],
                })
                .collect(),
            after: opt(after).unwrap_or_default(),
            ret: opt(ret),
            where_clause: (!clause.is_empty()).then(|| WhereParts {
                one: vec![s(clause)],
                predicates: clause
                    .trim_start_matches("where ")
                    .split(", ")
                    .map(|p| vec![s(p)])
                    .collect(),
            }),
            end: vec![s(";")],
        }
    }

    /// `(label, indent, [name, after, ret, where_clause], params, expected_joined)`
    type WrapCase = (
        &'static str,
        usize,
        [&'static str; 4],
        &'static [&'static str],
        &'static str,
    );

    const LONG_PARAM: &str = "a_parameter_with_a_long_name: u64";

    const WRAP_CASES: &[WrapCase] = &[
        (
            "exactly max width does not break",
            0,
            [
                "fxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
                "",
                "",
                "",
            ],
            &["a: u8"],
            "fxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx(a: u8);",
        ),
        (
            "one column past max width breaks after arrow",
            4,
            [
                "fxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
                "",
                "u32",
                "",
            ],
            &["a: u8"],
            "    fxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx(a: u8) ->\n        u32;",
        ),
        (
            "long parameter list puts one parameter per line",
            0,
            ["f", "", "u8", ""],
            &[LONG_PARAM, LONG_PARAM, LONG_PARAM],
            "f(\n    a_parameter_with_a_long_name: u64,\n    a_parameter_with_a_long_name: u64,\n    a_parameter_with_a_long_name: u64) -> u8;",
        ),
        (
            "where clause moves last when it fits on one line",
            4,
            [
                "f<T>",
                "",
                "",
                "where T: Clone + Clone + Clone + Clone + Clone + Clone + Clone + Clone",
            ],
            &["name: &str", "value: T"],
            "    f<T>(\n        name: &str,\n        value: T)\n        where T: Clone + Clone + Clone + Clone + Clone + Clone + Clone + Clone;",
        ),
        (
            "where clause over width goes one predicate per line",
            4,
            [
                "f<A, B>",
                "",
                "",
                "where A: Clone + Clone + Clone + Clone + Clone, B: Send + Send + Send + Send + Send",
            ],
            &["a: A", "b: B"],
            "    f<A, B>(\n        a: A,\n        b: B)\n        where\n            A: Clone + Clone + Clone + Clone + Clone,\n            B: Send + Send + Send + Send + Send;",
        ),
        (
            "mut receiver with long return type and where clause",
            4,
            [
                "update<T>",
                " mut",
                "Result<Option<VeryLongReturnValueType<T>>, Error>",
                "where T: Clone + Debug + Default + Send + Sync",
            ],
            &["key: &str", "value: T"],
            "    update<T>(key: &str, value: T) mut ->\n        Result<Option<VeryLongReturnValueType<T>>, Error>\n        where T: Clone + Debug + Default + Send + Sync;",
        ),
        (
            "unbreakable parameter line stays intact",
            0,
            ["f", "", "", ""],
            &[
                "p: xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
            ],
            "f(\n    p: xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx);",
        ),
    ];

    #[test]
    fn function_wrapping_follows_width_and_clause_rules() {
        assert_eq!(WRAP_CASES[0].4.len(), MAX_WIDTH);
        for &(label, indent, [name, after, ret, clause], params, expected) in WRAP_CASES {
            let lines = function(parts(name, params, after, ret, clause), indent, None, &[]);
            assert_eq!(text(&lines).join("\n"), expected, "{label}");
        }
    }

    #[test]
    fn a_commented_parameter_list_stays_packed() {
        let mut commented = parts("f", &["a: u8", "b: u8"], "", "", "");
        commented.params[0].notes = vec![line(0, vec![s("// first")])];
        commented.params[1].notes = vec![line(0, vec![s("// second")])];
        let lines = function(commented, 4, None, &[]);
        assert_eq!(
            text(&lines).join("\n"),
            "    f(\n        // first\n        a: u8,\n        // second\n        b: u8);"
        );
    }
}
