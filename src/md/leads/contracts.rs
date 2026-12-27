//! Caller obligations, fallible APIs, and the examples readers copy from rustdoc.

use std::collections::BTreeSet;
use std::ops::Range;

use proc_macro2::{Delimiter, Spacing, TokenStream, TokenTree};
use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};

use super::api::hidden;
use super::doc_text::{boilerplate, without};
use super::idioms::macro_matches;
use super::items::{Catalog, FnKind, is_test_code, written_in};
use super::{Lead, Mode};
use crate::analysis::{AnalysisRun, ItemId, ItemRef};
use crate::model::{ItemKind, MemberKind, Seg, Shape, Sig, Text, ValueRef};

pub(super) const IDS: &[&str] = &[
    "missing-safety-doc",
    "missing-errors-doc",
    "ignored-doctest",
    "doc-example-unwrap",
    "doc-html-link",
    "missing-panics-doc",
    "ffi-panic",
];
pub(super) const ABSENT: &[&str] = &[
    "missing-safety-doc",
    "missing-errors-doc",
    "missing-panics-doc",
];
const LIMITS: &[&str] = &["cfg-selection", "generated-code", "macros"];

/// Visit definitions once, even when several public names reach them. The
/// trait declaration owns the contract of each trait implementation.
pub(super) fn find(run: &AnalysisRun<'_>, catalog: &Catalog<'_>, out: &mut Vec<Lead>) {
    for func in &catalog.funcs {
        let krate = &run.krates[func.item.target];
        if func.is_own()
            && func
                .sig
                .quals
                .iter()
                .any(|q| matches!(q.as_str(), "extern" | "extern \"C\""))
            && !is_test_code(run, func.item)
            && invokes_panic(run, func.item)
        {
            let evidence = "non-unwinding C ABI body contains `panic!`; check whether the boundary can be reached";
            out.push(
                Lead::new("ffi-panic", Mode::DirectSyntax, evidence.to_owned())
                    .item(run, func.item),
            );
        }
        if func.kind == FnKind::TraitImpl || func.decl.is_some_and(|d| hidden(&krate.decls[d].meta))
        {
            continue;
        }
        let unsafe_fn = func.sig.quals.iter().any(|q| q == "unsafe");
        check(
            run,
            func.item,
            unsafe_fn.then_some("unsafe fn"),
            Some(func.sig),
            out,
        );
    }
    for (target, krate) in run.krates.iter().enumerate() {
        let at = |item| ItemId { target, item };
        let mut inspect = |item, safety| check(run, at(item), safety, None, out);
        for (m, module) in krate.modules.iter().enumerate() {
            inspect(ItemRef::Module(m), None);
            for (k, value) in module.items.iter().enumerate() {
                if matches!(
                    value.kind,
                    ItemKind::Const { .. } | ItemKind::Static { .. } | ItemKind::Foreign { .. }
                ) {
                    inspect(ItemRef::Value(ValueRef { module: m, item: k }), None);
                }
            }
        }
        for (d, decl) in krate.decls.iter().enumerate() {
            if hidden(&decl.meta) {
                continue;
            }
            let unsafe_trait = matches!(&decl.shape, Shape::Trait { prefix, .. }
                if prefix.split_whitespace().any(|word| word == "unsafe"));
            inspect(ItemRef::Decl(d), unsafe_trait.then_some("unsafe trait"));
            if let Shape::Enum(variants) = &decl.shape {
                for v in 0..variants.len() {
                    inspect(ItemRef::Variant(d, v), None);
                }
            }
            for (item, member) in run.members(target, d) {
                if !matches!(item, ItemRef::TraitImpl(..))
                    && !matches!(member.kind, MemberKind::Fn(_))
                {
                    inspect(item, None);
                }
            }
        }
    }
}

/// Follow only the outer type. A local `struct Result<T>` is not the
/// prelude enum, and an alias may be incomplete or circular during edits.
fn returns_result<'a>(run: &AnalysisRun<'a>, mut target: usize, mut ty: &'a Text) -> bool {
    let mut seen = BTreeSet::new();
    while let [Seg::Ref(head), ..] = ty.rust() {
        let Some((t, d)) = run.decl_of_ref(target, *head) else {
            return run.krates[target].refs[*head]
                .outside()
                .and_then(|path| path.last())
                .is_some_and(|name| name == "Result");
        };
        let Shape::Alias(next) = &run.krates[t].decls[d].shape else {
            break;
        };
        if !seen.insert((t, d)) {
            break;
        }
        target = t;
        ty = next;
    }
    false
}

fn invokes_panic(run: &AnalysisRun<'_>, item: ItemId) -> bool {
    let Some(body) = run.body_of(item) else {
        return false;
    };
    let krate = &run.krates[item.target];
    let module = &krate.modules[written_in(run, item)];
    let macros = &krate.bodies[body].facts.macros;
    // The body records a local macro definition but not its name or scope.
    // In that case trust only qualified calls.
    let local = macros.iter().any(|path| path == "macro_rules");
    macros.iter().any(|path| {
        (!local || path.contains("::"))
            && macro_matches(module, path, &["panic", "std::panic", "core::panic"])
    })
}

/// Safety obligations apply even to internal callers. The other checks
/// concern published documentation, not the coverage of undocumented APIs.
fn check(
    run: &AnalysisRun<'_>,
    item: ItemId,
    safety: Option<&str>,
    sig: Option<&Sig>,
    out: &mut Vec<Lead>,
) {
    let public = run.on_surface(item);
    if !public && safety.is_none() {
        return;
    }
    let krate = &run.krates[item.target];
    let Some(loc) = run.loc(item).filter(|loc| krate.via(loc.file).is_none()) else {
        return;
    };
    let raw = if let ItemRef::Module(m) = item.item {
        krate.modules[m].raw_doc.as_deref()
    } else {
        let Some(meta) = run.meta(item).filter(|meta| !hidden(meta)) else {
            return;
        };
        meta.raw_doc.as_deref()
    };
    if (raw.is_none() && safety.is_none()) || is_test_code(run, item) {
        return;
    }
    let raw = raw.unwrap_or_default();
    let ignored = boilerplate(raw, &run.boilerplate);
    let cues = Cues::read(raw, &ignored);
    let mut add = |lead: Lead| {
        let lead = if item.item == ItemRef::Module(0) {
            lead.part(run, item, &["crate".to_owned()])
                .at(item.target, loc)
        } else {
            lead.item(run, item)
        };
        out.push(lead);
    };
    let missing = |id, evidence| Lead::new(id, Mode::Resolved, evidence).limits(LIMITS);
    if let Some(kind) = safety.filter(|_| !cues.has_heading("safety")) {
        add(missing(
            "missing-safety-doc",
            format!("`{kind}` lacks a `# Safety` heading in the collected docs"),
        ));
    }
    if !public || without(raw, &ignored).trim().is_empty() {
        return;
    }
    if let Some(sig) = sig {
        if !cues.has_heading("errors")
            && sig
                .ret
                .as_ref()
                .is_some_and(|ty| returns_result(run, item.target, ty))
        {
            add(missing(
                "missing-errors-doc",
                "public `Result` return lacks a `# Errors` heading in the collected docs"
                    .to_owned(),
            ));
        }
        if !cues.has_heading("panics") && invokes_panic(run, item) {
            add(missing(
                "missing-panics-doc",
                "body invokes `panic!` but collected docs lack a `# Panics` heading; verify whether callers can reach it".to_owned(),
            ));
        }
    }
    if cues.ignored {
        add(Lead::new(
            "ignored-doctest",
            Mode::DirectSyntax,
            "Rust example marked `ignore`",
        ));
    }
    if cues.unwrap {
        add(Lead::new(
            "doc-example-unwrap",
            Mode::DirectSyntax,
            "visible Rust example calls `.unwrap()`",
        ));
    }
    if let Some(path) = cues.html_link {
        add(Lead::new(
            "doc-html-link",
            Mode::DirectSyntax,
            format!("links to the HTML page for `{path}` on doc.rust-lang.org"),
        ));
    }
}

#[derive(Default)]
struct Cues {
    headings: Vec<String>,
    ignored: bool,
    unwrap: bool,
    html_link: Option<String>,
}

impl Cues {
    fn has_heading(&self, name: &str) -> bool {
        self.headings
            .iter()
            .any(|title| title.trim().eq_ignore_ascii_case(name))
    }

    /// Read Markdown structure so a heading or link written in a code
    /// sample, inline span, or HTML comment stays inside it. Boilerplate
    /// can suppress a cue but never turn a present heading into a missing one.
    fn read(doc: &str, ignored: &[Range<usize>]) -> Self {
        let mut cues = Self::default();
        let mut events = Parser::new(doc).into_offset_iter();
        while let Some((event, span)) = events.next() {
            let skipped = || {
                ignored
                    .iter()
                    .any(|r| r.start < span.end && span.start < r.end)
            };
            match event {
                Event::Start(Tag::Heading { .. }) => {
                    let mut title = String::new();
                    for (inner, _) in events.by_ref() {
                        match inner {
                            Event::End(TagEnd::Heading(_)) => break,
                            Event::Text(text) | Event::Code(text) => title.push_str(&text),
                            _ => {}
                        }
                    }
                    cues.headings.push(title);
                }
                Event::Start(Tag::CodeBlock(kind)) if !skipped() => {
                    let info = match &kind {
                        CodeBlockKind::Fenced(info) => info.as_ref(),
                        CodeBlockKind::Indented => "",
                    };
                    let mut code = String::new();
                    for (inner, _) in events.by_ref() {
                        match inner {
                            Event::End(TagEnd::CodeBlock) => break,
                            Event::Text(text) => code.push_str(&text),
                            _ => {}
                        }
                    }
                    cues.example(info, &code);
                }
                Event::Start(Tag::Link { dest_url, .. })
                    if cues.html_link.is_none() && !skipped() =>
                {
                    cues.html_link = rustdoc_path(&dest_url);
                }
                _ => {}
            }
        }
        cues
    }

    fn example(&mut self, info: &str, code: &str) {
        let mut ignored = false;
        for word in info.split(|c: char| c == ',' || c.is_whitespace()) {
            match word {
                "ignore" => ignored = true,
                "" | "rust" | "no_run" | "test_harness" | "standalone_crate" | "edition2015"
                | "edition2018" | "edition2021" | "edition2024" => {}
                // Other languages, target exceptions, and examples meant to fail.
                _ => return,
            }
        }
        self.ignored |= ignored;
        self.unwrap |= code.contains("unwrap") && visible_unwrap(code);
    }
}

/// Tokenize the entire example, including hidden setup so multiline literals
/// and comments stay intact. Never treat quoted Rust as an executed call.
fn visible_unwrap(code: &str) -> bool {
    let Ok(stream) = code.parse::<TokenStream>() else {
        return false;
    };
    let hidden: Vec<_> = code
        .lines()
        .map(|s| s.trim_start().starts_with("# "))
        .collect();
    let mut pending = vec![stream];
    while let Some(stream) = pending.pop() {
        let trees: Vec<_> = stream.into_iter().collect();
        for (i, tree) in trees.iter().enumerate() {
            let TokenTree::Group(group) = tree else {
                continue;
            };
            let before = &trees[..i];
            if matches!(before, [.., TokenTree::Ident(name), TokenTree::Punct(bang)]
                if bang.as_char() == '!' && (name == "stringify" || name == "quote"))
            {
                continue;
            }
            if let [prefix @ .., TokenTree::Punct(dot), TokenTree::Ident(name)] = before {
                let range = matches!(prefix.last(), Some(TokenTree::Punct(p))
                    if p.as_char() == '.' && p.spacing() == Spacing::Joint);
                if name == "unwrap"
                    && dot.as_char() == '.'
                    && !range
                    && group.delimiter() == Delimiter::Parenthesis
                    && group.stream().is_empty()
                    && hidden.get(name.span().start().line.saturating_sub(1)) == Some(&false)
                {
                    return true;
                }
            }
            pending.push(group.stream());
        }
    }
    false
}

/// Only unversioned standard-library item pages, not guides, third-party
/// sites, pinned versions, or anchors into a particular part of a page.
fn rustdoc_path(url: &str) -> Option<String> {
    let url = url.strip_prefix("https://doc.rust-lang.org/")?;
    let url = url.strip_prefix("stable/").unwrap_or(url);
    let (module, file) = url.rsplit_once('/')?;
    let (kind, name) = file.strip_suffix(".html")?.split_once('.')?;
    let ident = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !matches!(module.split('/').next()?, "std" | "core" | "alloc")
        || !matches!(
            kind,
            "struct" | "enum" | "fn" | "trait" | "type" | "constant" | "macro" | "union"
        )
        || !module.split('/').all(ident)
        || !ident(name)
    {
        return None;
    }
    Some(format!("{}::{name}", module.replace('/', "::")))
}

#[cfg(test)]
#[path = "contracts-tests.rs"]
mod tests;
