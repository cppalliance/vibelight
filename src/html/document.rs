//! Builds the outline document that the HTML renderer prints: source links,
//! marks, code blocks, declaration sections, module sections, coupling and
//! anatomy lines, the Public API, Other impls, Spellings, and the kill
//! list.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::mem;

use crate::access::spelled;
use crate::anatomy::{self, Anatomy};
use crate::html::layout::items::{docs_block, item_text, module_block, root_exports};
use crate::html::layout::{self, Block, Line, Repeat, Span};
use crate::html::order::{Order, block_texts};
use crate::macros;
use crate::model::{
    Crate, CrossRef, DeclId, DeclKind, Holder, ItemKind, Loc, MacroKind, ModId, TypeRef, ValueRef,
    name_order, path_order,
};
use crate::module_graph::{ModEdge, used_by};
use crate::source_links::LinkBase;
use crate::spellings::Entry;
use crate::surface::{Entry as SurfaceEntry, Kind as SurfaceKind};
use crate::typerefs::strip_raw;

/// A link to a source file and line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Link {
    pub(crate) text: String,
    pub(crate) target: String,
}

/// One link of a `Source:` line: the definition or an impl block, with the
/// names of the members an inherent impl adds, and the macro whose
/// invocation wrote it, such as `events!`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SourceLink {
    pub(crate) link: Link,
    /// Sorted; empty for the definition, a trait impl, and a module.
    pub(crate) members: Vec<String>,
    pub(crate) via: Option<String>,
}

/// One piece of inline content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Inline {
    Text(String),
    Bold(String),
    /// Dim text, such as the count beside a module's link in the sidebar.
    Dim(String),
    /// Inline code, styled for HTML.
    Code(Vec<Span>),
    /// A link to a heading, bold for a node on the public surface.
    Anchor {
        text: String,
        id: String,
        strong: bool,
    },
    /// A link to an item of another crate of the run, which the renderer
    /// points at that crate's page, or leaves as plain text when the run
    /// holds no page for it.
    Cross {
        text: String,
        to: CrossRef,
    },
    /// A kill list link: it points at the mark, under its heading.
    Kill {
        text: String,
        heading_id: String,
        mark: Option<String>,
    },
    /// ` (source: ...)`, with one link or more.
    Source(Vec<Link>),
    /// A hard line break inside a list item.
    Break,
}

/// One list item and its nested items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Item {
    pub(crate) inlines: Vec<Inline>,
    pub(crate) children: Vec<Item>,
}

/// One block-level piece of the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Node {
    /// A heading: dim text that leads to it, such as a module's parent path
    /// `engine::`, then its own text.
    Heading {
        level: u8,
        id: String,
        kind: Option<DeclKind>,
        crumb: String,
        text: String,
    },
    Code(Block),
    /// A `Source:` line: the definition, then any impl blocks.
    Source(Vec<SourceLink>),
    /// A line of plain text in a styled paragraph, such as a module's
    /// anatomy.
    Note {
        class: &'static str,
        text: String,
    },
    Coupling {
        used_by: Vec<Connection>,
        uses: Vec<Connection>,
        instability: String,
    },
    /// A bold label line outside a block, such as `MACRO derive: Clone`.
    Mark {
        label: &'static str,
        text: String,
        source: Option<Link>,
        id: Option<String>,
    },
    List {
        class: &'static str,
        items: Vec<Item>,
    },
}

/// The whole outline of one target.
#[derive(Debug, Default)]
pub(crate) struct Document {
    pub(crate) title: String,
    pub(crate) id: String,
    pub(crate) crate_docs: Option<Block>,
    /// The sidebar's first list: the page's sections, with the module tree.
    pub(crate) contents: Vec<Item>,
    /// The sidebar's second list: each module that declares a symbol, with
    /// its symbols below it.
    pub(crate) symbols: Vec<Item>,
    /// The macro counts.
    pub(crate) kill_summary: String,
    /// One entry per macro.
    pub(crate) kill: Vec<Item>,
    pub(crate) sections: Vec<Node>,
    pub(crate) refs: Vec<TypeRef>,
    /// The id each declaration's heading has.
    pub(crate) decl_ids: Vec<String>,
    /// The id of each module-level function, constant, and static.
    pub(crate) value_ids: BTreeMap<ValueRef, String>,
}

/// One mark line the builder has added.
struct MarkLine {
    /// The id of the heading it sits under.
    heading_id: String,
    text: String,
    id: String,
}

struct Builder<'a> {
    krate: &'a Crate,
    links: Option<&'a LinkBase>,
    /// The blocks the document prints for the declarations.
    blocks: &'a [Block],
    decl_ids: Vec<String>,
    mod_ids: Vec<String>,
    /// The id of each module-level function, constant, and static.
    value_ids: BTreeMap<ValueRef, String>,
    /// For each module, the other modules whose items it uses.
    graph: &'a [BTreeMap<ModId, ModEdge>],
    /// For each module, the other modules that use its items.
    users: Vec<BTreeMap<ModId, ModEdge>>,
    nodes: Vec<Node>,
    /// Each mark line, in the order it was added.
    marks: Vec<MarkLine>,
    heading_id: String,
}

/// Builds the document from the ordered declarations and their blocks.
pub(crate) fn build(
    krate: &Crate,
    others: &[usize],
    order: &Order,
    blocks: &[Block],
    spellings: &[Entry],
    surface: &[SurfaceEntry],
    graph: &[BTreeMap<ModId, ModEdge>],
    links: Option<&LinkBase>,
) -> Document {
    let texts = block_texts(krate, blocks);
    let decl_ids = decl_ids(krate, &texts);
    let mod_ids = mod_ids(krate);
    let mut b = Builder {
        krate,
        links,
        blocks,
        decl_ids,
        mod_ids,
        value_ids: value_ids(krate),
        graph,
        users: used_by(graph),
        nodes: Vec::new(),
        marks: Vec::new(),
        heading_id: String::new(),
    };
    let mut contents: Vec<Item> = b.surface(surface).into_iter().collect();
    let (tree, symbols) = b.modules_body(order, surface);
    contents.push(tree);
    contents.extend(b.other_impls_section(others));
    if !spellings.is_empty() {
        contents.push(Item {
            inlines: vec![anchor("Spellings", "spellings")],
            children: Vec::new(),
        });
        b.heading(2, "spellings", "Spellings");
        let items = b.spelling_items(spellings);
        b.nodes.push(Node::List {
            class: "spellings",
            items,
        });
    }
    let (kill_summary, kill) = b.kill_list();
    Document {
        title: krate.title.clone(),
        id: format!("crate.{}", krate.name),
        crate_docs: docs_block(&krate.modules[0].docs, &[]),
        contents,
        symbols,
        kill_summary,
        kill,
        sections: b.nodes,
        refs: krate.refs.clone(),
        decl_ids: b.decl_ids,
        value_ids: b.value_ids,
    }
}

/// Returns the instability of a module or an outline that `fan_in` others
/// use and that uses `fan_out` others, `fan_out / (fan_in + fan_out)`,
/// with two decimals.
#[expect(
    clippy::cast_precision_loss,
    reason = "a count of modules or outlines is far below 2^53, so f64 holds it exactly"
)]
pub(crate) fn instability(fan_in: usize, fan_out: usize) -> String {
    format!("{:.2}", fan_out as f64 / (fan_in + fan_out) as f64)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Connection {
    pub(crate) href: String,
    pub(crate) name: String,
    pub(crate) count: usize,
}

/// Returns the crumb that leads to a node of module `path`: each segment
/// followed by `::`, or nothing for the root.
fn crumb(path: &[String]) -> String {
    let mut out = path.join("::");
    if !out.is_empty() {
        out.push_str("::");
    }
    out
}

fn anchor(text: &str, id: &str) -> Inline {
    strong_anchor(text, id, false)
}

/// Returns a link to a heading, bold when `strong`.
fn strong_anchor(text: &str, id: &str, strong: bool) -> Inline {
    Inline::Anchor {
        text: text.to_owned(),
        id: id.to_owned(),
        strong,
    }
}

/// Formats `<prefix>.<krate_name>(.<seg>)*(.<tail>)?` into one `String`,
/// stripping `r#` prefixes from module segments and `tail`.
fn dotted_id(prefix: &str, krate_name: &str, module_path: &[String], tail: Option<&str>) -> String {
    let extra: usize = module_path.iter().map(|s| 1 + s.len()).sum();
    let tail_len = tail.map_or(0, |t| 1 + t.len());
    let mut out = String::with_capacity(prefix.len() + 1 + krate_name.len() + extra + tail_len);
    out.push_str(prefix);
    out.push('.');
    out.push_str(krate_name);
    for seg in module_path {
        let _ = write!(out, ".{}", strip_raw(seg));
    }
    if let Some(tail) = tail {
        let _ = write!(out, ".{}", strip_raw(tail));
    }
    out
}

/// Gives each declaration its id; ids that would repeat get `-2`, `-3`,
/// and so on, ordered by the declarations' rendered text.
fn decl_ids(krate: &Crate, texts: &[String]) -> Vec<String> {
    let base: Vec<String> = krate
        .decls
        .iter()
        .map(|decl| {
            dotted_id(
                "type",
                &krate.name,
                &krate.modules[decl.module].path,
                Some(&decl.name),
            )
        })
        .collect();
    suffixed(base, |a, b| texts[a].cmp(&texts[b]).then(a.cmp(&b)))
}

fn mod_ids(krate: &Crate) -> Vec<String> {
    let base: Vec<String> = krate
        .modules
        .iter()
        .map(|m| dotted_id("mod", &krate.name, &m.path, None))
        .collect();
    suffixed(base, |a, b| a.cmp(&b))
}

/// Returns the id of each function, constant, and static of a module:
/// `fn.`, `const.`, or `static.`, then the crate, the module path, and the
/// name, joined with dots, with case kept and raw prefixes removed. An id
/// that would repeat, such as one function under two `cfg`s, gets `-2`,
/// `-3`, and so on, ordered by the items' rendered text. Methods and extern
/// block items get none.
fn value_ids(krate: &Crate) -> BTreeMap<ValueRef, String> {
    let mut places = Vec::new();
    let mut base = Vec::new();
    for (module, holder) in krate.modules.iter().enumerate() {
        for (item, entry) in holder.items.iter().enumerate() {
            let kind = match entry.kind {
                ItemKind::Fn(_) => "fn",
                ItemKind::Const { .. } => "const",
                ItemKind::Static { .. } => "static",
                ItemKind::Reexport { .. }
                | ItemKind::Mark(_)
                | ItemKind::Foreign { .. }
                | ItemKind::Unsupported(_) => continue,
            };
            places.push(ValueRef { module, item });
            base.push(dotted_id(
                kind,
                &krate.name,
                &holder.path,
                Some(&entry.name),
            ));
        }
    }
    let ids = suffixed(base, |a, b| {
        item_text(krate, places[a])
            .cmp(&item_text(krate, places[b]))
            .then(a.cmp(&b))
    });
    places.into_iter().zip(ids).collect()
}

/// Numbers the ids that repeat: the first of a group in `order` keeps its
/// id, and the rest get `-2`, `-3`, and so on.
fn suffixed(mut out: Vec<String>, order: impl Fn(usize, usize) -> Ordering) -> Vec<String> {
    let mut groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, id) in out.iter().enumerate() {
        groups.entry(id).or_default().push(i);
    }
    let dups: Vec<Vec<usize>> = groups
        .into_values()
        .filter(|members| members.len() > 1)
        .collect();
    for mut members in dups {
        members.sort_by(|&a, &b| order(a, b));
        for (rank, i) in members.into_iter().enumerate().skip(1) {
            let _ = write!(out[i], "-{}", rank + 1);
        }
    }
    out
}

/// The nodes a library's public surface names, which the tree shows bold.
#[derive(Default)]
struct Surface {
    modules: BTreeSet<ModId>,
    decls: BTreeSet<DeclId>,
    values: BTreeSet<ValueRef>,
}

impl Surface {
    fn of(entries: &[SurfaceEntry]) -> Surface {
        let mut out = Surface::default();
        for entry in entries {
            match entry.kind {
                SurfaceKind::Module(m) => {
                    out.modules.insert(m);
                }
                SurfaceKind::Decl(d) => {
                    out.decls.insert(d);
                }
                SurfaceKind::Value(at) | SurfaceKind::Function(at) => {
                    out.values.insert(at);
                }
                SurfaceKind::Macro(_) | SurfaceKind::Cross(..) | SurfaceKind::Unlinked(_) => {}
            }
        }
        out
    }
}

/// Where a surface line links.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Target<'a> {
    /// The heading of this page with the id.
    Page(&'a str),
    /// An item of another crate of the run.
    Cross(CrossRef),
}

/// One surface line before it is made into inline content.
struct SurfaceLine<'a> {
    /// The path, ending in `()` for a function and `!` for a macro.
    text: String,
    /// The path a re-export of another crate's item is written with.
    written: Option<&'a str>,
    target: Option<Target<'a>>,
    test_support: bool,
}

/// Borrowed path of the heading that holds a macro entry in the kill list.
enum KillPath<'a> {
    Decl(&'a [String], &'a str),
    Module(&'a [String]),
    Impl,
}

impl<'a> KillPath<'a> {
    fn len(&self) -> usize {
        match self {
            KillPath::Decl(path, _) => path.len() + 1,
            KillPath::Module(path) => path.len(),
            KillPath::Impl => 1,
        }
    }

    fn seg(&self, i: usize) -> &'a str {
        match self {
            KillPath::Decl(path, name) => path.get(i).map_or(name, String::as_str),
            KillPath::Module(path) => path[i].as_str(),
            KillPath::Impl => "Other impls",
        }
    }

    fn cmp_order(&self, other: &Self) -> Ordering {
        let common = self.len().min(other.len());
        for i in 0..common {
            let ord = name_order(self.seg(i), other.seg(i));
            if ord != Ordering::Equal {
                return ord;
            }
        }
        self.len().cmp(&other.len())
    }
}

/// One macro of the kill list, with the heading that holds it.
struct KillEntry<'a> {
    kind: MacroKind,
    text: &'a str,
    path: KillPath<'a>,
    /// The text of the holding heading.
    heading: Cow<'a, str>,
    /// The id of the holding heading.
    id: &'a str,
    loc: Loc,
}

impl Builder<'_> {
    /// Records `id` as the active heading id and appends a heading node.
    fn push_heading(
        &mut self,
        level: u8,
        id: String,
        crumb: String,
        text: String,
        kind: Option<DeclKind>,
    ) {
        self.heading_id.clone_from(&id);
        self.nodes.push(Node::Heading {
            level,
            id,
            kind,
            crumb,
            text,
        });
    }

    fn heading(&mut self, level: u8, id: &str, text: &str) {
        self.push_heading(level, id.to_owned(), String::new(), text.to_owned(), None);
    }

    fn decl_heading(&self, d: DeclId) -> Cow<'_, str> {
        let decl = &self.krate.decls[d];
        let path = &self.krate.modules[decl.module].path;
        if path.is_empty() {
            return Cow::Borrowed(decl.name.as_str());
        }
        let mut out = path.join("::");
        out.push_str("::");
        out.push_str(&decl.name);
        Cow::Owned(out)
    }

    fn mod_heading(&self, m: ModId) -> Cow<'_, str> {
        let path = &self.krate.modules[m].path;
        match path.as_slice() {
            [] => Cow::Borrowed(self.krate.title.as_str()),
            [only] => Cow::Borrowed(only.as_str()),
            _ => Cow::Owned(path.join("::")),
        }
    }

    /// Returns every module in path order.
    fn sorted_modules(&self) -> Vec<ModId> {
        let mut out: Vec<ModId> = (0..self.krate.modules.len()).collect();
        out.sort_by(|&x, &y| self.module_order(x, y));
        out
    }

    /// Compares two modules by path, then by id.
    fn module_order(&self, x: ModId, y: ModId) -> Ordering {
        let modules = &self.krate.modules;
        path_order(&modules[x].path, &modules[y].path).then(self.mod_ids[x].cmp(&self.mod_ids[y]))
    }

    /// Returns the link to a source line, in a real file: a line an
    /// expansion wrote links to its invocation.
    fn link(&self, loc: Loc, with_line: bool) -> Option<Link> {
        let base = self.links?;
        let loc = self.krate.real_loc(loc);
        let rel = &self.krate.files[loc.file].rel;
        let line = with_line.then_some(loc.line);
        Some(Link {
            text: base.text(rel, line),
            target: base.target(rel, line),
        })
    }

    /// Returns the macro, such as `events!`, whose invocation wrote a
    /// location, or `None` for a location in a real file.
    fn via(&self, loc: Loc) -> Option<String> {
        self.krate.via(loc.file).map(str::to_owned)
    }

    fn mark(&mut self, label: &'static str, text: &str, loc: Option<Loc>) {
        let source = loc.and_then(|loc| self.link(loc, true));
        let id = (label == "MACRO").then(|| format!("macro.{}", self.marks.len() + 1));
        if let Some(id) = &id {
            self.marks.push(MarkLine {
                heading_id: self.heading_id.clone(),
                text: text.to_owned(),
                id: id.clone(),
            });
        }
        self.nodes.push(Node::Mark {
            label,
            text: text.to_owned(),
            source,
            id,
        });
    }

    fn code(&mut self, block: Block) {
        self.push_code(block.lines, &block.repeats);
    }

    fn push_code(&mut self, lines: Vec<Line>, repeats: &[Repeat]) {
        self.nodes.push(Node::Code(Block {
            lines,
            repeats: Vec::new(),
        }));
        for repeat in repeats {
            self.mark(repeat.label, &repeat.text, repeat.loc);
        }
    }

    /// Adds a declaration's section: its heading, its module's path dim
    /// before its name, its `Source:` line, its marks, and its block.
    fn decl(&mut self, d: DeclId) {
        let krate = self.krate;
        let decl = &krate.decls[d];
        let crumb = crumb(&krate.modules[decl.module].path);
        let id = self.decl_ids[d].clone();
        self.push_heading(3, id, crumb, decl.name.clone(), Some(decl.kind));
        if self.links.is_some() {
            let mut impls: Vec<(Loc, Vec<String>, Option<String>)> = (decl.impl_locs.iter())
                .map(|i| (krate.real_loc(i.loc), i.members.clone(), self.via(i.loc)))
                .collect();
            impls.sort_by(|a, b| {
                (krate.files[a.0.file].rel.cmp(&krate.files[b.0.file].rel))
                    .then(a.0.line.cmp(&b.0.line))
            });
            impls.dedup_by(|later, kept| {
                let same = later.0 == kept.0;
                if same {
                    kept.1.append(&mut later.1);
                    kept.1.sort();
                    kept.1.dedup();
                    kept.2 = kept.2.take().or(later.2.take());
                }
                same
            });
            let mut links = plain_links(self.link(decl.loc, true), self.via(decl.loc));
            links.extend(impls.into_iter().filter_map(|(loc, members, via)| {
                self.link(loc, true)
                    .map(|link| SourceLink { link, members, via })
            }));
            self.nodes.push(Node::Source(links));
        }
        if !decl.derives.is_empty() {
            self.mark(
                "MACRO",
                &macros::mark_text(macros::DERIVE, &decl.derives),
                None,
            );
        }
        if !decl.attributes.is_empty() {
            self.mark(
                "MACRO",
                &macros::mark_text(macros::ATTRIBUTE, &decl.attributes),
                None,
            );
        }
        let block = &self.blocks[d];
        let prefix = layout::fn_prefix(&self.decl_ids[d]);
        self.push_code(layout::anchored(&block.lines, &prefix), &block.repeats);
    }

    /// Adds one section per module, in path order, each with its types in
    /// `order`, and returns the sidebar's two lists of modules: the module
    /// tree, then each module that declares a symbol, in the order of the
    /// sections, with its symbols below it.
    fn modules_body(&mut self, order: &Order, surface: &[SurfaceEntry]) -> (Item, Vec<Item>) {
        let krate = self.krate;
        let all: Vec<DeclId> = (order.sequence.iter())
            .chain(&order.unconnected)
            .chain(&order.test_support)
            .copied()
            .collect();
        let sorted = self.sorted_modules();
        for &m in &sorted {
            let types: Vec<DeclId> = (all.iter().copied())
                .filter(|&d| krate.decls[d].module == m)
                .collect();
            self.module_section(m, &types);
        }
        let surface = Surface::of(surface);
        let mut symbols: Vec<Vec<Item>> = (0..krate.modules.len())
            .map(|m| self.symbols(m, &surface))
            .collect();
        let counts: Vec<usize> = symbols.iter().map(Vec::len).collect();
        let tree = self.tree(0, &surface, &counts);
        let by_module = (sorted.into_iter())
            .filter(|&m| counts[m] > 0)
            .map(|m| {
                let strong = surface.modules.contains(&m);
                Item {
                    inlines: vec![strong_anchor(
                        &self.mod_heading(m),
                        &self.mod_ids[m],
                        strong,
                    )],
                    children: mem::take(&mut symbols[m]),
                }
            })
            .collect();
        (tree, by_module)
    }

    /// Adds a module's section: its heading, `Source:` line, docs, anatomy,
    /// and coupling, then its types, then its block of items.
    fn module_section(&mut self, m: ModId, types: &[DeclId]) {
        let krate = self.krate;
        let module = &krate.modules[m];
        let (crumb, name) = match module.path.split_last() {
            Some((name, up)) => (crumb(up), name.as_str()),
            None => (String::new(), krate.title.as_str()),
        };
        let id = self.mod_ids[m].clone();
        self.push_heading(2, id, crumb, name.to_owned(), None);
        if self.links.is_some() {
            let link = match module.inline {
                Some(loc) => self.link(loc, true),
                None => self.link(
                    Loc {
                        file: module.file,
                        line: 0,
                    },
                    false,
                ),
            };
            self.nodes.push(Node::Source(plain_links(link, None)));
        }
        let notes = if m == 0 { &[][..] } else { &module.docs[..] };
        if let Some(docs) = docs_block(notes, &module.cfgs) {
            self.code(docs);
        }
        self.nodes.push(Node::Note {
            class: "anatomy",
            text: anatomy_line(krate, m),
        });
        if let Some(coupling) = self.coupling(m) {
            self.nodes.push(coupling);
        }
        for &d in types {
            self.decl(d);
        }
        if m == 0 {
            for (path, exports) in root_exports(krate) {
                let heading = if path.is_empty() { "Re-exports" } else { &path };
                self.nodes.push(Node::Note {
                    class: "export-module",
                    text: heading.to_owned(),
                });
                self.code(exports);
            }
        }
        if let Some(block) = module_block(krate, m) {
            self.code(block);
        }
    }

    /// Keep each direction in module path order.
    fn coupling(&self, m: ModId) -> Option<Node> {
        let (used_by, uses) = (&self.users[m], &self.graph[m]);
        if used_by.is_empty() && uses.is_empty() {
            return None;
        }
        let [incoming, outgoing] = [used_by, uses].map(|edges| {
            let mut ids: Vec<_> = edges.keys().copied().collect();
            ids.sort_by(|&a, &b| self.module_order(a, b));
            ids.into_iter()
                .map(|id| Connection {
                    name: self.mod_heading(id).into_owned(),
                    href: format!("#{}", self.mod_ids[id]),
                    count: edges[&id].items,
                })
                .collect()
        });
        Some(Node::Coupling {
            used_by: incoming,
            uses: outgoing,
            instability: instability(used_by.len(), uses.len()),
        })
    }

    /// Returns module `m`'s entry in the sidebar's tree: its name, the
    /// number of symbols it declares when it declares one, from `counts`,
    /// and its child modules in path order.
    fn tree(&self, m: ModId, surface: &Surface, counts: &[usize]) -> Item {
        let krate = self.krate;
        let mut children: Vec<ModId> = (0..krate.modules.len())
            .filter(|&c| krate.modules[c].parent == Some(m))
            .collect();
        children.sort_by(|&x, &y| self.module_order(x, y));
        let name = (krate.modules[m].path.last()).map_or(krate.title.as_str(), String::as_str);
        let strong = surface.modules.contains(&m);
        let mut inlines = vec![strong_anchor(name, &self.mod_ids[m], strong)];
        if counts[m] > 0 {
            inlines.push(Inline::Text(" ".to_owned()));
            inlines.push(Inline::Dim(counts[m].to_string()));
        }
        Item {
            inlines,
            children: (children.into_iter())
                .map(|c| self.tree(c, surface, counts))
                .collect(),
        }
    }

    /// Returns the sidebar's entries of the symbols that module `m`
    /// declares: its types, functions, constants, and statics by name.
    /// Extern items and macros have no entry.
    fn symbols(&self, m: ModId, surface: &Surface) -> Vec<Item> {
        let krate = self.krate;
        let module = &krate.modules[m];
        let mut entries: Vec<(&str, &str, Item)> = Vec::new();
        for (d, decl) in krate.decls.iter().enumerate() {
            if decl.module == m {
                let item = leaf(&decl.name, &self.decl_ids[d], surface.decls.contains(&d));
                entries.push((decl.name.as_str(), self.decl_ids[d].as_str(), item));
            }
        }
        for (k, item) in module.items.iter().enumerate() {
            let at = ValueRef { module: m, item: k };
            let Some(id) = self.value_ids.get(&at) else {
                continue;
            };
            let entry = if matches!(item.kind, ItemKind::Fn(_)) {
                let text = format!("{}()", item.name);
                leaf(&text, id, surface.values.contains(&at))
            } else {
                leaf(&item.name, id, surface.values.contains(&at))
            };
            entries.push((item.name.as_str(), id.as_str(), entry));
        }
        entries.sort_by(|a, b| name_order(a.0, b.0).then_with(|| a.1.cmp(b.1)));
        entries.into_iter().map(|(_, _, item)| item).collect()
    }

    /// Adds the Public API section and returns its contents entry, when
    /// the surface has entries.
    fn surface(&mut self, surface: &[SurfaceEntry]) -> Option<Item> {
        if surface.is_empty() {
            return None;
        }
        self.heading(2, "surface", "Public API");
        let items = self.surface_items(surface);
        self.nodes.push(Node::List {
            class: "surface",
            items,
        });
        Some(Item {
            inlines: vec![anchor("Public API", "surface")],
            children: Vec::new(),
        })
    }

    /// Returns one list item per surface path. A function's path ends in
    /// `()` and a macro's in `!`. Functions, constants, and statics link to
    /// their ids, and macros, which have none, to the heading of the module
    /// that declares them. A re-export of an item of another crate of the
    /// run shows the path as written after it, and links to the item on that
    /// crate's page. A re-export of an item of a crate outside the run, or
    /// one the walk cannot place, shows the path as written and has no link.
    /// A path that two declarations share, as under different `cfg`s, is
    /// listed once, linking to the heading whose id sorts first.
    fn surface_items(&self, surface: &[SurfaceEntry]) -> Vec<Item> {
        let mut lines: Vec<SurfaceLine<'_>> = Vec::new();
        for entry in surface {
            let mut text = entry.path.join("::");
            let value = |at: &ValueRef| {
                Target::Page((self.value_ids.get(at)).unwrap_or(&self.mod_ids[at.module]))
            };
            let (target, written) = match &entry.kind {
                SurfaceKind::Module(m) => (Some(Target::Page(&self.mod_ids[*m])), None),
                SurfaceKind::Value(at) => (Some(value(at)), None),
                SurfaceKind::Decl(d) => (Some(Target::Page(&self.decl_ids[*d])), None),
                SurfaceKind::Function(at) => {
                    text.push_str("()");
                    (Some(value(at)), None)
                }
                SurfaceKind::Macro(m) => {
                    text.push('!');
                    (Some(Target::Page(&self.mod_ids[*m])), None)
                }
                SurfaceKind::Cross(path, to) => (Some(Target::Cross(*to)), Some(path.as_str())),
                SurfaceKind::Unlinked(path) => (None, Some(path.as_str())),
            };
            match lines.last_mut() {
                Some(last) if last.text == text && last.written == written => {
                    last.target = last.target.min(target);
                    last.test_support &= entry.test_support;
                }
                _ => lines.push(SurfaceLine {
                    text,
                    written,
                    target,
                    test_support: entry.test_support,
                }),
            }
        }
        lines
            .into_iter()
            .map(|line| {
                let SurfaceLine {
                    text,
                    written,
                    target,
                    test_support,
                } = line;
                let mut inlines = vec![match target {
                    Some(Target::Page(id)) => anchor(&text, id),
                    Some(Target::Cross(to)) => Inline::Cross { text, to },
                    None => Inline::Text(text),
                }];
                if let Some(path) = written {
                    inlines.push(Inline::Text(format!(" ({path})")));
                }
                if test_support {
                    inlines.push(Inline::Text(" (test support)".to_owned()));
                }
                Item {
                    inlines,
                    children: Vec::new(),
                }
            })
            .collect()
    }

    /// Adds the Other impls section and returns its contents entry, when
    /// an impl has no declared type to attach to.
    fn other_impls_section(&mut self, others: &[usize]) -> Option<Item> {
        if others.is_empty() {
            return None;
        }
        self.heading(2, "impls", "Other impls");
        self.other_impls(others);
        Some(Item {
            inlines: vec![anchor("Other impls", "impls")],
            children: Vec::new(),
        })
    }

    fn other_impls(&mut self, ids: &[usize]) {
        let (lines, blocks) = layout::items::other_impls(self.krate, ids);
        if !lines.is_empty() {
            let items = lines
                .into_iter()
                .map(|entry| {
                    let mut inlines = Vec::new();
                    for note in entry.notes {
                        inlines.push(Inline::Code(note.spans));
                        inlines.push(Inline::Break);
                    }
                    inlines.push(Inline::Code(entry.spans));
                    if let Some(link) = self.link(entry.loc, true) {
                        inlines.push(Inline::Source(vec![link]));
                    }
                    for mark in entry.marks {
                        inlines.push(Inline::Break);
                        inlines.push(Inline::Bold("MACRO".to_owned()));
                        inlines.push(Inline::Text(format!(" {mark}")));
                    }
                    Item {
                        inlines,
                        children: Vec::new(),
                    }
                })
                .collect();
            self.nodes.push(Node::List {
                class: "impls",
                items,
            });
        }
        for (block, loc) in blocks {
            if self.links.is_some() {
                let (link, via) = (self.link(loc, true), self.via(loc));
                self.nodes.push(Node::Source(plain_links(link, via)));
            }
            self.code(block);
        }
    }

    /// Builds one item per entry with a nested item per spelling. The text
    /// is the same with or without source links, so the search hint stays.
    /// The preferred spelling needs no change, so it lists no lines.
    fn spelling_items(&self, entries: &[Entry]) -> Vec<Item> {
        entries
            .iter()
            .map(|entry| Item {
                inlines: spelling_heading(entry),
                children: entry
                    .spellings
                    .iter()
                    .map(|spelling| {
                        let mut inlines = vec![
                            Inline::Code(vec![Span::Code(spelling.text.clone())]),
                            Inline::Text(format!(", {}", times(spelling.count))),
                        ];
                        let links: Vec<Link> = spelling
                            .locs
                            .iter()
                            .filter_map(|&loc| self.link(loc, true))
                            .collect();
                        let preferred = entry.preferred.as_ref() == Some(&spelling.text);
                        if !links.is_empty() && !preferred {
                            inlines.push(Inline::Source(links));
                        }
                        Item {
                            inlines,
                            children: Vec::new(),
                        }
                    })
                    .collect(),
            })
            .collect()
    }

    /// Builds the kill list summary and entries, sorted by kind, then mark
    /// text, then the path of the heading that holds each macro.
    fn kill_list(&self) -> (String, Vec<Item>) {
        let krate = self.krate;
        let mut entries: Vec<KillEntry<'_>> = krate
            .macros
            .iter()
            .map(|m| {
                let (path, heading, id) = match m.holder {
                    Holder::Decl(d) => {
                        let decl = &krate.decls[d];
                        (
                            KillPath::Decl(&krate.modules[decl.module].path, &decl.name),
                            self.decl_heading(d),
                            self.decl_ids[d].as_str(),
                        )
                    }
                    Holder::Module(id) => (
                        KillPath::Module(&krate.modules[id].path),
                        self.mod_heading(id),
                        self.mod_ids[id].as_str(),
                    ),
                    Holder::Impl(_) => (KillPath::Impl, Cow::Borrowed("Other impls"), "impls"),
                };
                KillEntry {
                    kind: m.kind,
                    text: m.text.as_str(),
                    path,
                    heading,
                    id,
                    loc: krate.real_loc(m.loc),
                }
            })
            .collect();
        entries.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| name_order(a.text, b.text))
                .then_with(|| a.path.cmp_order(&b.path))
                .then_with(|| {
                    self.krate.files[a.loc.file]
                        .rel
                        .cmp(&self.krate.files[b.loc.file].rel)
                })
                .then(a.loc.line.cmp(&b.loc.line))
        });
        let mut counts = [0usize; 4];
        for entry in &entries {
            counts[entry.kind as usize] += 1;
        }
        let names = [
            ("definition", "definitions"),
            ("invocation", "invocations"),
            ("derive list", "derive lists"),
            ("attribute list", "attribute lists"),
        ];
        let mut summary = String::new();
        for (count, (one, many)) in counts.into_iter().zip(names) {
            if count == 0 {
                continue;
            }
            if !summary.is_empty() {
                summary.push_str(", ");
            }
            let _ = write!(summary, "{count} {}", if count == 1 { one } else { many });
        }
        if summary.is_empty() {
            summary.push_str("none");
        }
        let mut used = vec![false; self.marks.len()];
        let items = entries
            .into_iter()
            .map(
                |KillEntry {
                     text,
                     heading,
                     id,
                     loc,
                     ..
                 }| {
                    let kind = macros::mark_parts(text)
                        .map(|(kind, _)| kind)
                        .filter(|kind| matches!(*kind, macros::ATTRIBUTE | macros::DERIVE));
                    let exact = (self.marks.iter().enumerate())
                        .position(|(i, m)| !used[i] && m.heading_id == id && m.text == text);
                    let mark = exact
                        .or_else(|| {
                            let kind = kind?;
                            self.marks.iter().enumerate().position(|(i, m)| {
                                !used[i]
                                    && m.heading_id == id
                                    && macros::mark_parts(&m.text).is_some_and(|(k, _)| k == kind)
                            })
                        })
                        .map(|i| {
                            used[i] = true;
                            self.marks[i].id.clone()
                        });
                    let mut inlines = vec![
                        Inline::Bold("MACRO".to_owned()),
                        Inline::Text(" ".to_owned()),
                        Inline::Code(vec![Span::Code(text.to_owned())]),
                        Inline::Text(", in ".to_owned()),
                        Inline::Kill {
                            text: heading.into_owned(),
                            heading_id: id.to_owned(),
                            mark,
                        },
                    ];
                    if let Some(link) = self.link(loc, true) {
                        inlines.push(Inline::Source(vec![link]));
                    }
                    Item {
                        inlines,
                        children: Vec::new(),
                    }
                },
            )
            .collect();
        (summary, items)
    }
}

/// Returns a sidebar entry with no children.
fn leaf(text: &str, id: &str, strong: bool) -> Item {
    Item {
        inlines: vec![strong_anchor(text, id, strong)],
        children: Vec::new(),
    }
}

/// Returns a module's anatomy line: what it is, how far it reaches when
/// that is less than written, what it declares, and the same items by
/// written visibility, such as `pub mod, reaches pub(crate): 1 type, 2
/// functions; pub 2, pub(self) 1`.
fn anatomy_line(krate: &Crate, m: ModId) -> String {
    let module = &krate.modules[m];
    let stamp = module.access.as_ref();
    let vis = spelled(krate, module.vis);
    let mut out = if module.parent.is_none() {
        "crate root".to_owned()
    } else if vis == "pub(self)" {
        "mod".to_owned()
    } else {
        format!("{vis} mod")
    };
    if let Some(reach) = stamp.and_then(|s| s.reaches.as_ref()) {
        let _ = write!(out, ", reaches {reach}");
    }
    let Anatomy { counts, mix } = anatomy::of(krate, m);
    let names = [
        ("type", "types"),
        ("function", "functions"),
        ("value", "values"),
        ("re-export", "re-exports"),
    ];
    let mut first = true;
    for (&(one, many), n) in names.iter().zip(counts) {
        if n == 0 {
            continue;
        }
        out.push_str(if first { ": " } else { ", " });
        first = false;
        let _ = write!(out, "{n} {}", if n == 1 { one } else { many });
    }
    if first {
        return out;
    }
    out.push_str("; ");
    for (i, (vis, n)) in mix.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{vis} {n}");
    }
    out
}

/// Returns a `Source:` line's links that list no members, with the macro
/// that wrote the node, if one did.
fn plain_links(link: Option<Link>, via: Option<String>) -> Vec<SourceLink> {
    let link = link.map(|link| SourceLink {
        link,
        members: Vec::new(),
        via,
    });
    link.into_iter().collect()
}

/// Returns an entry's first line: the item, how many ways it is written,
/// and the spelling to prefer, or a hint to pick one when there is none.
fn spelling_heading(entry: &Entry) -> Vec<Inline> {
    let ways = entry.spellings.len();
    let mut inlines = vec![Inline::Code(vec![Span::Code(entry.item.clone())])];
    match &entry.preferred {
        None => inlines.push(Inline::Text(format!(
            " is written {ways} ways; pick one and search for the rest:"
        ))),
        Some(bare) => {
            inlines.push(Inline::Text(format!(" is written {ways} ways; prefer ")));
            inlines.push(Inline::Code(vec![Span::Code(bare.clone())]));
            let written = entry.spellings.iter().any(|s| s.text == *bare);
            inlines.push(Inline::Text(
                if written {
                    ":"
                } else {
                    ", which is not used yet:"
                }
                .to_owned(),
            ));
        }
    }
    inlines
}

fn times(count: usize) -> Cow<'static, str> {
    if count == 1 {
        Cow::Borrowed("once")
    } else {
        Cow::Owned(format!("{count} times"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::render_html;
    use crate::html::tests::test_crate;
    use crate::{stamp, surface};

    /// Renders the page of a crate named `t` made of one `lib.rs`, whose
    /// module graph has an edge for each `(from, to, items)`: module `from`
    /// uses `items` items of module `to`, both by path.
    fn page(lib: &str, edges: &[(&str, &str, usize)]) -> String {
        let krate = test_crate(lib);
        let at = |path: &str| {
            (krate.modules.iter())
                .position(|m| m.path.join("::") == path)
                .unwrap()
        };
        let mut graph = vec![BTreeMap::new(); krate.modules.len()];
        for &(from, to, items) in edges {
            let edge = ModEdge {
                items,
                resolved: true,
                example: crate::analysis::ItemRef::Module(at(to)),
            };
            graph[at(from)].insert(at(to), edge);
        }
        let doc = build(
            &krate,
            &[],
            &Order::default(),
            &[],
            &[],
            &surface::walk(&krate),
            &graph,
            None,
        );
        render_html::fragment(&doc, None, &[], stamp::PLACEHOLDER)
    }

    /// Returns each coupling line of the page that `page` renders, with the
    /// id of the section it is in.
    fn coupling(lib: &str, edges: &[(&str, &str, usize)]) -> Vec<(String, String)> {
        let page = page(lib, edges);
        let mut section = "";
        let mut out = Vec::new();
        for line in page.lines() {
            if let Some(rest) = line.strip_prefix("<h2 id=\"") {
                section = rest.split('"').next().unwrap();
            } else if let Some(text) = line.strip_prefix("<div class=\"coupling\">") {
                let text = text.strip_suffix("</div>").unwrap();
                out.push((section.to_owned(), text.to_owned()));
            }
        }
        out
    }

    #[test]
    fn a_coupling_line_counts_and_links_the_modules_in_path_order() {
        let lib = "pub mod d {}\npub mod b {\n    pub mod c {}\n}\npub mod a {}\npub mod e {}\n";
        let edges = [
            ("a", "d", 1),
            ("a", "b::c", 5),
            ("b", "a", 2),
            ("b::c", "d", 3),
        ];
        let to = |path: &str, count: usize| {
            let id = path.replace("::", ".");
            format!(
                "<li><a href=\"#mod.t.{id}\"><span>{path}</span><small>{count}</small></a></li>"
            )
        };
        let grid = |label: &str, items: String| {
            format!(
                "<div class=\"connections\"><h2>{label} <small>Distinct items</small></h2><ul>{items}</ul></div>"
            )
        };
        let lines = [
            (
                "mod.t.a",
                format!(
                    "{}{}<p>Instability 0.67</p>",
                    grid("Used by 1 module", to("b", 2)),
                    grid("Uses 2 modules", to("b::c", 5) + &to("d", 1))
                ),
            ),
            (
                "mod.t.b",
                format!(
                    "{}<p>Instability 1.00</p>",
                    grid("Uses 1 module", to("a", 2))
                ),
            ),
            (
                "mod.t.b.c",
                format!(
                    "{}{}<p>Instability 0.50</p>",
                    grid("Used by 1 module", to("a", 5)),
                    grid("Uses 1 module", to("d", 3))
                ),
            ),
            (
                "mod.t.d",
                format!(
                    "{}<p>Instability 0.00</p>",
                    grid("Used by 2 modules", to("a", 1) + &to("b::c", 3))
                ),
            ),
        ];
        let lines = lines.map(|(id, text)| (id.to_owned(), text));
        assert_eq!(
            coupling(lib, &edges),
            lines,
            "no line for the crate root or e"
        );
    }

    #[test]
    fn the_sidebar_has_the_module_tree_then_each_module_with_its_symbols() {
        let lib = "pub struct Top;\nfn helper() {}\n\
                   pub mod b {\n    pub struct Mid;\n    \
                   pub mod c {\n        pub const N: u8 = 0;\n        struct Leaf;\n    }\n    \
                   fn run() {}\n}\n\
                   mod empty {}\n";
        let page = page(lib, &[]);
        let sidebar = &page[..page.find("</nav>").expect("a page has a sidebar")];
        assert_eq!(
            sidebar,
            "<nav>\n<ul>\n\
             <li><a href=\"#surface\">Public API</a></li>\n\
             <li><a href=\"#mod.t\">t</a> <span class=\"dim\">2</span>\n<ul>\n\
             <li><a href=\"#mod.t.b\"><b>b</b></a> <span class=\"dim\">2</span>\n<ul>\n\
             <li><a href=\"#mod.t.b.c\"><b>c</b></a> <span class=\"dim\">2</span></li>\n\
             </ul>\n</li>\n\
             <li><a href=\"#mod.t.empty\">empty</a></li>\n\
             </ul>\n</li>\n\
             </ul>\n\
             <hr>\n<ul class=\"modules\">\n\
             <li><a href=\"#mod.t\">t</a>\n<ul>\n\
             <li><a href=\"#fn.t.helper\">helper()</a></li>\n\
             <li><a href=\"#type.t.Top\"><b>Top</b></a></li>\n\
             </ul>\n</li>\n\
             <li><a href=\"#mod.t.b\"><b>b</b></a>\n<ul>\n\
             <li><a href=\"#type.t.b.Mid\"><b>Mid</b></a></li>\n\
             <li><a href=\"#fn.t.b.run\">run()</a></li>\n\
             </ul>\n</li>\n\
             <li><a href=\"#mod.t.b.c\"><b>b::c</b></a>\n<ul>\n\
             <li><a href=\"#type.t.b.c.Leaf\">Leaf</a></li>\n\
             <li><a href=\"#const.t.b.c.N\"><b>N</b></a></li>\n\
             </ul>\n</li>\n\
             </ul>\n",
            "the tree nests the modules and counts each one's symbols, with no number for a \
             module that declares none; the second list has each module that declares a \
             symbol under its path, and leaves `empty` out; a name on the public surface is \
             bold in both"
        );
    }

    #[test]
    fn a_crate_that_declares_no_symbol_has_no_second_list() {
        let page = page("pub mod a {}\n", &[]);
        let sidebar = &page[..page.find("</nav>").expect("a page has a sidebar")];
        assert_eq!(
            sidebar,
            "<nav>\n<ul>\n\
             <li><a href=\"#surface\">Public API</a></li>\n\
             <li><a href=\"#mod.t\">t</a>\n<ul>\n\
             <li><a href=\"#mod.t.a\"><b>a</b></a></li>\n\
             </ul>\n</li>\n\
             </ul>\n"
        );
    }

    /// The ids of a crate named `t` made of one `lib.rs`, with the item
    /// each one names, as `module::name`.
    fn ids_of(lib: &str) -> Vec<(String, String)> {
        let krate = test_crate(lib);
        value_ids(&krate)
            .into_iter()
            .map(|(at, id)| {
                let module = &krate.modules[at.module];
                let mut path = module.path.clone();
                path.push(module.items[at.item].name.clone());
                (path.join("::"), id)
            })
            .collect()
    }

    type ValueIdCase = (
        &'static str,
        &'static str,
        &'static [(&'static str, &'static str)],
    );

    const VALUE_ID_CASES: &[ValueIdCase] = &[
        (
            "kind, crate, module path, and name joined with dots",
            "pub fn Run() {}\n\
             pub mod a { pub mod b { pub const LIMIT: u8 = 1; pub static mut Total: u8 = 0; } }\n",
            &[
                ("Run", "fn.t.Run"),
                ("a::b::LIMIT", "const.t.a.b.LIMIT"),
                ("a::b::Total", "static.t.a.b.Total"),
            ],
        ),
        (
            "non-mut pub static and pub(crate) const",
            "pub static FLAG: bool = true;\npub(crate) const MAX: usize = 8;\n",
            &[("FLAG", "static.t.FLAG"), ("MAX", "const.t.MAX")],
        ),
        (
            "raw prefixes removed from module path and name",
            "pub mod r#impl { pub fn r#fn() {} }\n",
            &[("r#impl::r#fn", "fn.t.impl.fn")],
        ),
        (
            "private items kept while methods and extern items skipped",
            "fn hidden() {}\n\
             pub struct S;\n\
             impl S { pub fn method(&self) {} }\n\
             extern \"C\" { pub fn outside(); pub static LIMIT: u8; }\n",
            &[("hidden", "fn.t.hidden")],
        ),
        (
            "repeated ids numbered by rendered text order",
            "/// Zeta.\n#[cfg(unix)]\npub fn f() {}\n\
             /// Alpha.\n#[cfg(windows)]\npub fn f() {}\n\
             /// Middle.\n#[cfg(wasm)]\npub fn f() {}\n",
            &[("f", "fn.t.f-3"), ("f", "fn.t.f"), ("f", "fn.t.f-2")],
        ),
        (
            "type and function sharing a name keep separate ids",
            "pub struct Shape { pub sides: u8 }\npub fn Shape() {}\n",
            &[("Shape", "fn.t.Shape")],
        ),
    ];

    #[test]
    fn value_ids_follow_kind_path_visibility_and_disambiguation_rules() {
        for &(label, source, expected) in VALUE_ID_CASES {
            let expected: Vec<(String, String)> = expected
                .iter()
                .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect();
            assert_eq!(ids_of(source), expected, "{label}");
        }
    }
}
