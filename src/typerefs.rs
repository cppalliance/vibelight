//! Finds type paths inside syn nodes, spells references and raw pointers with
//! the sigil after the inner type, and builds text with type references.

use std::iter::Peekable;
use std::mem;
use std::ops::Range;
use std::slice;

use proc_macro2::Span;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{
    Expr, Macro, Path, PathArguments, PointerMutability, ReturnType, TraitBound, Type,
    TypeParamBound, TypePath, TypePtr, TypeReference,
};

use crate::model::{FileId, Loc, ModId, RefId, Seg, Text, TypeRef, Written};
use crate::source::{Comment, SourceFile, normalize, scan};

/// The word that marks what can change. A reference, a pointer, or a
/// receiver without it is read-only.
pub(crate) const MUT: &str = "mut";

/// Returns the byte range a syn node covers in its file.
pub(crate) fn range_of<T: Spanned + ?Sized>(node: &T, file: &SourceFile) -> Range<usize> {
    let span = node.span();
    let start = file.start(span);
    let end = file.end(span).max(start);
    start..end
}

/// A type path found inside a node.
#[derive(Debug, Clone)]
struct Found {
    /// From the path's start to the end of its last segment's name.
    range: Range<usize>,
    /// The segment names, with any `r#` prefix removed.
    segments: Vec<String>,
    global: bool,
}

/// Collects the type paths and trait-bound paths a node holds, and the edits
/// that move each reference's and raw pointer's sigil after its inner type.
pub(crate) struct Finder<'a> {
    file: &'a SourceFile,
    found: Vec<Found>,
    /// Source to drop, such as the `&'a mut ` before an inner type.
    cuts: Vec<Range<usize>>,
    /// Text to write where an inner type ends, recorded innermost first so
    /// that suffixes at one position nest.
    inserts: Vec<(usize, String)>,
}

impl<'a> Finder<'a> {
    fn new(file: &'a SourceFile) -> Finder<'a> {
        Finder {
            file,
            found: Vec::new(),
            cuts: Vec::new(),
            inserts: Vec::new(),
        }
    }

    /// Visits `elem`, then records the edits that drop the sigil starting at
    /// `sigil` and write `suffix` after `elem`, with `elem` in parentheses
    /// when `needs_parens` says so.
    fn move_sigil(&mut self, sigil: Span, elem: &Type, suffix: String) {
        let start = self.file.start(sigil);
        let inner = range_of(elem, self.file);
        self.visit_type(elem);
        if start < inner.start {
            self.cuts.push(start..inner.start);
            if needs_parens(elem) {
                self.inserts.push((inner.start, "(".to_owned()));
                self.inserts.push((inner.end, format!("){suffix}")));
            } else {
                self.inserts.push((inner.end, suffix));
            }
        }
    }

    /// Records a path that is not inside a type, such as an impl's trait,
    /// along with the types in its generic arguments.
    pub(crate) fn bare_path(&mut self, path: &Path) {
        self.record(path);
        for segment in &path.segments {
            self.visit_path_arguments(&segment.arguments);
        }
    }

    fn record(&mut self, path: &Path) {
        let Some(last) = path.segments.last() else {
            return;
        };
        let start = match &path.leading_colon {
            Some(colons) => self.file.start(colons.spans[0]),
            None => self.file.start(path.segments[0].ident.span()),
        };
        let end = self.file.end(last.ident.span());
        if start >= end {
            return;
        }
        self.found.push(Found {
            range: start..end,
            segments: path
                .segments
                .iter()
                .map(|s| strip_raw(&s.ident.to_string()).to_owned())
                .collect(),
            global: path.leading_colon.is_some(),
        });
    }
}

impl<'ast> Visit<'ast> for Finder<'_> {
    fn visit_type_path(&mut self, node: &'ast TypePath) {
        match &node.qself {
            None => self.record(&node.path),
            Some(qself) => self.visit_type(&qself.ty),
        }
        for segment in &node.path.segments {
            self.visit_path_arguments(&segment.arguments);
        }
    }

    fn visit_trait_bound(&mut self, node: &'ast TraitBound) {
        self.record(&node.path);
        if let Some(lifetimes) = &node.lifetimes {
            self.visit_bound_lifetimes(lifetimes);
        }
        for segment in &node.path.segments {
            self.visit_path_arguments(&segment.arguments);
        }
    }

    fn visit_type_reference(&mut self, node: &'ast TypeReference) {
        let sigil = marked('&', node.mutability.is_some());
        let suffix = match &node.lifetime {
            Some(lifetime) => format!("{sigil} {lifetime}"),
            None => sigil,
        };
        self.move_sigil(node.and_token.spans[0], &node.elem, suffix);
    }

    fn visit_type_ptr(&mut self, node: &'ast TypePtr) {
        let mutable = matches!(node.mutability, PointerMutability::Mut(_));
        self.move_sigil(node.star_token.spans[0], &node.elem, marked('*', mutable));
    }

    fn visit_macro(&mut self, _: &'ast Macro) {}

    fn visit_expr(&mut self, node: &'ast Expr) {
        if let Expr::Block(_) = node {
            return;
        }
        visit::visit_expr(self, node);
    }
}

/// Removes a raw identifier's `r#` prefix.
pub(crate) fn strip_raw(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// The first private-use character, which marks a type reference while a
/// slice is normalized.
const MARK: u32 = 0xE000;
const MARKS: u32 = 0x1900;

/// Builds text from source slices, recording type references as it goes.
pub(crate) struct Slicer<'a> {
    pub(crate) file: &'a SourceFile,
    pub(crate) file_id: FileId,
    pub(crate) refs: &'a mut Vec<TypeRef>,
    pub(crate) module: ModId,
    pub(crate) generics: &'a [String],
}

impl Slicer<'_> {
    /// Returns a node's text with the type paths `visit` finds as references.
    pub(crate) fn node<T: Spanned + ?Sized>(
        &mut self,
        node: &T,
        visit: impl FnOnce(&mut Finder<'_>),
    ) -> Text {
        let range = range_of(node, self.file);
        self.range(range, visit).0
    }

    /// Returns the text of a byte range with the type paths `visit` finds as
    /// references, and each reference's id with its range.
    pub(crate) fn range(
        &mut self,
        range: Range<usize>,
        visit: impl FnOnce(&mut Finder<'_>),
    ) -> (Text, Vec<(Range<usize>, RefId)>) {
        let mut finder = Finder::new(self.file);
        visit(&mut finder);
        let Finder {
            mut found,
            cuts,
            inserts,
            ..
        } = finder;
        found.sort_by(|a, b| {
            a.range
                .start
                .cmp(&b.range.start)
                .then(b.range.end.cmp(&a.range.end))
        });
        let mut kept: Vec<Found> = Vec::new();
        let mut last_end = range.start;
        for item in found {
            let inside = item.range.start >= last_end && item.range.end <= range.end;
            if inside && kept.len() < MARKS as usize {
                last_end = item.range.end;
                kept.push(item);
            }
        }
        let text = &self.file.text;
        let slice = &text[range.clone()];
        if slice
            .chars()
            .any(|c| (MARK..MARK + MARKS).contains(&(c as u32)))
        {
            kept.clear();
        }

        let (raw, rust) = raws(text, &range, pieces(&kept, &cuts, &inserts, &range));
        let mut out = Text::default();
        let mut ids = Vec::new();
        let mut by_mark = vec![0; kept.len()];
        let normalized = normalize(&raw);
        for c in normalized.chars() {
            let code = c as u32;
            if (MARK..MARK + MARKS).contains(&code) {
                let item = &mut kept[(code - MARK) as usize];
                let id = self.refs.len();
                by_mark[(code - MARK) as usize] = id;
                self.refs.push(TypeRef {
                    text: self.file.clean(item.range.clone()),
                    path: mem::take(&mut item.segments),
                    global: item.global,
                    module: self.module,
                    generics: self.generics.to_vec(),
                    comment: false,
                    may_be_value: false,
                    res: None,
                    written: (self.file.origin.is_none()).then(|| Written {
                        loc: Loc {
                            file: self.file_id,
                            line: self.file.line_of(item.range.start),
                        },
                        offset: item.range.start,
                    }),
                    foreign: None,
                });
                out.push_ref(id);
                ids.push((item.range.clone(), id));
            } else {
                let mut buffer = [0u8; 4];
                out.push_str(c.encode_utf8(&mut buffer));
            }
        }
        let rust = normalize(&rust);
        if rust != normalized {
            out = out.spelled(respelled(&rust, &by_mark));
        }
        (out, ids)
    }
}

/// Builds a slice's two raw texts, each type name as its mark and each
/// comment as a space: the C++ one with each reference edit made, and the
/// Rust one as written.
fn raws(
    text: &str,
    range: &Range<usize>,
    pieces: Vec<(Range<usize>, Piece<'_>)>,
) -> (String, String) {
    let mut raw = String::with_capacity(range.len());
    let mut rust = String::with_capacity(range.len());
    let mut at = range.start;
    let comments = scan(text, range.clone());
    let mut comment = comments.iter().peekable();
    let mut gap = String::new();
    for (span, piece) in pieces {
        gap.clear();
        push_without_comments(&mut gap, text, at..span.start, &mut comment);
        raw.push_str(&gap);
        rust.push_str(&gap);
        match piece {
            Piece::Mark(index) => {
                let code = MARK + u32::try_from(index).unwrap_or(0);
                let mark = char::from_u32(code).unwrap_or(' ');
                raw.push(mark);
                rust.push(mark);
            }
            Piece::Cut => push_without_comments(&mut rust, text, span.clone(), &mut comment),
            Piece::Insert(suffix) => raw.push_str(suffix),
        }
        at = span.end;
        while comment.peek().is_some_and(|c| c.range.start < at) {
            comment.next();
        }
    }
    gap.clear();
    push_without_comments(&mut gap, text, at..range.end, &mut comment);
    raw.push_str(&gap);
    rust.push_str(&gap);
    (raw, rust)
}

/// Returns what follows the inner type of a reference or a pointer: the
/// sigil, after ` mut` when the target can change.
fn marked(sigil: char, mutable: bool) -> String {
    if mutable {
        format!(" {MUT}{sigil}")
    } else {
        sigil.to_string()
    }
}

/// Tells whether the inner type of a reference or a pointer prints inside
/// parentheses: a trait object or an `impl` type with a return type or more
/// than one bound, or a function pointer with a return type. Without them,
/// the suffix would read as part of the last bound or of the return type.
fn needs_parens(inner: &Type) -> bool {
    match inner {
        Type::TraitObject(object) => ambiguous(&object.bounds),
        Type::ImplTrait(bounded) => ambiguous(&bounded.bounds),
        Type::FnPtr(pointer) => matches!(pointer.output, ReturnType::Type(..)),
        _ => false,
    }
}

fn ambiguous<P>(bounds: &Punctuated<TypeParamBound, P>) -> bool {
    bounds.len() > 1
        || bounds.iter().any(|bound| match bound {
            TypeParamBound::Trait(t) => t.path.segments.iter().any(|segment| {
                matches!(&segment.arguments, PathArguments::Parenthesized(args)
                    if matches!(args.output, ReturnType::Type(..)))
            }),
            _ => false,
        })
}

/// One step of building a slice, at a source range.
enum Piece<'s> {
    /// The kept type name at this index.
    Mark(usize),
    /// Source to drop, such as the `&'a mut ` before an inner type.
    Cut,
    /// Text to write where an inner type ends.
    Insert(&'s str),
}

/// Orders a slice's type-name marks and reference edits by position. When an
/// edit falls outside the slice, inside a type name, or across another edit,
/// every edit is dropped and the slice keeps its source spelling.
fn pieces<'s>(
    kept: &[Found],
    cuts: &[Range<usize>],
    inserts: &'s [(usize, String)],
    range: &Range<usize>,
) -> Vec<(Range<usize>, Piece<'s>)> {
    let marks = || {
        kept.iter()
            .enumerate()
            .map(|(index, item)| (item.range.clone(), Piece::Mark(index)))
    };
    let mut all: Vec<(Range<usize>, Piece<'s>)> = inserts
        .iter()
        .map(|(at, suffix)| (*at..*at, Piece::Insert(suffix.as_str())))
        .chain(cuts.iter().map(|cut| (cut.clone(), Piece::Cut)))
        .chain(marks())
        .collect();
    all.sort_by_key(|(at, _)| at.start);
    let inside = |at: &Range<usize>| range.start <= at.start && at.end <= range.end;
    let apart = all.windows(2).all(|pair| pair[0].0.end <= pair[1].0.start);
    if apart && all.iter().all(|(at, _)| inside(at)) {
        all
    } else {
        marks().collect()
    }
}

/// Turns the normalized Rust text back into segments, each mark the
/// reference its type name got in the C++ pass.
fn respelled(rust: &str, by_mark: &[RefId]) -> Vec<Seg> {
    let mut spelled = Text::default();
    for c in rust.chars() {
        let code = c as u32;
        if (MARK..MARK + MARKS).contains(&code) {
            spelled.push_ref(by_mark[(code - MARK) as usize]);
        } else {
            let mut buffer = [0u8; 4];
            spelled.push_str(c.encode_utf8(&mut buffer));
        }
    }
    spelled.0
}

/// Appends `text[range]`, replacing each comment in it with one space.
fn push_without_comments(
    out: &mut String,
    text: &str,
    range: Range<usize>,
    comments: &mut Peekable<slice::Iter<'_, Comment>>,
) {
    let mut at = range.start;
    while let Some(comment) = comments.peek() {
        if comment.range.start >= range.end {
            break;
        }
        if comment.range.start >= at {
            out.push_str(&text[at..comment.range.start]);
            out.push(' ');
            at = comment.range.end.min(range.end);
        }
        comments.next();
    }
    if at < range.end {
        out.push_str(&text[at..range.end]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Slices the type of `type A = <ty>;`.
    fn slice(ty: &str) -> (Text, Vec<TypeRef>) {
        let file = SourceFile::new("a.rs".into(), &format!("type A = {ty};"));
        let item: syn::ItemType = syn::parse_str(&file.text).unwrap();
        let mut refs = Vec::new();
        let mut slicer = Slicer {
            file: &file,
            file_id: 0,
            refs: &mut refs,
            module: 0,
            generics: &[],
        };
        let text = slicer.node(&*item.ty, |f| f.visit_type(&item.ty));
        (text, refs)
    }

    const SLICE_CASES: &[(&str, &str, &[&str])] = &[
        ("Vec< Block >", "Vec<Block>", &["Vec", "Block"]),
        (
            "&'a   std::result::Result<\n    Prompt,\n    ParseError,\n>",
            "std::result::Result<Prompt, ParseError>& 'a",
            &["std::result::Result", "Prompt", "ParseError"],
        ),
        (
            "Box<dyn Fn(u32) -> Out /* note */ + Send>",
            "Box<dyn Fn(u32) -> Out + Send>",
            &["Box", "Fn", "u32", "Out", "Send"],
        ),
        ("<T as Trait>::Item", "<T as Trait>::Item", &["T"]),
    ];

    #[test]
    fn slicing_extracts_text_and_references() {
        for &(ty, want_text, want_refs) in SLICE_CASES {
            let (text, refs) = slice(ty);
            let names: Vec<String> = refs.iter().map(|r| r.path.join("::")).collect();
            assert_eq!(text.visible(&refs), want_text, "{ty}");
            assert_eq!(names, want_refs, "{ty}");
        }
    }

    #[test]
    fn the_rust_spelling_keeps_each_sigil_where_it_is_written() {
        let (text, refs) = slice("&'a mut Vec</* x */ &Block>");
        assert_eq!(text.visible(&refs), "Vec<Block&> mut& 'a");
        let rust = Text(text.rust().to_vec(), None);
        assert_eq!(rust.visible(&refs), "&'a mut Vec<&Block>");
        assert_eq!(
            refs.len(),
            2,
            "each name is one reference in both spellings"
        );
        let (plain, refs) = slice("Vec<Block>");
        assert_eq!(plain.visible(&refs), "Vec<Block>");
        assert_eq!(refs.len(), 2);
    }

    const SPELL_CASES: &[(&str, &str)] = &[
        ("&T", "T&"),
        ("&mut T", "T mut&"),
        ("*const T", "T*"),
        ("*mut T", "T mut*"),
        ("&Self", "Self&"),
        ("&'a T", "T& 'a"),
        ("&'a mut T", "T mut& 'a"),
        ("&'static str", "str& 'static"),
        ("&str", "str&"),
        ("&[T]", "[T]&"),
        ("&'a mut [T]", "[T] mut& 'a"),
        ("&dyn Trait", "dyn Trait&"),
        ("&mut impl Write", "impl Write mut&"),
        ("&(dyn Trait + Send)", "(dyn Trait + Send)&"),
        ("*const (dyn A + B)", "(dyn A + B)*"),
        ("&Vec<&T>", "Vec<T&>&"),
        ("Box<dyn Fn(&str) -> usize>", "Box<dyn Fn(str&) -> usize>"),
        ("Pin<&mut Self>", "Pin<Self mut&>"),
        ("&&T", "T&&"),
        ("*const *mut T", "T mut**"),
        ("&'a [&'a mut T]", "[T mut& 'a]& 'a"),
        ("fn(&str) -> &str", "fn(str&) -> str&"),
        ("fn(&mut T) -> &mut U", "fn(T mut&) -> U mut&"),
        ("&'a dyn Fn(&str) -> R", "(dyn Fn(str&) -> R)& 'a"),
        (
            "&mut impl FnMut(u8) -> bool",
            "(impl FnMut(u8) -> bool) mut&",
        ),
        ("*const dyn Fn() -> R", "(dyn Fn() -> R)*"),
        ("&fn(u8) -> u8", "(fn(u8) -> u8)&"),
        ("&dyn Fn() -> &R", "(dyn Fn() -> R&)&"),
        ("&mut (dyn A + B)", "(dyn A + B) mut&"),
        ("&(dyn Fn(&str) -> R + Send)", "(dyn Fn(str&) -> R + Send)&"),
        ("impl Fn(&T) -> &'a Section", "impl Fn(T&) -> Section& 'a"),
        ("&dyn Fn(u8)", "dyn Fn(u8)&"),
        ("&fn(u8)", "fn(u8)&"),
        ("& /* note */ mut T", "T mut&"),
        ("Vec<&'a /* note */ str>", "Vec<str& 'a>"),
        ("Vec<&T /* note */>", "Vec<T&>"),
        ("a::B<&T>::C", "a::B<&T>::C"),
    ];

    #[test]
    fn type_spelling_cases() {
        for &(ty, expected) in SPELL_CASES {
            let (text, refs) = slice(ty);
            assert_eq!(text.visible(&refs), expected, "{ty}");
        }
    }

    #[test]
    fn type_names_inside_stay_links() {
        let (text, refs) = slice("&mut Vec<&'a Block>");
        assert_eq!(text.visible(&refs), "Vec<Block& 'a> mut&");
        let names: Vec<String> = refs.iter().map(|r| r.path.join("::")).collect();
        assert_eq!(names, ["Vec", "Block"]);
        assert!(matches!(
            text.0.as_slice(),
            [Seg::Ref(0), Seg::Plain(open), Seg::Ref(1), Seg::Plain(close)]
                if open == "<" && close == "& 'a> mut&"
        ));
    }
}
