//! Effective visibility: how far each module, declaration, and module value
//! of a crate can be named from, through the modules around it and every
//! re-export that names it, and the stamps placed on shown nodes for HTML.

use std::borrow::Cow;

use crate::analysis::{AnalysisRun, ItemId, ItemRef, is_value};
use crate::model::{Crate, DeclId, DeclKind, ItemKind, ModId, Text, ValueRef, Vis};
use crate::surface::module_at;
use crate::typerefs::strip_raw;

/// How far one node reaches, stamped onto each shown node before attach.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    /// 0 for `pub`, otherwise 1 plus the depth of the module that the
    /// written visibility reaches, so wider visibilities sort first.
    pub(crate) rank: usize,
    /// The access in effect.
    pub(crate) eff: Access,
    /// The access in effect spelled from the node's own module, when it is
    /// less than the written visibility gives.
    pub(crate) reaches: Option<String>,
    /// Which inherent impl supplied this member, even after attachment.
    pub(crate) impl_id: Option<usize>,
}

impl Stamp {
    /// Returns the access a container's `reaches` note shows, if it shows
    /// one, which its nodes that reach as far leave unsaid.
    pub(crate) fn note(&self) -> Option<Access> {
        self.reaches.as_ref().map(|_| self.eff)
    }
}

/// The stamps of one crate's shown nodes, by the indexes collection gave.
pub(crate) struct Stamps {
    modules: Vec<Stamp>,
    decls: Vec<Stamp>,
    /// Each declaration's own members: fields and trait items.
    members: Vec<Vec<Stamp>>,
    /// Each impl's access and the stamps of its inherent members.
    impls: Vec<(ImplAccess, Vec<Stamp>)>,
    /// Each module's items.
    items: Vec<Vec<Stamp>>,
}

/// Returns the stamp of a node whose visibility `vis` is written in module
/// `m` and whose access in effect is `eff`.
fn stamp(krate: &Crate, vis: Vis, m: ModId, eff: Access) -> Stamp {
    let given = written(krate, vis, m);
    let rank = match given {
        Access::World => 0,
        Access::Within(w) => 1 + krate.modules[w].path.len(),
    };
    Stamp {
        rank,
        eff,
        reaches: (eff != given).then(|| spell(krate, eff, m).into_owned()),
        impl_id: None,
    }
}

/// Returns the stamps of target `t`'s nodes.
pub(crate) fn stamps(run: &AnalysisRun<'_>, t: usize) -> Stamps {
    let krate = &run.krates[t];
    let accesses = &run.accesses[t];
    let eff = |item: ItemRef| {
        run.access_of(ItemId { target: t, item })
            .unwrap_or(Access::World)
    };
    let modules = (krate.modules.iter().enumerate())
        .map(|(m, module)| {
            let parent = module.parent.unwrap_or(0);
            stamp(krate, module.vis, parent, accesses.modules[m])
        })
        .collect();
    let decls = (krate.decls.iter().enumerate())
        .map(|(d, decl)| stamp(krate, decl.vis, decl.module, accesses.decls[d]))
        .collect();
    let members = (krate.decls.iter().enumerate())
        .map(|(d, decl)| {
            (decl.members.iter().enumerate())
                .map(|(k, member)| stamp(krate, member.vis, decl.module, eff(ItemRef::Own(d, k))))
                .collect()
        })
        .collect();
    let impls = (krate.impls.iter().enumerate())
        .map(|(i, imp)| {
            let members = (imp.members.iter().enumerate())
                .map(|(k, member)| {
                    let reach = eff(ItemRef::Inherent(i, k));
                    Stamp {
                        impl_id: Some(i),
                        ..stamp(krate, member.vis, imp.module, reach)
                    }
                })
                .collect();
            (run.impl_access(t, i), members)
        })
        .collect();
    let items = (krate.modules.iter().enumerate())
        .map(|(m, module)| {
            (module.items.iter().enumerate())
                .map(|(k, item)| {
                    let at = ValueRef { module: m, item: k };
                    stamp(krate, item.vis, m, accesses.value(at))
                })
                .collect()
        })
        .collect();
    Stamps {
        modules,
        decls,
        members,
        impls,
        items,
    }
}

/// Writes each stamp onto its node, before attach.
pub(crate) fn apply_stamps(krate: &mut Crate, stamps: Stamps) {
    for (module, stamp) in krate.modules.iter_mut().zip(stamps.modules) {
        module.access = Some(stamp);
    }
    let decls = krate.decls.iter_mut().zip(stamps.decls);
    for ((decl, stamp), members) in decls.zip(stamps.members) {
        decl.meta.access = Some(stamp);
        for (member, stamp) in decl.members.iter_mut().zip(members) {
            member.meta.access = Some(stamp);
        }
    }
    for (imp, (access, members)) in krate.impls.iter_mut().zip(stamps.impls) {
        imp.access = Some(access);
        for (member, stamp) in imp.members.iter_mut().zip(members) {
            member.meta.access = Some(stamp);
        }
    }
    for (module, items) in krate.modules.iter_mut().zip(stamps.items) {
        for (item, stamp) in module.items.iter_mut().zip(items) {
            item.meta.access = Some(stamp);
        }
    }
}

/// Where a node can be named from: anywhere, or only inside one module and
/// the modules below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    /// Anywhere the crate can be named.
    World,
    /// Inside a module and the modules below it.
    Within(ModId),
}

/// The public report can label a private trait implemented by a public
/// type, but an impl for an inaccessible specialization never applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImplAccess {
    Public,
    PrivateTrait,
    PrivateType,
}

/// How far each node of one crate can be named from: the widest access
/// over its own path and every re-export that names it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Accesses {
    pub(crate) modules: Vec<Access>,
    pub(crate) decls: Vec<Access>,
    /// Each module value's access, by module and then by item index.
    pub(crate) values: Vec<Vec<Access>>,
}

impl Accesses {
    /// Returns a module value's access.
    pub(crate) fn value(&self, at: ValueRef) -> Access {
        self.values[at.module][at.item]
    }
}

/// Returns the access a visibility written in module `m` gives: `pub`
/// reaches anywhere, `pub(crate)` the crate, `pub(super)` the parent's
/// subtree, `pub(in path)` the named module's, and no keyword `m`'s own.
pub(crate) fn written(krate: &Crate, vis: Vis, m: ModId) -> Access {
    match vis {
        Vis::Public => Access::World,
        Vis::Crate => Access::Within(0),
        Vis::Super => Access::Within(krate.parent_module(m).unwrap_or(0)),
        Vis::In(target) => Access::Within(target),
        Vis::Private => Access::Within(m),
    }
}

/// Tells whether module `outer` is module `inner` or holds it.
pub(crate) fn encloses(krate: &Crate, outer: ModId, inner: ModId) -> bool {
    let mut at = Some(inner);
    while let Some(m) = at {
        if m == outer {
            return true;
        }
        at = krate.parent_module(m);
    }
    false
}

/// Tells whether access `outer` reaches everywhere access `inner` does.
pub(crate) fn covers(krate: &Crate, outer: Access, inner: Access) -> bool {
    match (outer, inner) {
        (Access::World, _) => true,
        (Access::Within(_), Access::World) => false,
        (Access::Within(a), Access::Within(b)) => encloses(krate, a, b),
    }
}

/// Returns `base` narrowed by a visibility written in module `m`, or
/// `None` when they share no module.
pub(crate) fn narrowed(krate: &Crate, base: Access, vis: Vis, m: ModId) -> Option<Access> {
    narrow(krate, base, written(krate, vis, m))
}

/// Returns the narrower of two accesses, or `None` when neither reaches
/// everywhere the other does.
fn narrow(krate: &Crate, a: Access, b: Access) -> Option<Access> {
    if covers(krate, a, b) {
        Some(b)
    } else if covers(krate, b, a) {
        Some(a)
    } else {
        None
    }
}

/// Returns the narrowest access that reaches everywhere both do: the
/// lowest module that holds both, or anywhere when one of them is.
pub(crate) fn join(krate: &Crate, a: Access, b: Access) -> Access {
    let (Access::Within(x), Access::Within(y)) = (a, b) else {
        return Access::World;
    };
    let mut at = Some(x);
    while let Some(m) = at {
        if encloses(krate, m, y) {
            return Access::Within(m);
        }
        at = krate.parent_module(m);
    }
    Access::Within(0)
}

/// Writes an access the way Rust spells the visibility that gives it to a
/// node of module `from`: `pub`, `pub(crate)`, `pub(self)` for `from`
/// itself, `pub(super)` for its parent, and `pub(in crate::path)` for any
/// other module.
pub(crate) fn spell(krate: &Crate, access: Access, from: ModId) -> Cow<'static, str> {
    match access {
        Access::World => Cow::Borrowed("pub"),
        Access::Within(0) => Cow::Borrowed("pub(crate)"),
        Access::Within(m) if m == from => Cow::Borrowed("pub(self)"),
        Access::Within(m) if krate.parent_module(from) == Some(m) => Cow::Borrowed("pub(super)"),
        Access::Within(m) => Cow::Owned(format!(
            "pub(in crate::{})",
            krate.modules[m].path.join("::")
        )),
    }
}

/// Spells a visibility from its kind, the same wherever it is written:
/// `pub`, `pub(crate)`, `pub(super)`, `pub(in crate::path)`, and
/// `pub(self)` for no keyword.
pub(crate) fn spelled(krate: &Crate, vis: Vis) -> Cow<'static, str> {
    match vis {
        Vis::Public => Cow::Borrowed("pub"),
        Vis::Crate => Cow::Borrowed("pub(crate)"),
        Vis::Super => Cow::Borrowed("pub(super)"),
        Vis::In(m) => Cow::Owned(format!(
            "pub(in crate::{})",
            krate.modules[m].path.join("::")
        )),
        Vis::Private => Cow::Borrowed("pub(self)"),
    }
}

/// Returns the one item of the crate that a re-export written in module
/// `m` names; a glob names none.
pub(crate) fn reexported(krate: &Crate, m: ModId, text: &Text) -> Option<ItemRef> {
    match target(krate, m, text)? {
        Target::Module(t) => Some(ItemRef::Module(t)),
        Target::Decl(d) => Some(ItemRef::Decl(d)),
        Target::Value(at) => Some(ItemRef::Value(at)),
        Target::Glob(_) => None,
    }
}

impl AnalysisRun<'_> {
    /// Check the resolved self type and trait, including their arguments.
    /// `Wrapper<Hidden>` can have a public owner, and `&Hidden` no owner.
    pub(crate) fn impl_access(&self, target: usize, i: usize) -> ImplAccess {
        let public = |id| self.access_of(id) == Some(Access::World);
        if self.attached[target][i].is_some_and(|d| !public(ItemId::decl(target, d))) {
            return ImplAccess::PrivateType;
        }
        let imp = &self.krates[target].impls[i];
        let trait_ref = imp.trait_.as_ref().and_then(|base| base.path_ref);
        let refs = imp
            .self_text
            .refs()
            .chain(imp.trait_.iter().flat_map(|base| base.text.refs()));
        let mut access = ImplAccess::Public;
        for r in refs {
            if self.item_of_ref(target, r).is_some_and(|id| !public(id)) {
                if Some(r) != trait_ref {
                    return ImplAccess::PrivateType;
                }
                access = ImplAccess::PrivateTrait;
            }
        }
        access
    }

    /// Returns how far an item can be named from: a module's, a
    /// declaration's, or a module value's access, a variant's or a trait
    /// item's declaration's, and a field's or an impl member's access
    /// narrowed by its own visibility, from its declaration or from
    /// anywhere for an impl of an outside type.
    pub(crate) fn access_of(&self, item: ItemId) -> Option<Access> {
        let t = item.target;
        let (krate, accesses) = (self.krates.get(t)?, self.accesses.get(t)?);
        let within = |base: Access, vis: Vis, m: ModId| narrow(krate, base, written(krate, vis, m));
        match item.item {
            ItemRef::Module(m) => Some(accesses.modules[m]),
            ItemRef::Decl(d) | ItemRef::Variant(d, _) => Some(accesses.decls[d]),
            ItemRef::Value(at) => Some(accesses.value(at)),
            ItemRef::Own(d, k) => {
                let decl = &krate.decls[d];
                if decl.kind == DeclKind::Trait {
                    return Some(accesses.decls[d]);
                }
                within(accesses.decls[d], decl.members.get(k)?.vis, decl.module)
            }
            ItemRef::Inherent(i, k) => {
                let imp = &krate.impls[i];
                let base = self.attached[t][i].map_or(Access::World, |d| accesses.decls[d]);
                within(base, imp.members.get(k)?.vis, imp.module)
            }
            ItemRef::TraitImpl(i, _) => {
                Some(self.attached[t][i].map_or(Access::World, |d| accesses.decls[d]))
            }
        }
    }

    /// Tells whether item `wide` can be named from strictly more places
    /// than item `narrow` of the same target; an item of another target
    /// counts as named from anywhere.
    pub(crate) fn strictly_wider(&self, wide: ItemId, narrow: ItemId) -> bool {
        if wide.target != narrow.target {
            return false;
        }
        let krate = &self.krates[wide.target];
        match (self.access_of(wide), self.access_of(narrow)) {
            (Some(a), Some(b)) => a != b && covers(krate, a, b),
            _ => false,
        }
    }
}

/// Returns how far every module, declaration, and module value of a crate
/// can be named from. The root is named anywhere. A node's access through
/// a path is the path's access narrowed by the node's written visibility,
/// and a re-export or glob names its targets with its own access narrowed
/// the same way, so no node is ever wider than it is written.
pub(crate) fn accesses(krate: &Crate) -> Accesses {
    let mut walk = Walk::new(krate);
    walk.modules[0] = Some(Access::World);
    loop {
        walk.changed = false;
        for m in 0..krate.modules.len() {
            if let Some(here) = walk.modules[m] {
                walk.visit(m, here);
            }
        }
        if !walk.changed {
            break;
        }
    }
    walk.finish()
}

/// What a re-export names inside its crate.
#[derive(Clone, Copy)]
enum Target {
    Module(ModId),
    Decl(DeclId),
    Value(ValueRef),
    /// Every item a glob of this module imports.
    Glob(ModId),
}

/// One node whose access the walk widens.
#[derive(Clone, Copy)]
enum Slot {
    Module(ModId),
    Decl(DeclId),
    Value(ValueRef),
}

/// The fixed-point walk over a crate's modules and re-exports.
struct Walk<'a> {
    krate: &'a Crate,
    /// The modules directly inside each module.
    children: Vec<Vec<ModId>>,
    /// The declarations of each module.
    decls_of: Vec<Vec<DeclId>>,
    /// The accesses found so far; `None` for a node no path reached yet.
    modules: Vec<Option<Access>>,
    decls: Vec<Option<Access>>,
    values: Vec<Vec<Option<Access>>>,
    changed: bool,
}

/// The most re-exports a chain of re-exports is followed through.
const CHAIN: usize = 16;

impl<'a> Walk<'a> {
    fn new(krate: &'a Crate) -> Self {
        let n = krate.modules.len();
        let mut children = vec![Vec::new(); n];
        for (m, module) in krate.modules.iter().enumerate() {
            if let Some(parent) = module.parent {
                children[parent].push(m);
            }
        }
        let mut decls_of = vec![Vec::new(); n];
        for (d, decl) in krate.decls.iter().enumerate() {
            decls_of[decl.module].push(d);
        }
        Walk {
            krate,
            children,
            decls_of,
            modules: vec![None; n],
            decls: vec![None; krate.decls.len()],
            values: (krate.modules.iter())
                .map(|module| vec![None; module.items.len()])
                .collect(),
            changed: false,
        }
    }

    /// Widens what module `m` declares and re-exports, from its access.
    fn visit(&mut self, m: ModId, here: Access) {
        let krate = self.krate;
        for i in 0..self.children[m].len() {
            let c = self.children[m][i];
            let reach = narrow(krate, here, written(krate, krate.modules[c].vis, m));
            self.widen(Slot::Module(c), reach);
        }
        for i in 0..self.decls_of[m].len() {
            let d = self.decls_of[m][i];
            let reach = narrow(krate, here, written(krate, krate.decls[d].vis, m));
            self.widen(Slot::Decl(d), reach);
        }
        for (k, item) in krate.modules[m].items.iter().enumerate() {
            let reach = narrow(krate, here, written(krate, item.vis, m));
            self.widen(Slot::Value(ValueRef { module: m, item: k }), reach);
            if let (ItemKind::Reexport { text, .. }, Some(reach)) = (&item.kind, reach) {
                if let Some(target) = target(krate, m, text) {
                    self.reexport(m, target, reach, 0);
                }
            }
        }
    }

    /// Widens what a re-export written in module `m` names, from the
    /// re-export's own access.
    fn reexport(&mut self, m: ModId, target: Target, reach: Access, depth: usize) {
        let krate = self.krate;
        match target {
            Target::Module(t) => {
                let parent = krate.parent_module(t).unwrap_or(0);
                let own = written(krate, krate.modules[t].vis, parent);
                self.widen(Slot::Module(t), narrow(krate, reach, own));
            }
            Target::Decl(d) => {
                let decl = &krate.decls[d];
                let own = written(krate, decl.vis, decl.module);
                self.widen(Slot::Decl(d), narrow(krate, reach, own));
            }
            Target::Value(at) => self.value(at, reach, depth),
            Target::Glob(g) => self.glob(m, g, reach, depth),
        }
    }

    /// Widens a module value that a re-export or a glob names, and follows
    /// it when it is a re-export itself.
    fn value(&mut self, at: ValueRef, reach: Access, depth: usize) {
        let krate = self.krate;
        let item = &krate.modules[at.module].items[at.item];
        let Some(reach) = narrow(krate, reach, written(krate, item.vis, at.module)) else {
            return;
        };
        self.widen(Slot::Value(at), Some(reach));
        if let ItemKind::Reexport { text, .. } = &item.kind {
            if depth < CHAIN {
                if let Some(next) = target(krate, at.module, text) {
                    self.reexport(at.module, next, reach, depth + 1);
                }
            }
        }
    }

    /// Widens the items of module `g` that a glob written in module `m`
    /// imports: those whose visibility reaches `m`.
    fn glob(&mut self, m: ModId, g: ModId, reach: Access, depth: usize) {
        let krate = self.krate;
        let seen = |access: Access| covers(krate, access, Access::Within(m));
        for i in 0..self.children[g].len() {
            let c = self.children[g][i];
            let own = written(krate, krate.modules[c].vis, g);
            if seen(own) {
                self.widen(Slot::Module(c), narrow(krate, reach, own));
            }
        }
        for i in 0..self.decls_of[g].len() {
            let d = self.decls_of[g][i];
            let own = written(krate, krate.decls[d].vis, g);
            if seen(own) {
                self.widen(Slot::Decl(d), narrow(krate, reach, own));
            }
        }
        for (k, item) in krate.modules[g].items.iter().enumerate() {
            let named = is_value(&item.kind) || matches!(item.kind, ItemKind::Reexport { .. });
            if named && seen(written(krate, item.vis, g)) && depth < CHAIN {
                self.value(ValueRef { module: g, item: k }, reach, depth + 1);
            }
        }
    }

    /// Joins `access` into a node's access, and notes a change.
    fn widen(&mut self, slot: Slot, access: Option<Access>) {
        let Some(access) = access else {
            return;
        };
        let krate = self.krate;
        let cell = match slot {
            Slot::Module(m) => &mut self.modules[m],
            Slot::Decl(d) => &mut self.decls[d],
            Slot::Value(at) => &mut self.values[at.module][at.item],
        };
        let next = cell.map_or(access, |old| join(krate, old, access));
        if *cell != Some(next) {
            *cell = Some(next);
            self.changed = true;
        }
    }

    /// Returns the accesses, with a node that no path reached private to
    /// its own module.
    fn finish(self) -> Accesses {
        let krate = self.krate;
        Accesses {
            modules: (self.modules.into_iter().enumerate())
                .map(|(m, access)| access.unwrap_or(Access::Within(m)))
                .collect(),
            decls: (self.decls.into_iter().enumerate())
                .map(|(d, access)| access.unwrap_or(Access::Within(krate.decls[d].module)))
                .collect(),
            values: (self.values.into_iter().enumerate())
                .map(|(m, items)| {
                    let own = Access::Within(m);
                    items.into_iter().map(|a| a.unwrap_or(own)).collect()
                })
                .collect(),
        }
    }
}

/// Returns what a re-export written in module `m` names inside the crate:
/// a module, a declaration, a module value, or, for `path::*`, a glob of a
/// module.
fn target(krate: &Crate, m: ModId, text: &Text) -> Option<Target> {
    let Some(id) = text.refs().next() else {
        let shown = text.visible(&krate.refs);
        let path = shown.strip_suffix("::*")?;
        let global = path.starts_with("::");
        let segments: Vec<&str> = (path.trim_start_matches("::").split("::"))
            .map(strip_raw)
            .collect();
        return module_at(krate, m, &segments, global).map(Target::Glob);
    };
    let reference = &krate.refs[id];
    if let Some(d) = reference.decl() {
        return Some(Target::Decl(d));
    }
    if let Some(at) = reference.value() {
        return Some(Target::Value(at));
    }
    let (from, path, global) = (reference.module, &reference.path, reference.global);
    if let Some(t) = module_at(krate, from, path, global) {
        return Some(Target::Module(t));
    }
    let (name, parent) = path.split_last()?;
    let at = module_at(krate, from, parent, global)?;
    let name = strip_raw(name);
    if let Some(d) = (0..krate.decls.len())
        .find(|&d| krate.decls[d].module == at && strip_raw(&krate.decls[d].name) == name)
    {
        return Some(Target::Decl(d));
    }
    let k = krate.modules[at].items.iter().position(|item| {
        strip_raw(&item.name) == name
            && (is_value(&item.kind) || matches!(item.kind, ItemKind::Reexport { .. }))
    })?;
    Some(Target::Value(ValueRef {
        module: at,
        item: k,
    }))
}
