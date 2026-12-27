//! The catalog records of modules, declarations, impls, members, and macros:
//! each module's own record, its re-exports, constants, statics, free
//! functions, extern items, structs, enums, unions, traits, aliases,
//! commented fields and variants, grouped impls, macro definitions and
//! invocations, and unsupported constructs, with each signature and shape
//! spelled on one line of Rust without bodies or comments.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use syn::{BinOp, Expr, Lit, UnOp};

use crate::access::{Access, ImplAccess};
use crate::analysis::{ItemId, ItemRef};
use crate::anatomy::{self, Anatomy};
use crate::macros;
use crate::md::leads::words::split_param;
use crate::md::slop::facts::{comment, module_path, note_doc};
use crate::md::slop::split::Node;
use crate::md::slop::{AnalysisTarget, Doc, Loc, Obj, Outline, Rank};
use crate::model::{
    self, Decl, DeclId, DeclKind, Foreign, Holder, ItemKind, MacroKind, Member, MemberKind, Meta,
    ModId, Param, Receiver, Shape, Sig, Text, TypeRef, ValueRef, Variant, VariantFields, Where,
    name_order,
};
use crate::model_body::Role;
use crate::module_graph::{self, ModEdge};
use crate::test_support::is_test_support;

/// The longest initializer a constant or static shows.
const VALUE_WIDTH: usize = 100;

/// Where a member or a module item sits, and what its record needs.
struct Place<'m> {
    item: ItemRef,
    path: String,
    meta: &'m Meta,
    loc: model::Loc,
    module: ModId,
    /// The enclosing impl, including inherent impls for grouped Markdown.
    impl_header: Option<&'m str>,
    test_support: bool,
}

impl Place<'_> {
    /// Keep outline notation out of schema 2 and implementation signatures.
    fn trait_role(&self, outline: &Outline<'_>) -> Option<&'static str> {
        let ItemRef::Own(d, k) = self.item else {
            return None;
        };
        let decl = &outline.krate().decls[d];
        (outline.format == crate::md::Format::Markdown && decl.kind == DeclKind::Trait).then_some(
            if decl.members[k].has_default {
                "provided"
            } else {
                "required"
            },
        )
    }

    /// Returns whether the node is test support: its owner is, or its own
    /// `cfg`s make it so.
    fn support(&self) -> bool {
        self.test_support || is_test_support(&self.meta.cfgs)
    }

    /// Returns the macro whose invocation wrote a module item, or `None`
    /// for a member, whose record is not top-level.
    fn via<'a>(&self, outline: &Outline<'a>) -> Option<&'a str> {
        matches!(self.item, ItemRef::Value(_))
            .then(|| outline.via(self.loc))
            .flatten()
    }
}

/// Returns a path below the crate root: a module's, then a name.
pub(crate) fn under(path: &[String], name: &str) -> String {
    let cap = path.iter().map(|s| s.len() + 2).sum::<usize>() + name.len();
    let mut out = String::with_capacity(cap);
    for seg in path {
        out.push_str(seg);
        out.push_str("::");
    }
    out.push_str(name);
    out
}

/// Use resolved accessibility, including re-exports through private modules.
/// A public type can implement an internal trait, so check both endpoints.
fn exposed(outline: &Outline<'_>, item: ItemRef) -> bool {
    let AnalysisTarget { run, target } = outline.target;
    if let ItemRef::TraitImpl(i, _) | ItemRef::Inherent(i, _) = item {
        if run.impl_access(target, i) != ImplAccess::Public {
            return false;
        }
    }
    run.access_of(ItemId { target, item }) == Some(Access::World)
}

/// Adds every module's records, its items' records, and every macro's.
pub(crate) fn modules(outline: &mut Outline<'_>) {
    let krate = outline.krate();
    let AnalysisTarget { run, target: t } = outline.target;
    let users = module_graph::used_by(&run.graph[t]);
    for (m, module) in krate.modules.iter().enumerate() {
        module_record(outline, m, &users);
        for (k, item) in module.items.iter().enumerate() {
            let at = ItemRef::Value(ValueRef { module: m, item: k });
            let place = Place {
                item: at,
                path: under(&module.path, &item.name),
                meta: &item.meta,
                loc: item.loc,
                module: m,
                impl_header: None,
                test_support: module.test_support,
            };
            item_record(outline, &place, &item.kind);
        }
    }
    macros(outline);
}

/// Adds every declaration's records: its own, its commented fields and
/// variants, its trait items, and its unsupported members.
pub(crate) fn decls(outline: &mut Outline<'_>) {
    let krate = outline.krate();
    for (d, decl) in krate.decls.iter().enumerate() {
        decl_record(outline, d);
        parts(outline, d);
        let path = krate.decl_path(d);
        for (k, member) in decl.members.iter().enumerate() {
            let place = Place {
                item: ItemRef::Own(d, k),
                path: under(&path, &member.name),
                meta: &member.meta,
                loc: member.loc,
                module: decl.module,
                impl_header: None,
                test_support: decl.test_support,
            };
            member_record(outline, &place, member, &path);
        }
    }
}

/// Appends `text` to `out`, separated by a newline when `out` is non-empty.
fn push_line(out: &mut String, text: Option<String>) {
    let Some(text) = text else {
        return;
    };
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(&text);
}

/// Grouped impl blocks sharing one owner and header.
struct ImplGroup {
    module: ModId,
    test_support: bool,
    ids: Vec<usize>,
}

/// Adds the impls' records: one for each owner and header, with every
/// impl block that has them, and then a record for each of their members.
pub(crate) fn impls(outline: &mut Outline<'_>) {
    let krate = outline.krate();
    let AnalysisTarget { run, target } = outline.target;
    let mut groups: BTreeMap<(Vec<String>, String), ImplGroup> = BTreeMap::new();
    for (i, item) in krate.impls.iter().enumerate() {
        let (module, path, test_support) = impl_owner(outline, i);
        groups
            .entry((path, item.header.clone()))
            .or_insert_with(|| ImplGroup {
                module,
                test_support,
                ids: Vec::new(),
            })
            .ids
            .push(i);
    }
    for ((path, header), group) in groups {
        let ImplGroup {
            module,
            test_support,
            ids: list,
        } = group;
        let via = list.iter().find_map(|&i| outline.via(krate.impls[i].loc));
        let mut at: Vec<model::Loc> = (list.iter())
            .map(|&i| krate.real_loc(krate.impls[i].loc))
            .collect();
        let rel = |loc: &model::Loc| krate.files[loc.file].rel.as_str();
        at.sort_by(|a, b| rel(a).cmp(rel(b)).then(a.line.cmp(&b.line)));
        at.dedup();
        let mut attributes: Vec<&str> = Vec::new();
        let mut macros: Vec<&str> = Vec::new();
        let mut comments = String::new();
        let mut dangling = String::new();
        let mut doc = String::new();
        for &i in &list {
            let item = &krate.impls[i];
            attributes.extend(item.attributes.iter().map(String::as_str));
            macros.extend(item.marks.iter().map(String::as_str));
            push_line(&mut comments, comment(&item.notes, None));
            push_line(&mut dangling, comment(&item.dangling, None));
            push_line(&mut doc, note_doc(&item.notes, krate));
        }
        for list in [&mut attributes, &mut macros] {
            list.sort_by(|a, b| name_order(a, b));
            list.dedup();
        }
        let shown = path.join("::");
        let locs: Vec<Loc> = at.iter().map(|&loc| outline.own(loc)).collect();
        let mut obj = Obj::new("impl");
        obj.str("path", &shown)
            .str("rust", header)
            .locs("locs", &locs)
            .opt_str("via", via)
            .opt_strs("attributes", attributes)
            .opt_strs("macros", macros)
            .flag("test_support", test_support)
            .opt_str("comment", (!comments.is_empty()).then_some(comments))
            .opt_str("dangling", (!dangling.is_empty()).then_some(dangling));
        let doc = Doc {
            path: &shown,
            text: (!doc.is_empty()).then_some(doc.as_str()),
        };
        outline.push(
            module,
            at[0],
            run.impl_access(target, list[0]) == ImplAccess::Public,
            obj.build(),
            doc,
        );
        for &i in &list {
            impl_members(outline, i, module, &path, test_support);
        }
    }
}

/// Returns the module an impl's records belong to, the path of its owner,
/// and whether the owner is test support: the declaration it belongs to,
/// or, for an impl that belongs to none, its self type as written.
fn impl_owner(outline: &Outline<'_>, i: usize) -> (ModId, Vec<String>, bool) {
    let krate = outline.krate();
    if let Some(d) = outline.target.run.attached[outline.target.target][i] {
        let decl = &krate.decls[d];
        return (decl.module, krate.decl_path(d), decl.test_support);
    }
    let m = krate.impls[i].module;
    let owner = krate.impls[i].self_text.rust_visible(&krate.refs);
    (m, vec![owner], krate.modules[m].test_support)
}

/// Tells whether a node has comments of its own: a doc or a plain one.
fn commented(meta: &Meta) -> bool {
    meta.raw_doc.is_some() || comment(&meta.notes, meta.trailing.as_deref()).is_some()
}

/// Adds a module's own record, with its doc after it. `users` holds, for
/// each module of the target, the modules that use its items.
fn module_record(outline: &mut Outline<'_>, m: ModId, users: &[BTreeMap<ModId, ModEdge>]) {
    let krate = outline.krate();
    let AnalysisTarget { run, target: t } = outline.target;
    let module = &krate.modules[m];
    let loc = module.inline.unwrap_or(model::Loc {
        file: module.file,
        line: 1,
    });
    let Anatomy { counts, mix } = anatomy::of(krate, m);
    let [types, functions, values, reexports] = counts.map(|n| (n > 0).then_some(n));
    let fan = [users[m].len(), run.graph[t][m].len()];
    let [fan_in, fan_out] = fan.map(|n| (n > 0).then_some(n));
    let path = module_path(krate, m);
    let mut obj = Obj::new("mod");
    obj.str("path", path.as_ref())
        .loc("loc", &outline.own(loc))
        .opt_strs("cfgs", module.cfgs.iter().map(String::as_str))
        .opt_strs("lints", module.lints.iter().map(String::as_str))
        .flag("test_support", module.test_support)
        .opt_num("types", types)
        .opt_num("functions", functions)
        .opt_num("values", values)
        .opt_num("reexports", reexports)
        .opt_counts("mix", &mix)
        .opt_num("fan_in", fan_in)
        .opt_num("fan_out", fan_out)
        .opt_str("comment", comment(&module.docs, None))
        .opt_str("dangling", comment(&module.dangling, None));
    let doc = Doc {
        path: &path,
        text: module.raw_doc.as_deref(),
    };
    outline.push_ranked(
        Rank::Own,
        m,
        exposed(outline, ItemRef::Module(m)),
        obj.build(),
        doc,
    );
}

/// Adds a module item's record: a re-export, a constant, a static, a free
/// function, an extern item, or an unsupported construct. A macro's record
/// comes from the crate's macro list.
fn item_record(outline: &mut Outline<'_>, place: &Place<'_>, kind: &ItemKind) {
    let krate = outline.krate();
    let meta = place.meta;
    match kind {
        ItemKind::Reexport { text, .. } => {
            let rust = reexport(text, meta, &krate.refs);
            let mut obj = Obj::new("use");
            obj.str("path", &place.path)
                .str("rust", &rust)
                .loc("loc", &outline.own(place.loc))
                .opt_str("via", outline.via(place.loc))
                .opt_strs("cfgs", meta.cfgs.iter().map(String::as_str))
                .flag("test_support", place.support())
                .opt_str("comment", comment(&meta.notes, meta.trailing.as_deref()));
            // An alias can carry its own migration or visibility contract.
            // Schema 2 predates documentation and attributes on use records.
            let text = if outline.format == crate::md::Format::Markdown {
                obj.opt_strs("attrs", meta.attrs.iter().map(String::as_str))
                    .opt_strs("lints", meta.lints.iter().map(String::as_str));
                meta.raw_doc.as_deref()
            } else {
                None
            };
            let doc = Doc {
                path: &place.path,
                text,
            };
            let rank = Rank::Reexport(format!("{rust} {}", meta.cfgs.join(" ")));
            let public = meta.vis == "pub" && exposed(outline, ItemRef::Module(place.module));
            outline.push_ranked(rank, place.module, public, obj.build(), doc);
        }
        ItemKind::Mark(_) => {}
        ItemKind::Const { ty, value } => {
            let name = place.path.rsplit("::").next().unwrap_or_default();
            let head = const_head(name, ty, meta, &krate.refs);
            push_value(outline, place, false, head, value.as_deref());
        }
        ItemKind::Static { mutable, ty, value } => {
            let name = place.path.rsplit("::").next().unwrap_or_default();
            let head = static_head(name, *mutable, ty, meta, &krate.refs);
            push_value(outline, place, true, head, value.as_deref());
        }
        ItemKind::Fn(sig) => push_fn(outline, place, sig),
        ItemKind::Foreign { abi, item } => {
            let name = place.path.rsplit("::").next().unwrap_or_default();
            let mut obj = Obj::new("extern");
            obj.str("path", &place.path)
                .str("rust", extern_item(abi, name, item, meta, &krate.refs))
                .loc("loc", &outline.own(place.loc))
                .opt_str("eff", outline.facts.eff(place.item))
                .opt_str("via", outline.via(place.loc))
                .opt_strs("cfgs", meta.cfgs.iter().map(String::as_str))
                .opt_strs("attrs", meta.attrs.iter().map(String::as_str))
                .opt_strs("lints", meta.lints.iter().map(String::as_str))
                .flag("test_support", place.support())
                .opt_str("comment", comment(&meta.notes, meta.trailing.as_deref()));
            let doc = Doc {
                path: &place.path,
                text: meta.raw_doc.as_deref(),
            };
            outline.push(
                place.module,
                place.loc,
                exposed(outline, place.item),
                obj.build(),
                doc,
            );
        }
        ItemKind::Unsupported(what) => {
            let path = module_path(krate, place.module);
            push_unsupported(outline, place.module, path, what, place.loc);
        }
    }
}

/// Adds a declaration's own record, with its doc after it.
fn decl_record(outline: &mut Outline<'_>, d: DeclId) {
    let krate = outline.krate();
    let decl = &krate.decls[d];
    let facts = &outline.facts;
    let path = krate.decl_path(d).join("::");
    let item = ItemRef::Decl(d);
    let (crates, tests) = facts.observed(item);
    let named_by = facts.named_by(d);
    let reexported_by = facts.reexported_by(item);
    let rust = shape(decl, &krate.refs);
    let loc = outline.own(decl.loc);
    let eff = facts.eff(item);
    let via = outline.via(decl.loc);
    let meta = &decl.meta;
    let comment_text = comment(&meta.notes, meta.trailing.as_deref());
    let kind = match decl.kind {
        DeclKind::Struct => "struct",
        DeclKind::Enum => "enum",
        DeclKind::Union => "union",
        DeclKind::Trait => "trait",
        DeclKind::TraitAlias | DeclKind::Alias => "alias",
    };
    let is_type = matches!(
        decl.kind,
        DeclKind::Struct | DeclKind::Enum | DeclKind::Union
    );
    let has_body = is_type || decl.kind == DeclKind::Trait;
    let mut obj = Obj::new(kind);
    obj.str("path", &path)
        .str("rust", rust)
        .loc("loc", &loc)
        .opt_str("eff", eff)
        .opt_str("via", via)
        .opt_strs("cfgs", meta.cfgs.iter().map(String::as_str))
        .opt_strs("attrs", meta.attrs.iter().map(String::as_str));
    if is_type {
        obj.opt_strs("derives", decl.written_derives.iter().map(String::as_str));
    }
    if has_body {
        obj.opt_strs("attributes", decl.attributes.iter().map(String::as_str));
    }
    obj.opt_strs("lints", meta.lints.iter().map(String::as_str))
        .flag("test_support", decl.test_support)
        .opt_strs("named_by", named_by)
        .opt_strs("reexported_by", reexported_by)
        .opt_strs("crates", crates)
        .opt_strs("tests", tests)
        .opt_str("comment", comment_text);
    if has_body {
        obj.opt_str("dangling", comment(&decl.dangling, None));
    }
    let doc = Doc {
        path: &path,
        text: meta.raw_doc.as_deref(),
    };
    outline.push(
        decl.module,
        decl.loc,
        exposed(outline, item),
        obj.build(),
        doc,
    );
}

/// Adds a record for each field and variant of a declaration that has
/// comments of its own, or a variant whose discriminant holds comments.
fn parts(outline: &mut Outline<'_>, d: DeclId) {
    let krate = outline.krate();
    let decl = &krate.decls[d];
    let mut path = krate.decl_path(d);
    let refs = &krate.refs;
    let public = exposed(outline, ItemRef::Decl(d));
    let field =
        |outline: &mut Outline<'_>, path: String, rust: String, loc, meta: &Meta, visible: bool| {
            let mut obj = Obj::new("field");
            obj.str("path", &path)
                .str("rust", rust)
                .loc("loc", &outline.own(loc))
                .flag(
                    "test_support",
                    decl.test_support || is_test_support(&meta.cfgs),
                )
                .opt_str("comment", comment(&meta.notes, meta.trailing.as_deref()));
            let doc = Doc {
                path: &path,
                text: meta.raw_doc.as_deref(),
            };
            outline.push(decl.module, loc, public && visible, obj.build(), doc);
        };
    let params = |outline: &mut Outline<'_>, owner: &[String], params: &[Param], loc, named| {
        for (k, param) in params
            .iter()
            .enumerate()
            .filter(|(_, p)| commented(&p.meta))
        {
            let name = split_param(&param.text)
                .filter(|_| named)
                .map_or_else(|| k.to_string(), |(pattern, _)| pattern);
            let mut rust = String::new();
            push_tuple_field(&mut rust, param, refs);
            field(
                outline,
                under(owner, &name),
                rust,
                loc,
                &param.meta,
                decl.kind == DeclKind::Enum || param.vis == model::Vis::Public,
            );
        }
    };
    match &decl.shape {
        Shape::Named => {
            for member in decl.members.iter().filter(|m| commented(&m.meta)) {
                if let MemberKind::Field(ty) = &member.kind {
                    let mut rust = String::new();
                    push_named_field(&mut rust, &member.meta, &member.name, ty, refs);
                    let at = under(&path, &member.name);
                    field(
                        outline,
                        at,
                        rust,
                        member.loc,
                        &member.meta,
                        member.vis == model::Vis::Public,
                    );
                }
            }
        }
        Shape::Tuple(fields) => params(outline, &path, fields, decl.loc, false),
        Shape::Enum(variants) => {
            for (v, item) in variants.iter().enumerate() {
                let comments = outline.facts.comments(ItemRef::Variant(d, v));
                let at = under(&path, &item.name);
                if commented(&item.meta) || !comments.is_empty() {
                    let mut rust = String::new();
                    push_variant(&mut rust, item, refs);
                    let mut obj = Obj::new("variant");
                    obj.str("path", &at)
                        .str("rust", rust)
                        .loc("loc", &outline.own(item.loc))
                        .flag(
                            "test_support",
                            decl.test_support || is_test_support(&item.meta.cfgs),
                        )
                        .opt_list("comments", comments)
                        .opt_str(
                            "comment",
                            comment(&item.meta.notes, item.meta.trailing.as_deref()),
                        );
                    let doc = Doc {
                        path: &at,
                        text: item.meta.raw_doc.as_deref(),
                    };
                    outline.push(decl.module, item.loc, public, obj.build(), doc);
                }
                let (fields, named) = match &item.fields {
                    VariantFields::Unit => continue,
                    VariantFields::Tuple(fields) => (fields, false),
                    VariantFields::Named(fields) => (fields, true),
                };
                if fields.iter().any(|p| commented(&p.meta)) {
                    path.push(item.name.clone());
                    params(outline, &path, fields, item.loc, named);
                    path.pop();
                }
            }
        }
        Shape::Trait { .. } | Shape::Unit | Shape::Alias(_) => {}
    }
}

/// Adds a member's record: a function, an associated constant or type, or
/// an unsupported construct. A field prints in its type's shape, and a
/// macro mark has a macro record.
fn member_record(outline: &mut Outline<'_>, place: &Place<'_>, member: &Member, owner: &[String]) {
    let refs = &outline.krate().refs;
    match &member.kind {
        MemberKind::Fn(sig) => push_fn(outline, place, sig),
        MemberKind::Const { value, .. } => {
            let head = member_head(&member.kind, &member.name, &member.meta, refs);
            push_value(outline, place, false, head, value.as_deref());
        }
        MemberKind::Type(_) => {
            let meta = place.meta;
            let mut obj = Obj::new("alias");
            obj.str("path", &place.path)
                .str("rust", member_head(&member.kind, &member.name, meta, refs))
                .opt_str("trait_role", place.trait_role(outline))
                .loc("loc", &outline.own(place.loc))
                .opt_str("impl", place.impl_header)
                .opt_strs("cfgs", meta.cfgs.iter().map(String::as_str))
                .opt_strs("attrs", meta.attrs.iter().map(String::as_str))
                .opt_strs("lints", meta.lints.iter().map(String::as_str))
                .flag("test_support", place.support())
                .opt_str("comment", comment(&meta.notes, meta.trailing.as_deref()));
            let doc = Doc {
                path: &place.path,
                text: meta.raw_doc.as_deref(),
            };
            outline.push(
                place.module,
                place.loc,
                exposed(outline, place.item),
                obj.build(),
                doc,
            );
        }
        MemberKind::Unsupported(what) => {
            push_unsupported(outline, place.module, owner.join("::"), what, place.loc);
        }
        MemberKind::Field(_) | MemberKind::Mark(_) => {}
    }
}

/// Adds the records of one impl's members: an inherent impl's, or a trait
/// impl's under its header.
fn impl_members(outline: &mut Outline<'_>, i: usize, module: ModId, owner: &[String], ts: bool) {
    let krate = outline.krate();
    let item = &krate.impls[i];
    let inherent = (item.members.iter().enumerate()).map(|(k, m)| (ItemRef::Inherent(i, k), m));
    let traits =
        (item.trait_members.iter().enumerate()).map(|(k, m)| (ItemRef::TraitImpl(i, k), m));
    for (at, member) in inherent.chain(traits) {
        let place = Place {
            item: at,
            path: under(owner, &member.name),
            meta: &member.meta,
            loc: member.loc,
            module,
            impl_header: (outline.format == crate::md::Format::Markdown
                || matches!(at, ItemRef::TraitImpl(..)))
            .then_some(item.header.as_str()),
            test_support: ts,
        };
        member_record(outline, &place, member, owner);
    }
}

/// Adds the record of a construct the outline does not know.
fn push_unsupported(
    outline: &mut Outline<'_>,
    module: ModId,
    path: impl Into<String>,
    what: &str,
    loc: model::Loc,
) {
    let mut obj = Obj::new("unsupported");
    obj.str("path", path)
        .str("text", what)
        .loc("loc", &outline.own(loc));
    let doc = Doc {
        path: "",
        text: None,
    };
    outline.push(module, loc, false, obj.build(), doc);
}

/// Returns the attribute macros among a node's marks, sorted.
fn attributes(meta: &Meta) -> Vec<&str> {
    let mut names: Vec<&str> = (meta.marks.iter())
        .filter_map(|mark| macros::mark_parts(mark))
        .filter(|(kind, _)| *kind == macros::ATTRIBUTE)
        .flat_map(|(_, names)| names)
        .collect();
    names.sort_by(|a, b| name_order(a, b));
    names.dedup();
    names
}

/// Returns the doc and comments above each parameter that has some.
fn param_docs(sig: &Sig, refs: &[TypeRef]) -> Vec<Node> {
    sig.params
        .iter()
        .filter_map(|param| {
            let mut doc = String::new();
            if let Some(raw) = &param.meta.raw_doc {
                doc.push_str(raw);
            }
            if let Some(plain) = comment(&param.meta.notes, None) {
                if !doc.is_empty() {
                    doc.push('\n');
                }
                doc.push_str(&plain);
            }
            if doc.is_empty() {
                return None;
            }
            let name =
                split_param(&param.text).map_or_else(|| param.text.rust_visible(refs), |(p, _)| p);
            let mut obj = Obj::empty();
            obj.str("param", name).str("doc", doc);
            Some(obj.build())
        })
        .collect()
}

/// Adds a function's record: free, inherent, a trait impl's, or a trait's
/// own.
fn push_fn(outline: &mut Outline<'_>, place: &Place<'_>, sig: &Sig) {
    let krate = outline.krate();
    let meta = place.meta;
    let facts = &outline.facts;
    let (crates, tests) = facts.observed(place.item);
    let (body, ops, comments) = facts.body(place.item);
    let mut obj = Obj::new("fn");
    obj.str("path", &place.path)
        .str("sig", sig_text(sig, &meta.vis, &krate.refs))
        .opt_str("trait_role", place.trait_role(outline))
        .loc("loc", &outline.own(place.loc))
        .opt_str("eff", facts.eff(place.item))
        .opt_str("via", place.via(outline))
        .opt_str("impl", place.impl_header)
        .opt_strs("cfgs", meta.cfgs.iter().map(String::as_str))
        .opt_strs("attrs", meta.attrs.iter().map(String::as_str))
        .opt_strs("attributes", attributes(meta))
        .opt_strs("lints", meta.lints.iter().map(String::as_str))
        .flag("test_support", place.support())
        .opt_list("param_docs", param_docs(sig, &krate.refs))
        .opt_strs(
            "direct_callers",
            facts.function_users(place.item, Role::Call),
        );
    if outline.format == crate::md::Format::Markdown {
        obj.opt_strs(
            "used_as_value_by",
            facts.function_users(place.item, Role::ValueEscape),
        );
    }
    obj.opt_strs("reexported_by", facts.reexported_by(place.item))
        .opt_strs("crates", crates)
        .opt_strs("tests", tests)
        .opt_node("body", body)
        .opt_strs("ops", ops)
        .opt_list("comments", comments)
        .opt_str("comment", comment(&meta.notes, meta.trailing.as_deref()));
    let doc = Doc {
        path: &place.path,
        text: meta.raw_doc.as_deref(),
    };
    outline.push(
        place.module,
        place.loc,
        exposed(outline, place.item),
        obj.build(),
        doc,
    );
}

/// Adds a constant's or a static's record, its head written already.
fn push_value(
    outline: &mut Outline<'_>,
    place: &Place<'_>,
    is_static: bool,
    head: String,
    value: Option<&str>,
) {
    let meta = place.meta;
    let facts = &outline.facts;
    let (crates, tests) = facts.observed(place.item);
    let (body, _, comments) = facts.body(place.item);
    let mut obj = Obj::new(if is_static { "static" } else { "const" });
    let formulas = !is_static && outline.format == crate::md::Format::Markdown;
    obj.str("path", &place.path)
        .str("rust", head)
        .opt_str("trait_role", place.trait_role(outline))
        .opt_str("value", value.and_then(|v| initializer(v, formulas)))
        .loc("loc", &outline.own(place.loc))
        .opt_str("eff", facts.eff(place.item))
        .opt_str("via", place.via(outline))
        .opt_str("impl", place.impl_header)
        .opt_strs("cfgs", meta.cfgs.iter().map(String::as_str))
        .opt_strs("attrs", meta.attrs.iter().map(String::as_str))
        .opt_strs("lints", meta.lints.iter().map(String::as_str))
        .flag("test_support", place.support())
        .opt_strs("reexported_by", facts.reexported_by(place.item))
        .opt_strs("crates", crates)
        .opt_strs("tests", tests)
        .opt_node("body", body)
        .opt_list("comments", comments)
        .opt_str("comment", comment(&meta.notes, meta.trailing.as_deref()));
    let doc = Doc {
        path: &place.path,
        text: meta.raw_doc.as_deref(),
    };
    outline.push(
        place.module,
        place.loc,
        exposed(outline, place.item),
        obj.build(),
        doc,
    );
}

/// Adds a record for each macro definition and invocation of the crate:
/// a definition under its own name, an invocation under what holds it.
fn macros(outline: &mut Outline<'_>) {
    let krate = outline.krate();
    for mark in &krate.macros {
        if !matches!(mark.kind, MacroKind::Definition | MacroKind::Invocation) {
            continue;
        }
        let (module, mut path, test_support, meta) = match mark.holder {
            Holder::Module(m) => {
                let module = &krate.modules[m];
                let meta = (module.items.iter())
                    .find(|item| {
                        item.loc == mark.loc
                            && matches!(&item.kind, ItemKind::Mark(t) if *t == mark.text)
                    })
                    .map(|item| &item.meta);
                (m, module.path.clone(), module.test_support, meta)
            }
            Holder::Decl(d) => {
                let decl = &krate.decls[d];
                let meta = (decl.members.iter())
                    .find(|m| {
                        m.loc == mark.loc
                            && matches!(&m.kind, MemberKind::Mark(t) if *t == mark.text)
                    })
                    .map(|member| &member.meta);
                (decl.module, krate.decl_path(d), decl.test_support, meta)
            }
            Holder::Impl(i) => {
                let (module, path, test_support) = impl_owner(outline, i);
                (module, path, test_support, None)
            }
        };
        if let Some(name) = macros::definition_name(&mark.text) {
            path.push(name.to_owned());
        }
        let shown = if path.is_empty() {
            "crate".to_owned()
        } else {
            path.join("::")
        };
        let empty = Meta::default();
        let meta = meta.unwrap_or(&empty);
        let mut obj = Obj::new("macro");
        obj.str("path", &shown)
            .str("rust", &mark.text)
            .loc("loc", &outline.own(mark.loc))
            .opt_str(
                "via",
                matches!(mark.holder, Holder::Module(_))
                    .then(|| outline.via(mark.loc))
                    .flatten(),
            )
            .opt_strs("cfgs", meta.cfgs.iter().map(String::as_str))
            .opt_strs("attrs", meta.attrs.iter().map(String::as_str))
            .flag("test_support", test_support || is_test_support(&meta.cfgs))
            .opt_str("comment", comment(&meta.notes, meta.trailing.as_deref()));
        let doc = Doc {
            path: &shown,
            text: meta.raw_doc.as_deref(),
        };
        let public = macros::definition_name(&mark.text).is_some_and(|name| {
            krate
                .exported_macros
                .iter()
                .any(|(n, m)| *m == module && n == name)
        });
        outline.push(module, mark.loc, public, obj.build(), doc);
    }
}

/// Appends a visibility as written with a trailing space when non-empty.
fn push_vis(out: &mut String, written: &str) {
    if !written.is_empty() {
        out.push_str(written);
        out.push(' ');
    }
}

/// Appends a `where` clause on one line after a space when non-empty.
fn push_where(out: &mut String, clause: Option<&Where>, refs: &[TypeRef]) {
    if let Some(clause) = clause.filter(|c| !c.0.is_empty()) {
        out.push(' ');
        out.push_str(&clause.joined().rust_visible(refs));
    }
}

/// Appends the `cfg` and API attributes of a field or a variant as they
/// print inside a shape, each followed by a space.
fn push_inline_attrs(out: &mut String, meta: &Meta) {
    for cfg in &meta.cfgs {
        let _ = write!(out, "#[cfg({cfg})] ");
    }
    for attr in &meta.attrs {
        let _ = write!(out, "#[{attr}] ");
    }
}

/// Spells a qualifier the way Rust writes it.
fn qualifier(text: &str) -> &str {
    if text == "constexpr" { "const" } else { text }
}

/// Returns a function's signature on one line: its visibility, qualifiers,
/// name, generics, receiver and parameters, return type, and `where`
/// clause.
fn sig_text(sig: &Sig, written_vis: &str, refs: &[TypeRef]) -> String {
    let mut out = String::new();
    push_vis(&mut out, written_vis);
    for qual in &sig.quals {
        out.push_str(qualifier(qual));
        out.push(' ');
    }
    let _ = write!(out, "fn {}{}(", sig.name, sig.generics.rust_visible(refs));
    let mut any = false;
    if let Receiver::Shared(text) | Receiver::Mutable(text) = &sig.receiver {
        out.push_str(text);
        any = true;
    }
    for param in &sig.params {
        if any {
            out.push_str(", ");
        }
        any = true;
        out.push_str(&param.text.rust_visible(refs));
    }
    out.push(')');
    if let Some(ret) = &sig.ret {
        let _ = write!(out, " -> {}", ret.rust_visible(refs));
    }
    push_where(&mut out, sig.where_clause.as_ref(), refs);
    out
}

/// Returns a declaration's whole shape: a struct's or union's fields, an
/// enum's variants, a trait's header, or an alias's target.
fn shape(decl: &Decl, refs: &[TypeRef]) -> String {
    let mut out = String::new();
    push_vis(&mut out, &decl.meta.vis);
    if let Shape::Trait { prefix, .. } = &decl.shape {
        let trimmed = prefix.trim();
        if !trimmed.is_empty() {
            out.push_str(trimmed);
            out.push(' ');
        }
    }
    let keyword = match decl.kind {
        DeclKind::Struct => "struct",
        DeclKind::Enum => "enum",
        DeclKind::Union => "union",
        DeclKind::Trait | DeclKind::TraitAlias => "trait",
        DeclKind::Alias => "type",
    };
    let _ = write!(
        out,
        "{keyword} {}{}",
        decl.name,
        decl.generics.rust_visible(refs)
    );
    let where_clause = decl.where_clause.as_ref();
    match &decl.shape {
        Shape::Alias(target) => {
            let _ = write!(out, " = {}", target.rust_visible(refs));
            push_where(&mut out, where_clause, refs);
        }
        Shape::Unit => push_where(&mut out, where_clause, refs),
        Shape::Tuple(fields) => {
            push_tuple_fields(&mut out, fields, refs);
            push_where(&mut out, where_clause, refs);
        }
        Shape::Named => {
            push_where(&mut out, where_clause, refs);
            let mut any = false;
            for member in &decl.members {
                if let MemberKind::Field(ty) = &member.kind {
                    out.push_str(if any { ", " } else { " { " });
                    any = true;
                    push_named_field(&mut out, &member.meta, &member.name, ty, refs);
                }
            }
            out.push_str(if any { " }" } else { " {}" });
        }
        Shape::Enum(variants) => {
            push_where(&mut out, where_clause, refs);
            if variants.is_empty() {
                out.push_str(" {}");
            } else {
                out.push_str(" { ");
                for (i, v) in variants.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    push_variant(&mut out, v, refs);
                }
                out.push_str(" }");
            }
        }
        Shape::Trait { bounds, .. } => {
            if !bounds.is_empty() {
                let _ = write!(out, ": {bounds}");
            }
            push_where(&mut out, where_clause, refs);
        }
    }
    out
}

/// Appends a parenthesized comma-separated list of tuple fields.
fn push_tuple_fields(out: &mut String, fields: &[Param], refs: &[TypeRef]) {
    out.push('(');
    for (i, field) in fields.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        push_tuple_field(out, field, refs);
    }
    out.push(')');
}

/// Appends a tuple field or a variant's field as a shape writes it.
fn push_tuple_field(out: &mut String, param: &Param, refs: &[TypeRef]) {
    push_inline_attrs(out, &param.meta);
    push_vis(out, &param.meta.vis);
    out.push_str(&param.text.rust_visible(refs));
}

/// Appends a named field as a shape writes it.
fn push_named_field(out: &mut String, meta: &Meta, name: &str, ty: &Text, refs: &[TypeRef]) {
    push_inline_attrs(out, meta);
    push_vis(out, &meta.vis);
    let _ = write!(out, "{name}: {}", ty.rust_visible(refs));
}

/// Appends a variant as its enum's shape writes it: its attributes, its
/// name, its fields, and its discriminant.
fn push_variant(out: &mut String, variant: &Variant, refs: &[TypeRef]) {
    push_inline_attrs(out, &variant.meta);
    out.push_str(&variant.name);
    match &variant.fields {
        VariantFields::Unit => {}
        VariantFields::Tuple(fields) => push_tuple_fields(out, fields, refs),
        VariantFields::Named(fields) => {
            if fields.is_empty() {
                out.push_str(" {}");
            } else {
                out.push_str(" { ");
                for (i, field) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    push_tuple_field(out, field, refs);
                }
                out.push_str(" }");
            }
        }
    }
    if let Some(value) = &variant.discriminant {
        let _ = write!(out, " = {value}");
    }
}

/// Returns an associated constant's or type's head: `const N: usize`, or
/// `type Item: Clone` in a trait and `type Item = u8` in an impl.
fn member_head(kind: &MemberKind, name: &str, meta: &Meta, refs: &[TypeRef]) -> String {
    match kind {
        MemberKind::Const { ty, .. } => const_head(name, ty, meta, refs),
        MemberKind::Type(text) => {
            let mut out = String::new();
            push_vis(&mut out, &meta.vis);
            let _ = write!(out, "type {}", text.rust_visible(refs));
            out
        }
        MemberKind::Field(ty) => {
            let mut out = String::new();
            push_named_field(&mut out, meta, name, ty, refs);
            out
        }
        MemberKind::Fn(sig) => sig_text(sig, &meta.vis, refs),
        MemberKind::Mark(text) | MemberKind::Unsupported(text) => text.clone(),
    }
}

/// Returns a constant's head, `pub const N: usize`.
fn const_head(name: &str, ty: &Text, meta: &Meta, refs: &[TypeRef]) -> String {
    let mut out = String::new();
    push_vis(&mut out, &meta.vis);
    let _ = write!(out, "const {name}: {}", ty.rust_visible(refs));
    out
}

/// Returns a static's head, `pub static mut N: usize`.
fn static_head(name: &str, mutable: bool, ty: &Text, meta: &Meta, refs: &[TypeRef]) -> String {
    let mut out = String::new();
    push_vis(&mut out, &meta.vis);
    let mutable = if mutable { "mut " } else { "" };
    let _ = write!(out, "static {mutable}{name}: {}", ty.rust_visible(refs));
    out
}

/// Returns an extern block's item inside a block of its own ABI, such as
/// `extern "C" { pub fn write(fd: i32) -> isize }`.
fn extern_item(abi: &str, name: &str, item: &Foreign, meta: &Meta, refs: &[TypeRef]) -> String {
    let inner = match item {
        Foreign::Fn(sig) => sig_text(sig, &meta.vis, refs),
        Foreign::Static { mutable, ty } => static_head(name, *mutable, ty, meta, refs),
        Foreign::Type => {
            let mut out = String::new();
            push_vis(&mut out, &meta.vis);
            let _ = write!(out, "type {name}");
            out
        }
    };
    let mut out = String::from("extern ");
    if !abi.is_empty() {
        out.push_str(abi);
        out.push(' ');
    }
    let _ = write!(out, "{{ {inner} }}");
    out
}

/// Returns a re-export, `pub use path::Item as Alias`.
fn reexport(text: &Text, meta: &Meta, refs: &[TypeRef]) -> String {
    let mut out = String::new();
    push_vis(&mut out, &meta.vis);
    let _ = write!(out, "use {}", text.rust_visible(refs));
    out
}

/// Show short arithmetic as written, without evaluating it or exposing calls,
/// blocks, macros or expressions inside generic arguments.
fn initializer(value: &str, formulas: bool) -> Option<&str> {
    fn simple(expr: &Expr) -> bool {
        match expr {
            Expr::Lit(l) => matches!(l.lit, Lit::Int(_) | Lit::Float(_)),
            Expr::Path(p) => {
                p.qself.is_none() && p.path.segments.iter().all(|s| s.arguments.is_empty())
            }
            Expr::Paren(p) => simple(&p.expr),
            Expr::Unary(u) => matches!(u.op, UnOp::Neg(_) | UnOp::Not(_)) && simple(&u.expr),
            Expr::Binary(b) => {
                matches!(
                    b.op,
                    BinOp::Add(_)
                        | BinOp::Sub(_)
                        | BinOp::Mul(_)
                        | BinOp::Div(_)
                        | BinOp::Rem(_)
                        | BinOp::Shl(_)
                        | BinOp::Shr(_)
                        | BinOp::BitAnd(_)
                        | BinOp::BitOr(_)
                        | BinOp::BitXor(_)
                ) && simple(&b.left)
                    && simple(&b.right)
            }
            _ => false,
        }
    }
    if value.chars().count() > VALUE_WIDTH {
        return None;
    }
    let expr: Expr = syn::parse_str(value).ok()?;
    let lit = match &expr {
        Expr::Lit(_) => true,
        Expr::Unary(unary) => {
            matches!(unary.op, UnOp::Neg(_)) && matches!(*unary.expr, Expr::Lit(_))
        }
        _ => false,
    };
    (lit || (formulas && simple(&expr))).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LITERAL_CASES: &[(&str, &str, Option<&str>)] = &[
        ("int", "5", Some("5")),
        ("neg-float", "-1.5", Some("-1.5")),
        ("string-with-pipe", "\"a | b\"", Some("\"a | b\"")),
        ("call-expr", "Duration::from_secs(5)", None),
        ("binary-expr", "1 << 3", None),
    ];

    #[test]
    fn only_a_short_literal_initializer_shows() {
        for &(label, input, expected) in LITERAL_CASES {
            assert_eq!(initializer(input, false), expected, "{label}");
        }
        assert_eq!(
            initializer(&format!("\"{}\"", "x".repeat(200)), false),
            None,
            "over-width"
        );
    }

    #[test]
    fn formulas_stop_at_code_even_inside_a_path() {
        for input in ["1 << 3", "crate::LIMIT", "!(MASK | 3)"] {
            assert_eq!(initializer(input, true), Some(input));
        }
        for input in [
            "f()",
            "1 + f()",
            "{ 4 }",
            "m!()",
            "A::<{ f() }>::N",
            &"1".repeat(101),
        ] {
            assert_eq!(initializer(input, true), None, "{input}");
        }
    }
}
