//! The lexical census of a run: how often each scanned source writes each
//! name, split by source and context, and the qualified paths it writes,
//! kept apart from the bare names. It lexes each target's module tree,
//! the files that test-only `mod` items load, each package's tests, benches,
//! examples, and build script, and each library's compiled doc tests, and
//! counts the names that the run declares. A hit shows that code writes a
//! name, never that it uses an item: macro expansion, generated files,
//! disabled `cfg` selection, dynamic dispatch, and code outside the run go
//! unseen.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::mem;
use std::ops::Range;

use proc_macro2::{Delimiter, LineColumn, Spacing, Span, TokenStream, TokenTree};

use crate::analysis::{Extra, PackageInfo, Scopes, TargetInfo, innermost};
use crate::macros;
use crate::model::{Crate, FileId, ItemKind, Loc, MemberKind, ModId, Seg, Shape, VariantFields};
use crate::root::TargetKind;
use crate::source::SourceFile;

/// Index into [`Census::sources`].
pub(crate) type SourceId = usize;

/// The kind of code a hit is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Context {
    /// A target's module tree, outside its test-only nodes.
    Production,
    /// Test-only code: a `cfg(test)` node, a file that a test-only `mod`
    /// item loads, or a package test.
    Test,
    /// A package bench.
    Bench,
    /// A package example.
    Example,
    /// A package build script.
    Build,
    /// A compiled Rust code block in a library's doc text.
    Doctest,
}

/// How a hit writes its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Form {
    /// Any other place: a path segment, a type, a binding, or an attribute.
    Plain,
    /// The name of a method call, `.name(` or `.name::<`.
    Method,
    /// A name after a dot that no call follows, such as a field, `.name`.
    Field,
    /// The name of a macro invocation, `name!`.
    Macro,
}

/// Whether the census read a source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scan {
    Lexed,
    /// The file cannot be read.
    Unreadable,
    /// The text does not lex as Rust tokens.
    Unlexable,
}

/// One text the census reads.
#[derive(Clone, Debug)]
pub(crate) struct Source {
    pub(crate) package: usize,
    /// The target whose module tree, test-only `mod` items, or doc text
    /// holds the text; `None` for a package's tests, benches, examples, and
    /// build script.
    pub(crate) target: Option<usize>,
    /// The crate-relative path, with forward slashes.
    pub(crate) rel: String,
    /// The target's file that holds the text: a file of its module tree, or
    /// the file of a documented node.
    pub(crate) file: Option<FileId>,
    /// What the text's hits count as. In a file of a module tree, the hits
    /// inside test-only nodes count as `Test` instead.
    pub(crate) context: Context,
    /// The line the text starts on: 1 for a file, and the documented node's
    /// line for a doc test.
    pub(crate) line: u32,
    pub(crate) scan: Scan,
}

/// How often one source writes one name in one context and form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TokenHit {
    pub(crate) source: SourceId,
    pub(crate) context: Context,
    pub(crate) form: Form,
    /// Whether the name is inside a macro's arguments or a `macro_rules!`
    /// body.
    pub(crate) in_macro: bool,
    pub(crate) count: usize,
}

/// A path of two or more segments that a source writes, such as
/// `parse::Args` or `crate::run`. A `use` group gives one path for each
/// name it brings in.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct QualifiedPathHit {
    pub(crate) source: SourceId,
    /// The line of its first segment; the paths of a doc test carry the
    /// documented node's line.
    pub(crate) line: u32,
    /// The segments, without `r#`.
    pub(crate) segments: Vec<String>,
    /// True for a path that starts with `::`.
    pub(crate) global: bool,
    pub(crate) context: Context,
    pub(crate) in_macro: bool,
    /// The innermost module of the target's tree that holds the path;
    /// `None` outside the files of the tree.
    pub(crate) module: Option<ModId>,
}

/// How often the scanned sources write one name, beside how many items of
/// the run declare it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NameCount {
    /// The items of the run with this name; each declaration writes the
    /// name once.
    pub(crate) declared: usize,
    /// The hits by package, target, and context.
    pub(crate) by_place: BTreeMap<(usize, Option<usize>, Context), usize>,
}

impl NameCount {
    /// Returns every token hit of the name.
    pub(crate) fn total(&self) -> usize {
        self.by_place.values().sum()
    }

    /// Returns the name-use count: the hits that are not declarations.
    pub(crate) fn uses(&self) -> usize {
        self.total().saturating_sub(self.declared)
    }
}

/// The census of a run.
#[derive(Debug, Default)]
pub(crate) struct Census {
    /// Each target's tree files, in target and file order, then the files
    /// that the test-only `mod` items of each target load, then each
    /// package's files, then the doc tests.
    pub(crate) sources: Vec<Source>,
    /// The first source of each target's tree files.
    pub(crate) tree: Vec<SourceId>,
    /// Each name's hits, sorted by source, context, form, and macro flag.
    /// Keywords and lifetimes are no names.
    pub(crate) tokens: BTreeMap<String, Vec<TokenHit>>,
    /// Sorted by source, line, and segments.
    pub(crate) paths: Vec<QualifiedPathHit>,
    /// The index in `paths` of each path, by its last segment.
    pub(crate) by_last: BTreeMap<String, Vec<usize>>,
    /// The index in `paths` of each path, by its first segment.
    pub(crate) by_first: BTreeMap<String, Vec<usize>>,
    /// How many items of the run declare each name.
    pub(crate) declarations: BTreeMap<String, usize>,
}

impl Census {
    /// Builds the census of a run's crates and the inputs analysis gathered
    /// beside them. `scopes` holds, for each target and file, the modules
    /// there with their bytes.
    pub(crate) fn build(
        krates: &[Crate],
        targets: &[TargetInfo],
        packages: &[PackageInfo],
        scopes: &[Scopes],
    ) -> Self {
        let mut census = Self::default();
        for (t, krate) in krates.iter().enumerate() {
            census.tree.push(census.sources.len());
            for (f, file) in krate.files.iter().enumerate() {
                let source = Source {
                    package: targets[t].package,
                    target: Some(t),
                    rel: file.rel.clone(),
                    file: Some(f),
                    context: Context::Production,
                    line: 1,
                    scan: Scan::Lexed,
                };
                if file.origin.is_some() {
                    census.add(source, Some(""), &[], None);
                    continue;
                }
                let tree = (file, scopes[t][f].as_slice());
                census.add(source, Some(&file.text), &spans(krate, f), Some(tree));
            }
        }
        for (t, info) in targets.iter().enumerate() {
            for extra in &info.files {
                let source = outside(info.package, Some(t), extra);
                census.add(source, extra.text.as_deref(), &[], None);
            }
        }
        for (p, package) in packages.iter().enumerate() {
            for extra in &package.files {
                let source = outside(p, None, extra);
                census.add(source, extra.text.as_deref(), &[], None);
            }
        }
        for (t, krate) in krates.iter().enumerate() {
            if targets[t].kind != TargetKind::Lib {
                continue;
            }
            for (loc, doc) in doc_texts(krate) {
                for code in doctests(doc) {
                    let source = Source {
                        package: targets[t].package,
                        target: Some(t),
                        rel: krate.files[loc.file].rel.clone(),
                        file: Some(loc.file),
                        context: Context::Doctest,
                        line: loc.line,
                        scan: Scan::Lexed,
                    };
                    census.add(source, Some(&code), &[], None);
                }
            }
        }
        census.paths.sort();
        for (p, path) in census.paths.iter().enumerate() {
            if let (Some(first), Some(last)) = (path.segments.first(), path.segments.last()) {
                push_index(&mut census.by_first, first, p);
                push_index(&mut census.by_last, last, p);
            }
        }
        census.declarations = declarations(krates);
        census
    }

    /// Returns the source of target `t`'s tree file `f`.
    pub(crate) fn tree_source(&self, t: usize, f: FileId) -> SourceId {
        self.tree[t] + f
    }

    /// Returns the ids of the sources that could not be read or lexed, in
    /// source order.
    pub(crate) fn unread(&self) -> impl Iterator<Item = SourceId> + '_ {
        (self.sources.iter().enumerate())
            .filter(|(_, source)| source.scan != Scan::Lexed)
            .map(|(id, _)| id)
    }

    /// Tells whether every source was read and lexed.
    pub(crate) fn fully_read(&self) -> bool {
        self.unread().next().is_none()
    }

    /// Returns every token hit of a name written without `r#`.
    pub(crate) fn token_hits(&self, name: &str) -> &[TokenHit] {
        self.tokens.get(name).map_or(&[], Vec::as_slice)
    }

    /// Returns the qualified paths whose last segment is `name`.
    pub(crate) fn paths_ending(&self, name: &str) -> impl Iterator<Item = &QualifiedPathHit> {
        let found = self.by_last.get(name).map_or(&[][..], Vec::as_slice);
        found.iter().map(|&p| &self.paths[p])
    }

    /// Returns the qualified paths whose first segment is `name`, such as
    /// the paths that start with a dependency's crate name.
    pub(crate) fn paths_starting(&self, name: &str) -> impl Iterator<Item = &QualifiedPathHit> {
        let found = self.by_first.get(name).map_or(&[][..], Vec::as_slice);
        found.iter().map(|&p| &self.paths[p])
    }

    /// Returns how many items of the run declare a name.
    pub(crate) fn declared(&self, name: &str) -> usize {
        self.declarations.get(name).copied().unwrap_or(0)
    }

    /// Counts a name's hits by package, target, and context, beside its
    /// declarations.
    pub(crate) fn count(&self, name: &str) -> NameCount {
        let mut count = NameCount {
            declared: self.declared(name),
            ..NameCount::default()
        };
        for hit in self.token_hits(name) {
            let source = &self.sources[hit.source];
            *count
                .by_place
                .entry((source.package, source.target, hit.context))
                .or_default() += hit.count;
        }
        count
    }

    /// Lexes one source's text into the census; a text that is missing or
    /// does not lex leaves only the source, marked. Inside `spans`, hits count
    /// as test code.
    fn add(
        &mut self,
        mut source: Source,
        text: Option<&str>,
        spans: &[(LineColumn, LineColumn)],
        tree: Option<Placed<'_>>,
    ) {
        let id = self.sources.len();
        let lexed = text.map(|text| lex(text, spans));
        source.scan = match &lexed {
            None => Scan::Unreadable,
            Some(None) => Scan::Unlexable,
            Some(Some(_)) => Scan::Lexed,
        };
        let (base, line) = (source.context, source.line);
        self.sources.push(source);
        let Some(Some(lexed)) = lexed else {
            return;
        };
        let context = |in_test: bool| if in_test { Context::Test } else { base };
        let mut counts: BTreeMap<&str, Vec<(Key, usize)>> = BTreeMap::new();
        for name in &lexed.names {
            let key = (context(name.in_test), name.form, name.in_macro);
            let keys = counts.entry(&lexed.words[name.text.clone()]).or_default();
            match keys.iter_mut().find(|(k, _)| *k == key) {
                Some((_, count)) => *count += 1,
                None => keys.push((key, 1)),
            }
        }
        for (name, mut keys) in counts {
            keys.sort_unstable();
            let hits = match self.tokens.get_mut(name) {
                Some(hits) => hits,
                None => self.tokens.entry(name.to_owned()).or_default(),
            };
            hits.extend(
                keys.into_iter()
                    .map(|((context, form, in_macro), count)| TokenHit {
                        source: id,
                        context,
                        form,
                        in_macro,
                        count,
                    }),
            );
        }
        for path in lexed.paths {
            let at_line = u32::try_from(path.at.line).unwrap_or(u32::MAX);
            self.paths.push(QualifiedPathHit {
                source: id,
                line: if base == Context::Doctest {
                    line
                } else {
                    at_line
                },
                context: context(path.in_test),
                module: tree.and_then(|(file, modules)| innermost(modules, file.offset(path.at))),
                segments: path.segments,
                global: path.global,
                in_macro: path.in_macro,
            });
        }
    }
}

/// The test-only spans of one file as token positions, sorted and apart.
type Spans = Vec<(LineColumn, LineColumn)>;

/// What one token hit is counted by inside its source: its context, its
/// form, and whether it is in macro arguments.
type Key = (Context, Form, bool);

/// A file of a module tree, with the modules it holds and their bytes,
/// which place each qualified path.
type Placed<'a> = (&'a SourceFile, &'a [(Range<usize>, ModId)]);

/// Appends `p` under `key` without allocating when `key` is already present.
fn push_index(map: &mut BTreeMap<String, Vec<usize>>, key: &str, p: usize) {
    match map.get_mut(key) {
        Some(list) => list.push(p),
        None => {
            map.insert(key.to_owned(), vec![p]);
        }
    }
}

/// Returns the source of a file outside a target's module tree.
fn outside(package: usize, target: Option<usize>, extra: &Extra) -> Source {
    Source {
        package,
        target,
        rel: extra.rel.clone(),
        file: None,
        context: extra.context,
        line: 1,
        scan: Scan::Lexed,
    }
}

/// Returns the test-only spans of a crate's file, merged.
fn spans(krate: &Crate, f: FileId) -> Spans {
    let file = &krate.files[f];
    let ranges = &krate.test_ranges;
    let first = ranges.partition_point(|(at, _)| *at < f);
    let mut out: Spans = Vec::new();
    for (_, range) in ranges[first..].iter().take_while(|(at, _)| *at == f) {
        let span = (line_column(file, range.start), line_column(file, range.end));
        match out.last_mut() {
            Some(last) if span.0 <= last.1 => last.1 = last.1.max(span.1),
            _ => out.push(span),
        }
    }
    out
}

/// Returns the token position of a byte offset: its line, and its column
/// in characters.
fn line_column(file: &SourceFile, offset: usize) -> LineColumn {
    let offset = offset.min(file.text.len());
    let start = file.text[..offset].rfind('\n').map_or(0, |n| n + 1);
    LineColumn {
        line: usize::try_from(file.line_of(offset)).unwrap_or(usize::MAX),
        column: file.text[start..offset].chars().count(),
    }
}

/// Counts how many items of the run declare each name: declarations, their
/// variants and named variant fields, the members of declarations and
/// impls, modules, and module items other than re-exports and macro
/// invocations. Each declaration writes its name once, and a node that an
/// expansion writes, in no scanned text, counts for nothing.
fn declarations(krates: &[Crate]) -> BTreeMap<String, usize> {
    let mut out: BTreeMap<String, usize> = BTreeMap::new();
    let mut add = |name: &str| {
        let name = name.strip_prefix("r#").unwrap_or(name);
        match out.get_mut(name) {
            Some(count) => *count += 1,
            None if !name.is_empty() => {
                out.insert(name.to_owned(), 1);
            }
            None => {}
        }
    };
    for krate in krates {
        let real = |loc: Loc| krate.files[loc.file].origin.is_none();
        for decl in krate.decls.iter().filter(|d| real(d.loc)) {
            add(&decl.name);
            let Shape::Enum(variants) = &decl.shape else {
                continue;
            };
            for variant in variants {
                add(&variant.name);
                if let VariantFields::Named(fields) = &variant.fields {
                    for field in fields {
                        if let Some(Seg::Plain(text)) = field.text.0.first() {
                            add(text.split(':').next().unwrap_or_default().trim());
                        }
                    }
                }
            }
        }
        let impls = krate
            .impls
            .iter()
            .flat_map(|i| i.members.iter().chain(&i.trait_members));
        for member in krate.decls.iter().flat_map(|d| &d.members).chain(impls) {
            if real(member.loc)
                && !matches!(
                    member.kind,
                    MemberKind::Mark(_) | MemberKind::Unsupported(_)
                )
            {
                add(&member.name);
            }
        }
        for module in &krate.modules {
            if let Some(name) = module.path.last() {
                add(name);
            }
            for item in module.items.iter().filter(|i| real(i.loc)) {
                let declares = match &item.kind {
                    ItemKind::Mark(text) => macros::definition_name(text).is_some(),
                    ItemKind::Reexport { .. } | ItemKind::Unsupported(_) => false,
                    ItemKind::Fn(_)
                    | ItemKind::Const { .. }
                    | ItemKind::Static { .. }
                    | ItemKind::Foreign { .. } => true,
                };
                if declares {
                    add(&item.name);
                }
            }
        }
    }
    out
}

/// The words of a code block's info string that rustdoc reads itself; a
/// block whose info string holds only these, or nothing, is Rust.
const RUSTDOC_WORDS: [&str; 8] = [
    "allow_fail",
    "compile_fail",
    "ignore",
    "no_run",
    "rust",
    "should_panic",
    "standalone_crate",
    "test_harness",
];

/// Returns each doc text of a crate's nodes, with the node's location: the
/// modules, the declarations, their members, fields, and variants, the
/// members of every impl, and the module items other than re-exports, which
/// share their `use` item's doc text.
fn doc_texts<'a>(krate: &'a Crate) -> Vec<(Loc, &'a str)> {
    let mut out = Vec::new();
    let mut add = |loc: Loc, doc: &'a Option<String>| {
        if let Some(doc) = doc {
            out.push((loc, doc.as_str()));
        }
    };
    for module in &krate.modules {
        let loc = module.inline.unwrap_or(Loc {
            file: module.file,
            line: 1,
        });
        add(loc, &module.raw_doc);
        for item in &module.items {
            if !matches!(item.kind, ItemKind::Reexport { .. }) {
                add(item.loc, &item.meta.raw_doc);
            }
        }
    }
    for decl in &krate.decls {
        add(decl.loc, &decl.meta.raw_doc);
        for member in &decl.members {
            add(member.loc, &member.meta.raw_doc);
        }
        match &decl.shape {
            Shape::Tuple(params) => {
                for param in params {
                    add(decl.loc, &param.meta.raw_doc);
                }
            }
            Shape::Enum(variants) => {
                for variant in variants {
                    add(variant.loc, &variant.meta.raw_doc);
                    match &variant.fields {
                        VariantFields::Tuple(params) | VariantFields::Named(params) => {
                            for param in params {
                                add(variant.loc, &param.meta.raw_doc);
                            }
                        }
                        VariantFields::Unit => {}
                    }
                }
            }
            Shape::Named | Shape::Unit | Shape::Trait { .. } | Shape::Alias(_) => {}
        }
    }
    for member in krate
        .impls
        .iter()
        .flat_map(|i| i.members.iter().chain(&i.trait_members))
    {
        add(member.loc, &member.meta.raw_doc);
    }
    out
}

/// Returns the fence a line opens or closes: its character, how many of
/// them it has, and the info string after them. A backtick fence's info
/// string holds no backtick.
pub(crate) fn fence(line: &str) -> Option<(char, usize, &str)> {
    let line = line.trim_start();
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let count = line.chars().take_while(|&c| c == mark).count();
    let info = line[count..].trim();
    (count >= 3 && !(mark == '`' && info.contains('`'))).then_some((mark, count, info))
}

/// Tells whether a code block with this info string is a doc test rustdoc
/// compiles: Rust, and neither `ignore`d nor `compile_fail`; a `no_run`
/// block counts.
fn runnable(info: &str) -> bool {
    let mut words = info
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|w| !w.is_empty());
    words.all(|word| {
        let known = RUSTDOC_WORDS.contains(&word) || word.starts_with("edition");
        known && word != "compile_fail" && !word.starts_with("ignore")
    })
}

/// Returns the code of each doc test a doc text fences, with the marker
/// of each hidden line removed: `# ` or a lone `#`, and the first `#` of
/// `##`. A block that is never closed runs to the end of the text.
fn doctests(doc: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut open: Option<(char, usize, bool)> = None;
    let mut code = String::new();
    for line in doc.lines() {
        match open {
            None => {
                if let Some((mark, count, info)) = fence(line) {
                    open = Some((mark, count, runnable(info)));
                    code.clear();
                }
            }
            Some((mark, count, run)) => {
                let closed = fence(line)
                    .is_some_and(|(m, n, info)| m == mark && n >= count && info.is_empty());
                if closed {
                    if run {
                        out.push(mem::take(&mut code));
                    }
                    open = None;
                } else if run {
                    code.push_str(shown(line));
                    code.push('\n');
                }
            }
        }
    }
    if let Some((_, _, true)) = open {
        out.push(code);
    }
    out
}

/// Returns a doc test line as rustdoc compiles it.
fn shown(line: &str) -> &str {
    match line.trim_start().strip_prefix('#') {
        Some("") => "",
        Some(rest) => rest
            .strip_prefix(' ')
            .or_else(|| rest.starts_with('#').then_some(rest))
            .unwrap_or(line),
        None => line,
    }
}

/// Returns a doc text's summary: its lines up to the first blank line or
/// code fence, with their line breaks; `None` when that leaves nothing.
pub(crate) fn summary(doc: &str) -> Option<String> {
    let mut out = String::new();
    for line in doc
        .lines()
        .take_while(|line| !line.trim().is_empty() && fence(line).is_none())
    {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        None
    } else if trimmed.len() == out.len() {
        Some(out)
    } else {
        Some(trimmed.to_owned())
    }
}

/// Rust's strict and reserved keywords, sorted for a binary search. A
/// keyword never names an item, but a raw identifier such as `r#type` does.
const KEYWORDS: [&str; 51] = [
    "Self", "abstract", "as", "async", "await", "become", "box", "break", "const", "continue",
    "crate", "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "if", "impl",
    "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref",
    "return", "self", "static", "struct", "super", "trait", "true", "try", "type", "typeof",
    "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

/// The word that, before a `!`, starts a macro definition and names no
/// item there. Anywhere else it is a name, such as a module's.
const MACRO_RULES: &str = "macro_rules";

/// The keywords that may start a path.
pub(crate) const PATH_KEYWORDS: [&str; 4] = ["Self", "crate", "self", "super"];

/// Tells whether a word, as written, is a keyword.
pub(crate) fn is_keyword(word: &str) -> bool {
    KEYWORDS.binary_search(&word).is_ok()
}

/// What one text writes, in source order.
struct Lexed {
    /// The text of every identifier, one after another, without `r#`.
    words: String,
    names: Vec<Name>,
    paths: Vec<Path>,
}

/// One name a text writes.
struct Name {
    /// The name, as a range of `Lexed::words`.
    text: Range<usize>,
    form: Form,
    in_macro: bool,
    in_test: bool,
}

/// One qualified path a text writes.
struct Path {
    /// The segments, without `r#`.
    segments: Vec<String>,
    global: bool,
    /// Where the path starts: its first segment, or its leading `::`.
    at: LineColumn,
    in_macro: bool,
    in_test: bool,
}

/// The flags of the token a path starts at.
#[derive(Clone, Copy)]
struct Start {
    global: bool,
    in_macro: bool,
    in_test: bool,
}

/// One token, with each group flattened into its delimiters.
enum Tok {
    /// An identifier, as a range of the words without `r#`, and whether it
    /// is a keyword, which a raw identifier never is.
    Ident(Range<usize>, bool),
    /// A punctuation character, and whether another one follows at once.
    Punct(char, bool),
    Lit,
    /// An open delimiter and the index of its close.
    Open(Delimiter, usize),
    Close,
}

struct Flat {
    tok: Tok,
    span: Span,
}

/// The flat tokens of one text and the words their identifiers index.
struct Toks {
    toks: Vec<Flat>,
    words: String,
}

/// Lexes a text; `None` when it does not lex. A token that starts inside
/// one of `tests`, sorted spans that do not overlap, is in test code.
fn lex(text: &str, tests: &[(LineColumn, LineColumn)]) -> Option<Lexed> {
    let stream: TokenStream = text.parse().ok()?;
    let mut toks = Toks {
        toks: Vec::new(),
        words: String::new(),
    };
    toks.flatten(stream);
    let hidden = toks.doc_flags();
    let in_macro = toks.macro_flags();
    let in_test = toks.test_flags(tests);
    let mut names = Vec::new();
    for (i, flat) in toks.toks.iter().enumerate() {
        if let (Tok::Ident(text, _), Some(form), false) = (&flat.tok, toks.form(i), hidden[i]) {
            names.push(Name {
                text: text.clone(),
                form,
                in_macro: in_macro[i],
                in_test: in_test[i],
            });
        }
    }
    let paths = toks.paths(&hidden, &in_macro, &in_test);
    Some(Lexed {
        words: toks.words,
        names,
        paths,
    })
}

impl Toks {
    /// Flattens a stream, taking each group apart without copying it.
    fn flatten(&mut self, stream: TokenStream) {
        for tree in stream {
            let span = tree.span();
            let tok = match tree {
                TokenTree::Group(group) => {
                    let open = self.toks.len();
                    let delimiter = group.delimiter();
                    self.toks.push(Flat {
                        tok: Tok::Open(delimiter, open),
                        span: group.span_open(),
                    });
                    let close_span = group.span_close();
                    let inner = group.stream();
                    drop(group);
                    self.flatten(inner);
                    let close = self.toks.len();
                    self.toks[open].tok = Tok::Open(delimiter, close);
                    self.toks.push(Flat {
                        tok: Tok::Close,
                        span: close_span,
                    });
                    continue;
                }
                TokenTree::Ident(ident) => {
                    let start = self.words.len();
                    let _ = write!(self.words, "{ident}");
                    let raw = self.words[start..].starts_with("r#");
                    if raw {
                        self.words.replace_range(start..start + 2, "");
                    }
                    let keyword = !raw && is_keyword(&self.words[start..]);
                    Tok::Ident(start..self.words.len(), keyword)
                }
                TokenTree::Punct(punct) => {
                    Tok::Punct(punct.as_char(), punct.spacing() == Spacing::Joint)
                }
                TokenTree::Literal(_) => Tok::Lit,
            };
            self.toks.push(Flat { tok, span });
        }
    }

    fn tok(&self, i: usize) -> Option<&Tok> {
        self.toks.get(i).map(|flat| &flat.tok)
    }

    /// Returns the identifier at `i` as written without `r#`, and whether
    /// it is a keyword.
    fn ident(&self, i: usize) -> Option<(&str, bool)> {
        let Tok::Ident(text, keyword) = self.tok(i)? else {
            return None;
        };
        Some((&self.words[text.clone()], *keyword))
    }

    /// Tells whether `::` starts at `i`.
    fn colons(&self, i: usize) -> bool {
        matches!(self.tok(i), Some(Tok::Punct(':', true)))
            && matches!(self.tok(i + 1), Some(Tok::Punct(':', _)))
    }

    /// Tells whether the token at `i` is a lone `.`, not the second dot of
    /// `..`.
    fn dot(&self, i: usize) -> bool {
        let range = i > 0 && matches!(self.tok(i - 1), Some(Tok::Punct('.', true)));
        matches!(self.tok(i), Some(Tok::Punct('.', _))) && !range
    }

    /// Returns, for each token, whether it is part of a doc attribute: `#`,
    /// an optional `!`, and a bracket group that starts with `doc`.
    fn doc_flags(&self) -> Vec<bool> {
        let mut flags = vec![false; self.toks.len()];
        for i in 0..self.toks.len() {
            if !matches!(self.tok(i), Some(Tok::Punct('#', _))) {
                continue;
            }
            let at = i + 1 + usize::from(matches!(self.tok(i + 1), Some(Tok::Punct('!', _))));
            if let Some(Tok::Open(Delimiter::Bracket, close)) = self.tok(at) {
                if self.ident(at + 1).is_some_and(|(word, _)| word == "doc") {
                    flags[i..=*close].fill(true);
                }
            }
        }
        flags
    }

    /// Returns, for each token, whether it is inside a macro invocation's
    /// arguments or a `macro_rules!` body. Each token is marked at most
    /// once, since an invocation inside another one lies inside its group.
    fn macro_flags(&self) -> Vec<bool> {
        let mut flags = vec![false; self.toks.len()];
        let mut done = 0;
        for i in 0..self.toks.len() {
            if let Some((open, close)) = self.macro_group(i) {
                let from = (open + 1).max(done);
                if from < close {
                    flags[from..close].fill(true);
                }
                done = done.max(close);
            }
        }
        flags
    }

    /// Returns the group that a macro invocation at `i` opens, as the
    /// indexes of its delimiters: a name that is not a keyword, `!`, and a
    /// group, or `macro_rules!`, a name, and a group.
    fn macro_group(&self, i: usize) -> Option<(usize, usize)> {
        let (word, keyword) = self.ident(i)?;
        let rules = word == MACRO_RULES;
        if keyword || !matches!(self.tok(i + 1), Some(Tok::Punct('!', false))) {
            return None;
        }
        let open = if rules { i + 3 } else { i + 2 };
        let Tok::Open(_, close) = self.tok(open)? else {
            return None;
        };
        Some((open, *close))
    }

    /// Returns, for each token, whether it starts inside one of `tests`.
    /// Only the bounds of each span are looked up, since tokens are in
    /// source order.
    fn test_flags(&self, tests: &[(LineColumn, LineColumn)]) -> Vec<bool> {
        let mut flags = vec![false; self.toks.len()];
        for (start, end) in tests {
            let from = self.toks.partition_point(|flat| flat.span.start() < *start);
            let to = self.toks.partition_point(|flat| flat.span.start() < *end);
            flags[from..to.max(from)].fill(true);
        }
        flags
    }

    /// Returns how the identifier at `i` writes a name, or `None` for a
    /// keyword, a lifetime, or a token that is no identifier.
    fn form(&self, i: usize) -> Option<Form> {
        let (word, keyword) = self.ident(i)?;
        let lifetime = i > 0 && matches!(self.tok(i - 1), Some(Tok::Punct('\'', _)));
        let defines =
            word == MACRO_RULES && matches!(self.tok(i + 1), Some(Tok::Punct('!', false)));
        if keyword || defines || lifetime {
            return None;
        }
        if i > 0 && self.dot(i - 1) {
            let called = matches!(self.tok(i + 1), Some(Tok::Open(Delimiter::Parenthesis, _)))
                || self.colons(i + 1);
            return Some(if called { Form::Method } else { Form::Field });
        }
        let invoked = matches!(self.tok(i + 1), Some(Tok::Punct('!', false)))
            && matches!(self.tok(i + 2), Some(Tok::Open(..)));
        Some(if invoked { Form::Macro } else { Form::Plain })
    }

    /// Reads every qualified path outside doc attributes.
    fn paths(&self, hidden: &[bool], in_macro: &[bool], in_test: &[bool]) -> Vec<Path> {
        let mut out = Vec::new();
        let mut segments = Vec::new();
        let mut i = 0;
        while i < self.toks.len() {
            i = match self.start(i).filter(|_| !hidden[i]) {
                Some(global) => {
                    let start = Start {
                        global,
                        in_macro: in_macro[i],
                        in_test: in_test[i],
                    };
                    self.scan(i, start, &mut segments, &mut out)
                }
                None => i + 1,
            };
        }
        out
    }

    /// Tells whether a path starts at `i`, and whether it starts with `::`:
    /// a name or a path keyword that `::` follows, with no `.`, `::`, or
    /// lifetime quote just before it, or a `::` with no name, closing `>` of
    /// generic arguments, group, or literal just before it. A `:` or the `>`
    /// of `->` or `=>` ends no path, so a `::` after one starts a path.
    fn start(&self, i: usize) -> Option<bool> {
        let before = i.checked_sub(1).and_then(|b| self.tok(b));
        if let Some((word, keyword)) = self.ident(i) {
            let pathable = !keyword || PATH_KEYWORDS.contains(&word);
            let joined = i > 0 && (self.dot(i - 1) || (i > 1 && self.colons(i - 2)));
            let lifetime = matches!(before, Some(Tok::Punct('\'', _)));
            return (self.colons(i + 1) && pathable && !joined && !lifetime).then_some(false);
        }
        if !self.colons(i) || self.ident(i + 2).is_none() {
            return None;
        }
        let joined = match before {
            Some(Tok::Ident(..)) => self
                .ident(i - 1)
                .is_some_and(|(word, keyword)| !keyword || PATH_KEYWORDS.contains(&word)),
            Some(Tok::Punct('>', _)) => !matches!(
                i.checked_sub(2).and_then(|b| self.tok(b)),
                Some(Tok::Punct('-' | '=', true))
            ),
            Some(Tok::Close | Tok::Lit) => true,
            Some(Tok::Punct(..) | Tok::Open(..)) | None => false,
        };
        (!joined).then_some(true)
    }

    /// Reads the path that starts at `i` into `out` when it has two or more
    /// segments, and returns where to go on: past the `use` group the path
    /// ends in, or else just past its start, so that the paths inside its
    /// generic arguments are read too.
    fn scan<'a>(
        &'a self,
        i: usize,
        start: Start,
        segments: &mut Vec<&'a str>,
        out: &mut Vec<Path>,
    ) -> usize {
        let saved = segments.len();
        let mut k = if start.global { i + 2 } else { i };
        while let Some((word, _)) = self.ident(k) {
            segments.push(word);
            if !self.colons(k + 1) {
                break;
            }
            k += 3;
            match self.tok(k) {
                Some(Tok::Punct('<', _)) => {
                    let Some(end) = self.angles_end(k).filter(|&end| self.colons(end)) else {
                        break;
                    };
                    k = end + 2;
                }
                Some(Tok::Open(Delimiter::Brace, close)) => {
                    let close = *close;
                    self.group(k, close, segments, start, out);
                    segments.truncate(saved);
                    return close + 1;
                }
                Some(Tok::Ident(..) | Tok::Punct(..) | Tok::Lit | Tok::Open(..) | Tok::Close)
                | None => {}
            }
        }
        if segments.len() > 1 {
            out.push(path(segments, start, self.toks[i].span.start()));
        }
        segments.truncate(saved);
        i + 1
    }

    /// Returns the index past the `>` that closes the `<` at `open`,
    /// passing over each `->` and each group; `None` when the enclosing
    /// group or the statement ends first.
    fn angles_end(&self, open: usize) -> Option<usize> {
        let mut depth = 0usize;
        let mut k = open;
        while let Some(flat) = self.toks.get(k) {
            match flat.tok {
                Tok::Punct('<', _) => depth += 1,
                Tok::Punct('>', _) if !matches!(self.tok(k - 1), Some(Tok::Punct('-', true))) => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(k + 1);
                    }
                }
                Tok::Open(_, close) => k = close,
                Tok::Close | Tok::Punct(';', _) => return None,
                Tok::Ident(..) | Tok::Punct(..) | Tok::Lit => {}
            }
            k += 1;
        }
        None
    }

    /// Reads each tree of the `use` group between `open` and `close`, such
    /// as `{a, b::c, d::{e, self}, *}`, as a path after `segments`.
    fn group<'a>(
        &'a self,
        open: usize,
        close: usize,
        segments: &mut Vec<&'a str>,
        start: Start,
        out: &mut Vec<Path>,
    ) {
        let mut k = open + 1;
        while k < close {
            let mut end = k;
            while end < close && !matches!(self.toks[end].tok, Tok::Punct(',', _)) {
                end = match self.toks[end].tok {
                    Tok::Open(_, inner) => inner + 1,
                    Tok::Ident(..) | Tok::Punct(..) | Tok::Lit | Tok::Close => end + 1,
                };
            }
            if k < end {
                let saved = segments.len();
                let mut at = k;
                let mut branched = false;
                while at < end {
                    match self.ident(at) {
                        Some((word, _)) if word != "self" => segments.push(word),
                        Some(_) => break,
                        None => {
                            if let Some(Tok::Open(Delimiter::Brace, inner)) = self.tok(at) {
                                self.group(at, *inner, segments, start, out);
                                branched = true;
                            }
                            break;
                        }
                    }
                    if !self.colons(at + 1) {
                        break;
                    }
                    at += 3;
                }
                if !branched && segments.len() > 1 {
                    out.push(path(segments, start, self.toks[k].span.start()));
                }
                segments.truncate(saved);
            }
            k = end + 1;
        }
    }
}

fn path(segments: &[&str], start: Start, at: LineColumn) -> Path {
    Path {
        segments: segments.iter().map(|&s| s.to_owned()).collect(),
        global: start.global,
        at,
        in_macro: start.in_macro,
        in_test: start.in_test,
    }
}

#[cfg(test)]
mod tests {
    use super::Form::{Field, Macro, Method, Plain};
    use super::*;

    type NameHit = (&'static str, Form, bool);
    type PathHit = (&'static str, bool, bool);

    const EXPECTED_NAMES: &[NameHit] = &[
        ("f", Plain, false),
        ("x", Plain, false),
        ("Gauge", Plain, false),
        ("u8", Plain, false),
        ("x", Plain, false),
        ("len", Method, false),
        ("x", Plain, false),
        ("level", Field, false),
        ("x", Plain, false),
        ("iter", Method, false),
        ("count", Method, false),
        ("u8", Plain, false),
        ("m", Macro, false),
        ("Gauge", Plain, true),
        ("new", Plain, true),
        ("y", Plain, true),
        ("size", Method, true),
        ("type", Plain, false),
    ];

    const PATH_CASES: &[(&str, &str, &[PathHit])] = &[
        (
            "use groups, turbofish, and method paths",
            "use crate::{a::b, c::{self, d}, e as f, *};\n\
             fn g() { let v = Vec::<u8>::new(); ::std::mem::take(&mut x); \
             <T as Tr>::m(); foo.bar::<X>(); m!(t::Gauge::new()); \
             let r = 0..Limit::MAX; HashMap::<K, Vec<crate::Item>>::default(); }",
            &[
                ("crate::a::b", false, false),
                ("crate::c", false, false),
                ("crate::c::d", false, false),
                ("crate::e", false, false),
                ("Vec::new", false, false),
                ("std::mem::take", true, false),
                ("t::Gauge::new", false, true),
                ("Limit::MAX", false, false),
                ("HashMap::default", false, false),
                ("crate::Item", false, false),
            ],
        ),
        ("colon", "x: ::a::B", &[("a::B", true, false)]),
        ("ret arrow", "-> ::a::B", &[("a::B", true, false)]),
        ("fat arrow", "=> ::a::B", &[("a::B", true, false)]),
        ("range", "..::a::B", &[("a::B", true, false)]),
        ("raw", "r#mod::r#type", &[("mod::type", false, false)]),
        (
            "nested use",
            "use a::{b::{c, self}, d::*};",
            &[
                ("a::b::c", false, false),
                ("a::b", false, false),
                ("a::d", false, false),
            ],
        ),
        (
            "macro",
            "macro_rules! m { () => { $crate::run() } }",
            &[("crate::run", false, true)],
        ),
        ("doc attr", "#[doc = concat!(a::b)] struct S;", &[]),
    ];

    fn name_hits(lexed: &Lexed) -> Vec<(&str, Form, bool)> {
        lexed
            .names
            .iter()
            .map(|n| (&lexed.words[n.text.clone()], n.form, n.in_macro))
            .collect()
    }

    #[test]
    fn only_runnable_rust_blocks_are_doc_tests_with_hidden_markers_removed() {
        let doc = "Runs it.\n\n```\nlet a = t::one();\n# let hidden = 1;\n##[derive]\n```\n\
                   ```rust,no_run\nt::two();\n```\n```ignore\nt::three();\n```\n\
                   ```compile_fail\nt::four();\n```\n```text\nt::five();\n```\n\
                   ~~~edition2021\nt::six();\n~~~\n  ```should_panic\n  t::seven();\n";
        assert_eq!(
            doctests(doc),
            [
                "let a = t::one();\nlet hidden = 1;\n#[derive]\n",
                "t::two();\n",
                "t::six();\n",
                "  t::seven();\n"
            ]
        );
    }

    #[test]
    fn a_summary_is_the_first_paragraph_before_any_fence() {
        assert_eq!(
            summary("First line\nsecond line.\n\nMore.").as_deref(),
            Some("First line\nsecond line.")
        );
        assert_eq!(
            summary("Reads it:\n```\ncode\n```").as_deref(),
            Some("Reads it:")
        );
        assert_eq!(summary("```\ncode\n```"), None);
        assert_eq!(fence("  ````rust "), Some(('`', 4, "rust")));
        assert_eq!(fence("``not`"), None);
    }

    #[test]
    fn keywords_are_sorted_for_the_binary_search() {
        assert!(KEYWORDS.windows(2).all(|w| w[0] < w[1]));
        assert!(PATH_KEYWORDS.iter().all(|k| is_keyword(k)));
    }

    #[test]
    fn names_keep_form_and_macro_flag_without_keywords_docs_or_lifetimes() {
        let text = "/// Gauge in a doc\nfn f<'a>(x: &'a Gauge) -> u8 { x.len() + x.level \
                    + x.iter().count::<u8>() + m!(Gauge::new(), y.size()) + r#type }";
        assert_eq!(name_hits(&lex(text, &[]).unwrap()), EXPECTED_NAMES);
        let gen_lex = lex("fn f() { r.gen(); }", &[]).unwrap();
        assert!(name_hits(&gen_lex).contains(&("gen", Method, false)));
        let mr = "mod macro_rules;\nuse crate::macro_rules::Rules;\nmacro_rules! m {}\n";
        assert!(
            name_hits(&lex(mr, &[]).unwrap())
                .into_iter()
                .map(|(w, ..)| w)
                .eq(["macro_rules", "macro_rules", "Rules", "m"])
        );
    }

    #[test]
    fn macro_bodies_are_macro_tokens_test_spans_mark_tokens_and_bad_text_is_none() {
        let mac = lex(
            "macro_rules! twice { ($x:expr) => { $crate::run($x) } }",
            &[],
        )
        .unwrap();
        let hits = name_hits(&mac);
        assert!(hits.contains(&("twice", Plain, false)) && hits.contains(&("run", Plain, true)));
        let at = |line, column| LineColumn { line, column };
        let src = "fn a() { x::y() }\nfn b() { z::w() }\n";
        let lexed = lex(src, &[(at(2, 0), at(2, 17))]).unwrap();
        let tested: Vec<_> = lexed
            .names
            .iter()
            .map(|n| (&lexed.words[n.text.clone()], n.in_test))
            .collect();
        assert_eq!(
            tested,
            [
                ("a", false),
                ("x", false),
                ("y", false),
                ("b", true),
                ("z", true),
                ("w", true)
            ]
        );
        let paths: Vec<_> = lexed.paths.iter().map(|p| (p.at.line, p.in_test)).collect();
        assert_eq!(paths, [(1, false), (2, true)]);
        assert!(lex("fn f() { \"open", &[]).is_none());
    }

    #[test]
    fn paths_cover_use_groups_globals_raw_idents_macros_and_docs() {
        for &(label, text, expected) in PATH_CASES {
            let found: Vec<_> = lex(text, &[])
                .unwrap()
                .paths
                .into_iter()
                .map(|p| (p.segments.join("::"), p.global, p.in_macro))
                .collect();
            let actual: Vec<_> = found.iter().map(|(p, g, m)| (p.as_str(), *g, *m)).collect();
            assert_eq!(actual, expected, "{label}");
        }
    }
}
