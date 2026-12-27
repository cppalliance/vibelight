//! Collects declarations, impls, module items, attributes, and macro
//! expansions from the parsed tree, with generic parameter lists and `where`
//! clauses sliced into text with type references.

mod body;
pub(crate) mod check;

use std::collections::{BTreeMap, BTreeSet};
use std::mem;
use std::ops::Range;
use std::path::Path;

use proc_macro2::Span;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{
    Attribute, Expr, Fields, FieldsNamed, FieldsUnnamed, FnArg, ForeignItem, GenericArgument,
    GenericParam, Generics, Ident, ImplItem, ImplItemType, Item, ItemConst, ItemEnum, ItemFn,
    ItemForeignMod, ItemImpl, ItemMacro, ItemMod, ItemStatic, ItemStruct, ItemTrait,
    ItemTraitAlias, ItemType, ItemUnion, ItemUse, PathArguments, ReceiverKind, ReturnType, Safety,
    Signature, StaticMutability, Token, TraitItem, TraitItemType, Type, TypeParamBound, UseTree,
    Visibility, WhereClause,
};

use self::body::{Code, self_fields};
use crate::attrs::{self, string_value};
use crate::comments::{DocText, NoteCx, Placed, Pool, doc_text, place_comments};
use crate::macro_rules::{self, Expansion, Expansions};
use crate::macros;
use crate::model::{
    Base, BodyName, BodyOwner, Crate, Decl, DeclId, DeclKind, FileId, Foreign, Holder, Impl,
    Item as ModItem, ItemKind, Loc, MacroKind, MacroUse, Member, MemberKind, Meta, ModId, Module,
    Note, Param, Receiver, RefId, Seg, Shape, Sig, Text, TypeRef, Use, ValueRef, Variant,
    VariantFields, Vis, Warning, Where, name_order,
};
use crate::model_body::{AttrPath, Body, BodyKind, Owner};
use crate::modtree::{ModSource, Tree};
use crate::source::{Comment, SourceFile, real, scan};
use crate::typerefs::{Slicer, range_of, strip_raw};

/// The `serde` attribute keys whose string value is a path the derived
/// code calls or reads.
const SERDE_PATH_KEYS: [&str; 6] = [
    "default",
    "deserialize_with",
    "getter",
    "serialize_with",
    "skip_serializing_if",
    "with",
];

/// Where the node being collected lives.
#[derive(Clone)]
struct Here {
    module: ModId,
    file: FileId,
    /// Generic parameter names in scope.
    generics: Vec<String>,
}

impl Here {
    /// Returns this place with more generic parameters in scope.
    fn with(&self, generics: &Generics) -> Here {
        let mut here = self.clone();
        here.generics.extend(generic_names(generics));
        here
    }

    /// Returns the file and line where a span starts.
    fn loc(&self, span: Span) -> Loc {
        Loc {
            file: self.file,
            line: u32::try_from(span.start().line).unwrap_or(0),
        }
    }
}

/// The parts of one impl or trait member.
struct Parts<'p> {
    attrs: &'p [Attribute],
    ident: &'p Ident,
    /// `None` for a trait item, which is public.
    vis: Option<&'p Visibility>,
    kind: MemberKind,
    placed: Placed,
    loc: Loc,
    marks: Vec<String>,
    range: Range<usize>,
}

/// One name a `use` tree binds.
struct Binding {
    /// The bound name, or `None` for a glob.
    name: Option<String>,
    /// The source path as written, with `r#` kept, ending in the item's own
    /// name; a glob's module path.
    written: Vec<String>,
    rename: Option<String>,
    /// Where the name, its rename, or the glob's `*` is written.
    range: Range<usize>,
}

impl Binding {
    /// Returns the source path with `r#` stripped from each segment.
    fn path(&self) -> Vec<String> {
        self.written
            .iter()
            .map(|s| strip_raw(s).to_owned())
            .collect()
    }

    /// The name a re-export sorts by: its rename, its own name, or `*`.
    fn sort_name(&self) -> String {
        match (&self.name, &self.rename) {
            (None, _) => "*".to_owned(),
            (Some(_), Some(rename)) => rename.clone(),
            (Some(_), None) => self.written.last().cloned().unwrap_or_default(),
        }
    }
}

/// One re-exported name and its own comments, before sorting.
struct Named {
    sort: String,
    text: Text,
    notes: Vec<Note>,
    trailing: Option<String>,
}

/// Collects one target.
struct Collector<'a> {
    files: &'a [SourceFile],
    crate_dir: &'a Path,
    pools: Vec<Pool>,
    refs: Vec<TypeRef>,
    body_names: Vec<BodyName>,
    modules: Vec<Module>,
    decls: Vec<Decl>,
    impls: Vec<Impl>,
    macros: Vec<MacroUse>,
    exported_macros: Vec<(String, ModId)>,
    warnings: Vec<Warning>,
    bodies: Vec<Body>,
    test_ranges: Vec<(FileId, Range<usize>)>,
    attr_paths: Vec<AttrPath>,
    /// The notes, `cfg`s, and visibility of each module's `mod` line.
    mod_lines: BTreeMap<ModId, (Vec<Note>, Vec<String>, Vis)>,
    /// Each child module, keyed by its parent and the `mod` item's index.
    children: BTreeMap<(ModId, usize), ModId>,
    /// Module-level invocations and the identifiers their tokens hold.
    invocations: Vec<(ModId, String, BTreeSet<String>)>,
    /// The items the crate's own `macro_rules!` invocations expand into.
    expansions: &'a Expansions,
}

/// Collects every module of a walked tree into a crate model, with the
/// items each of the crate's own item-position `macro_rules!` invocations
/// expands into collected from a virtual file into the invoking module.
pub(crate) fn collect(tree: Tree, crate_dir: &Path, name: &str, title: &str) -> Crate {
    let Tree {
        mut files,
        modules: sources,
        mut warnings,
        test_files,
    } = tree;
    let expansions = macro_rules::expand(&mut files, &sources, &mut warnings);
    let mut collector = Collector {
        files: &files,
        crate_dir,
        pools: files.iter().map(Pool::new).collect(),
        refs: Vec::new(),
        body_names: Vec::new(),
        modules: Vec::new(),
        decls: Vec::new(),
        impls: Vec::new(),
        macros: Vec::new(),
        exported_macros: Vec::new(),
        warnings,
        bodies: Vec::new(),
        test_ranges: Vec::new(),
        attr_paths: Vec::new(),
        mod_lines: BTreeMap::new(),
        children: BTreeMap::new(),
        invocations: Vec::new(),
        expansions: &expansions,
    };
    for (id, source) in sources.iter().enumerate() {
        collector.modules.push(Module {
            path: source.path.clone(),
            file: source.file,
            inline: source.inline_line.map(|line| Loc {
                file: source.file,
                line,
            }),
            docs: Vec::new(),
            cfgs: Vec::new(),
            items: Vec::new(),
            uses: Vec::new(),
            dangling: Vec::new(),
            vis: Vis::Public,
            access: None,
            parent: source.decl.map(|(parent, _)| parent),
            test_support: false,
            raw_doc: None,
            lints: Vec::new(),
            scope: source.scope.clone(),
        });
        if let Some(decl) = source.decl {
            collector.children.insert(decl, id);
        }
    }
    for (id, source) in sources.iter().enumerate() {
        collector.module(id, source);
    }
    collector.finish_invocations();
    collector.module_facts(&sources);
    let Collector {
        refs,
        body_names,
        modules,
        decls,
        impls,
        macros,
        exported_macros,
        warnings,
        bodies,
        mut test_ranges,
        attr_paths,
        ..
    } = collector;
    test_ranges.sort_by_key(|(file, range)| (*file, range.start, range.end));
    Crate {
        name: name.to_owned(),
        title: title.to_owned(),
        files,
        modules,
        decls,
        impls,
        refs,
        body_names,
        macros,
        exported_macros,
        warnings,
        bodies,
        test_ranges,
        test_files,
        attr_paths,
    }
}

impl Collector<'_> {
    fn module(&mut self, id: ModId, source: &ModSource) {
        let here = Here {
            module: id,
            file: source.file,
            generics: Vec::new(),
        };
        let (mut docs, cfgs, vis) =
            self.mod_lines
                .remove(&id)
                .unwrap_or((Vec::new(), Vec::new(), Vis::Public));
        self.modules[id].cfgs = cfgs;
        self.modules[id].vis = vis;
        if let Some(problem) = &source.problem {
            self.modules[id].docs = docs;
            let loc = Loc {
                file: source.file,
                line: source.inline_line.unwrap_or(1),
            };
            self.unsupported_item(&here, problem, loc, false);
            return;
        }
        let files = self.files;
        let file = &files[source.file];
        let inner_end = source
            .inner
            .iter()
            .map(|a| range_of(a, file).end)
            .fold(source.scope.start, usize::max);
        let comments = self.pools[source.file].take(source.scope.start..inner_end);
        docs.extend(self.notes(&here, &source.inner, comments));
        self.modules[id].docs = docs;

        let (placed, dangling) =
            self.place_spanned(source.file, inner_end..source.scope.end, &source.items);
        for (index, (item, placed)) in source.items.iter().zip(placed).enumerate() {
            self.item(&here, index, item, placed);
        }
        let dangling = self.notes(&here, &[], dangling);
        self.modules[id].dangling = dangling;
    }

    /// Places comments in `scope` against the source ranges of `items`.
    fn place_spanned<'n, T: Spanned + 'n>(
        &mut self,
        file_id: FileId,
        scope: Range<usize>,
        items: impl IntoIterator<Item = &'n T>,
    ) -> (Vec<Placed>, Vec<Comment>) {
        let file = &self.files[file_id];
        let children: Vec<Range<usize>> = items.into_iter().map(|i| range_of(i, file)).collect();
        place_comments(&mut self.pools[file_id], file, scope, &children)
    }

    /// Collects one module item, `index` among its module's items.
    fn item(&mut self, here: &Here, index: usize, item: &Item, placed: Placed) {
        match item {
            Item::Const(c) => self.item_const(here, c, placed),
            Item::Enum(e) => self.item_enum(here, e, placed),
            Item::ExternCrate(_) => {}
            Item::Fn(f) => self.item_fn(here, f, placed),
            Item::ForeignMod(f) => self.item_foreign(here, f, placed),
            Item::Impl(i) => self.item_impl(here, i, placed),
            Item::Macro(m) => self.item_macro(here, m, placed),
            Item::Mod(m) => self.item_mod(here, index, m, placed),
            Item::Static(s) => self.item_static(here, s, placed),
            Item::Struct(s) => self.item_struct(here, s, placed),
            Item::Trait(t) => self.item_trait(here, t, placed),
            Item::TraitAlias(t) => self.item_trait_alias(here, t, placed),
            Item::Type(t) => self.item_type(here, t, placed),
            Item::Union(u) => self.item_union(here, u, placed),
            Item::Use(u) => self.item_use(here, u, placed),
            Item::Verbatim(tokens) => {
                let loc = here.loc(macros::tokens_span(tokens));
                self.unsupported_item(here, "verbatim item", loc, true);
            }
            _ => {
                let loc = Loc {
                    file: here.file,
                    line: self.files[here.file]
                        .line_of(range_of(item, &self.files[here.file]).start),
                };
                self.unsupported_item(here, "unknown item", loc, true);
            }
        }
    }

    fn item_mod(&mut self, here: &Here, index: usize, m: &ItemMod, placed: Placed) {
        if self.test_only(here, &m.attrs, m) {
            return;
        }
        let Some(&child) = self.children.get(&(here.module, index)) else {
            return;
        };
        let files = self.files;
        let file = &files[here.file];
        let range = range_of(m, file);
        let head_end = m
            .content
            .as_ref()
            .map_or(range.end, |(brace, _)| file.start(brace.span.open()));
        let (outer, _) = attrs::split_inner(&m.attrs);
        let mut notes = self.node_notes(here, &outer, placed.leading, range.start..head_end);
        if let Some(text) = self.trailing(here, &placed.trailing) {
            notes.push(Note::Plain(vec![text]));
        }
        let cfgs = attrs::cfgs(&m.attrs, file);
        let vis = self.vis(here, &m.vis);
        self.mod_lines.insert(child, (notes, cfgs, vis));
    }

    /// Returns a visibility written in `here`'s module, with the module a
    /// `pub(in path)` names.
    fn vis(&self, here: &Here, vis: &Visibility) -> Vis {
        attrs::vis(vis, |path| self.module_named(here.module, path))
    }

    /// Returns the module that the path of a `pub(in path)` written in
    /// module `from` names: a path from `crate`, `self`, or `super`.
    fn module_named(&self, from: ModId, path: &syn::Path) -> Option<ModId> {
        let mut target: Vec<String> = Vec::new();
        for (k, segment) in path.segments.iter().enumerate() {
            let word = segment.ident.to_string();
            match word.as_str() {
                "crate" if k == 0 => {}
                "self" if k == 0 => target.clone_from(&self.modules[from].path),
                "super" => {
                    if k == 0 {
                        target.clone_from(&self.modules[from].path);
                    }
                    target.pop()?;
                }
                _ => target.push(word),
            }
        }
        self.modules.iter().position(|m| m.path == target)
    }

    /// Adds a `// UNSUPPORTED` entry to the module's trailing block. It also
    /// warns when `warn` is set; a module whose `problem` the tree walk
    /// already warned about passes `false`.
    fn unsupported_item(&mut self, here: &Here, kind: &str, loc: Loc, warn: bool) {
        if warn {
            self.warn(loc, format!("unsupported {kind}"));
        }
        self.modules[here.module].items.push(ModItem {
            name: String::new(),
            vis: Vis::Public,
            kind: ItemKind::Unsupported(kind.to_owned()),
            meta: Meta::default(),
            loc,
        });
    }

    /// Builds notes from attributes and comments, sorted into written order.
    fn notes(&mut self, here: &Here, attrs: &[Attribute], comments: Vec<Comment>) -> Vec<Note> {
        let files = self.files;
        let mut cx = NoteCx {
            file: &files[here.file],
            refs: &mut self.refs,
            module: here.module,
            generics: &here.generics,
            crate_dir: self.crate_dir,
            warnings: &mut self.warnings,
        };
        cx.notes(attrs, comments)
    }

    /// Builds a node's notes: its leading comments, its doc attributes, and
    /// every comment still unused inside `range`.
    fn node_notes(
        &mut self,
        here: &Here,
        attrs: &[Attribute],
        mut lead: Vec<Comment>,
        range: Range<usize>,
    ) -> Vec<Note> {
        lead.extend(self.pools[here.file].take(range));
        self.notes(here, attrs, lead)
    }

    /// Returns a trailing comment's text.
    fn trailing(&self, here: &Here, comments: &[Comment]) -> Option<String> {
        if comments.is_empty() {
            return None;
        }
        let file = &self.files[here.file];
        let mut out = String::new();
        for (i, c) in comments.iter().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            out.push_str(file.text[c.range.clone()].trim_end());
        }
        Some(out)
    }

    /// Drops every comment inside `range`, such as a function body's.
    fn discard(&mut self, here: &Here, range: Range<usize>) {
        self.pools[here.file].take(range);
    }

    fn slicer<'s>(&'s mut self, here: &'s Here) -> Slicer<'s> {
        let files = self.files;
        Slicer {
            file: &files[here.file],
            file_id: here.file,
            refs: &mut self.refs,
            module: here.module,
            generics: &here.generics,
        }
    }

    /// Warns about a location, named where it is written in a real file.
    fn warn(&mut self, loc: Loc, message: String) {
        let loc = real(self.files, loc);
        self.warnings.push(Warning {
            file: self.files[loc.file].rel.clone(),
            line: loc.line,
            message,
        });
    }

    /// Returns a generic parameter list as `<...>`, each parameter sliced
    /// on its own, or empty text.
    fn generics_text(&mut self, here: &Here, generics: &Generics) -> Text {
        let mut text = Text::default();
        if generics.params.is_empty() {
            return text;
        }
        text.push_str("<");
        for (i, param) in generics.params.iter().enumerate() {
            if i > 0 {
                text.push_str(", ");
            }
            let part = self
                .slicer(here)
                .node(param, |f| Visit::visit_generic_param(f, param));
            text.append(&part);
        }
        text.push_str(">");
        text
    }

    /// Returns a `where` clause, each predicate sliced on its own.
    fn where_text(&mut self, here: &Here, clause: Option<&WhereClause>) -> Option<Where> {
        let clause = clause.filter(|c| !c.predicates.is_empty())?;
        let mut predicates = Vec::new();
        for predicate in &clause.predicates {
            predicates.push(self.slicer(here).node(predicate, |f| {
                Visit::visit_where_predicate(f, predicate);
            }));
        }
        Some(Where(predicates))
    }

    /// Tells whether a node is test-only. When it is, records its bytes,
    /// which the census reads as test code.
    fn test_only<T: Spanned + ?Sized>(
        &mut self,
        here: &Here,
        attrs: &[Attribute],
        node: &T,
    ) -> bool {
        let test = attrs::is_test_only(attrs);
        if test {
            let range = range_of(node, &self.files[here.file]);
            self.test_ranges.push((here.file, range));
        }
        test
    }

    /// Returns a node's raw doc text and lint attributes, and records the
    /// paths its `serde` attributes name.
    fn attr_facts(&mut self, here: &Here, attrs: &[Attribute]) -> (Option<String>, Vec<String>) {
        let files = self.files;
        let file = &files[here.file];
        for (key, global, path, line) in serde_paths(attrs, file) {
            let path_ref = self.analysis_ref(here, global, path.clone(), true);
            self.attr_paths.push(AttrPath {
                key,
                path,
                path_ref,
                loc: Loc {
                    file: here.file,
                    line,
                },
            });
        }
        (
            raw_doc(attrs, file, self.crate_dir),
            attrs::lints(attrs, file),
        )
    }

    /// Gives each module its raw doc text and lint attributes: those of its
    /// `mod` line, then its inner ones.
    fn module_facts(&mut self, sources: &[ModSource]) {
        let files = self.files;
        for (id, source) in sources.iter().enumerate() {
            let mut lints = Vec::new();
            let declared = source.decl.and_then(|(parent, index)| {
                let parent = &sources[parent];
                match parent.items.get(index) {
                    Some(Item::Mod(m)) => Some((&files[parent.file], m)),
                    _ => None,
                }
            });
            let outer_doc = declared.and_then(|(file, m)| {
                let (outer, _) = attrs::split_inner(&m.attrs);
                lints.extend(attrs::lints(&outer, file));
                raw_doc(&outer, file, self.crate_dir)
            });
            let file = &files[source.file];
            let inner_doc = raw_doc(&source.inner, file, self.crate_dir);
            lints.extend(attrs::lints(&source.inner, file));
            attrs::sort_marks(&mut lints);
            let module = &mut self.modules[id];
            module.raw_doc = match (outer_doc, inner_doc) {
                (Some(mut outer), Some(inner)) => {
                    outer.push('\n');
                    outer.push_str(&inner);
                    Some(outer)
                }
                (outer, inner) => outer.or(inner),
            };
            module.lints = lints;
        }
    }

    /// Slices a special member's argument type, adding `&` unless the type
    /// is a reference already.
    fn argument(&mut self, here: &Here, ty: &Type) -> Text {
        let mut text = self.slicer(here).node(ty, |f| f.visit_type(ty));
        if !matches!(ty, Type::Reference(_)) {
            text.push_str("&");
        }
        text
    }

    /// Slices one supertrait bound into a base-list entry.
    fn bound_base(&mut self, here: &Here, bound: &TypeParamBound) -> Base {
        let files = self.files;
        let file = &files[here.file];
        let (text, ids) = self
            .slicer(here)
            .range(range_of(bound, file), |f| f.visit_type_param_bound(bound));
        match bound {
            TypeParamBound::Trait(t) => {
                let start = range_of(&t.path, file).start;
                Base {
                    name: t
                        .path
                        .segments
                        .last()
                        .map(|s| s.ident.to_string())
                        .unwrap_or_default(),
                    path_ref: ids
                        .iter()
                        .find(|(r, _)| r.start == start)
                        .map(|(_, id)| *id),
                    text,
                    ..Base::default()
                }
            }
            _ => Base {
                name: text.visible(&self.refs),
                text,
                ..Base::default()
            },
        }
    }

    /// Records a derive name as a reference for resolve to fill in, so
    /// routing can tell a standard derive from another crate's.
    fn derive_ref(&mut self, here: &Here, name: &str) -> RefId {
        self.refs.push(TypeRef {
            text: name.to_owned(),
            path: name
                .trim_start_matches("::")
                .split("::")
                .map(|s| strip_raw(s).to_owned())
                .collect(),
            global: name.starts_with("::"),
            module: here.module,
            generics: Vec::new(),
            comment: true,
            may_be_value: false,
            res: None,
            written: None,
            foreign: None,
        });
        self.refs.len() - 1
    }

    /// Collects named fields, returning the members and the comments with
    /// nothing after them.
    fn named_fields(
        &mut self,
        here: &Here,
        named: &FieldsNamed,
        helpers: bool,
        id: DeclId,
    ) -> (Vec<Member>, Vec<Note>) {
        let files = self.files;
        let file = &files[here.file];
        let scope =
            file.end(named.brace_token.span.open())..file.start(named.brace_token.span.close());
        let (placed, dangling) = self.place_spanned(here.file, scope, &named.named);
        let mut members = Vec::new();
        for (field, placed) in named.named.iter().zip(placed) {
            if self.test_only(here, &field.attrs, field) {
                continue;
            }
            let Some(ident) = &field.ident else {
                continue;
            };
            let ty = self
                .slicer(here)
                .node(&field.ty, |f| f.visit_type(&field.ty));
            let loc = here.loc(ident.span());
            let notes = self.node_notes(here, &field.attrs, placed.leading, range_of(field, file));
            let mark = self.attribute_mark(&field.attrs, helpers, Holder::Decl(id), loc);
            let (raw_doc, lints) = self.attr_facts(here, &field.attrs);
            members.push(Member {
                name: ident.to_string(),
                vis: self.vis(here, &field.vis),
                kind: MemberKind::Field(ty),
                meta: Meta {
                    notes,
                    trailing: self.trailing(here, &placed.trailing),
                    cfgs: attrs::cfgs(&field.attrs, file),
                    attrs: attrs::api(&field.attrs, file),
                    marks: mark.into_iter().collect(),
                    vis: attrs::spelled(&field.vis, file),
                    raw_doc,
                    lints,
                    access: None,
                },
                loc,
                has_default: false,
                self_fields: Vec::new(),
            });
        }
        let dangling = self.notes(here, &[], dangling);
        (members, dangling)
    }

    /// Collects tuple fields as parameters, comments above each.
    fn tuple_fields(&mut self, here: &Here, unnamed: &FieldsUnnamed) -> Vec<Param> {
        let files = self.files;
        let file = &files[here.file];
        let scope =
            file.end(unnamed.paren_token.span.open())..file.start(unnamed.paren_token.span.close());
        let (placed, _) = self.place_spanned(here.file, scope, &unnamed.unnamed);
        let mut params = Vec::new();
        for (field, placed) in unnamed.unnamed.iter().zip(placed) {
            if self.test_only(here, &field.attrs, field) {
                continue;
            }
            let text = self
                .slicer(here)
                .node(&field.ty, |f| f.visit_type(&field.ty));
            let mut comments = placed.leading;
            comments.extend(placed.trailing);
            let notes = self.node_notes(here, &field.attrs, comments, range_of(field, file));
            let (raw_doc, lints) = self.attr_facts(here, &field.attrs);
            params.push(Param {
                text,
                meta: Meta {
                    notes,
                    cfgs: attrs::cfgs(&field.attrs, file),
                    vis: attrs::spelled(&field.vis, file),
                    raw_doc,
                    lints,
                    ..Meta::default()
                },
                vis: self.vis(here, &field.vis),
            });
        }
        params
    }

    fn item_fn(&mut self, here: &Here, f: &ItemFn, placed: Placed) {
        if self.test_only(here, &f.attrs, f) {
            return;
        }
        let files = self.files;
        let file = &files[here.file];
        let here = here.with(&f.sig.generics);
        let owner = self.next_item(&here);
        let code = Code::Block(&f.block);
        self.body(&here, BodyKind::Fn, owner, code, Some(&f.sig));
        self.body_names(&here, &f.block, BodyOwner::Module);
        let mut sig = self.sig(&here, &f.sig);
        // Built-in attributes are omitted from the macro marks.
        sig.test_or_bench = f
            .attrs
            .iter()
            .any(|a| a.path().is_ident("test") || a.path().is_ident("bench"));
        let loc = here.loc(f.sig.ident.span());
        let notes = self.node_notes(&here, &f.attrs, placed.leading, range_of(f, file));
        let mark = self.attribute_mark(&f.attrs, false, Holder::Module(here.module), loc);
        let (raw_doc, lints) = self.attr_facts(&here, &f.attrs);
        let meta = Meta {
            notes,
            trailing: self.trailing(&here, &placed.trailing),
            cfgs: attrs::cfgs(&f.attrs, file),
            attrs: attrs::api(&f.attrs, file),
            marks: mark.into_iter().collect(),
            vis: attrs::spelled(&f.vis, file),
            raw_doc,
            lints,
            access: None,
        };
        let vis = self.vis(&here, &f.vis);
        self.modules[here.module].items.push(ModItem {
            name: f.sig.ident.to_string(),
            vis,
            kind: ItemKind::Fn(sig),
            meta,
            loc,
        });
    }

    /// Splits a signature into its parts, collecting comments on each
    /// parameter. `here` must already hold the function's own generics.
    fn sig(&mut self, here: &Here, sig: &Signature) -> Sig {
        let files = self.files;
        let file = &files[here.file];
        let mut quals = Vec::new();
        if sig.constness.is_some() {
            quals.push("constexpr".to_owned());
        }
        if sig.asyncness.is_some() {
            quals.push("async".to_owned());
        }
        match &sig.safety {
            Safety::Unsafe(_) => quals.push("unsafe".to_owned()),
            Safety::Safe(_) => quals.push("safe".to_owned()),
            Safety::Default => {}
        }
        if let Some(abi) = &sig.abi {
            quals.push(match &abi.name {
                Some(name) => format!("extern \"{}\"", name.value()),
                None => "extern".to_owned(),
            });
        }
        let generics = self.generics_text(here, &sig.generics);

        let scope = file.end(sig.paren_token.span.open())..file.start(sig.paren_token.span.close());
        let mut children: Vec<Range<usize>> =
            sig.inputs.iter().map(|a| range_of(a, file)).collect();
        if let Some(variadic) = &sig.variadic {
            children.push(range_of(variadic, file));
        }
        let (per_param, _) = place_comments(&mut self.pools[here.file], file, scope, &children);
        let mut comments = per_param.into_iter();
        let mut receiver = Receiver::None;
        let mut params = Vec::new();
        let mut push_param = |this: &mut Self,
                              attrs: &[Attribute],
                              text: Text,
                              placed: Placed,
                              range: Range<usize>| {
            let mut lead = placed.leading;
            lead.extend(placed.trailing);
            let notes = this.node_notes(here, attrs, lead, range);
            let (raw_doc, lints) = this.attr_facts(here, attrs);
            params.push(Param {
                text,
                meta: Meta {
                    notes,
                    raw_doc,
                    lints,
                    ..Meta::default()
                },
                vis: Vis::Private,
            });
        };
        for arg in &sig.inputs {
            let placed = comments.next().unwrap_or_default();
            let range = range_of(arg, file);
            match arg {
                FnArg::Receiver(r) => {
                    let text = file.clean(range.clone());
                    receiver = match &r.kind {
                        ReceiverKind::Reference(_, _, None) => Receiver::Shared(text),
                        ReceiverKind::Reference(_, _, Some(_)) => Receiver::Mutable(text),
                        ReceiverKind::Typed(_, ty) => typed_receiver(ty, text),
                        _ => Receiver::Value,
                    };
                    if matches!(receiver, Receiver::Value) {
                        let text = self.slicer(here).node(r, |f| f.visit_receiver(r));
                        push_param(self, &r.attrs, text, placed, range);
                    } else {
                        self.discard(here, range);
                    }
                }
                FnArg::Typed(pt) => {
                    let text = self.slicer(here).node(pt, |f| f.visit_type(&pt.ty));
                    push_param(self, &pt.attrs, text, placed, range);
                }
            }
        }
        if let Some(variadic) = &sig.variadic {
            let placed = comments.next().unwrap_or_default();
            let range = range_of(variadic, file);
            let text = Text::plain(file.clean(range.clone()));
            push_param(self, &variadic.attrs, text, placed, range);
        }
        let ret = match &sig.output {
            ReturnType::Type(_, ty) => Some(self.slicer(here).node(&**ty, |f| f.visit_type(ty))),
            ReturnType::Default => None,
        };
        let where_clause = self.where_text(here, sig.generics.where_clause.as_ref());
        Sig {
            test_or_bench: false,
            quals,
            name: sig.ident.to_string(),
            generics,
            receiver,
            params,
            ret,
            where_clause,
        }
    }

    fn item_macro(&mut self, here: &Here, m: &ItemMacro, placed: Placed) {
        if self.test_only(here, &m.attrs, m) {
            return;
        }
        self.discard(
            here,
            macros::delimiter_range(&m.mac.delimiter, &self.files[here.file]),
        );
        let notes = self.node_notes(
            here,
            &m.attrs,
            placed.leading,
            range_of(m, &self.files[here.file]),
        );
        let name = macros::path_text(&m.mac.path);
        let (text, sort, kind) = match &m.ident {
            Some(ident) if m.mac.path.is_ident("macro_rules") => {
                let ident = ident.to_string();
                if macros::is_exported(&m.attrs) {
                    self.exported_macros.push((ident.clone(), here.module));
                }
                (
                    macros::definition_text(&ident),
                    ident,
                    MacroKind::Definition,
                )
            }
            _ => (format!("{name}!"), name, MacroKind::Invocation),
        };
        let loc = here.loc(m.mac.path.segments[0].ident.span());
        if kind == MacroKind::Invocation {
            self.invocations
                .push((here.module, text.clone(), macros::idents(&m.mac.tokens)));
        }
        self.macros.push(MacroUse {
            kind,
            text: text.clone(),
            holder: Holder::Module(here.module),
            loc,
        });
        let (raw_doc, lints) = self.attr_facts(here, &m.attrs);
        let meta = Meta {
            notes,
            trailing: self.trailing(here, &placed.trailing),
            cfgs: attrs::cfgs(&m.attrs, &self.files[here.file]),
            attrs: attrs::api(&m.attrs, &self.files[here.file]),
            marks: Vec::new(),
            vis: String::new(),
            raw_doc,
            lints,
            access: None,
        };
        self.modules[here.module].items.push(ModItem {
            name: sort,
            vis: Vis::Public,
            kind: ItemKind::Mark(text),
            meta,
            loc,
        });
        let expansions = self.expansions;
        let key = (here.file, macro_rules::key(&self.files[here.file], m));
        if let Some(expansion) = expansions.get(&key) {
            self.expanded(here, expansion);
        }
    }

    /// Collects the items an invocation expands into, from their virtual
    /// file, into the invoking module.
    fn expanded(&mut self, here: &Here, expansion: &Expansion) {
        let inside = Here {
            module: here.module,
            file: expansion.file,
            generics: Vec::new(),
        };
        let file = &self.files[expansion.file];
        let (placed, _) = self.place_spanned(expansion.file, 0..file.text.len(), &expansion.items);
        for (index, (item, placed)) in expansion.items.iter().zip(placed).enumerate() {
            self.item(&inside, index, item, placed);
        }
    }

    /// Gives each declaration named by a module-level invocation in its
    /// module a mark at the end of its block, except the declarations that
    /// an expansion writes.
    fn finish_invocations(&mut self) {
        let files = self.files;
        for (module, text, idents) in mem::take(&mut self.invocations) {
            let named = (self.decls.iter_mut())
                .filter(|d| d.module == module && files[d.loc.file].origin.is_none());
            for decl in named {
                if idents.contains(strip_raw(&decl.name)) && !decl.end_marks.contains(&text) {
                    decl.end_marks.push(text.clone());
                }
            }
        }
    }

    /// Records attribute macros on a node in the kill list and returns its
    /// mark, `attribute: a, b`, if it has any.
    fn attribute_mark(
        &mut self,
        attrs: &[Attribute],
        helpers: bool,
        holder: Holder,
        loc: Loc,
    ) -> Option<String> {
        let names = macros::attribute_macros(attrs, helpers);
        self.attribute_names_mark(&names, holder, loc)
    }

    /// Records the attribute macros `names` in the kill list and returns
    /// their mark, `attribute: a, b`, if there are any.
    fn attribute_names_mark(
        &mut self,
        names: &[String],
        holder: Holder,
        loc: Loc,
    ) -> Option<String> {
        if names.is_empty() {
            return None;
        }
        let text = macros::mark_text(macros::ATTRIBUTE, names);
        self.macros.push(MacroUse {
            kind: MacroKind::Attribute,
            text: text.clone(),
            holder,
            loc,
        });
        Some(text)
    }

    fn item_struct(&mut self, here: &Here, s: &ItemStruct, placed: Placed) {
        if self.test_only(here, &s.attrs, s) {
            return;
        }
        let here = here.with(&s.generics);
        let id = self.decls.len();
        let helpers = !macros::derives(&s.attrs).is_empty();
        let mut members = Vec::new();
        let mut dangling = Vec::new();
        let shape = match &s.fields {
            Fields::Named(named) => {
                (members, dangling) = self.named_fields(&here, named, helpers, id);
                Shape::Named
            }
            Fields::Unnamed(unnamed) => Shape::Tuple(self.tuple_fields(&here, unnamed)),
            Fields::Unit => Shape::Unit,
        };
        let range = range_of(s, &self.files[here.file]);
        let loc = here.loc(s.ident.span());
        self.push_decl(
            &here,
            DeclKind::Struct,
            &s.ident,
            &s.vis,
            &s.attrs,
            &s.generics,
            placed,
            range,
            loc,
            shape,
            members,
            dangling,
        );
    }

    fn item_union(&mut self, here: &Here, u: &ItemUnion, placed: Placed) {
        if self.test_only(here, &u.attrs, u) {
            return;
        }
        let here = here.with(&u.generics);
        let id = self.decls.len();
        let helpers = !macros::derives(&u.attrs).is_empty();
        let (members, dangling) = self.named_fields(&here, &u.fields, helpers, id);
        let range = range_of(u, &self.files[here.file]);
        let loc = here.loc(u.ident.span());
        self.push_decl(
            &here,
            DeclKind::Union,
            &u.ident,
            &u.vis,
            &u.attrs,
            &u.generics,
            placed,
            range,
            loc,
            Shape::Named,
            members,
            dangling,
        );
    }

    fn item_enum(&mut self, here: &Here, e: &ItemEnum, placed: Placed) {
        if self.test_only(here, &e.attrs, e) {
            return;
        }
        let here = here.with(&e.generics);
        let id = self.decls.len();
        let helpers = !macros::derives(&e.attrs).is_empty();
        let files = self.files;
        let file = &files[here.file];
        let scope = file.end(e.brace_token.span.open())..file.start(e.brace_token.span.close());
        let (per_variant, dangling) = self.place_spanned(here.file, scope, &e.variants);
        let mut variants = Vec::new();
        for (variant, variant_placed) in e.variants.iter().zip(per_variant) {
            if self.test_only(&here, &variant.attrs, variant) {
                continue;
            }
            let fields = match &variant.fields {
                Fields::Unit => VariantFields::Unit,
                Fields::Unnamed(unnamed) => VariantFields::Tuple(self.tuple_fields(&here, unnamed)),
                Fields::Named(named) => {
                    let scope = file.end(named.brace_token.span.open())
                        ..file.start(named.brace_token.span.close());
                    let (per_field, _) = self.place_spanned(here.file, scope, &named.named);
                    let mut params = Vec::new();
                    for (field, field_placed) in named.named.iter().zip(per_field) {
                        if self.test_only(&here, &field.attrs, field) {
                            continue;
                        }
                        let Some(ident) = &field.ident else {
                            continue;
                        };
                        let mut text = Text::plain(format!("{ident}: "));
                        text.append(
                            &self
                                .slicer(&here)
                                .node(&field.ty, |f| f.visit_type(&field.ty)),
                        );
                        let mut comments = field_placed.leading;
                        comments.extend(field_placed.trailing);
                        let notes =
                            self.node_notes(&here, &field.attrs, comments, range_of(field, file));
                        let (raw_doc, lints) = self.attr_facts(&here, &field.attrs);
                        params.push(Param {
                            text,
                            meta: Meta {
                                notes,
                                cfgs: attrs::cfgs(&field.attrs, file),
                                raw_doc,
                                lints,
                                ..Meta::default()
                            },
                            vis: Vis::Public,
                        });
                    }
                    VariantFields::Named(params)
                }
            };
            let discriminant = variant.discriminant.as_ref().map(|(_, expr)| {
                let owner = Owner::Variant(id, variant.ident.to_string());
                self.body(&here, BodyKind::Discriminant, owner, Code::Expr(expr), None);
                file.clean(range_of(expr, file))
            });
            let loc = here.loc(variant.ident.span());
            let notes = self.node_notes(
                &here,
                &variant.attrs,
                variant_placed.leading,
                range_of(variant, file),
            );
            let mark = self.attribute_mark(&variant.attrs, helpers, Holder::Decl(id), loc);
            let (raw_doc, lints) = self.attr_facts(&here, &variant.attrs);
            variants.push(Variant {
                name: variant.ident.to_string(),
                fields,
                discriminant,
                meta: Meta {
                    notes,
                    trailing: self.trailing(&here, &variant_placed.trailing),
                    cfgs: attrs::cfgs(&variant.attrs, file),
                    attrs: attrs::api(&variant.attrs, file),
                    marks: mark.into_iter().collect(),
                    vis: String::new(),
                    raw_doc,
                    lints,
                    access: None,
                },
                loc,
            });
        }
        let dangling = self.notes(&here, &[], dangling);
        let range = range_of(e, file);
        let loc = here.loc(e.ident.span());
        self.push_decl(
            &here,
            DeclKind::Enum,
            &e.ident,
            &e.vis,
            &e.attrs,
            &e.generics,
            placed,
            range,
            loc,
            Shape::Enum(variants),
            Vec::new(),
            dangling,
        );
    }

    fn item_trait(&mut self, here: &Here, t: &ItemTrait, placed: Placed) {
        if self.test_only(here, &t.attrs, t) {
            return;
        }
        let here = here.with(&t.generics);
        let id = self.decls.len();
        let files = self.files;
        let file = &files[here.file];
        let mut prefix = String::new();
        if t.unsafety.is_some() {
            prefix.push_str("unsafe ");
        }
        if t.modifiers.auto_token.is_some() {
            prefix.push_str("auto ");
        }
        let supertraits = t
            .supertraits
            .iter()
            .map(|bound| self.bound_base(&here, bound))
            .collect();
        let bounds = match (t.supertraits.first(), t.supertraits.last()) {
            (Some(first), Some(last)) => {
                file.clean(range_of(first, file).start..range_of(last, file).end)
            }
            _ => String::new(),
        };
        let scope = file.end(t.brace_token.span.open())..file.start(t.brace_token.span.close());
        let (members, dangling) = self.trait_items(&here, &t.items, scope, id);
        let range = range_of(t, file);
        let loc = here.loc(t.ident.span());
        self.push_decl(
            &here,
            DeclKind::Trait,
            &t.ident,
            &t.vis,
            &t.attrs,
            &t.generics,
            placed,
            range,
            loc,
            Shape::Trait {
                prefix,
                supertraits,
                bounds,
            },
            members,
            dangling,
        );
    }

    fn item_trait_alias(&mut self, here: &Here, t: &ItemTraitAlias, placed: Placed) {
        if self.test_only(here, &t.attrs, t) {
            return;
        }
        let here = here.with(&t.generics);
        let file = &self.files[here.file];
        let bounds = match (t.bounds.first(), t.bounds.last()) {
            (Some(first), Some(last)) => {
                let range = range_of(first, file).start..range_of(last, file).end;
                self.slicer(&here)
                    .range(range, |f| {
                        for bound in &t.bounds {
                            f.visit_type_param_bound(bound);
                        }
                    })
                    .0
            }
            _ => Text::default(),
        };
        let range = range_of(t, &self.files[here.file]);
        let loc = here.loc(t.ident.span());
        self.push_decl(
            &here,
            DeclKind::TraitAlias,
            &t.ident,
            &t.vis,
            &t.attrs,
            &t.generics,
            placed,
            range,
            loc,
            Shape::Alias(bounds),
            Vec::new(),
            Vec::new(),
        );
    }

    fn item_type(&mut self, here: &Here, t: &ItemType, placed: Placed) {
        if self.test_only(here, &t.attrs, t) {
            return;
        }
        let here = here.with(&t.generics);
        let target = self.slicer(&here).node(&*t.ty, |f| f.visit_type(&t.ty));
        let range = range_of(t, &self.files[here.file]);
        let loc = here.loc(t.ident.span());
        self.push_decl(
            &here,
            DeclKind::Alias,
            &t.ident,
            &t.vis,
            &t.attrs,
            &t.generics,
            placed,
            range,
            loc,
            Shape::Alias(target),
            Vec::new(),
            Vec::new(),
        );
    }

    fn push_decl(
        &mut self,
        here: &Here,
        kind: DeclKind,
        ident: &Ident,
        vis: &Visibility,
        attrs: &[Attribute],
        generics: &Generics,
        placed: Placed,
        range: Range<usize>,
        loc: Loc,
        shape: Shape,
        members: Vec<Member>,
        dangling: Vec<Note>,
    ) {
        let generics_text = self.generics_text(here, generics);
        let where_clause = self.where_text(here, generics.where_clause.as_ref());
        let notes = self.node_notes(here, attrs, placed.leading, range);
        let derives = macros::derives(attrs);
        let derive_refs = derives
            .iter()
            .map(|name| self.derive_ref(here, name))
            .collect();
        let attributes = macros::attribute_macros(attrs, !derives.is_empty());
        let (raw_doc, lints) = self.attr_facts(here, attrs);
        let id = self.decls.len();
        if !derives.is_empty() {
            self.macros.push(MacroUse {
                kind: MacroKind::Derive,
                text: macros::mark_text(macros::DERIVE, &derives),
                holder: Holder::Decl(id),
                loc,
            });
        }
        self.attribute_names_mark(&attributes, Holder::Decl(id), loc);
        let vis_value = self.vis(here, vis);
        let meta = Meta {
            notes,
            trailing: self.trailing(here, &placed.trailing),
            cfgs: attrs::cfgs(attrs, &self.files[here.file]),
            attrs: attrs::api(attrs, &self.files[here.file]),
            marks: Vec::new(),
            vis: attrs::spelled(vis, &self.files[here.file]),
            raw_doc,
            lints,
            access: None,
        };
        self.decls.push(Decl {
            kind,
            name: ident.to_string(),
            module: here.module,
            loc,
            generics: generics_text,
            arity: generics.params.len(),
            where_clause,
            shape,
            members,
            meta,
            written_derives: derives.clone(),
            derives,
            derive_refs,
            special: Vec::new(),
            attributes,
            end_marks: Vec::new(),
            dangling,
            bases: Vec::new(),
            impl_notes: Vec::new(),
            impl_locs: Vec::new(),
            vis: vis_value,
            test_support: false,
        });
    }

    fn item_impl(&mut self, here: &Here, i: &ItemImpl, placed: Placed) {
        if self.test_only(here, &i.attrs, i) {
            return;
        }
        let here = here.with(&i.generics);
        let id = self.impls.len();
        let files = self.files;
        let file = &files[here.file];
        let self_range = range_of(&*i.self_ty, file);
        let (self_text, ids) = self
            .slicer(&here)
            .range(self_range.clone(), |f| f.visit_type(&i.self_ty));
        let self_ref = match &*i.self_ty {
            Type::Path(path) if path.qself.is_none() => ids
                .iter()
                .find(|(r, _)| r.start == self_range.start)
                .map(|(_, id)| *id),
            _ => None,
        };
        let trait_ = i.trait_.as_ref().map(|(path, _)| {
            let mut text = Text::default();
            if i.unsafety.is_some() {
                text.push_str("unsafe ");
            }
            if i.modifiers.polarity.is_some() {
                text.push_str("!");
            }
            let path_range = range_of(path, file);
            let start = path_range.start;
            let (slice, ids) = self.slicer(&here).range(path_range, |f| f.bare_path(path));
            text.append(&slice);
            let name = path
                .segments
                .last()
                .map(|s| s.ident.to_string())
                .unwrap_or_default();
            Base {
                text,
                name,
                path_ref: ids
                    .iter()
                    .find(|(r, _)| r.start == start)
                    .map(|(_, id)| *id),
                arg: single_arg(path).map(|ty| self.argument(&here, ty)),
                generic: !i.generics.params.is_empty() || i.generics.where_clause.is_some(),
                long: false,
            }
        });
        let loc = here.loc(i.impl_token.span);
        let scope = file.end(i.brace_token.span.open())..file.start(i.brace_token.span.close());
        let cfgs = attrs::cfgs(&i.attrs, file);
        let (members, trait_members, marks, dangling) =
            self.impl_items(&here, &i.items, scope.clone(), trait_.is_some(), &cfgs, id);
        self.discard(&here, scope);
        let range = range_of(i, file);
        let head_end = file.start(i.brace_token.span.open());
        let first = i
            .modifiers
            .defaultness
            .map(|t| t.span)
            .or_else(|| i.unsafety.map(|t| t.span))
            .unwrap_or(i.impl_token.span);
        let header = file
            .clean(file.start(first)..head_end)
            .trim_end_matches(',')
            .to_owned();
        let mut notes = self.node_notes(&here, &i.attrs, placed.leading, range.start..head_end);
        if let Some(text) = self.trailing(&here, &placed.trailing) {
            notes.push(Note::Plain(vec![text]));
        }
        let attributes = macros::attribute_macros(&i.attrs, false);
        self.attribute_names_mark(&attributes, Holder::Impl(id), loc);
        self.impls.push(Impl {
            loc,
            module: here.module,
            header,
            unbounded_arity: unbounded_arity(i),
            access: None,
            self_text,
            self_ref,
            trait_,
            members,
            trait_members,
            marks,
            attributes,
            notes,
            dangling,
            attached: None,
        });
    }

    /// Collects an impl's members; a trait impl's members are not shown, but
    /// its macro invocations are, and analysis keeps its functions,
    /// constants, and types apart.
    fn impl_items(
        &mut self,
        here: &Here,
        items: &[ImplItem],
        scope: Range<usize>,
        trait_impl: bool,
        impl_cfgs: &[String],
        id: usize,
    ) -> (Vec<Member>, Vec<Member>, Vec<String>, Vec<Note>) {
        let files = self.files;
        let file = &files[here.file];
        let (placed, dangling) = self.place_spanned(here.file, scope, items);
        let mut members = Vec::new();
        let mut trait_members = Vec::new();
        let mut marks = Vec::new();
        for (item, placed) in items.iter().zip(placed) {
            if self.test_only(here, impl_item_attrs(item), item) {
                continue;
            }
            let range = range_of(item, file);
            if let ImplItem::Fn(f) = item {
                let here = here.with(&f.sig.generics);
                self.body_names(&here, &f.block, BodyOwner::Impl(id));
            }
            let placed = if trait_impl {
                let member = self.trait_member(here, id, item, placed, impl_cfgs);
                trait_members.extend(member);
                Placed::default()
            } else {
                placed
            };
            let member = match item {
                ImplItem::Const(c) if !trait_impl => {
                    let here = here.with(&c.generics);
                    let ty = self.slicer(&here).node(&c.ty, |f| f.visit_type(&c.ty));
                    let loc = here.loc(c.ident.span());
                    let owner = Owner::Impl(id, c.ident.to_string());
                    let kind = BodyKind::AssocConst;
                    let holder = Holder::Impl(id);
                    let (value, marks) = self.value(&here, &c.expr, holder, loc, kind, owner);
                    let kind = MemberKind::Const { ty, value };
                    let parts = Parts {
                        attrs: &c.attrs,
                        ident: &c.ident,
                        vis: Some(&c.vis),
                        kind,
                        placed,
                        loc,
                        marks,
                        range,
                    };
                    Some(self.member(&here, parts))
                }
                ImplItem::Fn(f) if !trait_impl => {
                    let here = here.with(&f.sig.generics);
                    let owner = Owner::Impl(id, f.sig.ident.to_string());
                    let code = Code::Block(&f.block);
                    self.body(&here, BodyKind::Method, owner, code, Some(&f.sig));
                    let sig = self.sig(&here, &f.sig);
                    let loc = here.loc(f.sig.ident.span());
                    let marks = self
                        .attribute_mark(&f.attrs, false, Holder::Impl(id), loc)
                        .into_iter()
                        .collect();
                    let kind = MemberKind::Fn(sig);
                    let parts = Parts {
                        attrs: &f.attrs,
                        ident: &f.sig.ident,
                        vis: Some(&f.vis),
                        kind,
                        placed,
                        loc,
                        marks,
                        range,
                    };
                    let mut member = self.member(&here, parts);
                    member.self_fields = self_fields(&f.block);
                    Some(member)
                }
                ImplItem::Type(t) if !trait_impl => {
                    let here = here.with(&t.generics);
                    let text = self.impl_type(&here, t);
                    let loc = here.loc(t.ident.span());
                    let kind = MemberKind::Type(text);
                    let parts = Parts {
                        attrs: &t.attrs,
                        ident: &t.ident,
                        vis: Some(&t.vis),
                        kind,
                        placed,
                        loc,
                        marks: Vec::new(),
                        range,
                    };
                    Some(self.member(&here, parts))
                }
                ImplItem::Macro(m) => {
                    self.discard(here, macros::delimiter_range(&m.mac.delimiter, file));
                    let text = format!("{}!", macros::path_text(&m.mac.path));
                    let loc = here.loc(m.mac.path.segments[0].ident.span());
                    self.macros.push(MacroUse {
                        kind: MacroKind::Invocation,
                        text: text.clone(),
                        holder: Holder::Impl(id),
                        loc,
                    });
                    marks.push(text);
                    None
                }
                ImplItem::Verbatim(tokens) if !trait_impl => {
                    let loc = here.loc(macros::tokens_span(tokens));
                    Some(self.unsupported_member(
                        loc,
                        "unsupported verbatim impl item",
                        "verbatim impl item",
                    ))
                }
                ImplItem::Const(_)
                | ImplItem::Fn(_)
                | ImplItem::Type(_)
                | ImplItem::Verbatim(_) => None,
                _ => {
                    let loc = Loc {
                        file: here.file,
                        line: file.line_of(range_of(item, file).start),
                    };
                    Some(self.unsupported_member(loc, "unsupported impl item", "unknown impl item"))
                }
            };
            if let Some(mut member) = member {
                member.meta.cfgs.extend_from_slice(impl_cfgs);
                attrs::sort_marks(&mut member.meta.cfgs);
                members.push(member);
            }
        }
        let dangling = if trait_impl {
            Vec::new()
        } else {
            self.notes(here, &[], dangling)
        };
        (members, trait_members, marks, dangling)
    }

    /// Builds one member; its notes take every comment still unused inside
    /// its range.
    fn member(&mut self, here: &Here, parts: Parts<'_>) -> Member {
        let notes = self.node_notes(here, parts.attrs, parts.placed.leading, parts.range);
        let (raw_doc, lints) = self.attr_facts(here, parts.attrs);
        let file = &self.files[here.file];
        Member {
            name: parts.ident.to_string(),
            vis: parts.vis.map_or(Vis::Public, |vis| self.vis(here, vis)),
            kind: parts.kind,
            meta: Meta {
                notes,
                trailing: self.trailing(here, &parts.placed.trailing),
                cfgs: attrs::cfgs(parts.attrs, file),
                attrs: attrs::api(parts.attrs, file),
                marks: parts.marks,
                vis: parts
                    .vis
                    .map(|v| attrs::spelled(v, file))
                    .unwrap_or_default(),
                raw_doc,
                lints,
                access: None,
            },
            loc: parts.loc,
            has_default: false,
            self_fields: Vec::new(),
        }
    }

    /// Collects a trait's items; every one is public.
    fn trait_items(
        &mut self,
        here: &Here,
        items: &[TraitItem],
        scope: Range<usize>,
        id: DeclId,
    ) -> (Vec<Member>, Vec<Note>) {
        let files = self.files;
        let file = &files[here.file];
        let (placed, dangling) = self.place_spanned(here.file, scope, items);
        let mut members = Vec::new();
        for (item, placed) in items.iter().zip(placed) {
            if self.test_only(here, trait_item_attrs(item), item) {
                continue;
            }
            let range = range_of(item, file);
            let member = match item {
                TraitItem::Const(c) => {
                    let here = here.with(&c.generics);
                    let ty = self.slicer(&here).node(&c.ty, |f| f.visit_type(&c.ty));
                    let loc = here.loc(c.ident.span());
                    let (value, marks) = match &c.default {
                        Some((_, expr)) => {
                            let owner = Owner::Trait(id, c.ident.to_string());
                            let holder = Holder::Decl(id);
                            self.value(&here, expr, holder, loc, BodyKind::AssocConst, owner)
                        }
                        None => (None, Vec::new()),
                    };
                    let kind = MemberKind::Const { ty, value };
                    let parts = Parts {
                        attrs: &c.attrs,
                        ident: &c.ident,
                        vis: None,
                        kind,
                        placed,
                        loc,
                        marks,
                        range,
                    };
                    Some(self.member(&here, parts))
                }
                TraitItem::Fn(f) => {
                    let here = here.with(&f.sig.generics);
                    if let Some(block) = &f.default {
                        let owner = Owner::Trait(id, f.sig.ident.to_string());
                        let code = Code::Block(block);
                        self.body(&here, BodyKind::TraitDefault, owner, code, Some(&f.sig));
                        self.body_names(&here, block, BodyOwner::Trait(id));
                    }
                    let sig = self.sig(&here, &f.sig);
                    let loc = here.loc(f.sig.ident.span());
                    let marks = self
                        .attribute_mark(&f.attrs, false, Holder::Decl(id), loc)
                        .into_iter()
                        .collect();
                    let kind = MemberKind::Fn(sig);
                    let parts = Parts {
                        attrs: &f.attrs,
                        ident: &f.sig.ident,
                        vis: None,
                        kind,
                        placed,
                        loc,
                        marks,
                        range,
                    };
                    Some(self.member(&here, parts))
                }
                TraitItem::Type(t) => {
                    let here = here.with(&t.generics);
                    let text = self.trait_type(&here, t);
                    let loc = here.loc(t.ident.span());
                    let kind = MemberKind::Type(text);
                    let parts = Parts {
                        attrs: &t.attrs,
                        ident: &t.ident,
                        vis: None,
                        kind,
                        placed,
                        loc,
                        marks: Vec::new(),
                        range,
                    };
                    Some(self.member(&here, parts))
                }
                TraitItem::Macro(m) => {
                    self.discard(here, macros::delimiter_range(&m.mac.delimiter, file));
                    let text = format!("{}!", macros::path_text(&m.mac.path));
                    let loc = here.loc(m.mac.path.segments[0].ident.span());
                    self.macros.push(MacroUse {
                        kind: MacroKind::Invocation,
                        text: text.clone(),
                        holder: Holder::Decl(id),
                        loc,
                    });
                    Some(Member {
                        name: text.clone(),
                        vis: Vis::Public,
                        kind: MemberKind::Mark(text),
                        meta: Meta::default(),
                        loc,
                        has_default: false,
                        self_fields: Vec::new(),
                    })
                }
                TraitItem::Verbatim(tokens) => {
                    let loc = here.loc(macros::tokens_span(tokens));
                    Some(self.unsupported_member(
                        loc,
                        "unsupported verbatim trait item",
                        "verbatim trait item",
                    ))
                }
                _ => {
                    let loc = Loc {
                        file: here.file,
                        line: file.line_of(range_of(item, file).start),
                    };
                    Some(self.unsupported_member(
                        loc,
                        "unsupported trait item",
                        "unknown trait item",
                    ))
                }
            };
            if let Some(mut member) = member {
                member.has_default = match item {
                    TraitItem::Fn(f) => f.default.is_some(),
                    TraitItem::Const(c) => c.default.is_some(),
                    TraitItem::Type(t) => t.default.is_some(),
                    _ => false,
                };
                members.push(member);
            }
        }
        let dangling = self.notes(here, &[], dangling);
        (members, dangling)
    }

    /// Warns and builds an unsupported member entry for an impl or trait item.
    fn unsupported_member(&mut self, loc: Loc, warning: &str, kind: &str) -> Member {
        self.warn(loc, warning.to_owned());
        Member {
            name: String::new(),
            vis: Vis::Public,
            kind: MemberKind::Unsupported(kind.to_owned()),
            meta: Meta::default(),
            loc,
            has_default: false,
            self_fields: Vec::new(),
        }
    }

    /// Returns an impl associated type's text: its name, generics, and target.
    fn impl_type(&mut self, here: &Here, t: &ImplItemType) -> Text {
        let mut text = Text::plain(t.ident.to_string());
        text.append(&self.generics_text(here, &t.generics));
        text.push_str(" = ");
        text.append(&self.slicer(here).node(&t.ty, |f| f.visit_type(&t.ty)));
        text
    }

    /// Returns an associated type's text after `using`: its name, generics,
    /// bounds, default, and `where` clause.
    fn trait_type(&mut self, here: &Here, t: &TraitItemType) -> Text {
        let files = self.files;
        let file = &files[here.file];
        let mut text = Text::plain(t.ident.to_string());
        text.append(&self.generics_text(here, &t.generics));
        if let (Some(first), Some(last)) = (t.bounds.first(), t.bounds.last()) {
            let range = range_of(first, file).start..range_of(last, file).end;
            let (bounds, _) = self.slicer(here).range(range, |f| {
                for bound in &t.bounds {
                    f.visit_type_param_bound(bound);
                }
            });
            text.push_str(": ");
            text.append(&bounds);
        }
        if let Some((_, ty)) = &t.default {
            text.push_str(" = ");
            text.append(&self.slicer(here).node(ty, |f| f.visit_type(ty)));
        }
        if let Some(clause) = self.where_text(here, t.generics.where_clause.as_ref()) {
            text.push_str(" ");
            text.append(&clause.joined());
        }
        text
    }

    /// Builds one item of a trait impl for analysis only: a function's
    /// signature, a constant's type and value, or a type. It keeps plain
    /// comments and the raw doc text, but no doc note, mark, or kill list
    /// entry, and every reference it writes becomes a comment reference, so
    /// no outline counts or shows it. A function's or constant's code
    /// records a body. Any other item gives `None`.
    fn trait_member(
        &mut self,
        here: &Here,
        id: usize,
        item: &ImplItem,
        placed: Placed,
        impl_cfgs: &[String],
    ) -> Option<Member> {
        let files = self.files;
        let file = &files[here.file];
        let first = self.refs.len();
        let (attrs, ident, vis, kind, loc, self_fields) = match item {
            ImplItem::Fn(f) => {
                let here = here.with(&f.sig.generics);
                let owner = Owner::Impl(id, f.sig.ident.to_string());
                let code = Code::Block(&f.block);
                self.body(&here, BodyKind::TraitImplMethod, owner, code, Some(&f.sig));
                let kind = MemberKind::Fn(self.sig(&here, &f.sig));
                let loc = here.loc(f.sig.ident.span());
                (
                    &f.attrs,
                    &f.sig.ident,
                    &f.vis,
                    kind,
                    loc,
                    self_fields(&f.block),
                )
            }
            ImplItem::Const(c) => {
                let here = here.with(&c.generics);
                let ty = self.slicer(&here).node(&c.ty, |f| f.visit_type(&c.ty));
                let value = written_value(file, &c.expr);
                let owner = Owner::Impl(id, c.ident.to_string());
                self.body(
                    &here,
                    BodyKind::AssocConst,
                    owner,
                    Code::Expr(&c.expr),
                    None,
                );
                let kind = MemberKind::Const { ty, value };
                (
                    &c.attrs,
                    &c.ident,
                    &c.vis,
                    kind,
                    here.loc(c.ident.span()),
                    Vec::new(),
                )
            }
            ImplItem::Type(t) => {
                let here = here.with(&t.generics);
                let kind = MemberKind::Type(self.impl_type(&here, t));
                (
                    &t.attrs,
                    &t.ident,
                    &t.vis,
                    kind,
                    here.loc(t.ident.span()),
                    Vec::new(),
                )
            }
            _ => return None,
        };
        let mut comments = placed.leading;
        comments.extend(self.pools[here.file].take(range_of(item, file)));
        let notes = self.notes(here, &[], comments);
        for reference in &mut self.refs[first..] {
            reference.comment = true;
        }
        let (raw_doc, lints) = self.attr_facts(here, attrs);
        let mut cfgs = attrs::cfgs(attrs, file);
        cfgs.extend_from_slice(impl_cfgs);
        attrs::sort_marks(&mut cfgs);
        Some(Member {
            name: ident.to_string(),
            vis: self.vis(here, vis),
            kind,
            meta: Meta {
                notes,
                trailing: self.trailing(here, &placed.trailing),
                cfgs,
                attrs: attrs::api(attrs, file),
                marks: Vec::new(),
                vis: attrs::spelled(vis, file),
                raw_doc,
                lints,
                access: None,
            },
            loc,
            has_default: false,
            self_fields,
        })
    }

    fn item_use(&mut self, here: &Here, u: &ItemUse, placed: Placed) {
        if self.test_only(here, &u.attrs, u) {
            return;
        }
        let global = u.leading_colon.is_some();
        let files = self.files;
        let file = &files[here.file];
        let mut bindings = Vec::new();
        expand(&u.tree, file, &mut Vec::new(), &mut bindings);
        for binding in &bindings {
            self.modules[here.module].uses.push(Use {
                name: binding.name.clone(),
                path: binding.path(),
                global,
            });
        }
        if matches!(u.vis, Visibility::Inherited) {
            self.discard(here, range_of(u, file));
            return;
        }
        self.reexports(here, u, placed, &bindings);
    }

    /// Pushes one module item per name a public `use` binds. A comment
    /// inside the braces belongs to the name after it. When the `use` has
    /// comments of its own and binds more than one name, its names form a
    /// group, which prints together under those comments.
    fn reexports(&mut self, here: &Here, u: &ItemUse, placed: Placed, bindings: &[Binding]) {
        let files = self.files;
        let file = &files[here.file];
        let range = range_of(u, file);
        let global = u.leading_colon.is_some();
        let children: Vec<Range<usize>> = bindings.iter().map(|b| b.range.clone()).collect();
        let (per_name, dangling) =
            place_comments(&mut self.pools[here.file], file, range.clone(), &children);
        let mut notes = self.notes(here, &u.attrs, placed.leading);
        notes.extend(self.notes(here, &[], dangling));
        let mut named = Vec::new();
        for (binding, around) in bindings.iter().zip(per_name) {
            let mut written = String::new();
            if global {
                written.push_str("::");
            }
            for (i, seg) in binding.written.iter().enumerate() {
                if i > 0 {
                    written.push_str("::");
                }
                written.push_str(seg);
            }
            let mut text = Text::default();
            if binding.name.is_none() {
                text.push_str(&written);
                text.push_str("::*");
            } else {
                if let Some(rename) = &binding.rename {
                    text.push_str(rename);
                    text.push_str(" = ");
                }
                let id = self.refs.len();
                self.refs.push(TypeRef {
                    text: written,
                    path: binding.path(),
                    global,
                    module: here.module,
                    generics: Vec::new(),
                    comment: true,
                    may_be_value: true,
                    res: None,
                    written: None,
                    foreign: None,
                });
                text.push_ref(id);
                if let Some(rename) = &binding.rename {
                    text = text.spelled(vec![Seg::Ref(id), Seg::Plain(format!(" as {rename}"))]);
                }
            }
            named.push(Named {
                sort: binding.sort_name(),
                text,
                notes: self.notes(here, &[], around.leading),
                trailing: self.trailing(here, &around.trailing),
            });
        }
        named.sort_by(|a, b| {
            name_order(&a.sort, &b.sort)
                .then_with(|| a.text.visible(&self.refs).cmp(&b.text.visible(&self.refs)))
        });
        let group = (!notes.is_empty() && named.len() > 1).then_some(range.start);
        let cfgs = attrs::cfgs(&u.attrs, file);
        let api = attrs::api(&u.attrs, file);
        let mut trailing = self.trailing(here, &placed.trailing);
        let loc = here.loc(u.use_token.span);
        let vis = self.vis(here, &u.vis);
        let (raw_doc, lints) = self.attr_facts(here, &u.attrs);
        for (index, entry) in named.into_iter().enumerate() {
            let mut meta = Meta {
                notes: entry.notes,
                trailing: entry.trailing,
                cfgs: cfgs.clone(),
                attrs: api.clone(),
                marks: Vec::new(),
                vis: attrs::spelled(&u.vis, file),
                raw_doc: raw_doc.clone(),
                lints: lints.clone(),
                access: None,
            };
            if index == 0 {
                meta.notes.splice(0..0, mem::take(&mut notes));
                meta.trailing = match (trailing.take(), meta.trailing) {
                    (Some(outer), Some(inner)) => Some(format!("{inner} {outer}")),
                    (outer, inner) => inner.or(outer),
                };
            }
            self.modules[here.module].items.push(ModItem {
                name: entry.sort,
                vis,
                kind: ItemKind::Reexport {
                    text: entry.text,
                    group,
                },
                meta,
                loc,
            });
        }
    }

    fn item_const(&mut self, here: &Here, c: &ItemConst, placed: Placed) {
        if self.test_only(here, &c.attrs, c) {
            return;
        }
        let here = here.with(&c.generics);
        if c.ident == "_" {
            let owner = Owner::Anon(here.module);
            self.body(&here, BodyKind::AnonConst, owner, Code::Expr(&c.expr), None);
            return;
        }
        let ty = self.slicer(&here).node(&*c.ty, |f| f.visit_type(&c.ty));
        let loc = here.loc(c.ident.span());
        let owner = self.next_item(&here);
        let holder = Holder::Module(here.module);
        let (value, marks) = self.value(&here, &c.expr, holder, loc, BodyKind::Const, owner);
        let kind = ItemKind::Const { ty, value };
        self.push_value_item(
            &here,
            &c.attrs,
            &c.vis,
            c.ident.to_string(),
            kind,
            placed,
            loc,
            marks,
            range_of(c, &self.files[here.file]),
        );
    }

    fn item_static(&mut self, here: &Here, s: &ItemStatic, placed: Placed) {
        if self.test_only(here, &s.attrs, s) {
            return;
        }
        let ty = self.slicer(here).node(&*s.ty, |f| f.visit_type(&s.ty));
        let loc = here.loc(s.ident.span());
        let owner = self.next_item(here);
        let holder = Holder::Module(here.module);
        let (value, marks) = self.value(here, &s.expr, holder, loc, BodyKind::Static, owner);
        let mutable = matches!(s.mutability, StaticMutability::Mut(_));
        let kind = ItemKind::Static { mutable, ty, value };
        self.push_value_item(
            here,
            &s.attrs,
            &s.vis,
            s.ident.to_string(),
            kind,
            placed,
            loc,
            marks,
            range_of(s, &self.files[here.file]),
        );
    }

    fn push_value_item(
        &mut self,
        here: &Here,
        attrs: &[Attribute],
        vis: &Visibility,
        name: String,
        kind: ItemKind,
        placed: Placed,
        loc: Loc,
        marks: Vec<String>,
        range: Range<usize>,
    ) {
        let notes = self.node_notes(here, attrs, placed.leading, range);
        let (raw_doc, lints) = self.attr_facts(here, attrs);
        let meta = Meta {
            notes,
            trailing: self.trailing(here, &placed.trailing),
            cfgs: attrs::cfgs(attrs, &self.files[here.file]),
            attrs: attrs::api(attrs, &self.files[here.file]),
            marks,
            vis: attrs::spelled(vis, &self.files[here.file]),
            raw_doc,
            lints,
            access: None,
        };
        let vis = self.vis(here, vis);
        self.modules[here.module].items.push(ModItem {
            name,
            vis,
            kind,
            meta,
            loc,
        });
    }

    /// Returns the owner of the next item pushed to the module.
    fn next_item(&self, here: &Here) -> Owner {
        Owner::Item(ValueRef {
            module: here.module,
            item: self.modules[here.module].items.len(),
        })
    }

    /// Returns a constant's value as written, or `None` with one mark per
    /// macro the value calls. A value holding a comment is not shown either.
    /// The value records a body of `kind` that belongs to `owner`.
    fn value(
        &mut self,
        here: &Here,
        expr: &Expr,
        holder: Holder,
        loc: Loc,
        kind: BodyKind,
        owner: Owner,
    ) -> (Option<String>, Vec<String>) {
        let files = self.files;
        let file = &files[here.file];
        let calls = macros::expr_macros(expr);
        self.body(here, kind, owner, Code::Expr(expr), None);
        if !calls.is_empty() {
            for call in &calls {
                self.macros.push(MacroUse {
                    kind: MacroKind::Invocation,
                    text: call.clone(),
                    holder,
                    loc,
                });
            }
            return (None, calls);
        }
        (written_value(file, expr), Vec::new())
    }

    fn item_foreign(&mut self, here: &Here, block: &ItemForeignMod, placed: Placed) {
        if self.test_only(here, &block.attrs, block) {
            return;
        }
        let files = self.files;
        let file = &files[here.file];
        let abi = block.abi.name.as_ref().map_or_else(
            || "\"C\"".to_owned(),
            |name| format!("\"{}\"", name.value()),
        );
        let scope =
            file.end(block.brace_token.span.open())..file.start(block.brace_token.span.close());
        let (inner, dangling) = self.place_spanned(here.file, scope.clone(), &block.items);
        let head = range_of(block, file).start..scope.start;
        let mut block_notes = self.node_notes(here, &block.attrs, placed.leading, head);
        if let Some(text) = self.trailing(here, &placed.trailing) {
            block_notes.push(Note::Plain(vec![text]));
        }
        let cfgs = attrs::cfgs(&block.attrs, file);
        for (item, item_placed) in block.items.iter().zip(inner) {
            let range = range_of(item, file);
            let (attrs, vis, name, foreign, loc) = match item {
                ForeignItem::Fn(f) => {
                    let here = here.with(&f.sig.generics);
                    let sig = self.sig(&here, &f.sig);
                    (
                        &f.attrs,
                        &f.vis,
                        f.sig.ident.to_string(),
                        Foreign::Fn(sig),
                        here.loc(f.sig.ident.span()),
                    )
                }
                ForeignItem::Static(s) => {
                    let ty = self.slicer(here).node(&*s.ty, |f| f.visit_type(&s.ty));
                    let mutable = matches!(s.mutability, StaticMutability::Mut(_));
                    (
                        &s.attrs,
                        &s.vis,
                        s.ident.to_string(),
                        Foreign::Static { mutable, ty },
                        here.loc(s.ident.span()),
                    )
                }
                ForeignItem::Type(t) => (
                    &t.attrs,
                    &t.vis,
                    t.ident.to_string(),
                    Foreign::Type,
                    here.loc(t.ident.span()),
                ),
                ForeignItem::Macro(m) => {
                    let sort = macros::path_text(&m.mac.path);
                    let text = format!("{sort}!");
                    let loc = here.loc(m.mac.path.segments[0].ident.span());
                    self.discard(here, range);
                    self.macros.push(MacroUse {
                        kind: MacroKind::Invocation,
                        text: text.clone(),
                        holder: Holder::Module(here.module),
                        loc,
                    });
                    self.modules[here.module].items.push(ModItem {
                        name: sort,
                        vis: Vis::Public,
                        kind: ItemKind::Mark(text),
                        meta: Meta::default(),
                        loc,
                    });
                    continue;
                }
                ForeignItem::Verbatim(tokens) => {
                    let loc = here.loc(macros::tokens_span(tokens));
                    self.unsupported_item(here, "verbatim foreign item", loc, true);
                    continue;
                }
                _ => {
                    let loc = Loc {
                        file: here.file,
                        line: file.line_of(range.start),
                    };
                    self.unsupported_item(here, "unknown foreign item", loc, true);
                    continue;
                }
            };
            if self.test_only(here, attrs, item) {
                continue;
            }
            let mut notes = mem::take(&mut block_notes);
            notes.extend(self.node_notes(here, attrs, item_placed.leading, range));
            let mut item_cfgs = attrs::cfgs(attrs, file);
            item_cfgs.extend_from_slice(&cfgs);
            attrs::sort_marks(&mut item_cfgs);
            let (raw_doc, lints) = self.attr_facts(here, attrs);
            let meta = Meta {
                notes,
                trailing: self.trailing(here, &item_placed.trailing),
                cfgs: item_cfgs,
                attrs: attrs::api(attrs, file),
                marks: Vec::new(),
                vis: attrs::spelled(vis, file),
                raw_doc,
                lints,
                access: None,
            };
            let vis = self.vis(here, vis);
            self.modules[here.module].items.push(ModItem {
                name,
                vis,
                kind: ItemKind::Foreign {
                    abi: abi.clone(),
                    item: foreign,
                },
                meta,
                loc,
            });
        }
        let dangling = self.notes(here, &[], dangling);
        self.modules[here.module].dangling.extend(dangling);
    }
}

/// Returns the names of type and const generic parameters.
fn generic_names(generics: &Generics) -> Vec<String> {
    generics
        .params
        .iter()
        .filter_map(|p| match p {
            GenericParam::Type(t) => Some(strip_raw(&t.ident.to_string()).to_owned()),
            GenericParam::Const(c) => Some(strip_raw(&c.ident.to_string()).to_owned()),
            GenericParam::Lifetime(_) => None,
        })
        .collect()
}

/// Count the parameters of a plain `impl<T> Wrapper<T>`. Comparing this
/// with the declaration's arity also catches omitted default arguments.
fn unbounded_arity(item: &ItemImpl) -> Option<usize> {
    let Type::Path(ty) = &*item.self_ty else {
        return None;
    };
    let params = &item.generics.params;
    if item.generics.where_clause.is_some() {
        return None;
    }
    let PathArguments::AngleBracketed(args) = &ty.path.segments.last()?.arguments else {
        return params.is_empty().then_some(0);
    };
    if params.len() != args.args.len() {
        return None;
    }
    for (param, arg) in params.iter().zip(&args.args) {
        let plain = match (param, arg) {
            (GenericParam::Lifetime(p), GenericArgument::Lifetime(a)) => {
                p.bounds.is_empty() && p.lifetime == *a
            }
            (GenericParam::Type(p), GenericArgument::Type(Type::Path(a))) => {
                p.bounds.is_empty() && a.path.is_ident(&p.ident)
            }
            // A bare const argument also parses as a type path.
            (GenericParam::Const(p), GenericArgument::Type(Type::Path(a))) => {
                a.path.is_ident(&p.ident)
            }
            _ => false,
        };
        if !plain {
            return None;
        }
    }
    Some(params.len())
}

/// Returns the one type argument of a path's last segment, such as the `T`
/// of `From<T>`.
fn single_arg(path: &syn::Path) -> Option<&Type> {
    let PathArguments::AngleBracketed(args) = &path.segments.last()?.arguments else {
        return None;
    };
    let mut iter = args.args.iter();
    match (iter.next(), iter.next()) {
        (Some(GenericArgument::Type(ty)), None) => Some(ty),
        _ => None,
    }
}

/// Classifies `self: Type`: `&Self` and `&mut Self` count as `&self` and
/// `&mut self`, holding `text` as the receiver as written; anything else is
/// taken by value.
fn typed_receiver(ty: &Type, text: String) -> Receiver {
    if let Type::Reference(reference) = ty {
        let is_self = matches!(&*reference.elem, Type::Path(p) if p.qself.is_none() && p.path.is_ident("Self"));
        if is_self {
            return if reference.mutability.is_some() {
                Receiver::Mutable(text)
            } else {
                Receiver::Shared(text)
            };
        }
    }
    Receiver::Value
}

/// Returns an impl item's attributes; a verbatim or unknown item has none.
fn impl_item_attrs(item: &ImplItem) -> &[Attribute] {
    match item {
        ImplItem::Const(c) => &c.attrs,
        ImplItem::Fn(f) => &f.attrs,
        ImplItem::Type(t) => &t.attrs,
        ImplItem::Macro(m) => &m.attrs,
        _ => &[],
    }
}

/// Returns a trait item's attributes; a verbatim or unknown item has none.
fn trait_item_attrs(item: &TraitItem) -> &[Attribute] {
    match item {
        TraitItem::Const(c) => &c.attrs,
        TraitItem::Fn(f) => &f.attrs,
        TraitItem::Type(t) => &t.attrs,
        TraitItem::Macro(m) => &m.attrs,
        _ => &[],
    }
}

/// Returns a node's doc text before flattening, for analysis: the lines of
/// each doc attribute in order, a written line without the one space after
/// `///`, a block doc beautified, and a file `include_str!` reads as it is.
/// The lines are joined by newlines, without blank lines at either end;
/// `None` when there is no doc text.
fn raw_doc(attrs: &[Attribute], file: &SourceFile, crate_dir: &Path) -> Option<String> {
    let mut out = String::new();
    let mut blanks = 0usize;
    let mut push_line = |line: &str| {
        if line.is_empty() {
            if !out.is_empty() {
                blanks += 1;
            }
            return;
        }
        if !out.is_empty() {
            for _ in 0..=blanks {
                out.push('\n');
            }
            blanks = 0;
        }
        out.push_str(line);
    };
    for attr in attrs {
        match doc_text(attr, file, crate_dir) {
            Some(DocText::Written(written)) => {
                for line in &written {
                    let line = line.trim_end();
                    push_line(line.strip_prefix(' ').unwrap_or(line));
                }
            }
            Some(DocText::Included(included)) => {
                for line in &included {
                    push_line(line.trim_end());
                }
            }
            Some(DocText::Unreadable(_)) | None => {}
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Returns each path a `serde` attribute names in a string, with its key,
/// whether it starts with `::`, and its line. A `serde` attribute inside a
/// `cfg_attr` that is not test-only counts.
fn serde_paths(attrs: &[Attribute], file: &SourceFile) -> Vec<(String, bool, Vec<String>, u32)> {
    let mut out = Vec::new();
    for meta in macros::effective(attrs) {
        let syn::Meta::List(list) = &meta else {
            continue;
        };
        if !list.path.is_ident("serde") {
            continue;
        }
        let Ok(items) = list.parse_args_with(Punctuated::<syn::Meta, Token![,]>::parse_terminated)
        else {
            continue;
        };
        for item in &items {
            let syn::Meta::NameValue(pair) = item else {
                continue;
            };
            let key = SERDE_PATH_KEYS.iter().find(|key| pair.path.is_ident(key));
            let value = string_value(&pair.value);
            let (Some(key), Some(value)) = (key, value) else {
                continue;
            };
            let Ok(path) = syn::parse_str::<syn::Path>(&value) else {
                continue;
            };
            let segments = path
                .segments
                .iter()
                .map(|s| strip_raw(&s.ident.to_string()).to_owned())
                .collect();
            let line = file.line_of(range_of(pair, file).start);
            out.push((
                (*key).to_owned(),
                path.leading_colon.is_some(),
                segments,
                line,
            ));
        }
    }
    out
}

/// Expands a `use` tree into the names it binds, in written order.
fn expand(tree: &UseTree, file: &SourceFile, written: &mut Vec<String>, out: &mut Vec<Binding>) {
    match tree {
        UseTree::Path(p) => {
            written.push(p.ident.to_string());
            expand(&p.tree, file, written, out);
            written.pop();
        }
        UseTree::Name(n) => {
            let name = n.ident.to_string();
            let range = file.start(n.ident.span())..file.end(n.ident.span());
            if name == "self" {
                let bound = written.last().map_or("", String::as_str);
                out.push(Binding {
                    name: Some(strip_raw(bound).to_owned()),
                    written: written.clone(),
                    rename: None,
                    range,
                });
            } else {
                let bound = strip_raw(&name).to_owned();
                let mut shown = Vec::with_capacity(written.len() + 1);
                shown.extend_from_slice(written);
                shown.push(name);
                out.push(Binding {
                    name: Some(bound),
                    written: shown,
                    rename: None,
                    range,
                });
            }
        }
        UseTree::Rename(r) => {
            let name = r.ident.to_string();
            let mut shown = Vec::with_capacity(written.len() + usize::from(name != "self"));
            shown.extend_from_slice(written);
            if name != "self" {
                shown.push(name);
            }
            let rename = r.rename.to_string();
            out.push(Binding {
                name: Some(strip_raw(&rename).to_owned()),
                written: shown,
                rename: Some(rename),
                range: file.start(r.ident.span())..file.end(r.rename.span()),
            });
        }
        UseTree::Glob(g) => out.push(Binding {
            name: None,
            written: written.clone(),
            rename: None,
            range: file.start(g.span())..file.end(g.span()),
        }),
        UseTree::Group(g) => {
            for item in &g.items {
                expand(item, file, written, out);
            }
        }
    }
}

/// Returns a constant's value as written, or `None` when it invokes a macro
/// or holds a comment, the way `value` decides, without recording a mark.
fn written_value(file: &SourceFile, expr: &Expr) -> Option<String> {
    let range = range_of(expr, file);
    let plain = macros::expr_macros(expr).is_empty() && scan(&file.text, range.clone()).is_empty();
    plain.then(|| file.clean(range))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;

    use super::collect;
    use crate::model::{Crate, MemberKind};
    use crate::modtree::walk_text;
    use crate::resolve::resolve;

    /// Collects and resolves a crate made of one `lib.rs`.
    pub(crate) fn collected(lib: &str) -> Crate {
        let tree = walk_text(Path::new(""), "src/lib.rs", lib);
        let mut krate = collect(tree, Path::new(""), "t", "t");
        resolve(&mut krate);
        krate
    }

    #[test]
    fn raw_docs_keep_text_before_flattening() {
        let krate = collected(
            "/// First, with [`Link`] kept.\n\
             ///\n\
             ///     indented code\n\
             /** A block\n * doc. */\n\
             #[doc = \"plain\"]\n\
             pub struct Link;\n\
             pub struct Bare;\n",
        );
        assert_eq!(
            krate.decls[0].meta.raw_doc.as_deref(),
            Some("First, with [`Link`] kept.\n\n    indented code\nA block\ndoc.\nplain")
        );
        assert_eq!(krate.decls[1].meta.raw_doc, None);
    }

    #[test]
    fn modules_get_docs_and_lints_of_the_mod_line_and_inner_ones() {
        let krate = collected(
            "//! The root.\n\
             /// Outer.\n\
             #[allow(dead_code)]\n\
             pub mod inner { #![doc = \"Inside.\"] #![warn(unused)] }\n",
        );
        assert_eq!(krate.modules[0].raw_doc.as_deref(), Some("The root."));
        assert_eq!(krate.modules[1].raw_doc.as_deref(), Some("Outer.\nInside."));
        assert_eq!(krate.modules[1].lints, ["allow(dead_code)", "warn(unused)"]);
    }

    #[test]
    fn test_only_nodes_record_their_bytes_and_stay_out() {
        let lib = "pub struct Kept { pub a: u8, #[cfg(test)] pub b: u8 }\n\
                   #[cfg(test)] fn helper() {}\n\
                   #[cfg(test)]\nmod tests { fn t() {} }\n";
        let krate = collected(lib);
        let text = &krate.files[0].text;
        let found: Vec<&str> = krate
            .test_ranges
            .iter()
            .map(|(file, range)| {
                assert_eq!(*file, 0);
                &text[range.clone()]
            })
            .collect();
        assert_eq!(
            found,
            [
                "#[cfg(test)] pub b: u8",
                "#[cfg(test)] fn helper() {}",
                "#[cfg(test)]\nmod tests { fn t() {} }"
            ]
        );
        assert_eq!(krate.modules.len(), 1);
        assert_eq!(krate.decls[0].members.len(), 1);
        assert!(krate.bodies.is_empty());
    }

    #[test]
    fn serde_paths_get_value_references() {
        let krate = collected(
            "pub struct Config {\n\
             #[serde(default = \"port\", rename = \"p\")]\n\
             #[cfg_attr(feature = \"x\", serde(with = \"self::codec\"))]\n\
             pub port: u16,\n\
             }\n\
             fn port() -> u16 { 1 }\n\
             mod codec {}\n",
        );
        let found: Vec<(&str, String, u32)> = krate
            .attr_paths
            .iter()
            .map(|p| (p.key.as_str(), p.path.join("::"), p.loc.line))
            .collect();
        assert_eq!(
            found,
            [
                ("default", "port".to_owned(), 2),
                ("with", "self::codec".to_owned(), 3)
            ]
        );
        let port = &krate.refs[krate.attr_paths[0].path_ref];
        assert!(port.comment);
        assert_eq!(port.value().map(|v| v.item), Some(0));
    }

    #[test]
    fn a_trait_impl_constant_with_a_comment_shows_no_value() {
        let krate = collected(
            "pub struct G;\n\
             pub trait T { const A: u8; const B: u8; const C: u8; }\n\
             impl T for G {\n\
             const A: u8 = 1 /* one */ + 0;\n\
             const B: u8 = 2 + 0;\n\
             const C: u8 = u8::MAX - 1;\n\
             }\n",
        );
        let value = |name: &str| {
            let member = krate.impls[0]
                .trait_members
                .iter()
                .find(|m| m.name == name)
                .expect("the member exists");
            let MemberKind::Const { value, .. } = &member.kind else {
                panic!("{name} is a constant");
            };
            value.clone()
        };
        assert_eq!(value("A"), None);
        assert_eq!(value("B").as_deref(), Some("2 + 0"));
        assert_eq!(value("C").as_deref(), Some("u8::MAX - 1"));
    }
}
