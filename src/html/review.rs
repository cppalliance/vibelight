//! Public API review. Every target uses its reachable paths, including
//! aliases and re-exports. The full outline remains a separate view.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use super::facade_page::Owner;
use super::layout::{self, Line, Span, decl, items};
use super::render_html::{Anchors, ApiIds, Page, attr, escape};
use super::root_page::{self, Overview};
use crate::access::ImplAccess;
use crate::model::{
    Decl, DeclKind, Foreign, ItemKind, Loc, MemberKind, Meta, Note, Reach, Receiver, Shape, Sig,
    Text, Vis, name_order,
};
use crate::roles::Role;
use crate::root::TargetKind;
use crate::surface::{Entry, Kind};

/// Pages in the same order as the full outline, workspace first.
#[derive(Default)]
pub(crate) struct Report {
    pub(crate) pages: Vec<String>,
    pub(crate) search: String,
}

struct Export<'a> {
    entry: &'a Entry,
    path: String,
    id: String,
    target: Option<(usize, Reach)>,
}

fn exports(index: usize, surface: &[Entry]) -> Vec<Export<'_>> {
    let mut seen = BTreeSet::new();
    surface
        .iter()
        .filter(|e| !e.test_support)
        .map(|entry| {
            let target = match entry.kind {
                Kind::Decl(d) => Some((index, Reach::Decl(d))),
                Kind::Value(v) | Kind::Function(v) => Some((index, Reach::Value(v))),
                Kind::Cross(_, to) => Some((to.krate, to.reach)),
                _ => None,
            };
            let base = format!("api.{}", entry.path.join("."));
            let mut id = base.clone();
            let mut n = 1;
            while !seen.insert(id.clone()) {
                n += 1;
                id = format!("{base}-{n}");
            }
            Export {
                entry,
                path: entry.path.join("::"),
                id,
                target,
            }
        })
        .collect()
}

/// Only reachable definitions receive links. A re-export on the current
/// page takes precedence over a link back to the original crate.
fn anchors(index: usize, owner: &Owner<'_>, api: &ApiIds) -> Anchors {
    let mut out = Anchors {
        file: owner.file.clone(),
        ids: vec![String::new(); owner.krate.decls.len()],
        values: BTreeMap::new(),
    };
    for (&(t, reach), id) in api {
        if t == index {
            match reach {
                Reach::Decl(d) => out.ids[d].clone_from(id),
                Reach::Value(at) => {
                    out.values.insert(at, id.clone());
                }
            }
        }
    }
    out
}

pub(crate) fn render(
    overview: &Overview<'_>,
    owners: &[Owner<'_>],
    surfaces: &[Vec<Entry>],
    kinds: &[TargetKind],
) -> Report {
    let lists: Vec<_> = surfaces
        .iter()
        .enumerate()
        .map(|(t, s)| exports(t, s))
        .collect();
    let maps: Vec<_> = lists
        .iter()
        .map(|list| {
            let mut map = ApiIds::new();
            for item in list {
                if let Some(key) = item.target {
                    map.entry(key).or_insert_with(|| item.id.clone());
                }
            }
            map
        })
        .collect();
    let run: Vec<_> = owners
        .iter()
        .enumerate()
        .map(|(t, o)| anchors(t, o, &maps[t]))
        .collect();
    let mut search = Vec::new();
    let mut pages = vec![workspace(overview, &lists, kinds)];
    for (t, list) in lists.iter().enumerate() {
        let mut view = View {
            index: t,
            owners,
            run: &run,
            api: &maps[t],
            search: &mut search,
        };
        pages.push(view.library(overview, list, kinds[t]));
    }
    let stems: Vec<_> = overview.rows.iter().map(|row| &row.stem).collect();
    Report {
        pages,
        search: serde_json::json!({"pages":stems,"ids":search}).to_string(),
    }
}

fn target_label(kind: TargetKind) -> &'static str {
    match kind {
        TargetKind::Lib => "crate",
        TargetKind::Bin => "binary",
        TargetKind::SingleFile => "file",
    }
}

fn workspace(overview: &Overview<'_>, lists: &[Vec<Export<'_>>], kinds: &[TargetKind]) -> String {
    let mut out = format!(
        "<main class=\"workspace\"><h1><em>workspace</em> {}</h1><p>{} targets &middot; {} public paths</p>",
        escape(overview.name),
        lists.len(),
        lists.iter().map(Vec::len).sum::<usize>()
    );
    let mut order: Vec<_> = (0..lists.len()).collect();
    order.sort_by(|&a, &b| name_order(&overview.rows[a].title, &overview.rows[b].title));
    let (facades, others): (Vec<_>, Vec<_>) = order
        .into_iter()
        .partition(|&i| overview.roles.each[i] == Role::Facade);
    let rest = if facades.is_empty() {
        "Targets"
    } else {
        "Other crates"
    };
    for (title, group) in [("Facades", facades), (rest, others)] {
        if group.is_empty() {
            continue;
        }
        let _ = write!(
            out,
            "<table><thead><tr><th>{title} <small>{}</small></th><th>Description</th><th>Exports</th><th>Uses</th><th>Used by</th></tr></thead><tbody>",
            group.len()
        );
        for i in group {
            let row = &overview.rows[i];
            let item = &overview.entries[i];
            let label = if kinds[i] == TargetKind::Lib {
                String::new()
            } else {
                format!(" <small>{}</small>", target_label(kinds[i]))
            };
            let _ = write!(
                out,
                "<tr><th><a href=\"{}.html\">{}</a>{label}<small class=\"folder\">{}</small></th><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                attr(&row.stem),
                escape(&row.title),
                escape(&row.dir),
                row.summary,
                lists[i].len(),
                item.uses.len(),
                item.used_by.len()
            );
        }
        out.push_str("</tbody></table>");
    }
    out.push_str("<p>Exports count public paths. Uses and Used by count other targets with observed references in this run. Open a target to follow those connections.</p></main>");
    out
}

struct View<'a> {
    index: usize,
    owners: &'a [Owner<'a>],
    run: &'a [Anchors],
    api: &'a ApiIds,
    search: &'a mut Vec<(usize, String)>,
}

struct Row {
    name: String,
    id: String,
    description: String,
}

/// Group declarations by the public path a caller uses, including module aliases.
type Children<'a> = BTreeMap<&'a [String], Vec<&'a Export<'a>>>;

type Tables = BTreeMap<&'static str, Vec<Row>>;

fn table(out: &mut String, title: &str, rows: &[Row], mut nav: Option<&mut String>) {
    let _ = write!(
        out,
        "<table><thead><tr><th>{title} <small>{}</small></th><th>Description</th></tr></thead><tbody>",
        rows.len()
    );
    if let Some(side) = &mut nav {
        let _ = write!(side, "<h3>{title} <small>{}</small></h3>", rows.len());
    }
    let mut sorted: Vec<_> = rows.iter().collect();
    sorted.sort_by(|a, b| name_order(&a.name, &b.name));
    for row in sorted {
        let link = format!("<a href=\"#{}\">{}</a>", attr(&row.id), escape(&row.name));
        if let Some(side) = &mut nav {
            side.push_str(&link);
        }
        let _ = write!(out, "<tr><th>{link}</th><td>{}</td></tr>", row.description);
    }
    out.push_str("</tbody></table>");
}

fn summary(notes: &[Note], page: &Page<'_>) -> String {
    root_page::summary(items::docs_block(notes, &[]).as_ref(), &page.doc.refs, &[])
}

fn docs(out: &mut String, page: &Page<'_>, notes: &[Note]) {
    if let Some(block) = items::docs_block(notes, &[]) {
        page.crate_docs(out, &block);
    }
}

fn fact(out: &mut String, label: &str, value: &str) {
    if !value.is_empty() {
        let _ = write!(out, "<dt>{label}</dt><dd>{}</dd>", escape(value));
    }
}

fn source(owner: &Owner<'_>, loc: Loc) -> String {
    let Some(link) = owner.links else {
        return String::new();
    };
    let at = owner.krate.real_loc(loc);
    format!(
        "<a class=\"location\" href=\"{}\">{}:{}</a>",
        attr(&link(loc)),
        escape(&owner.krate.files[at.file].rel),
        at.line
    )
}

impl View<'_> {
    fn page(&self, owner: usize) -> Page<'_> {
        let target = &self.owners[owner];
        Page {
            doc: target.doc,
            member_links: None,
            run: self.run,
            foreign: (owner != self.index).then_some(target.file.as_str()),
            ids: false,
            api: Some((self.api, owner)),
        }
    }

    fn library(
        &mut self,
        overview: &Overview<'_>,
        list: &[Export<'_>],
        kind: TargetKind,
    ) -> String {
        let row = &overview.rows[self.index];
        let entry = &overview.entries[self.index];
        let mut nav = format!(
            "<nav><a class=\"crate-name\" href=\"#overview\">{}</a><b>Public exports <small>{}</small></b>",
            escape(&row.title),
            list.len()
        );
        let mut intro = format!(
            "<section id=\"overview\"><h1><em>{}</em> {}</h1><p>{}</p>",
            target_label(kind),
            escape(&row.title),
            row.summary
        );
        let page = self.page(self.index);
        if let Some(block) = &page.doc.crate_docs {
            intro.push_str("<details><summary>Crate docs</summary>");
            page.crate_docs(&mut intro, block);
            intro.push_str("</details>");
        }
        for (label, edges) in [("Uses", &entry.uses), ("Used by", &entry.used_by)] {
            if !edges.is_empty() {
                let _ = write!(intro, "<div class=\"connections\"><b>{label}</b>");
                for (other, count) in edges {
                    let _ = write!(
                        intro,
                        "<a href=\"{}.html\">{} <small title=\"distinct items\">({count} items)</small></a>",
                        attr(other),
                        escape(other)
                    );
                }
                intro.push_str("</div>");
            }
        }
        let mut children = Children::new();
        for item in list {
            if let Some((_, parent)) = item.entry.path.split_last() {
                children.entry(parent).or_default().push(item);
            }
        }
        let mut sections = String::new();
        self.search.push((self.index, "overview".to_owned()));
        if list.is_empty() {
            intro.push_str(
                "<p>No public exports. Open Full outline to inspect the source declarations.</p>",
            );
        } else {
            intro.push_str(&self.scope(&[], &mut children, &mut nav, &mut sections));
        }
        format!("{nav}</nav><main>{intro}</section>{sections}</main>")
    }

    /// Each overview lists its immediate exports. Keep the module tree in
    /// the sidebar, but put every page at the same level in the document.
    fn scope(
        &mut self,
        path: &[String],
        children: &mut Children<'_>,
        nav: &mut String,
        sections: &mut String,
    ) -> String {
        // Different cfgs may declare the same module path. Emit each child id once.
        let Some(exports) = children.remove(path) else {
            return String::new();
        };
        let mut groups = Tables::new();
        let mut modules = Vec::new();
        for item in &exports {
            self.search.push((self.index, item.id.clone()));
            if let Kind::Module(m) = item.entry.kind {
                modules.push((*item, m));
                continue;
            }
            let mut member_ids = Vec::new();
            let (label, description) = self.item(sections, item, &mut member_ids);
            self.search
                .extend(member_ids.into_iter().map(|id| (self.index, id)));
            groups.entry(label).or_default().push(Row {
                name: item.entry.path[path.len()].clone(),
                id: item.id.clone(),
                description,
            });
        }
        let mut intro = String::new();
        let root_group = path.is_empty() && !modules.is_empty() && exports.len() > modules.len();
        if root_group {
            let _ = write!(
                nav,
                "<details class=\"scope\"><summary>Crate root <small>{}</small></summary>",
                exports.len() - modules.len()
            );
        }
        for label in [
            "Structs",
            "Enums",
            "Unions",
            "Traits",
            "Type aliases",
            "Functions",
            "Constants",
            "Statics",
            "Macros",
            "Re-exports",
        ] {
            if let Some(rows) = groups.get(label) {
                table(&mut intro, label, rows, Some(nav));
            }
        }
        if root_group {
            nav.push_str("</details>");
        }
        if !modules.is_empty() {
            let _ = write!(nav, "<h3>Modules <small>{}</small></h3>", modules.len());
            let mut rows = Vec::new();
            // Surface entries are already in alphabetical path order.
            for (item, m) in modules {
                let name = &item.entry.path[path.len()];
                let key = item.entry.path.as_slice();
                let count = children.get(key).map_or(0, Vec::len);
                let link = format!("<a href=\"#{}\">{}</a>", attr(&item.id), escape(name));
                let mut body = String::new();
                if count == 0 {
                    nav.push_str(&link);
                } else {
                    let _ = write!(
                        nav,
                        "<details class=\"scope\"><summary>{link}<small>{count}</small></summary>"
                    );
                    body = self.scope(key, children, nav, sections);
                    nav.push_str("</details>");
                }
                let description = self.module_page(sections, item, m, &body);
                rows.push(Row {
                    name: name.clone(),
                    id: item.id.clone(),
                    description,
                });
            }
            table(&mut intro, "Modules", &rows, None);
        }
        intro
    }

    fn module_page(
        &self,
        sections: &mut String,
        item: &Export<'_>,
        m: usize,
        body: &str,
    ) -> String {
        let owner = &self.owners[self.index];
        let module = &owner.krate.modules[m];
        let description = summary(&module.docs, &self.page(self.index));
        let loc = source(
            owner,
            module.inline.unwrap_or(Loc {
                file: module.file,
                line: 1,
            }),
        );
        let _ = write!(
            sections,
            "<section id=\"{}\" hidden><div class=\"heading\"><h1><em>mod</em> {}</h1>{loc}</div>",
            attr(&item.id),
            escape(&item.path)
        );
        if !description.is_empty() {
            let _ = write!(sections, "<p>{description}</p>");
        }
        if !module.docs.is_empty() {
            sections.push_str("<details><summary>Module docs</summary>");
            docs(sections, &self.page(self.index), &module.docs);
            sections.push_str("</details>");
        }
        sections.push_str(body);
        sections.push_str("</section>");
        description
    }

    fn item(
        &self,
        out: &mut String,
        x: &Export<'_>,
        member_ids: &mut Vec<String>,
    ) -> (&'static str, String) {
        let (t, reach) = x.target.unzip();
        let t = t.unwrap_or(self.index);
        let owner = &self.owners[t];
        let k = owner.krate;
        let page = self.page(t);
        let path = escape(&x.path);
        let id = attr(&x.id);
        let name = x.entry.path.last().map_or("", String::as_str);
        let mut signature = String::new();
        let mut meta = None;
        let mut definition = None;
        let mut declaration = None;
        let (kind, group, notes, loc) = match reach {
            Some(Reach::Decl(d)) => {
                let ty = &k.decls[d];
                declaration = Some((d, ty));
                meta = Some(&ty.meta);
                definition = Some(k.decl_path(d).join("::"));
                let (kind, group) = match ty.kind {
                    DeclKind::Struct => ("struct", "Structs"),
                    DeclKind::Enum => ("enum", "Enums"),
                    DeclKind::Union => ("union", "Unions"),
                    DeclKind::Trait | DeclKind::TraitAlias => ("trait", "Traits"),
                    DeclKind::Alias => ("type", "Type aliases"),
                };
                (kind, group, ty.meta.notes.as_slice(), Some(ty.loc))
            }
            Some(Reach::Value(at)) => {
                let module = &k.modules[at.module];
                let value = &module.items[at.item];
                meta = Some(&value.meta);
                definition = Some(
                    module
                        .path
                        .iter()
                        .chain([&value.name])
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("::"),
                );
                let (kind, group) = match &value.kind {
                    ItemKind::Fn(sig)
                    | ItemKind::Foreign {
                        item: Foreign::Fn(sig),
                        ..
                    } => {
                        signature = function(&page, sig, name, false);
                        ("fn", "Functions")
                    }
                    ItemKind::Foreign {
                        item: Foreign::Type,
                        ..
                    } => ("type", "Type aliases"),
                    ItemKind::Foreign {
                        item: Foreign::Static { ty, mutable },
                        ..
                    } => {
                        signature = format!(
                            "{}{}: {}",
                            if *mutable { "mut " } else { "" },
                            escape(name),
                            text(&page, ty)
                        );
                        ("static", "Statics")
                    }
                    _ => {
                        signature = lines(&page, &items::item_block(k, at, name).lines);
                        if matches!(value.kind, ItemKind::Static { .. }) {
                            ("static", "Statics")
                        } else {
                            ("const", "Constants")
                        }
                    }
                };
                (kind, group, value.meta.notes.as_slice(), Some(value.loc))
            }
            None => match &x.entry.kind {
                Kind::Macro(m) => {
                    let item = k.modules[*m].items.iter().find(|v| {
                        matches!(&v.kind, ItemKind::Mark(mark) if crate::macros::definition_name(mark) == Some(name))
                    });
                    (
                        "macro",
                        "Macros",
                        item.map_or(&[][..], |v| v.meta.notes.as_slice()),
                        item.map(|v| v.loc),
                    )
                }
                Kind::Unlinked(v) => {
                    definition = Some(v.clone());
                    ("use", "Re-exports", &[][..], None)
                }
                _ => unreachable!(),
            },
        };
        let loc = loc.map_or_else(String::new, |at| source(owner, at));
        let _ = write!(
            out,
            "<section id=\"{id}\" hidden><div class=\"heading\"><h1><em>{kind}</em> {path}</h1>{loc}</div><dl>"
        );
        fact(out, "Access", "Public");
        if let Some(original) = definition.filter(|v| t != self.index || v != &x.path) {
            let label = if reach.is_some() {
                format!("{}::{original}", k.name)
            } else {
                original
            };
            if let Some(href) = reach
                .and_then(|r| match r {
                    Reach::Decl(d) => self.run[t].ids.get(d),
                    Reach::Value(v) => self.run[t].values.get(&v),
                })
                .filter(|s| !s.is_empty() && t != self.index)
            {
                let _ = write!(
                    out,
                    "<dt>Defined in</dt><dd><a href=\"{}#{}\">{}</a></dd>",
                    attr(&owner.file),
                    attr(href),
                    escape(&label)
                );
            } else {
                fact(out, "Defined in", &label);
            }
        }
        if let Some((d, ty)) = declaration {
            fact(out, "Derives", &ty.written_derives.join(", "));
            fact(out, "Macros", &ty.attributes.join(", "));
            let traits = k
                .impls
                .iter()
                .filter(|i| i.attached == Some(d) && i.access != Some(ImplAccess::PrivateType))
                .filter_map(|i| i.trait_.as_ref())
                .map(|base| text(&page, &base.text))
                .collect::<Vec<_>>();
            if !traits.is_empty() {
                let _ = write!(out, "<dt>Implements</dt><dd>{}</dd>", traits.join(", "));
            }
            if let Shape::Trait { bounds, prefix, .. } = &ty.shape {
                fact(out, "Qualifiers", prefix);
                fact(out, "Supertraits", bounds);
            }
            if let Shape::Alias(target) = &ty.shape {
                signature = format!(
                    "{}{} = {}",
                    escape(name),
                    text(&page, &ty.generics),
                    text(&page, target)
                );
            } else {
                fact(out, "Generics", &ty.generics.visible(&k.refs));
            }
            if let Some(clause) = &ty.where_clause {
                fact(out, "Constraints", &clause.joined().visible(&k.refs));
            }
        }
        if let Some(meta) = meta {
            for a in &meta.attrs {
                if let Some(v) = a.strip_prefix("serde(").and_then(|v| v.strip_suffix(')')) {
                    fact(out, "Serde", v);
                } else {
                    fact(out, "Attribute", a);
                }
            }
            fact(out, "cfg", &meta.cfgs.join(", "));
        }
        out.push_str("</dl>");
        if !signature.is_empty() {
            let _ = write!(out, "<code class=\"signature\">{signature}</code>");
        }
        let desc = summary(notes, &page);
        if let Some((_, ty)) = declaration {
            if !desc.is_empty() && !matches!(ty.shape, Shape::Alias(_) | Shape::Unit) {
                let _ = write!(out, "<p>{desc}</p>");
            }
            members(out, &page, owner, ty, x, member_ids);
        } else {
            docs(out, &page, notes);
        }
        out.push_str("</section>");
        (group, desc)
    }
}

fn text(page: &Page<'_>, t: &Text) -> String {
    let mut out = String::new();
    page.line(
        &mut out,
        &Line {
            spans: layout::code(t),
            ..Line::default()
        },
    );
    out
}

/// Format the return separately so a callback's own return stays legible.
fn function(page: &Page<'_>, sig: &Sig, name: &str, associated: bool) -> String {
    let mut out = String::new();
    if associated && sig.receiver == Receiver::None {
        out.push_str("<em>static</em> ");
    }
    for q in &sig.quals {
        let _ = write!(out, "<em>{}</em> ", escape(q));
    }
    let _ = write!(
        out,
        "<strong>{}</strong>{}(",
        escape(name),
        text(page, &sig.generics)
    );
    for (i, param) in sig.params.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&text(page, &param.text));
    }
    out.push(')');
    if matches!(sig.receiver, Receiver::Mutable(_)) {
        out.push_str(" <em>mut</em>");
    }
    if let Some(ret) = &sig.ret {
        let _ = write!(out, " <span class=\"ret\">-&gt; {}</span>", text(page, ret));
    }
    if let Some(clause) = &sig.where_clause {
        let _ = write!(out, " {}", text(page, &clause.joined()));
    }
    out
}

fn lines(page: &Page<'_>, lines: &[Line]) -> String {
    let mut html = String::new();
    for line in lines {
        if matches!(line.spans.first(), Some(Span::Marker(_)))
            || matches!(line.spans.first(), Some(Span::Dim(s)) if s.starts_with("reaches "))
        {
            continue;
        }
        page.line(&mut html, line);
        html.push('\n');
    }
    html.trim().to_owned()
}

struct MemberRow<'a> {
    group: &'static str,
    name: String,
    loc: Loc,
    meta: &'a Meta,
    impl_header: Option<&'a str>,
    signature: String,
}

fn members(
    out: &mut String,
    page: &Page<'_>,
    owner: &Owner<'_>,
    ty: &Decl,
    x: &Export<'_>,
    member_ids: &mut Vec<String>,
) {
    let k = owner.krate;
    let mut items = Vec::new();
    let mut private = BTreeMap::new();
    if let Shape::Enum(vars) = &ty.shape {
        for v in vars {
            items.push(MemberRow {
                group: "Public variants",
                name: v.name.clone(),
                loc: v.loc,
                meta: &v.meta,
                impl_header: None,
                signature: lines(page, &decl::variant_entry(v, &k.refs).lines),
            });
        }
    }
    if let Shape::Tuple(fields) = &ty.shape {
        for (i, f) in fields.iter().enumerate() {
            let value = text(page, &f.text);
            if f.vis == Vis::Public {
                items.push(MemberRow {
                    group: "Public data",
                    name: i.to_string(),
                    loc: ty.loc,
                    meta: &f.meta,
                    impl_header: None,
                    signature: format!("{i}: {value}"),
                });
            } else {
                private.entry(&f.meta.vis).or_insert_with(Vec::new).push((
                    i.to_string(),
                    value,
                    None,
                ));
            }
        }
    }
    for m in &ty.members {
        let imp = m
            .meta
            .access
            .as_ref()
            .and_then(|s| s.impl_id)
            .map(|i| &k.impls[i]);
        if imp.is_some_and(|i| i.access != Some(ImplAccess::Public)) {
            continue;
        }
        if m.vis != Vis::Public && ty.kind != DeclKind::Trait {
            if let MemberKind::Field(t) = &m.kind {
                private.entry(&m.meta.vis).or_default().push((
                    m.name.clone(),
                    text(page, t),
                    Some(m.loc),
                ));
            }
            continue;
        }
        let group = match &m.kind {
            MemberKind::Field(_) => "Public data",
            MemberKind::Type(_) => "Associated types",
            MemberKind::Const { .. } => "Associated constants",
            MemberKind::Fn(_) if m.kind.is_static_fn() => "Public static functions",
            MemberKind::Fn(_) => "Public methods",
            _ => continue,
        };
        let signature = if let MemberKind::Fn(sig) = &m.kind {
            function(page, sig, &m.name, true)
        } else {
            lines(page, &decl::member_entry(k, m, None).lines)
        };
        items.push(MemberRow {
            group,
            name: m.name.clone(),
            loc: m.loc,
            meta: &m.meta,
            impl_header: imp
                .filter(|i| i.unbounded_arity != Some(ty.arity))
                .map(|i| i.header.as_str()),
            signature,
        });
    }
    if items.is_empty() && private.is_empty() {
        if !ty.meta.notes.is_empty() && !matches!(ty.shape, Shape::Alias(_) | Shape::Unit) {
            // Summary is already above, preserve any longer documentation.
            out.push_str("<details><summary>Documentation</summary>");
            docs(out, page, &ty.meta.notes);
            out.push_str("</details>");
        } else {
            docs(out, page, &ty.meta.notes);
        }
        return;
    }
    let mut details = String::new();
    let mut groups = Tables::new();
    for (i, m) in items.iter().enumerate() {
        let id = format!("{}:{}.{}", x.id, i, m.name);
        member_ids.push(id.clone());
        let mut description = summary(&m.meta.notes, page);
        let header = m
            .impl_header
            .map_or_else(String::new, |h| format!("<code>{}</code>", escape(h)));
        if !header.is_empty() {
            let sep = if description.is_empty() { "" } else { "<br>" };
            description = format!("{header}{sep}{description}");
        }
        groups.entry(m.group).or_default().push(Row {
            name: m.name.clone(),
            id: id.clone(),
            description,
        });
        let _ = write!(
            details,
            "<div class=\"detail\" id=\"{}\">{header}<div class=\"heading\"><code class=\"signature\">{}</code>{}</div>",
            attr(&id),
            m.signature,
            source(owner, m.loc)
        );
        for cfg in &m.meta.cfgs {
            let _ = write!(details, "<code>cfg({})</code> ", escape(cfg));
        }
        if m.group.ends_with("functions") || m.group.ends_with("methods") {
            for a in &m.meta.attrs {
                let _ = write!(details, "<code class=\"dim\">[[{}]]</code> ", escape(a));
            }
        }
        docs(&mut details, page, &m.meta.notes);
        details.push_str("</div>");
    }
    for group in [
        "Public data",
        "Public variants",
        "Associated types",
        "Associated constants",
        "Public static functions",
        "Public methods",
    ] {
        if let Some(rows) = groups.get(group) {
            table(out, group, rows, None);
        }
    }
    for (vis, fields) in private {
        let label = if vis.is_empty() || vis == "pub(self)" {
            "Private data".to_owned()
        } else {
            format!("Restricted data &middot; {}", escape(vis))
        };
        let _ = write!(
            out,
            "<table class=\"representation\"><thead><tr><th>{label} <small>{}</small></th><th>Type</th></tr></thead><tbody>",
            fields.len()
        );
        for (name, value, loc) in fields {
            let _ = write!(
                out,
                "<tr><th>{}</th><td><code>{value}</code>{}</td></tr>",
                escape(&name),
                loc.map_or_else(String::new, |l| source(owner, l))
            );
        }
        out.push_str("</tbody></table>");
    }
    let _ = write!(
        out,
        "<div class=\"heading detail-title\"><h2>{} details</h2><a href=\"#{}\">&uarr; Synopsis</a></div>",
        escape(&x.path),
        attr(&x.id)
    );
    docs(out, page, &ty.meta.notes);
    out.push_str(&details);
}
