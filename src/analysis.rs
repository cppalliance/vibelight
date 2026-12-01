//! The immutable analysis view of a run, built after every crate of the run
//! is resolved and before any impl is attached. It associates each impl
//! with its type without moving it, resolves the paths that bodies call,
//! construct, and match, indexes the uses observed for each item, checks
//! its own invariants in debug builds, and holds the lexical census, the
//! doc summaries, the public surfaces, and the spellings, for the detectors
//! to read. Nothing in it depends on where the run's files are: it holds no
//! directory, link base, or stamp.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::Range;
use std::path::Path;
use std::ptr;

use crate::access::{self, Access};
use crate::census::{
    Census, Context, NameCount, QualifiedPathHit, Scan, Source, SourceId, is_keyword, summary,
};
use crate::inputs::Chosen;
use crate::manifest_facts::ManifestFacts;
use crate::model::{
    Crate, CrossRef, Decl, DeclId, DeclKind, FileId, Item, ItemKind, Loc, Member, MemberKind, Meta,
    ModId, Module, Reach, RefId, Shape, ValueRef, Variant, Vis,
};
use crate::model_body::{Body, BodyId, BodyKind, Owner, Role};
use crate::root::{Target, TargetKind};
use crate::source::SourceFile;
use crate::{attach, modtree, module_graph, resolve, spellings, surface};

/// For each file of a crate, the modules it holds with their bytes, by
/// ascending start.
pub(crate) type Scopes = Vec<Vec<(Range<usize>, ModId)>>;

/// What analysis knows of one target of the run.
#[derive(Debug)]
pub(crate) struct TargetInfo {
    /// The index of its package in the run.
    pub(crate) package: usize,
    /// The output stem, such as `runvil_parser` or `foo.bin`.
    pub(crate) stem: String,
    pub(crate) kind: TargetKind,
    /// The crate name that its own code and its users write.
    pub(crate) crate_name: String,
    /// Each dependency name it may write, mapped to that dependency's
    /// library target, as name resolution used them.
    pub(crate) deps: BTreeMap<String, usize>,
    /// The files that its test-only `mod` items load.
    pub(crate) files: Vec<Extra>,
}

/// What analysis knows of one package of the run.
#[derive(Debug)]
pub(crate) struct PackageInfo {
    pub(crate) facts: ManifestFacts,
    /// The files of its tests, benches, examples, and build script: each
    /// root and the module files it loads, each once per context.
    pub(crate) files: Vec<Extra>,
}

/// One file outside a target's module tree that the census reads.
#[derive(Debug)]
pub(crate) struct Extra {
    /// The crate-relative path, with forward slashes.
    pub(crate) rel: String,
    pub(crate) context: Context,
    /// The text with LF line endings; `None` when it cannot be read.
    pub(crate) text: Option<String>,
}

/// An item of one crate that analysis indexes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ItemRef {
    Module(ModId),
    /// A struct, enum, union, trait, trait alias, or type alias.
    Decl(DeclId),
    /// A module's function, constant, static, or extern item.
    Value(ValueRef),
    /// A declaration's own member, by its index in the members: a field of
    /// a struct or union, or a trait's item.
    Own(DeclId, usize),
    /// An enum's variant, by its index in the variants.
    Variant(DeclId, usize),
    /// A member of an inherent impl, by its index in the impl's members.
    Inherent(usize, usize),
    /// A member of a trait impl, by its index in the impl's trait members.
    TraitImpl(usize, usize),
}

/// An item of the run: its target, and the item in that target's crate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ItemId {
    pub(crate) target: usize,
    pub(crate) item: ItemRef,
}

impl ItemId {
    /// Returns the id of declaration `d` of target `t`.
    pub(crate) fn decl(target: usize, d: DeclId) -> Self {
        Self {
            target,
            item: ItemRef::Decl(d),
        }
    }
}

/// The node behind an item; a module carries the name of its crate, which
/// names the root.
enum Node<'a> {
    Module(&'a Module, &'a str),
    Decl(&'a Decl),
    Value(&'a Item),
    Variant(&'a Variant),
    Member(&'a Member),
}

/// What kind of body path an edge is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathKind {
    /// A path in expression position, with how the body uses it.
    Call(Role),
    /// The path of a struct literal.
    Construct,
    /// A path in a pattern.
    Pattern,
}

/// One path of one body and what it reaches.
#[derive(Clone, Debug)]
pub(crate) struct Edge {
    /// The target of the body.
    pub(crate) target: usize,
    pub(crate) body: BodyId,
    pub(crate) kind: PathKind,
    /// The index of the path in the body's calls, constructs, or patterns.
    pub(crate) fact: usize,
    /// The item the path reaches.
    pub(crate) item: Option<ItemId>,
    /// The declaration the path's prefix names, such as `Table` in
    /// `Table::new`, or the self type of `Self::name`.
    pub(crate) prefix: Option<ItemId>,
}

/// Where an observed use comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum UseKind {
    /// A name in a declaration: a signature, a field, a base, a bound, an
    /// alias, or the header of an impl that belongs to no declaration.
    Signature,
    /// A type name that a function body writes.
    Body,
    /// A link in a doc or a comment.
    Doc,
    Reexport,
    Derive,
    /// A path that a `serde` attribute names, which the derived code calls.
    Attr,
    /// The item a body path reaches: the edge at this index.
    Path(usize),
    /// The declaration that qualifies a body path, such as `Table` in
    /// `Table::new`: the edge at this index.
    Qualifier(usize),
    /// A qualified path that names the item and no other item its source
    /// can reach: the census path at this index.
    Qualified(usize),
}

/// One observed use of an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Use {
    pub(crate) item: ItemId,
    /// The census source the use is written in.
    pub(crate) source: SourceId,
    /// The module of the target's tree that holds it, when known.
    pub(crate) module: Option<ModId>,
    pub(crate) context: Context,
    pub(crate) kind: UseKind,
}

/// The places that an item's observed uses are in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Observed {
    pub(crate) packages: BTreeSet<usize>,
    pub(crate) targets: BTreeSet<usize>,
    /// Each module with its target.
    pub(crate) modules: BTreeSet<(usize, ModId)>,
    pub(crate) sources: BTreeSet<SourceId>,
    pub(crate) contexts: BTreeSet<Context>,
}

/// The items that a qualified path may name, by its last two segments.
struct Qualified<'a> {
    /// By qualifier, then by name: a module-level item under its module's
    /// name, or its crate's at the root, a module under its parent's, and a
    /// variant, a trait's item, or an impl member under its declaration's.
    pairs: BTreeMap<&'a str, BTreeMap<&'a str, Vec<ItemId>>>,
    /// The module-level items by name, for `crate::`, `self::`, and
    /// `super::`.
    names: BTreeMap<&'a str, Vec<ItemId>>,
    /// The targets each target's code can name: itself and its analysis
    /// dependencies.
    reach: Vec<BTreeSet<usize>>,
    /// The library target of each package, whose `reach` its tests, benches,
    /// and examples share.
    package_lib: Vec<Option<usize>>,
}

impl<'a> Qualified<'a> {
    fn new(run: &AnalysisRun<'a>) -> Self {
        let mut index = Self {
            pairs: BTreeMap::new(),
            names: BTreeMap::new(),
            reach: Vec::with_capacity(run.targets.len()),
            package_lib: (0..run.packages.len())
                .map(|p| library_of(run.targets, p))
                .collect(),
        };
        for t in 0..run.targets.len() {
            index.target(run, t);
            let mut reach: BTreeSet<usize> = run.analysis_deps[t].values().copied().collect();
            reach.insert(t);
            index.reach.push(reach);
        }
        index
    }

    /// Indexes the items of target `t` under their qualifiers.
    fn target(&mut self, run: &AnalysisRun<'a>, t: usize) {
        let krate = &run.krates[t];
        let at = |item| ItemId { target: t, item };
        let root = run.targets[t].crate_name.as_str();
        let qualifier =
            |m: ModId| -> &'a str { krate.modules[m].path.last().map_or(root, |n| unraw(n)) };
        let by_path: BTreeMap<&[String], ModId> = krate
            .modules
            .iter()
            .enumerate()
            .map(|(m, module)| (module.path.as_slice(), m))
            .collect();
        for (m, module) in krate.modules.iter().enumerate() {
            if let Some((name, parent)) = module.path.split_last() {
                if let Some(&p) = by_path.get(parent) {
                    self.add(qualifier(p), name, at(ItemRef::Module(m)), true);
                }
            }
            for (k, item) in module.items.iter().enumerate() {
                if is_value(&item.kind) {
                    let value = ItemRef::Value(ValueRef { module: m, item: k });
                    self.add(qualifier(m), &item.name, at(value), true);
                }
            }
        }
        for (d, decl) in krate.decls.iter().enumerate() {
            self.add(
                qualifier(decl.module),
                &decl.name,
                at(ItemRef::Decl(d)),
                true,
            );
            let owner = unraw(&decl.name);
            if let Shape::Enum(variants) = &decl.shape {
                for (k, variant) in variants.iter().enumerate() {
                    self.add(owner, &variant.name, at(ItemRef::Variant(d, k)), false);
                }
            }
            if decl.kind == DeclKind::Trait {
                for (k, member) in decl.members.iter().enumerate().filter(|(_, m)| named(m)) {
                    self.add(owner, &member.name, at(ItemRef::Own(d, k)), false);
                }
            }
        }
        for (i, item) in krate.impls.iter().enumerate() {
            let Some(d) = run.attached[t][i] else {
                continue;
            };
            let owner = unraw(&krate.decls[d].name);
            for (k, member) in item.members.iter().enumerate().filter(|(_, m)| named(m)) {
                self.add(owner, &member.name, at(ItemRef::Inherent(i, k)), false);
            }
            for (k, member) in item
                .trait_members
                .iter()
                .enumerate()
                .filter(|(_, m)| named(m))
            {
                self.add(owner, &member.name, at(ItemRef::TraitImpl(i, k)), false);
            }
        }
    }

    fn add(&mut self, qualifier: &'a str, name: &'a str, item: ItemId, top: bool) {
        let name = unraw(name);
        if top {
            self.names.entry(name).or_default().push(item);
        }
        self.pairs
            .entry(qualifier)
            .or_default()
            .entry(name)
            .or_default()
            .push(item);
    }

    /// Returns the one item that a qualified path names among the items its
    /// source can reach. A build script reaches none, `Self::` names no
    /// single item, and `crate::`, `self::`, and `super::` name a
    /// module-level item of the source's own target, which a doc test or a
    /// package's own file does not have; a path that starts with `::` never
    /// names one that way.
    fn unique(&self, run: &AnalysisRun<'_>, hit: &QualifiedPathHit) -> Option<ItemId> {
        let [.., qualifier, name] = hit.segments.as_slice() else {
            return None;
        };
        let source = &run.census.sources[hit.source];
        match qualifier.as_str() {
            "Self" => None,
            "crate" | "self" | "super" if hit.global => None,
            "crate" | "self" | "super" => {
                let t = source
                    .target
                    .filter(|_| source.context != Context::Doctest)?;
                let items = self.names.get(name.as_str())?.iter().copied();
                only_item(items.filter(|item| item.target == t))
            }
            _ => {
                if source.context == Context::Build {
                    return None;
                }
                let reach = &self.reach[source.target.or(self.package_lib[source.package])?];
                let items = self
                    .pairs
                    .get(qualifier.as_str())?
                    .get(name.as_str())?
                    .iter()
                    .copied();
                only_item(items.filter(|item| reach.contains(&item.target)))
            }
        }
    }
}

/// The immutable analysis view of a run. Every id refers to the crates as
/// resolve and `link` left them, before attach.
#[derive(Debug)]
pub(crate) struct AnalysisRun<'a> {
    pub(crate) krates: &'a [Crate],
    pub(crate) targets: &'a [TargetInfo],
    pub(crate) packages: &'a [PackageInfo],
    /// Each target's dependency map for analysis: its own, and for a
    /// binary also its package's library.
    pub(crate) analysis_deps: Vec<BTreeMap<String, usize>>,
    /// For each target, what that map reaches for each reference that
    /// nothing reached before.
    pub(crate) cross: Vec<BTreeMap<RefId, CrossRef>>,
    /// For each target and impl, the declaration the impl belongs to.
    pub(crate) attached: Vec<Vec<Option<DeclId>>>,
    /// For each target and declaration, the impls that belong to it.
    pub(crate) impls_of: Vec<Vec<Vec<usize>>>,
    /// For each target and body, the item the body belongs to.
    pub(crate) body_items: Vec<Vec<Option<ItemRef>>>,
    /// For each target, the body of each item that has one.
    pub(crate) item_bodies: Vec<BTreeMap<ItemRef, BodyId>>,
    /// For each target and file, the modules there with their bytes.
    pub(crate) scopes: Vec<Scopes>,
    /// Every path of every body, in target, body, kind, and source order.
    pub(crate) edges: Vec<Edge>,
    /// The indexes in `edges` of the edges that reach each item.
    pub(crate) edges_in: BTreeMap<ItemId, Vec<usize>>,
    /// Every observed use, sorted by item.
    pub(crate) uses: Vec<Use>,
    pub(crate) census: Census,
    /// For each target, the summary of each declaration and module value
    /// whose raw doc text has one.
    pub(crate) summaries: Vec<BTreeMap<ItemRef, String>>,
    /// For each target, its public surface; empty for a target that is not
    /// a library.
    pub(crate) surfaces: Vec<Vec<surface::Entry>>,
    /// For each target, how far each of its modules, declarations, and
    /// module values can be named from.
    pub(crate) accesses: Vec<access::Accesses>,
    /// For each target, which of its modules use items of which others.
    pub(crate) graph: module_graph::Graph,
    /// For each target, the other targets whose items its production code
    /// uses, each with how many distinct items.
    pub(crate) crate_graph: Vec<BTreeMap<usize, usize>>,
    /// For each target, the outside items its declarations write in more
    /// than one way, with the self types of the impls that belong to its
    /// declarations left out, as after attach.
    pub(crate) spellings: Vec<Vec<spellings::Entry>>,
    /// The texts that mark a doc passage as boilerplate, which the doc
    /// detectors leave unread.
    pub(crate) boilerplate: Vec<String>,
}

impl<'a> AnalysisRun<'a> {
    /// Builds the view of a run from its resolved, unattached crates, what
    /// `inputs` gathered for them, and the config's boilerplate texts, and
    /// changes none of the crates.
    pub(crate) fn build(
        krates: &'a [Crate],
        targets: &'a [TargetInfo],
        packages: &'a [PackageInfo],
        boilerplate: &[String],
    ) -> AnalysisRun<'a> {
        let analysis_deps = augmented(targets);
        let cross = cross(krates, &analysis_deps);
        let attached: Vec<Vec<Option<DeclId>>> = krates.iter().map(attach::owners).collect();
        let impls_of = krates
            .iter()
            .zip(&attached)
            .map(|(krate, attached)| impls_by_decl(krate, attached))
            .collect();
        let body_items: Vec<Vec<Option<ItemRef>>> = krates.iter().map(body_items).collect();
        let item_bodies = body_items
            .iter()
            .map(|owners| bodies_by_item(owners))
            .collect();
        let scopes: Vec<Scopes> = krates.iter().map(scopes).collect();
        let lib = |t: usize| targets[t].kind == TargetKind::Lib;
        let surfaces: Vec<Vec<surface::Entry>> = (0..krates.len())
            .map(|t| {
                if lib(t) {
                    surface::walk(&krates[t])
                } else {
                    Vec::new()
                }
            })
            .collect();
        let accesses = krates.iter().map(access::accesses).collect();
        let spellings = krates
            .iter()
            .zip(&attached)
            .map(|(krate, attached)| spellings::find_hiding(krate, |i| attached[i].is_some()))
            .collect();
        let census = Census::build(krates, targets, packages, &scopes);
        let mut run = AnalysisRun {
            krates,
            targets,
            packages,
            analysis_deps,
            cross,
            attached,
            impls_of,
            body_items,
            item_bodies,
            scopes,
            edges: Vec::new(),
            edges_in: BTreeMap::new(),
            uses: Vec::new(),
            census,
            summaries: krates.iter().map(summaries).collect(),
            surfaces,
            accesses,
            graph: Vec::new(),
            crate_graph: Vec::new(),
            spellings,
            boilerplate: boilerplate.to_vec(),
        };
        run.edges = run.link_bodies();
        for (e, edge) in run.edges.iter().enumerate() {
            if let Some(item) = edge.item {
                run.edges_in.entry(item).or_default().push(e);
            }
        }
        run.uses = run.observe();
        run.graph = module_graph::build(&run);
        run.crate_graph = module_graph::crates(&run);
        run
    }

    /// Returns the logical members of declaration `d` of target `t`: its
    /// own fields or trait items, then the members of each impl that
    /// belongs to it, in impl order, inherent and trait impls alike.
    pub(crate) fn members(
        &self,
        t: usize,
        d: DeclId,
    ) -> impl Iterator<Item = (ItemRef, &'a Member)> {
        let krate: &'a Crate = &self.krates[t];
        let own = krate.decls[d]
            .members
            .iter()
            .enumerate()
            .map(move |(k, m)| (ItemRef::Own(d, k), m));
        let impls = self.impls_of[t][d].iter().flat_map(move |&i| {
            let item = &krate.impls[i];
            let inherent = item.members.iter().enumerate();
            let traits = item.trait_members.iter().enumerate();
            let inherent = inherent.map(move |(k, m)| (ItemRef::Inherent(i, k), m));
            inherent.chain(traits.map(move |(k, m)| (ItemRef::TraitImpl(i, k), m)))
        });
        own.chain(impls)
    }

    /// Returns the member an item of target `t` is: a declaration's own
    /// member or an impl's.
    pub(crate) fn member(&self, t: usize, item: ItemRef) -> Option<&'a Member> {
        let krate: &'a Crate = self.krates.get(t)?;
        match item {
            ItemRef::Own(d, k) => krate.decls.get(d)?.members.get(k),
            ItemRef::Inherent(i, k) => krate.impls.get(i)?.members.get(k),
            ItemRef::TraitImpl(i, k) => krate.impls.get(i)?.trait_members.get(k),
            ItemRef::Module(_) | ItemRef::Decl(_) | ItemRef::Value(_) | ItemRef::Variant(..) => {
                None
            }
        }
    }

    /// Returns the body of an item: a function's block, or a constant's,
    /// static's, or discriminant's initializer.
    pub(crate) fn body_of(&self, item: ItemId) -> Option<BodyId> {
        self.item_bodies.get(item.target)?.get(&item.item).copied()
    }

    fn node(&self, item: ItemId) -> Option<Node<'a>> {
        let krate: &'a Crate = self.krates.get(item.target)?;
        Some(match item.item {
            ItemRef::Module(m) => {
                let root = self.targets.get(item.target)?.crate_name.as_str();
                Node::Module(krate.modules.get(m)?, root)
            }
            ItemRef::Decl(d) => Node::Decl(krate.decls.get(d)?),
            ItemRef::Value(at) => {
                let value = krate.modules.get(at.module)?.items.get(at.item)?;
                if !is_value(&value.kind) {
                    return None;
                }
                Node::Value(value)
            }
            ItemRef::Variant(d, k) => match &krate.decls.get(d)?.shape {
                Shape::Enum(variants) => Node::Variant(variants.get(k)?),
                Shape::Named
                | Shape::Tuple(_)
                | Shape::Unit
                | Shape::Trait { .. }
                | Shape::Alias(_) => {
                    return None;
                }
            },
            ItemRef::Own(..) | ItemRef::Inherent(..) | ItemRef::TraitImpl(..) => {
                Node::Member(self.member(item.target, item.item)?)
            }
        })
    }

    /// Returns an item's name as written, `r#` kept; the root module's is
    /// its crate's name. `None` when the item does not exist.
    pub(crate) fn name(&self, item: ItemId) -> Option<&'a str> {
        Some(match self.node(item)? {
            Node::Module(module, root) => module.path.last().map_or(root, String::as_str),
            Node::Decl(decl) => &decl.name,
            Node::Value(value) => &value.name,
            Node::Variant(variant) => &variant.name,
            Node::Member(member) => &member.name,
        })
    }

    /// Returns an item's path below its crate's root, such as
    /// `["parse", "Args", "new"]`. A member of an impl that belongs to no
    /// declaration is named after the impl's self type as Rust writes it.
    pub(crate) fn path(&self, item: ItemId) -> Vec<String> {
        let krate = &self.krates[item.target];
        let mut path = match item.item {
            ItemRef::Module(m) => return krate.modules[m].path.clone(),
            ItemRef::Decl(d) => return krate.decl_path(d),
            ItemRef::Value(at) => krate.modules[at.module].path.clone(),
            ItemRef::Own(d, _) | ItemRef::Variant(d, _) => krate.decl_path(d),
            ItemRef::Inherent(i, _) | ItemRef::TraitImpl(i, _) => {
                match self.attached[item.target][i] {
                    Some(d) => krate.decl_path(d),
                    None => vec![krate.impls[i].self_text.rust_visible(&krate.refs)],
                }
            }
        };
        path.extend(self.name(item).map(str::to_owned));
        path
    }

    /// Returns where an item is written; a module that is a file of its
    /// own is at its first line.
    pub(crate) fn loc(&self, item: ItemId) -> Option<Loc> {
        Some(match self.node(item)? {
            Node::Module(module, _) => module.inline.unwrap_or(Loc {
                file: module.file,
                line: 1,
            }),
            Node::Decl(decl) => decl.loc,
            Node::Value(value) => value.loc,
            Node::Variant(variant) => variant.loc,
            Node::Member(member) => member.loc,
        })
    }

    /// Returns an item's visibility as written; a variant is public.
    pub(crate) fn vis(&self, item: ItemId) -> Option<Vis> {
        Some(match self.node(item)? {
            Node::Module(module, _) => module.vis,
            Node::Decl(decl) => decl.vis,
            Node::Value(value) => value.vis,
            Node::Variant(_) => Vis::Public,
            Node::Member(member) => member.vis,
        })
    }

    /// Returns an item's comments, attributes, raw doc, and lints; a
    /// module keeps its own.
    pub(crate) fn meta(&self, item: ItemId) -> Option<&'a Meta> {
        match self.node(item)? {
            Node::Module(..) => None,
            Node::Decl(decl) => Some(&decl.meta),
            Node::Value(value) => Some(&value.meta),
            Node::Variant(variant) => Some(&variant.meta),
            Node::Member(member) => Some(&member.meta),
        }
    }

    /// Returns the summary of a declaration's or module value's raw doc.
    pub(crate) fn summary(&self, item: ItemId) -> Option<&str> {
        self.summaries
            .get(item.target)?
            .get(&item.item)
            .map(String::as_str)
    }

    /// Tells whether a library's users can name an item: a module,
    /// declaration, or module value whose access is anywhere, a variant or a
    /// trait's item of such a declaration, a public field or inherent member
    /// of one, or a member of a trait impl that belongs to one. Nothing of a
    /// target that is not a library is.
    pub(crate) fn on_surface(&self, item: ItemId) -> bool {
        let t = item.target;
        if self
            .targets
            .get(t)
            .is_none_or(|target| target.kind != TargetKind::Lib)
        {
            return false;
        }
        let krate = &self.krates[t];
        let accesses = &self.accesses[t];
        let world = |access: Access| access == Access::World;
        let shown = |d: Option<DeclId>| d.is_some_and(|d| world(accesses.decls[d]));
        let public = |member: Option<&Member>| member.is_some_and(|m| m.vis == Vis::Public);
        match item.item {
            ItemRef::Module(m) => world(accesses.modules[m]),
            ItemRef::Decl(d) => world(accesses.decls[d]),
            ItemRef::Value(at) => {
                is_value(&krate.modules[at.module].items[at.item].kind) && world(accesses.value(at))
            }
            ItemRef::Variant(d, _) => shown(Some(d)),
            ItemRef::Own(d, k) => {
                let trait_item = krate.decls[d].kind == DeclKind::Trait;
                shown(Some(d)) && (trait_item || public(krate.decls[d].members.get(k)))
            }
            ItemRef::Inherent(i, k) => {
                shown(self.attached[t][i]) && public(krate.impls[i].members.get(k))
            }
            ItemRef::TraitImpl(i, _) => shown(self.attached[t][i]),
        }
    }

    /// Returns the innermost module of target `t` that holds a byte offset
    /// of one of its files.
    pub(crate) fn module_at(&self, t: usize, file: FileId, offset: usize) -> Option<ModId> {
        innermost(self.scopes.get(t)?.get(file)?, offset)
    }

    /// Returns the module of impl `i` of target `t`: its declaration's, or the
    /// one it is written in for an impl of no declaration of the run.
    pub(crate) fn impl_home(&self, t: usize, i: usize) -> ModId {
        let krate = &self.krates[t];
        self.attached[t][i].map_or(krate.impls[i].module, |d| krate.decls[d].module)
    }

    /// Counts the hits of an item's name, written without `r#`, by
    /// package, target, and context, beside the run's declarations of it.
    pub(crate) fn name_count(&self, item: ItemId) -> Option<NameCount> {
        Some(self.census.count(unraw(self.name(item)?)))
    }

    /// Resolves every path of every body into an edge, in target and body
    /// order, and in each body its calls, struct literals, and patterns.
    fn link_bodies(&self) -> Vec<Edge> {
        let count = self
            .krates
            .iter()
            .flat_map(|k| &k.bodies)
            .map(|b| b.facts.calls.len() + b.facts.constructs.len() + b.facts.patterns.len())
            .sum();
        let mut edges = Vec::with_capacity(count);
        for (t, krate) in self.krates.iter().enumerate() {
            for (b, body) in krate.bodies.iter().enumerate() {
                let mut push = |kind, fact, path: &[String], full_ref, prefix_ref| {
                    let (item, prefix) = self.resolve(t, body, path, full_ref, prefix_ref);
                    edges.push(Edge {
                        target: t,
                        body: b,
                        kind,
                        fact,
                        item,
                        prefix,
                    });
                };
                let facts = &body.facts;
                for (fact, call) in facts.calls.iter().enumerate() {
                    push(
                        PathKind::Call(call.role),
                        fact,
                        &call.path,
                        call.full_ref,
                        call.prefix_ref,
                    );
                }
                for (kind, list) in [
                    (PathKind::Construct, &facts.constructs),
                    (PathKind::Pattern, &facts.patterns),
                ] {
                    for (fact, path) in list.iter().enumerate() {
                        push(kind, fact, &path.path, path.full_ref, path.prefix_ref);
                    }
                }
            }
        }
        edges
    }

    /// Returns what one path of a body of target `t` reaches and the
    /// declaration its prefix names.
    fn resolve(
        &self,
        t: usize,
        body: &Body,
        path: &[String],
        full: RefId,
        prefix: Option<RefId>,
    ) -> (Option<ItemId>, Option<ItemId>) {
        let at = |target, item| ItemId { target, item };
        if path.first().is_some_and(|first| first == "Self") {
            let Owner::Impl(i, _) = &body.owner else {
                return (None, None);
            };
            let Some(d) = self.attached[t][*i] else {
                return (None, None);
            };
            let own = at(t, ItemRef::Decl(d));
            let inherent = self.krates[t].impls[*i].trait_.is_none();
            return match path {
                [_] => (Some(own), None),
                [_, name] => {
                    let item = self
                        .variant(t, d, name)
                        .or_else(|| inherent.then(|| self.inherent(t, d, name)).flatten())
                        .map(|member| at(t, member));
                    (item, Some(own))
                }
                _ => (None, None),
            };
        }
        let owner = prefix.and_then(|r| self.decl_of_ref(t, r));
        let prefix = owner.map(|(c, d)| at(c, ItemRef::Decl(d)));
        if let Some(item) = self.item_of_ref(t, full) {
            return (Some(item), prefix);
        }
        let (Some((c, d)), Some(name)) = (owner, path.last()) else {
            return (None, prefix);
        };
        let item = self
            .variant(c, d, name)
            .or_else(|| self.inherent(c, d, name))
            .map(|member| at(c, member));
        (item, prefix)
    }

    /// Returns the inherent function or constant named `name` of
    /// declaration `d` of target `t`. Members that share a name differ in
    /// their `cfg`s, and the first by `cfg` lines wins, as for values; two
    /// with the same `cfg`s are no single member.
    fn inherent(&self, t: usize, d: DeclId, name: &str) -> Option<ItemRef> {
        let krate = &self.krates[t];
        let mut found: Vec<(&[String], ItemRef)> = Vec::new();
        for &i in &self.impls_of[t][d] {
            if krate.impls[i].trait_.is_some() {
                continue;
            }
            for (k, member) in krate.impls[i].members.iter().enumerate() {
                let callable = matches!(member.kind, MemberKind::Fn(_) | MemberKind::Const { .. });
                if callable && unraw(&member.name) == name {
                    found.push((&member.meta.cfgs, ItemRef::Inherent(i, k)));
                }
            }
        }
        if found.len() <= 1 {
            return found.first().map(|&(_, item)| item);
        }
        let mut keyed: Vec<(String, ItemRef)> = found
            .into_iter()
            .map(|(cfgs, item)| (cfgs.join(" "), item))
            .collect();
        keyed.sort();
        let distinct = keyed.windows(2).all(|w| w[0].0 != w[1].0);
        keyed.first().filter(|_| distinct).map(|&(_, item)| item)
    }

    /// Returns the variant named `name` of declaration `d` of target `t`,
    /// when the declaration is an enum.
    fn variant(&self, t: usize, d: DeclId, name: &str) -> Option<ItemRef> {
        let Shape::Enum(variants) = &self.krates[t].decls[d].shape else {
            return None;
        };
        variants
            .iter()
            .position(|v| unraw(&v.name) == name)
            .map(|k| ItemRef::Variant(d, k))
    }

    /// Returns the item a reference of target `t` reaches: a declaration or
    /// value of its own crate, or of another crate through `link` or the
    /// analysis map.
    pub(crate) fn item_of_ref(&self, t: usize, r: RefId) -> Option<ItemId> {
        let reference = self.krates.get(t)?.refs.get(r)?;
        if let Some(d) = reference.decl() {
            return Some(ItemId::decl(t, d));
        }
        if let Some(at) = reference.value() {
            return Some(ItemId {
                target: t,
                item: ItemRef::Value(at),
            });
        }
        let cross = reference
            .foreign
            .or_else(|| self.cross[t].get(&r).copied())?;
        let item = match cross.reach {
            Reach::Decl(d) => ItemRef::Decl(d),
            Reach::Value(at) => ItemRef::Value(at),
        };
        Some(ItemId {
            target: cross.krate,
            item,
        })
    }

    /// Returns the declaration a reference of target `t` reaches, with the
    /// target that declares it.
    pub(crate) fn decl_of_ref(&self, t: usize, r: RefId) -> Option<(usize, DeclId)> {
        let found = self.item_of_ref(t, r)?;
        let ItemRef::Decl(d) = found.item else {
            return None;
        };
        Some((found.target, d))
    }

    /// Returns the edges out of a body of target `t`: its calls, struct
    /// literals, and patterns.
    pub(crate) fn edges_from(&self, t: usize, body: BodyId) -> &[Edge] {
        let start = self
            .edges
            .partition_point(|e| (e.target, e.body) < (t, body));
        let end = self
            .edges
            .partition_point(|e| (e.target, e.body) <= (t, body));
        &self.edges[start..end]
    }

    /// Returns the edges into an item: every body path that reaches it.
    pub(crate) fn edges_to(&self, item: ItemId) -> impl Iterator<Item = &Edge> {
        self.edges_in
            .get(&item)
            .into_iter()
            .flatten()
            .map(|&e| &self.edges[e])
    }

    /// Gathers every observed use, sorted by item, then by where it is.
    fn observe(&self) -> Vec<Use> {
        let mut out = Vec::new();
        for (t, krate) in self.krates.iter().enumerate() {
            let mut origins: Vec<Option<UseKind>> = krate
                .refs
                .iter()
                .map(|r| {
                    Some(if r.comment {
                        UseKind::Doc
                    } else {
                        UseKind::Signature
                    })
                })
                .collect();
            let mut mark = |r: RefId, kind: Option<UseKind>| {
                if let Some(slot) = origins.get_mut(r) {
                    *slot = kind;
                }
            };
            for facts in krate.bodies.iter().map(|b| &b.facts) {
                let calls = facts.calls.iter().map(|c| (c.full_ref, c.prefix_ref));
                let paths = facts.constructs.iter().chain(&facts.patterns);
                for (full, prefix) in calls.chain(paths.map(|p| (p.full_ref, p.prefix_ref))) {
                    mark(full, None);
                    if let Some(prefix) = prefix {
                        mark(prefix, None);
                    }
                }
            }
            for name in &krate.body_names {
                mark(name.name, Some(UseKind::Body));
            }
            for path in &krate.attr_paths {
                mark(path.path_ref, Some(UseKind::Attr));
            }
            for &r in krate.decls.iter().flat_map(|d| &d.derive_refs) {
                mark(r, Some(UseKind::Derive));
            }
            for item in krate.modules.iter().flat_map(|m| &m.items) {
                if let ItemKind::Reexport { text, .. } = &item.kind {
                    for r in text.refs() {
                        mark(r, Some(UseKind::Reexport));
                    }
                }
            }
            for (i, item) in krate.impls.iter().enumerate() {
                for r in (item.trait_members.iter())
                    .filter_map(|m| m.kind.refs())
                    .flatten()
                {
                    mark(r, Some(UseKind::Signature));
                }
                if self.attached[t][i].is_some() {
                    for r in item.self_text.refs() {
                        mark(r, None);
                    }
                }
            }
            for (r, kind) in origins.into_iter().enumerate() {
                let (Some(kind), Some(item)) = (kind, self.item_of_ref(t, r)) else {
                    continue;
                };
                let module = krate.refs[r].module;
                out.push(Use {
                    item,
                    source: self.census.tree_source(t, krate.modules[module].file),
                    module: Some(module),
                    context: Context::Production,
                    kind,
                });
            }
        }
        for (e, edge) in self.edges.iter().enumerate() {
            let body = &self.krates[edge.target].bodies[edge.body];
            let source = self.census.tree_source(edge.target, body.loc.file);
            let module = self.module_at(edge.target, body.loc.file, body.start);
            let found = [
                (edge.item, UseKind::Path(e)),
                (edge.prefix, UseKind::Qualifier(e)),
            ];
            for (item, kind) in found
                .into_iter()
                .filter_map(|(item, kind)| Some((item?, kind)))
            {
                out.push(Use {
                    item,
                    source,
                    module,
                    context: Context::Production,
                    kind,
                });
            }
        }
        let index = Qualified::new(self);
        for (h, hit) in self.census.paths.iter().enumerate() {
            if let Some(item) = index.unique(self, hit) {
                out.push(Use {
                    item,
                    source: hit.source,
                    module: hit.module,
                    context: hit.context,
                    kind: UseKind::Qualified(h),
                });
            }
        }
        out.sort();
        out
    }

    /// Returns the observed uses of an item, sorted by where they are.
    pub(crate) fn uses_of(&self, item: ItemId) -> &[Use] {
        let start = self.uses.partition_point(|u| u.item < item);
        let end = self.uses.partition_point(|u| u.item <= item);
        &self.uses[start..end]
    }

    /// Returns where an item's observed uses are: in which packages,
    /// targets, modules, sources, and contexts.
    pub(crate) fn observed(&self, item: ItemId) -> Observed {
        let mut seen = Observed::default();
        for found in self.uses_of(item) {
            let source = &self.census.sources[found.source];
            seen.packages.insert(source.package);
            if let Some(t) = source.target {
                seen.targets.insert(t);
                if let Some(m) = found.module {
                    seen.modules.insert((t, m));
                }
            }
            seen.sources.insert(found.source);
            seen.contexts.insert(found.context);
        }
        seen
    }

    /// Checks the view's invariants.
    ///
    /// # Errors
    /// Returns a message that names the first invariant that fails.
    pub(crate) fn validate(&self) -> Result<(), String> {
        self.check_targets()?;
        self.check_items()?;
        self.check_edges()?;
        self.check_census()?;
        self.check_uses()
    }

    /// Checks the per-target tables, each target's package and dependency
    /// map, and the files each package and target reads.
    fn check_targets(&self) -> Result<(), String> {
        let n = self.krates.len();
        let lens = [
            self.targets.len(),
            self.analysis_deps.len(),
            self.cross.len(),
            self.attached.len(),
            self.impls_of.len(),
            self.body_items.len(),
            self.item_bodies.len(),
            self.scopes.len(),
            self.summaries.len(),
            self.surfaces.len(),
            self.accesses.len(),
            self.graph.len(),
            self.crate_graph.len(),
            self.spellings.len(),
            self.census.tree.len(),
        ];
        if lens.iter().any(|&len| len != n) {
            return Err("a table of the targets does not have one entry per target".to_owned());
        }
        let mut stems = BTreeSet::new();
        for (t, info) in self.targets.iter().enumerate() {
            if info.package >= self.packages.len()
                || info.crate_name.is_empty()
                || !stems.insert(info.stem.as_str())
            {
                return Err(format!(
                    "target {} has no package, no crate name, or a repeated stem",
                    info.stem
                ));
            }
            for (name, &lib) in &self.analysis_deps[t] {
                let library = lib != t
                    && self
                        .targets
                        .get(lib)
                        .is_some_and(|l| l.kind == TargetKind::Lib);
                let own = info.deps.get(name) == Some(&lib);
                let sibling = info.kind == TargetKind::Bin
                    && self
                        .targets
                        .get(lib)
                        .is_some_and(|l| l.package == info.package && l.crate_name == *name);
                if !library || !(own || sibling) {
                    return Err(format!("target {} may not name {name}", info.stem));
                }
            }
            let kept = info
                .deps
                .keys()
                .all(|name| self.analysis_deps[t].contains_key(name));
            let loaded = info.files.iter().all(|extra| {
                extra.context == Context::Test && self.krates[t].test_files.contains(&extra.rel)
            });
            if !kept || !loaded {
                return Err(format!(
                    "target {} lost a dependency or reads a stray file",
                    info.stem
                ));
            }
        }
        for (p, package) in self.packages.iter().enumerate() {
            let libs = (self.targets.iter())
                .filter(|t| t.package == p && t.kind == TargetKind::Lib)
                .count();
            if libs > 1 {
                return Err(format!("package {p} has more than one library"));
            }
            let facts = &package.facts;
            let roots = (facts.tests.iter().chain(&facts.benches))
                .chain(&facts.examples)
                .chain(&facts.build);
            let outside = package.files.iter().all(|extra| {
                !matches!(extra.context, Context::Production | Context::Doctest)
                    && !extra.rel.contains('\\')
            });
            for root in roots {
                if !outside || !package.files.iter().any(|extra| extra.rel == *root) {
                    return Err(format!(
                        "package {p} does not read its root {root} as a root"
                    ));
                }
            }
        }
        Ok(())
    }

    /// Checks the logical attachment, each declaration's members, each
    /// body's item, the module scopes, and each target's summaries, surface,
    /// and spellings.
    fn check_items(&self) -> Result<(), String> {
        for (t, krate) in self.krates.iter().enumerate() {
            let attached = &self.attached[t];
            let sized = attached.len() == krate.impls.len()
                && self.impls_of[t].len() == krate.decls.len()
                && self.body_items[t].len() == krate.bodies.len()
                && self.scopes[t].len() == krate.files.len();
            let placed: usize = self.impls_of[t].iter().map(Vec::len).sum();
            if !sized || placed != attached.iter().flatten().count() {
                return Err(format!(
                    "the item tables of {} do not fit its crate",
                    krate.name
                ));
            }
            for (d, impls) in self.impls_of[t].iter().enumerate() {
                let decl = &krate.decls[d];
                let typed = matches!(
                    decl.kind,
                    DeclKind::Struct | DeclKind::Enum | DeclKind::Union
                );
                let belong = impls.windows(2).all(|w| w[0] < w[1])
                    && impls.iter().all(|&i| attached.get(i) == Some(&Some(d)))
                    && (impls.is_empty() || typed);
                let expected = decl.members.len()
                    + impls
                        .iter()
                        .map(|&i| krate.impls[i].members.len() + krate.impls[i].trait_members.len())
                        .sum::<usize>();
                let mut members = 0;
                for (item, member) in self.members(t, d) {
                    members += 1;
                    if !self.member(t, item).is_some_and(|m| ptr::eq(m, member)) {
                        return Err(format!("a member of {} is out of place", decl.name));
                    }
                }
                if !belong || members != expected {
                    return Err(format!("the impls of {} do not belong to it", decl.name));
                }
            }
            for (b, item) in self.body_items[t].iter().enumerate() {
                let body = &krate.bodies[b];
                let Some(item) = *item else {
                    if body.kind != BodyKind::AnonConst {
                        return Err(format!("body {b} of {} belongs to no item", krate.name));
                    }
                    continue;
                };
                let fits = matches!(
                    (item, body.kind),
                    (
                        ItemRef::Value(_),
                        BodyKind::Fn | BodyKind::Const | BodyKind::Static
                    ) | (
                        ItemRef::Inherent(..),
                        BodyKind::Method | BodyKind::AssocConst
                    ) | (
                        ItemRef::TraitImpl(..),
                        BodyKind::TraitImplMethod | BodyKind::AssocConst
                    ) | (
                        ItemRef::Own(..),
                        BodyKind::TraitDefault | BodyKind::AssocConst
                    ) | (ItemRef::Variant(..), BodyKind::Discriminant)
                );
                let id = ItemId { target: t, item };
                let owner = match &body.owner {
                    Owner::Impl(_, name) | Owner::Trait(_, name) | Owner::Variant(_, name) => {
                        Some(name)
                    }
                    Owner::Item(_) | Owner::Anon(_) => None,
                };
                let named = self
                    .name(id)
                    .is_some_and(|name| owner.is_none_or(|own| own == name));
                let held = self.loc(id).is_some_and(|loc| loc.file == body.loc.file);
                if !fits || !named || !held || self.body_of(id) != Some(b) {
                    return Err(format!("body {b} of {} has the wrong item", krate.name));
                }
            }
            for (f, modules) in self.scopes[t].iter().enumerate() {
                let origin = krate.files[f].origin.as_ref().map(|origin| origin.module);
                for (range, m) in modules {
                    let home = |module: &Module| module.file == f || origin == Some(*m);
                    let fits = krate.modules.get(*m).is_some_and(home)
                        && range.end <= krate.files[f].text.len()
                        && self.module_at(t, f, range.start) == Some(*m);
                    if !fits {
                        return Err(format!("module {m} of {} is out of its file", krate.name));
                    }
                }
            }
            for (&item, text) in &self.summaries[t] {
                let id = ItemId { target: t, item };
                let doc = self.meta(id).and_then(|meta| meta.raw_doc.as_deref());
                let fits = matches!(item, ItemRef::Decl(_) | ItemRef::Value(_))
                    && self.summary(id) == Some(text.as_str())
                    && doc.is_some_and(|doc| doc.contains(text.as_str()))
                    && text.trim() == text
                    && !text.is_empty()
                    && !text.contains("\n\n");
                if !fits {
                    return Err(format!(
                        "a summary of {} is not its doc's first paragraph",
                        krate.name
                    ));
                }
            }
            if self.targets[t].kind == TargetKind::Lib {
                let accesses = &self.accesses[t];
                let named: BTreeSet<ItemRef> = (self.surfaces[t].iter())
                    .filter_map(|entry| match entry.kind {
                        surface::Kind::Module(m) => Some(ItemRef::Module(m)),
                        surface::Kind::Decl(d) => Some(ItemRef::Decl(d)),
                        surface::Kind::Function(at) | surface::Kind::Value(at) => {
                            Some(ItemRef::Value(at))
                        }
                        surface::Kind::Macro(_)
                        | surface::Kind::Cross(..)
                        | surface::Kind::Unlinked(_) => None,
                    })
                    .collect();
                let world = |access: Access| access == Access::World;
                let mut open: BTreeSet<ItemRef> = (1..krate.modules.len())
                    .filter(|&m| world(accesses.modules[m]))
                    .map(ItemRef::Module)
                    .collect();
                open.extend(
                    (0..krate.decls.len())
                        .filter(|&d| world(accesses.decls[d]))
                        .map(ItemRef::Decl),
                );
                for (m, module) in krate.modules.iter().enumerate() {
                    for (k, item) in module.items.iter().enumerate() {
                        let at = ValueRef { module: m, item: k };
                        if is_value(&item.kind) && world(accesses.value(at)) {
                            open.insert(ItemRef::Value(at));
                        }
                    }
                }
                if let Some(item) = named.symmetric_difference(&open).next() {
                    return Err(format!(
                        "the surface of {} and its accesses disagree on {item:?}",
                        krate.name
                    ));
                }
                if open
                    .iter()
                    .any(|&item| !self.on_surface(ItemId { target: t, item }))
                {
                    return Err(format!(
                        "an item anywhere in {} is not on its surface",
                        krate.name
                    ));
                }
            } else if !self.surfaces[t].is_empty() {
                return Err(format!("{} has a surface but is no library", krate.name));
            }
            for entry in &self.spellings[t] {
                let sound = entry.spellings.len() > 1
                    && entry.spellings.iter().all(|s| {
                        s.count > 0 && s.locs.iter().all(|loc| loc.file < krate.files.len())
                    });
                if !sound {
                    return Err(format!(
                        "the spelling of {} in {} is malformed",
                        entry.item, krate.name
                    ));
                }
            }
        }
        Ok(())
    }

    /// Checks that each body has one edge per path, in order, each fitting
    /// its fact, and that the cross references and the index of edges by
    /// item agree with the edges.
    fn check_edges(&self) -> Result<(), String> {
        let rank = |kind: PathKind| match kind {
            PathKind::Call(_) => 0,
            PathKind::Construct => 1,
            PathKind::Pattern => 2,
        };
        let key = |e: &Edge| (e.target, e.body, rank(e.kind), e.fact);
        if !self.edges.windows(2).all(|w| key(&w[0]) < key(&w[1])) {
            return Err("the edges are not in target, body, kind, and source order".to_owned());
        }
        for (t, krate) in self.krates.iter().enumerate() {
            for (b, body) in krate.bodies.iter().enumerate() {
                let facts = &body.facts;
                let edges = self.edges_from(t, b);
                if edges.len() != facts.calls.len() + facts.constructs.len() + facts.patterns.len()
                {
                    return Err(format!(
                        "body {b} of {} has not one edge per path",
                        krate.name
                    ));
                }
                for edge in edges {
                    let fits = match edge.kind {
                        PathKind::Call(role) => {
                            facts.calls.get(edge.fact).is_some_and(|c| c.role == role)
                        }
                        PathKind::Construct => edge.fact < facts.constructs.len(),
                        PathKind::Pattern => edge.fact < facts.patterns.len(),
                    };
                    let exists = edge.item.is_none_or(|item| self.name(item).is_some());
                    let prefixed = edge.prefix.is_none_or(|p| {
                        matches!(p.item, ItemRef::Decl(_)) && self.name(p).is_some()
                    });
                    if !(fits && exists && prefixed) {
                        return Err(format!(
                            "an edge of body {b} of {} is malformed",
                            krate.name
                        ));
                    }
                }
            }
            for (&r, cross) in &self.cross[t] {
                let open = krate.refs.get(r).is_some_and(|r| {
                    r.decl().is_none() && r.value().is_none() && r.foreign.is_none()
                });
                let reached = self
                    .item_of_ref(t, r)
                    .is_some_and(|item| self.name(item).is_some());
                let decl =
                    self.decl_of_ref(t, r).is_some() == matches!(cross.reach, Reach::Decl(_));
                if !open || !reached || !decl || cross.krate == t {
                    return Err(format!("reference {r} of {} crosses wrongly", krate.name));
                }
            }
        }
        let mut indexed = 0;
        for (&item, list) in &self.edges_in {
            let fits = list.windows(2).all(|w| w[0] < w[1])
                && list.iter().all(|&e| {
                    self.edges
                        .get(e)
                        .is_some_and(|edge| edge.item == Some(item))
                })
                && self.edges_to(item).count() == list.len();
            if !fits {
                return Err("the edges into an item are not indexed in order".to_owned());
            }
            indexed += list.len();
        }
        if indexed != self.edges.iter().filter(|e| e.item.is_some()).count() {
            return Err("an edge that reaches an item is not indexed".to_owned());
        }
        Ok(())
    }

    /// Checks the census: its sources, every hit, the declarations, and the
    /// qualified paths and their indexes.
    fn check_census(&self) -> Result<(), String> {
        let census = &self.census;
        for (t, krate) in self.krates.iter().enumerate() {
            for (f, file) in krate.files.iter().enumerate() {
                let source = census.sources.get(census.tree_source(t, f));
                let fits = source.is_some_and(|s| {
                    s.target == Some(t)
                        && s.file == Some(f)
                        && s.rel == file.rel
                        && s.context == Context::Production
                        && s.package == self.targets[t].package
                });
                if !fits {
                    return Err(format!("{} of {} has no tree source", file.rel, krate.name));
                }
            }
        }
        for source in &census.sources {
            let target = source.target.is_none_or(|t| {
                self.targets
                    .get(t)
                    .is_some_and(|info| info.package == source.package)
            });
            let file = source.file.is_none_or(|f| {
                (source.target).is_some_and(|t| {
                    self.krates[t]
                        .files
                        .get(f)
                        .is_some_and(|file| file.rel == source.rel)
                })
            });
            let placed = match source.context {
                Context::Production | Context::Doctest => source.file.is_some(),
                Context::Test | Context::Bench | Context::Example | Context::Build => {
                    source.file.is_none()
                }
            };
            if !(target && file && placed && source.line > 0) {
                return Err(format!("source {} is out of place", source.rel));
            }
        }
        for (name, hits) in &census.tokens {
            let ordered = hits.windows(2).all(|w| {
                (w[0].source, w[0].context, w[0].form, w[0].in_macro)
                    < (w[1].source, w[1].context, w[1].form, w[1].in_macro)
            });
            let placed = hits.iter().all(|hit| {
                hit.count > 0
                    && census
                        .sources
                        .get(hit.source)
                        .is_some_and(|s| counted(hit.context, s))
            });
            let count = census.count(name);
            let short = census.fully_read() && count.total() < count.declared;
            if name.is_empty() || !ordered || !placed || short {
                return Err(format!(
                    "the hits of {name} are malformed or miss a declaration"
                ));
            }
        }
        for (name, &declared) in &census.declarations {
            let unseen = census.fully_read() && !census.tokens.contains_key(name);
            if name.is_empty() || declared == 0 || census.declared(name) != declared || unseen {
                return Err(format!("the census misses declarations of {name}"));
            }
        }
        if !census.paths.windows(2).all(|w| w[0] <= w[1]) {
            return Err("the qualified paths are not sorted".to_owned());
        }
        for path in &census.paths {
            let Some(source) = census.sources.get(path.source) else {
                return Err("a qualified path has no source".to_owned());
            };
            let first = path.segments.first().map_or("", String::as_str);
            let hits = census.token_hits(first);
            let from = hits.partition_point(|hit| hit.source < path.source);
            let named = is_keyword(first)
                || hits[from..]
                    .iter()
                    .take_while(|hit| hit.source == path.source)
                    .any(|hit| hit.context == path.context && hit.in_macro == path.in_macro);
            let module = path.module.is_none_or(|m| {
                let held = |t: usize, f: usize| {
                    self.krates[t]
                        .modules
                        .get(m)
                        .is_some_and(|module| module.file == f)
                };
                source.context == Context::Production
                    && source
                        .target
                        .zip(source.file)
                        .is_some_and(|(t, f)| held(t, f))
            });
            let segments = path.segments.len() > 1
                && path
                    .segments
                    .iter()
                    .all(|s| !s.is_empty() && !s.starts_with("r#"));
            if !(named
                && module
                && segments
                && counted(path.context, source)
                && path.line >= source.line)
            {
                return Err(format!(
                    "the qualified path {} is malformed",
                    path.segments.join("::")
                ));
            }
        }
        for (index, last) in [(&census.by_last, true), (&census.by_first, false)] {
            let mut total = 0;
            for (name, list) in index {
                let segment = |p: usize| {
                    let segments = &census.paths[p].segments;
                    if last {
                        segments.last()
                    } else {
                        segments.first()
                    }
                };
                let found = if last {
                    census.paths_ending(name).count()
                } else {
                    census.paths_starting(name).count()
                };
                let fits = list.windows(2).all(|w| w[0] < w[1])
                    && list
                        .iter()
                        .all(|&p| p < census.paths.len() && segment(p) == Some(name))
                    && found == list.len();
                if !fits {
                    return Err(format!("the path index of {name} is malformed"));
                }
                total += list.len();
            }
            if total != census.paths.len() {
                return Err("a qualified path is not indexed".to_owned());
            }
        }
        Ok(())
    }

    /// Checks that the uses are sorted, that each used item exists and is
    /// found the same way by every query, and that each use fits its kind.
    fn check_uses(&self) -> Result<(), String> {
        if !self.uses.windows(2).all(|w| w[0] <= w[1]) {
            return Err("the observed uses are not sorted".to_owned());
        }
        let count = |kind: fn(&UseKind) -> bool| self.uses.iter().filter(|u| kind(&u.kind)).count();
        let reached = self.edges.iter().filter(|e| e.item.is_some()).count();
        let prefixed = self.edges.iter().filter(|e| e.prefix.is_some()).count();
        if count(|k| matches!(k, UseKind::Path(_))) != reached
            || count(|k| matches!(k, UseKind::Qualifier(_))) != prefixed
        {
            return Err("an edge is not one use of what it reaches and names".to_owned());
        }
        let mut start = 0;
        while let Some(first) = self.uses.get(start) {
            let item = first.item;
            let uses = self.uses_of(item);
            let name = self.name(item).ok_or("a used item does not exist")?;
            let path = self.path(item);
            let found = self.loc(item).is_some()
                && self.vis(item).is_some()
                && (path.last().map(String::as_str) == Some(name)
                    || item.item == ItemRef::Module(0));
            if !found || uses.is_empty() {
                return Err(format!(
                    "{} is not found the same way by every query",
                    path.join("::")
                ));
            }
            let lexical = uses.iter().any(|u| matches!(u.kind, UseKind::Qualified(_)));
            let count = (lexical.then(|| self.name_count(item)))
                .flatten()
                .unwrap_or_default();
            let raw_stripped = unraw(name);
            for u in uses {
                let source = self
                    .census
                    .sources
                    .get(u.source)
                    .ok_or("a use has no source")?;
                let fits = match u.kind {
                    UseKind::Path(e) => self
                        .edges
                        .get(e)
                        .is_some_and(|edge| edge.item == Some(item)),
                    UseKind::Qualifier(e) => self
                        .edges
                        .get(e)
                        .is_some_and(|edge| edge.prefix == Some(item)),
                    UseKind::Qualified(h) => self.census.paths.get(h).is_some_and(|hit| {
                        hit.source == u.source
                            && hit.context == u.context
                            && hit.module == u.module
                            && hit.segments.last().map(String::as_str) == Some(raw_stripped)
                            && !count.by_place.is_empty()
                    }),
                    UseKind::Signature
                    | UseKind::Body
                    | UseKind::Doc
                    | UseKind::Reexport
                    | UseKind::Derive
                    | UseKind::Attr => {
                        u.context == Context::Production
                            && u.module.is_some()
                            && source.file.is_some()
                    }
                };
                if !fits {
                    return Err(format!(
                        "a use of {} does not fit its kind",
                        path.join("::")
                    ));
                }
            }
            let observed = self.observed(item);
            let consistent = !observed.contexts.is_empty()
                && observed.sources.len() <= uses.len()
                && observed
                    .modules
                    .iter()
                    .all(|(t, _)| observed.targets.contains(t))
                && (observed.targets.iter())
                    .all(|&t| observed.packages.contains(&self.targets[t].package));
            if !consistent {
                return Err(format!(
                    "the observed places of {} disagree",
                    path.join("::")
                ));
            }
            start += uses.len();
        }
        Ok(())
    }
}

/// Gathers what analysis reads beside the crates: each target's identity,
/// its dependency map from `deps`, and the files its test-only `mod` items
/// load, and each package's manifest facts and the files of its tests,
/// benches, examples, and build script. `targets` lists the run's targets
/// in order, each with the index of its package in `chosen`.
pub(crate) fn inputs(
    chosen: &Chosen,
    targets: &[(usize, &Target)],
    krates: &[Crate],
    deps: Vec<BTreeMap<String, usize>>,
) -> (Vec<TargetInfo>, Vec<PackageInfo>) {
    let packages: Vec<PackageInfo> = chosen
        .packages
        .iter()
        .map(|package| PackageInfo {
            facts: package.facts.clone(),
            files: package_files(&package.input.dir, &package.facts),
        })
        .collect();
    let mut infos = Vec::with_capacity(targets.len());
    for ((&(p, target), krate), deps) in targets.iter().zip(krates).zip(deps) {
        let dir = &chosen.packages[p].input.dir;
        infos.push(TargetInfo {
            package: p,
            stem: target.stem.clone(),
            kind: target.kind,
            crate_name: target.crate_name.clone(),
            deps,
            files: krate
                .test_files
                .iter()
                .map(|rel| read(dir, rel, Context::Test))
                .collect(),
        });
    }
    (infos, packages)
}

/// Returns the index of the first target of `package` that is a library.
pub(crate) fn library_of(targets: &[TargetInfo], package: usize) -> Option<usize> {
    targets
        .iter()
        .position(|t| t.package == package && t.kind == TargetKind::Lib)
}

/// Returns the innermost of a file's modules whose bytes hold `offset`.
pub(crate) fn innermost(modules: &[(Range<usize>, ModId)], offset: usize) -> Option<ModId> {
    modules
        .iter()
        .rev()
        .find(|(range, _)| range.contains(&offset))
        .map(|(_, m)| *m)
}

/// Tells whether a module item is a value: a function, constant, static,
/// or extern item.
pub(crate) fn is_value(kind: &ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::Fn(_)
            | ItemKind::Const { .. }
            | ItemKind::Static { .. }
            | ItemKind::Foreign { .. }
    )
}

/// Removes a raw identifier's `r#` prefix without allocating.
fn unraw(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// Reads the module tree of each test, bench, example, and build script
/// root of a package, each file once per context. A root that cannot be
/// read is kept without text.
fn package_files(dir: &Path, facts: &ManifestFacts) -> Vec<Extra> {
    let roots = (facts.tests.iter().map(|r| (r, Context::Test)))
        .chain(facts.benches.iter().map(|r| (r, Context::Bench)))
        .chain(facts.examples.iter().map(|r| (r, Context::Example)))
        .chain(facts.build.iter().map(|r| (r, Context::Build)));
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (root, context) in roots {
        let alone = read(dir, root, context);
        if alone
            .text
            .as_deref()
            .is_some_and(|text| !may_load_modules(text))
        {
            if seen.insert((root.clone(), context)) {
                out.push(alone);
            }
            continue;
        }
        let Ok(tree) = modtree::walk(dir, root) else {
            if seen.insert((root.clone(), context)) {
                out.push(Extra {
                    rel: root.clone(),
                    context,
                    text: None,
                });
            }
            continue;
        };
        for file in tree.files {
            if seen.insert((file.rel.clone(), context)) {
                out.push(Extra {
                    rel: file.rel,
                    context,
                    text: Some(file.text),
                });
            }
        }
        for rel in &tree.test_files {
            if seen.insert((rel.clone(), context)) {
                out.push(read(dir, rel, context));
            }
        }
    }
    out
}

/// Tells whether a text may load other files: it holds the word `mod`
/// with whitespace after it. A root that does not is a tree of one file,
/// which needs no parse.
fn may_load_modules(text: &str) -> bool {
    text.match_indices("mod").any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + 3..].chars().next();
        before.is_none_or(|c| !c.is_alphanumeric() && c != '_')
            && after.is_some_and(char::is_whitespace)
    })
}

/// Reads one crate-relative file, normalized as source files are.
fn read(dir: &Path, rel: &str, context: Context) -> Extra {
    let text = fs::read_to_string(dir.join(rel))
        .ok()
        .map(|raw| SourceFile::new(String::new(), &raw).text);
    Extra {
        rel: rel.to_owned(),
        context,
        text,
    }
}

/// Returns, for each declaration, the impls that belong to it, ascending.
fn impls_by_decl(krate: &Crate, attached: &[Option<DeclId>]) -> Vec<Vec<usize>> {
    let mut out = vec![Vec::new(); krate.decls.len()];
    for (i, decl) in attached.iter().enumerate() {
        if let Some(d) = decl {
            out[*d].push(i);
        }
    }
    out
}

/// Returns, for each body of a crate, the item it belongs to; `None` for an
/// anonymous `const _`. Members that share a name under different `cfg`s
/// are told apart by place: a body belongs to the last member of its name
/// and kind that starts on or before the body's line.
fn body_items(krate: &Crate) -> Vec<Option<ItemRef>> {
    krate
        .bodies
        .iter()
        .map(|body| body_item(krate, body))
        .collect()
}

fn body_item(krate: &Crate, body: &Body) -> Option<ItemRef> {
    let consts = body.kind == BodyKind::AssocConst;
    let last = |members: &[Member], name: &str| {
        members
            .iter()
            .enumerate()
            .rev()
            .find(|(_, m)| {
                let kind = if consts {
                    matches!(m.kind, MemberKind::Const { .. })
                } else {
                    matches!(m.kind, MemberKind::Fn(_))
                };
                kind && m.name == name && m.loc.line <= body.loc.line
            })
            .map(|(k, _)| k)
    };
    match &body.owner {
        Owner::Item(at) => Some(ItemRef::Value(*at)),
        Owner::Anon(_) => None,
        Owner::Impl(i, name) => {
            let item = krate.impls.get(*i)?;
            if item.trait_.is_some() {
                last(&item.trait_members, name).map(|k| ItemRef::TraitImpl(*i, k))
            } else {
                last(&item.members, name).map(|k| ItemRef::Inherent(*i, k))
            }
        }
        Owner::Trait(d, name) => {
            last(&krate.decls.get(*d)?.members, name).map(|k| ItemRef::Own(*d, k))
        }
        Owner::Variant(d, name) => match &krate.decls.get(*d)?.shape {
            Shape::Enum(variants) => variants
                .iter()
                .enumerate()
                .rev()
                .find(|(_, v)| v.name == *name && v.loc.line <= body.loc.line)
                .map(|(k, _)| ItemRef::Variant(*d, k)),
            Shape::Named
            | Shape::Tuple(_)
            | Shape::Unit
            | Shape::Trait { .. }
            | Shape::Alias(_) => None,
        },
    }
}

/// Returns the body of each item that has one; the first body wins.
fn bodies_by_item(items: &[Option<ItemRef>]) -> BTreeMap<ItemRef, BodyId> {
    let mut out = BTreeMap::new();
    for (b, item) in items.iter().enumerate() {
        if let Some(item) = item {
            out.entry(*item).or_insert(b);
        }
    }
    out
}

/// Returns, for each file of a crate, the modules it holds with their
/// bytes; an outer module comes before the modules inside it, and a
/// virtual file is all its invoking module's.
fn scopes(krate: &Crate) -> Scopes {
    let mut out: Scopes = vec![Vec::new(); krate.files.len()];
    for (m, module) in krate.modules.iter().enumerate() {
        if !module.scope.is_empty() {
            out[module.file].push((module.scope.clone(), m));
        }
    }
    for (f, file) in krate.files.iter().enumerate() {
        if let (Some(origin), false) = (&file.origin, file.text.is_empty()) {
            out[f].push((0..file.text.len(), origin.module));
        }
    }
    for list in &mut out {
        list.sort_by_key(|(range, m)| (range.start, Reverse(range.end), *m));
    }
    out
}

/// Returns the summary of each declaration and module value whose raw doc
/// text has one.
fn summaries(krate: &Crate) -> BTreeMap<ItemRef, String> {
    let decls = krate
        .decls
        .iter()
        .enumerate()
        .map(|(d, decl)| (ItemRef::Decl(d), &decl.meta.raw_doc));
    let values = krate.modules.iter().enumerate().flat_map(|(m, module)| {
        module
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| is_value(&item.kind))
            .map(move |(k, item)| {
                let at = ValueRef { module: m, item: k };
                (ItemRef::Value(at), &item.meta.raw_doc)
            })
    });
    decls
        .chain(values)
        .filter_map(|(item, doc)| Some((item, summary(doc.as_deref()?)?)))
        .collect()
}

/// Returns each target's dependency map for analysis: the map name
/// resolution used, and for a binary also its package's library, under the
/// library's crate name unless the map already holds that name.
fn augmented(targets: &[TargetInfo]) -> Vec<BTreeMap<String, usize>> {
    targets
        .iter()
        .map(|info| {
            let mut deps = info.deps.clone();
            let lib = library_of(targets, info.package);
            if let (TargetKind::Bin, Some(lib)) = (info.kind, lib) {
                deps.entry(targets[lib].crate_name.clone()).or_insert(lib);
            }
            deps
        })
        .collect()
}

/// Returns, for each crate, the item in another crate that each reference
/// reaches through `deps`, kept only for a reference that reaches nothing
/// in its own crate or through `link`.
fn cross(krates: &[Crate], deps: &[BTreeMap<String, usize>]) -> Vec<BTreeMap<RefId, CrossRef>> {
    resolve::cross_refs(krates, deps)
        .into_iter()
        .zip(krates)
        .map(|(found, krate)| {
            found
                .into_iter()
                .zip(&krate.refs)
                .enumerate()
                .filter(|(_, (_, r))| {
                    r.decl().is_none() && r.value().is_none() && r.foreign.is_none()
                })
                .filter_map(|(r, (cross, _))| Some((r, cross?)))
                .collect()
        })
        .collect()
}

/// Tells whether a path can name a member: a function, constant, or type.
fn named(member: &Member) -> bool {
    matches!(
        member.kind,
        MemberKind::Fn(_) | MemberKind::Const { .. } | MemberKind::Type(_)
    )
}

/// Returns the single item yielded by `items`, or `None` when empty or ambiguous.
fn only_item(mut items: impl Iterator<Item = ItemId>) -> Option<ItemId> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

/// Tells whether a hit in `context` may be in `source`: a lexed source of
/// that context, or a test-only node of a module tree's file.
fn counted(context: Context, source: &Source) -> bool {
    source.scan == Scan::Lexed
        && (context == source.context
            || (source.context == Context::Production && context == Context::Test))
}

#[cfg(test)]
#[path = "analysis-tests.rs"]
pub(crate) mod tests;
