//! The types that detectors compare: tokens in their Rust spelling, each
//! name standing for what it reaches with no lifetime but `'static`, and
//! what a type is made of once references, options, and wrappers are
//! peeled.

use crate::analysis::{AnalysisRun, ItemId};
use crate::model::{RefId, Seg, Text};
use crate::prelude::item_path;

/// The standard collections and the common map and set crates' ones, by
/// the last segment of their path.
const COLLECTIONS: [&str; 10] = [
    "BTreeMap",
    "BTreeSet",
    "BinaryHeap",
    "HashMap",
    "HashSet",
    "IndexMap",
    "IndexSet",
    "LinkedList",
    "Vec",
    "VecDeque",
];

/// The pointers, cells, locks, and wrappers that [`Ty::core`] peels, by
/// the last segment of their path; a `Result` gives its value.
const PEELED: [&str; 15] = [
    "Arc",
    "Box",
    "Cell",
    "Cow",
    "LazyLock",
    "ManuallyDrop",
    "Mutex",
    "OnceCell",
    "OnceLock",
    "Pin",
    "Rc",
    "RefCell",
    "Result",
    "RwLock",
    "Weak",
];

/// One token of a compared type.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Tok {
    /// A name, as what it reaches: `#3::parse::Args` for an item of target
    /// 3, `std::string::String` for an item outside the run, `$T` for a
    /// generic parameter, `Self`, or the path as written when nothing
    /// resolves.
    Name(String),
    /// A keyword, a number, a `'static` lifetime, or punctuation.
    Code(String),
}

impl Tok {
    pub(crate) fn code(&self) -> Option<&str> {
        match self {
            Tok::Code(code) => Some(code),
            Tok::Name(_) => None,
        }
    }
}

/// A type, a generic parameter list, or a `where` clause, as compared
/// tokens.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Ty(pub(crate) Vec<Tok>);

/// Returns what reference `r` of target `t` names, as a [`Tok::Name`]
/// holds it; a name that reaches `own` is `Self`.
pub(crate) fn identity(run: &AnalysisRun<'_>, t: usize, r: RefId, own: Option<ItemId>) -> String {
    if let Some(item) = run.item_of_ref(t, r) {
        if Some(item) == own {
            return "Self".to_owned();
        }
        return item_name(run, item);
    }
    let reference = &run.krates[t].refs[r];
    if let Some(path) = reference.outside().and_then(item_path) {
        return path;
    }
    let written = reference.path.join("::");
    match reference.path.first() {
        Some(first) if reference.generics.contains(first) => format!("${written}"),
        _ => written,
    }
}

/// Returns an item of the run as a [`Tok::Name`] holds it.
pub(crate) fn item_name(run: &AnalysisRun<'_>, item: ItemId) -> String {
    format!("#{}::{}", item.target, run.path(item).join("::"))
}

/// Returns the last segment of a name as [`Tok::Name`] holds it, without
/// a generic parameter's mark.
pub(crate) fn leaf(name: &str) -> &str {
    let last = name.rsplit("::").next().unwrap_or(name);
    last.strip_prefix('$').unwrap_or(last)
}

/// Renders tokens as one string, formatting each [`Tok::Name`] with `name`.
pub(crate) fn render_toks(toks: &[Tok], name: impl Fn(&str) -> &str) -> String {
    let mut out = String::new();
    let mut wordy = false;
    for tok in toks {
        let (text, word) = match tok {
            Tok::Name(n) => (name(n), true),
            Tok::Code(c) => (c.as_str(), c.starts_with(|c: char| is_word(c) || c == '\'')),
        };
        if wordy && word {
            out.push(' ');
        }
        out.push_str(text);
        wordy = word;
    }
    out
}

/// Returns the primitive a resolved name stands for, such as `u32` or `str`.
pub(crate) fn primitive_name(name: &str) -> Option<&str> {
    name.strip_prefix("std::primitive::")
}

/// Returns the primitive a token slice names, such as `u32` or `str`.
pub(crate) fn primitive_toks(toks: &[Tok]) -> Option<&str> {
    match toks {
        [Tok::Name(name)] => primitive_name(name),
        _ => None,
    }
}

/// Returns the head name's last segment for a generic token slice `Head<...>`.
pub(crate) fn generic_head(toks: &[Tok]) -> Option<&str> {
    let [
        Tok::Name(head),
        Tok::Code(open),
        inner @ ..,
        Tok::Code(close),
    ] = toks
    else {
        return None;
    };
    (open == "<" && close == ">" && balanced(inner)).then(|| leaf(head))
}

/// Tells whether a token slice is a slice `[T]`.
pub(crate) fn is_slice_toks(toks: &[Tok]) -> bool {
    let [Tok::Code(open), inner @ .., Tok::Code(close)] = toks else {
        return false;
    };
    let array = inner.iter().any(|t| t.code() == Some(";"));
    open == "[" && close == "]" && !array && balanced(inner)
}

/// Tells whether a token slice is a collection or a slice.
pub(crate) fn is_collection_toks(toks: &[Tok]) -> bool {
    generic_head(toks).is_some_and(|head| COLLECTIONS.contains(&head)) || is_slice_toks(toks)
}

/// Appends items separated by `sep` into `out`.
pub(crate) fn push_join_fmt<T>(
    out: &mut String,
    items: impl IntoIterator<Item = T>,
    sep: &str,
    mut write_item: impl FnMut(&mut String, T),
) {
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            out.push_str(sep);
        }
        write_item(out, item);
    }
}

/// Formats items separated by `sep` into one string buffer.
pub(crate) fn join_fmt<T>(
    items: impl IntoIterator<Item = T>,
    sep: &str,
    write_item: impl FnMut(&mut String, T),
) -> String {
    let mut out = String::new();
    push_join_fmt(&mut out, items, sep, write_item);
    out
}

/// Formats items wrapped in backticks, separated by `, `.
pub(crate) fn backticked<S: AsRef<str>>(items: impl IntoIterator<Item = S>) -> String {
    join_fmt(items, ", ", |out, item| {
        out.push('`');
        out.push_str(item.as_ref());
        out.push('`');
    })
}

impl Ty {
    /// Reads a text of target `t` in its Rust spelling.
    pub(crate) fn of(run: &AnalysisRun<'_>, t: usize, text: &Text, own: Option<ItemId>) -> Ty {
        Ty::segs(run, t, text.rust(), own)
    }

    /// Reads segments of target `t`.
    pub(crate) fn segs(run: &AnalysisRun<'_>, t: usize, segs: &[Seg], own: Option<ItemId>) -> Ty {
        let mut toks = Vec::new();
        for seg in segs {
            match seg {
                Seg::Plain(text) => lex(text, &mut toks),
                Seg::Ref(r) => toks.push(Tok::Name(identity(run, t, *r, own))),
            }
        }
        Ty(tidy(toks))
    }

    /// Builds a type of one name.
    fn name(name: &str) -> Ty {
        Ty(vec![Tok::Name(name.to_owned())])
    }

    /// Returns the tokens as one string, each name as what it reaches.
    pub(crate) fn key(&self) -> String {
        self.render(|name| name)
    }

    /// Returns the tokens as a reader sees them, each name as its last
    /// segment.
    pub(crate) fn shown(&self) -> String {
        self.render(leaf)
    }

    /// Returns a field or a parameter as the evidence shows it, such as
    /// `` `names: Vec<String>` ``.
    pub(crate) fn typed(&self, name: &str) -> String {
        format!("`{name}: {}`", self.shown())
    }

    fn render(&self, name: impl Fn(&str) -> &str) -> String {
        render_toks(&self.0, name)
    }

    /// Returns the type's tokens without leading `&`, `'static`, and `mut`.
    pub(crate) fn deref_toks(&self) -> &[Tok] {
        let mut toks = self.0.as_slice();
        while let Some((first, rest)) = toks.split_first() {
            if !matches!(first.code(), Some("&" | "mut" | "'static")) {
                break;
            }
            toks = rest;
        }
        toks
    }

    /// Returns the type without the `&`, `'static`, and `mut` before it.
    pub(crate) fn deref(&self) -> Ty {
        Ty(self.deref_toks().to_vec())
    }

    /// Returns the head name and the generic arguments of a type written as
    /// one name and one argument list, such as `Option<u8>`.
    pub(crate) fn generic(&self) -> Option<(&str, Vec<Ty>)> {
        let [
            Tok::Name(head),
            Tok::Code(open),
            inner @ ..,
            Tok::Code(close),
        ] = self.0.as_slice()
        else {
            return None;
        };
        (open == "<" && close == ">" && balanced(inner)).then(|| (head.as_str(), split(inner)))
    }

    /// Returns what an `Option` holds.
    pub(crate) fn option(&self) -> Option<Ty> {
        match self.generic()? {
            ("std::option::Option", mut args) if args.len() == 1 => args.pop(),
            _ => None,
        }
    }

    /// Tells whether the type is a `Result`: the standard one, or an alias
    /// named `Result`.
    pub(crate) fn is_result(&self) -> bool {
        self.generic()
            .is_some_and(|(head, _)| leaf(head) == "Result")
    }

    /// Returns the parts of a tuple of two or more.
    pub(crate) fn tuple(&self) -> Option<Vec<Ty>> {
        let [Tok::Code(open), inner @ .., Tok::Code(close)] = self.0.as_slice() else {
            return None;
        };
        if open != "(" || close != ")" || !balanced(inner) {
            return None;
        }
        let parts = split(inner);
        (parts.len() > 1).then_some(parts)
    }

    pub(crate) fn is_unit(&self) -> bool {
        matches!(self.0.as_slice(), [Tok::Code(o), Tok::Code(c)] if o == "(" && c == ")")
    }

    /// Returns the primitive the type is, such as `u32` or `str`.
    fn primitive(&self) -> Option<&str> {
        primitive_toks(&self.0)
    }

    pub(crate) fn is_bool(&self) -> bool {
        self.primitive() == Some("bool")
    }

    /// Tells whether the type is `String` or `str`.
    pub(crate) fn is_string(&self) -> bool {
        matches!(self.0.as_slice(), [Tok::Name(n)]
            if n == "std::string::String" || n == "std::primitive::str")
    }

    /// Tells whether the type is a collection or a slice.
    pub(crate) fn is_collection(&self) -> bool {
        is_collection_toks(&self.0)
    }

    /// Returns what a slice `[T]` holds.
    fn slice(&self) -> Option<Ty> {
        let [Tok::Code(open), inner @ .., Tok::Code(close)] = self.0.as_slice() else {
            return None;
        };
        let array = inner.iter().any(|t| t.code() == Some(";"));
        (open == "[" && close == "]" && !array && balanced(inner)).then(|| Ty(inner.to_vec()))
    }

    /// Tells whether a name in the type is a generic parameter or `Self`.
    pub(crate) fn is_generic(&self) -> bool {
        self.names().any(|n| n.starts_with('$') || n == "Self")
    }

    /// Returns the names in the type, in order.
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|tok| match tok {
            Tok::Name(name) => Some(name.as_str()),
            Tok::Code(_) => None,
        })
    }

    /// Returns the type a name or a role stands for: without references or
    /// an `Option` around it, `str` as `String`, `Path` as `PathBuf`,
    /// `OsStr` as `OsString`, and a slice as a `Vec`.
    pub(crate) fn base(&self) -> Ty {
        let mut ty = self.deref();
        if let Some(inner) = ty.option() {
            ty = inner.deref();
        }
        if let Some(inner) = ty.slice() {
            let mut toks = vec![Tok::Name("std::vec::Vec".to_owned()), punct("<")];
            toks.extend(inner.0);
            toks.push(punct(">"));
            return Ty(toks);
        }
        let owned = match ty.0.as_slice() {
            [Tok::Name(name)] => match name.as_str() {
                "std::primitive::str" => "std::string::String",
                "std::path::Path" => "std::path::PathBuf",
                "std::ffi::OsStr" => "std::ffi::OsString",
                _ => return ty,
            },
            _ => return ty,
        };
        Ty::name(owned)
    }

    /// Returns the type a role holds at heart: [`Ty::base`] after every
    /// [`PEELED`] wrapper and every `impl Into`, `impl AsRef`, or `impl
    /// Borrow` around it is peeled, with an atomic as its primitive.
    pub(crate) fn core(&self) -> Ty {
        let mut ty = self.base();
        loop {
            let peeled = match ty.generic() {
                Some((head, args)) if PEELED.contains(&leaf(head)) => {
                    let one = args.len() == 1 || leaf(head) == "Result";
                    args.into_iter().next().filter(|_| one)
                }
                _ => None,
            };
            match peeled.or_else(|| ty.conversion()).or_else(|| ty.atomic()) {
                Some(inner) => ty = inner.base(),
                None => return ty,
            }
        }
    }

    /// Returns what `impl Into<T>`, `impl AsRef<T>`, or `impl Borrow<T>`
    /// converts to.
    fn conversion(&self) -> Option<Ty> {
        let [
            Tok::Code(word),
            Tok::Name(head),
            Tok::Code(open),
            inner @ ..,
            Tok::Code(close),
        ] = self.0.as_slice()
        else {
            return None;
        };
        let converts = matches!(leaf(head), "AsRef" | "Borrow" | "Into");
        let one = word == "impl" && converts && open == "<" && close == ">";
        (one && balanced(inner)).then(|| Ty(inner.to_vec()))
    }

    /// Returns the primitive a standard atomic holds, such as `u64` for
    /// `AtomicU64`.
    fn atomic(&self) -> Option<Ty> {
        let [Tok::Name(name)] = self.0.as_slice() else {
            return None;
        };
        let rest = name.strip_prefix("std::sync::atomic::Atomic")?;
        Some(Ty(vec![Tok::Name(format!(
            "std::primitive::{}",
            rest.to_lowercase()
        ))]))
    }

    /// Tells whether the type is `impl` or `dyn` some trait.
    pub(crate) fn is_opaque(&self) -> bool {
        (self.0.iter()).any(|tok| matches!(tok.code(), Some("dyn" | "impl")))
    }

    /// Tells whether every name in the type, and there is one, is `std`'s.
    pub(crate) fn is_std(&self) -> bool {
        let mut names = self.names().peekable();
        names.peek().is_some() && names.all(|name| name.starts_with("std::"))
    }
}

fn punct(text: &str) -> Tok {
    Tok::Code(text.to_owned())
}

/// Tells whether brackets of every kind open and close in order.
fn balanced(toks: &[Tok]) -> bool {
    let mut depth = 0usize;
    for tok in toks {
        match tok.code() {
            Some("<" | "(" | "[") => depth += 1,
            Some(">" | ")" | "]") => match depth.checked_sub(1) {
                Some(less) => depth = less,
                None => return false,
            },
            _ => {}
        }
    }
    depth == 0
}

/// Splits tokens at their top-level commas.
fn split(toks: &[Tok]) -> Vec<Ty> {
    let mut parts = vec![Vec::new()];
    let mut depth = 0usize;
    for tok in toks {
        match tok.code() {
            Some("<" | "(" | "[") => depth += 1,
            Some(">" | ")" | "]") => depth = depth.saturating_sub(1),
            Some(",") if depth == 0 => {
                parts.push(Vec::new());
                continue;
            }
            _ => {}
        }
        if let Some(part) = parts.last_mut() {
            part.push(tok.clone());
        }
    }
    parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .map(Ty)
        .collect()
}

/// Tells whether a character can be part of an identifier or a number.
pub(crate) fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Appends the tokens of plain type text, leaving out every lifetime but
/// `'static`.
fn lex(text: &str, out: &mut Vec<Tok>) {
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c.is_whitespace() {
            rest = &rest[c.len_utf8()..];
        } else if is_word(c) || c == '\'' {
            let after = &rest[c.len_utf8()..];
            let end = c.len_utf8() + after.find(|ch: char| !is_word(ch)).unwrap_or(after.len());
            let word = &rest[..end];
            if !word.starts_with('\'') || word == "'static" {
                out.push(Tok::Code(word.to_owned()));
            }
            rest = &rest[end..];
        } else {
            let len = if rest.starts_with("::") || rest.starts_with("->") {
                2
            } else {
                c.len_utf8()
            };
            out.push(Tok::Code(rest[..len].to_owned()));
            rest = &rest[len..];
        }
    }
}

/// Drops what leaving lifetimes out leaves behind: empty angle brackets,
/// and a comma or a `+` with nothing on one side.
fn tidy(toks: Vec<Tok>) -> Vec<Tok> {
    let mut out: Vec<Tok> = Vec::with_capacity(toks.len());
    let mut iter = toks.into_iter().peekable();
    while let Some(tok) = iter.next() {
        let at_end = iter.peek().is_none();
        let next = iter.peek().and_then(Tok::code);
        let prev = out.last().and_then(Tok::code);
        let lone = match tok.code() {
            Some(">") if prev == Some("<") => {
                out.pop();
                continue;
            }
            Some(",") => {
                matches!(prev, Some("<" | "(" | "[" | ",")) || matches!(next, Some(">" | "]"))
            }
            Some("+") => {
                out.is_empty()
                    || at_end
                    || matches!(prev, Some("<" | "(" | "," | "+" | ":"))
                    || matches!(next, Some(">" | ")" | "]" | ","))
            }
            _ => false,
        };
        if !lone {
            out.push(tok);
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::md::leads::tests::{finds, lib};

    /// A positive and close-negative single-library test case for one lead detector.
    pub(crate) struct Case {
        label: &'static str,
        id: &'static str,
        positive: &'static str,
        expected: &'static [&'static str],
        negative: &'static str,
    }

    impl Case {
        pub(crate) const fn new(
            id: &'static str,
            positive: &'static str,
            expected: &'static [&'static str],
            negative: &'static str,
        ) -> Self {
            Self::labeled(id, id, positive, expected, negative)
        }

        pub(crate) const fn labeled(
            label: &'static str,
            id: &'static str,
            positive: &'static str,
            expected: &'static [&'static str],
            negative: &'static str,
        ) -> Self {
            Self {
                label,
                id,
                positive,
                expected,
                negative,
            }
        }

        pub(crate) const fn positive(
            label: &'static str,
            id: &'static str,
            positive: &'static str,
            expected: &'static [&'static str],
        ) -> Self {
            Self::labeled(label, id, positive, expected, "")
        }

        pub(crate) const fn negative(
            label: &'static str,
            id: &'static str,
            negative: &'static str,
        ) -> Self {
            Self::labeled(label, id, "", &[], negative)
        }
    }

    fn check_case(label: &str, id: &str, positive: &str, expected: &[&str], negative: &str) {
        if label == id && !positive.is_empty() && !negative.is_empty() {
            finds(id, positive, expected, negative);
            return;
        }
        if !positive.is_empty() || !expected.is_empty() {
            assert_eq!(lib(positive, id), expected, "{label} ({id} positive)");
        }
        if !negative.is_empty() {
            assert_eq!(
                lib(negative, id),
                Vec::<String>::new(),
                "{label} ({id} negative)"
            );
        }
    }

    /// Asserts every [`Case`] in `cases`, naming the row label on failure.
    pub(crate) fn check_cases(cases: &[Case]) {
        for case in cases {
            check_case(
                case.label,
                case.id,
                case.positive,
                case.expected,
                case.negative,
            );
        }
    }

    /// Asserts every [`Case`] in `cases` with `prefix` prepended to both libraries.
    pub(crate) fn check_cases_with(prefix: &str, cases: &[Case]) {
        for case in cases {
            let pos = (!case.positive.is_empty()).then(|| format!("{prefix}{}", case.positive));
            let neg = (!case.negative.is_empty()).then(|| format!("{prefix}{}", case.negative));
            check_case(
                case.label,
                case.id,
                pos.as_deref().unwrap_or(""),
                case.expected,
                neg.as_deref().unwrap_or(""),
            );
        }
    }

    /// Builds a type from pieces: one with `::` or a leading `$` is a
    /// name, and any other is plain text.
    fn ty(pieces: &[&str]) -> Ty {
        let mut out = Vec::new();
        for piece in pieces {
            if piece.contains("::") || piece.starts_with('$') {
                out.push(Tok::Name((*piece).to_owned()));
            } else {
                lex(piece, &mut out);
            }
        }
        Ty(tidy(out))
    }

    #[test]
    fn lifetimes_leave_no_trace_but_static_stays() {
        let map = ty(&[
            "&'a ",
            "std::collections::BTreeMap",
            "<'a, ",
            "std::string::String",
            ">",
        ]);
        assert_eq!(map.shown(), "&BTreeMap<String>");
        assert_eq!(ty(&["#0::Iter", "<'_>"]).shown(), "Iter");
        assert_eq!(
            ty(&["&'static ", "std::primitive::str"]).shown(),
            "&'static str"
        );
        let bounded = ty(&["Box<dyn ", "#0::Run", " + 'a + ", "std::marker::Send", ">"]);
        assert_eq!(bounded.shown(), "Box<dyn Run+Send>");
        assert_eq!(
            bounded.key(),
            "Box<dyn #0::Run+std::marker::Send>",
            "a key keeps what each name reaches"
        );
    }

    #[test]
    fn a_type_splits_into_its_parts() {
        let option = ty(&["std::option::Option", "<&", "std::primitive::bool", ">"]);
        assert_eq!(option.option().map(|t| t.deref().is_bool()), Some(true));
        let tuple = ty(&[
            "(",
            "std::primitive::u8",
            ", ",
            "std::vec::Vec",
            "<(",
            "$T",
            ", ",
            "$U",
            ")>)",
        ]);
        let parts = tuple.tuple().unwrap();
        assert_eq!(parts.len(), 2);
        assert!(parts[1].is_collection() && parts[1].is_generic());
        assert!(ty(&["(", ")"]).is_unit());
        assert!(ty(&["[", "std::primitive::u8", "]"]).is_collection());
        assert!(!ty(&["[", "std::primitive::u8", "; 4]"]).is_collection());
        let slice = ty(&["&[", "std::primitive::str", "]"]);
        assert_eq!(slice.base().shown(), "Vec<str>");
        assert_eq!(ty(&["&", "std::path::Path"]).base().shown(), "PathBuf");
    }

    #[test]
    fn a_core_type_drops_its_wrappers() {
        let held = ty(&[
            "std::sync::Arc",
            "<",
            "std::sync::Mutex",
            "<",
            "#0::Inner",
            ">>",
        ]);
        assert_eq!(held.core().shown(), "Inner");
        let into = ty(&[
            "impl ",
            "std::convert::Into",
            "<",
            "std::string::String",
            ">",
        ]);
        assert_eq!(into.core(), ty(&["std::string::String"]));
        let shared = ty(&["std::sync::Arc", "<", "std::primitive::str", ">"]);
        assert_eq!(shared.core(), ty(&["std::string::String"]));
        assert_eq!(ty(&["std::sync::atomic::AtomicU64"]).core().shown(), "u64");
        let result = ty(&[
            "std::result::Result",
            "<",
            "#0::Form",
            ", ",
            "#0::Rejection",
            ">",
        ]);
        assert_eq!(result.core().shown(), "Form");
        assert!(ty(&["dyn ", "#0::Run"]).is_opaque());
        assert!(ty(&["(", "std::string::String", ", ", "std::path::PathBuf", ")"]).is_std());
        assert!(!ty(&["std::vec::Vec", "<", "#0::Form", ">"]).is_std());
    }
}
