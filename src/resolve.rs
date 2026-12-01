//! Resolves each type name to a declaration, a function, constant, or static
//! of the crate, to its full path outside the crate, or into another crate of
//! a run.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::{Crate, CrossRef, DeclId, ItemKind, ModId, Reach, Res, TypeRef, Use, ValueRef};
use crate::prelude::prelude_path;
use crate::typerefs::strip_raw;

/// What a path names inside a crate.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Hit {
    Decl(DeclId),
    /// A function, constant, or static, reachable only by a name that may
    /// be a value.
    Value(ValueRef),
    Module(ModId),
    /// A path into another crate, spelled out through the `use` items it
    /// passed.
    External(Vec<String>),
}

/// Where a path leads in a run: a declaration, a function, constant, or
/// static, or a module of some crate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hop {
    Decl(usize, DeclId),
    Value(usize, ValueRef),
    Module(usize, ModId),
}

/// How many names stayed plain.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Tally {
    pub(crate) unresolved: usize,
    pub(crate) ambiguous: usize,
}

/// The state of one single-crate name lookup.
#[derive(Default)]
struct Seen<'a> {
    /// The (module, name, may be a value) lookups already made.
    done: BTreeSet<(ModId, &'a str, bool)>,
    /// True once the lookup passed a glob from another crate, which may be
    /// where an unfound name comes from.
    external_glob: bool,
}

/// The (crate, module, name, may be a value) lookups one cross-crate query has
/// made, which stops `use` and glob cycles inside a crate and across crates.
type CrossSeen<'a> = BTreeSet<(usize, ModId, &'a str, bool)>;

/// The names one crate declares, by module, for lookups.
struct Scope<'a> {
    krate: &'a Crate,
    /// Each module's declarations by name.
    decls: Vec<BTreeMap<String, Vec<DeclId>>>,
    /// Each module's functions, constants, and statics by name, as indices
    /// into the module's items.
    values: Vec<BTreeMap<String, Vec<usize>>>,
    /// Each module's child modules by name.
    children: Vec<BTreeMap<String, Vec<ModId>>>,
    parents: Vec<Option<ModId>>,
    unique: BTreeMap<String, Vec<DeclId>>,
}

struct World<'a> {
    scopes: Vec<Scope<'a>>,
    deps: &'a [BTreeMap<String, usize>],
}

/// Fills in the target, the value, or the canonical path of every type
/// reference and returns how many names stayed plain.
pub(crate) fn resolve(krate: &mut Crate) -> Tally {
    let scope = Scope::new(krate);
    let mut tally = Tally::default();
    let found: Vec<Option<Res>> = krate
        .refs
        .iter()
        .map(|r| scope.lookup(r, &mut tally))
        .collect();
    for (r, res) in krate.refs.iter_mut().zip(found) {
        r.res = res;
    }
    tally
}

/// Fills in the foreign item of every name that reaches another crate of
/// the run. `deps[c]` maps each dependency name that crate `c` may write to
/// that dependency's index in `krates`. A name already resolved inside its
/// own crate keeps that target, and `canonical` never changes.
pub(crate) fn link(krates: &mut [Crate], deps: &[BTreeMap<String, usize>]) {
    let found = cross_refs(krates, deps);
    for (krate, found) in krates.iter_mut().zip(found) {
        for (r, foreign) in krate.refs.iter_mut().zip(found) {
            r.foreign = foreign;
        }
    }
}

/// Returns, for each crate and each of its names, the item in another
/// crate of the run that the name reaches through `deps`, as `link` would
/// fill it in, and changes no crate. A name resolved inside its own crate
/// reaches nothing here.
pub(crate) fn cross_refs(
    krates: &[Crate],
    deps: &[BTreeMap<String, usize>],
) -> Vec<Vec<Option<CrossRef>>> {
    let world = World {
        scopes: krates.iter().map(Scope::new).collect(),
        deps,
    };
    krates
        .iter()
        .enumerate()
        .map(|(c, krate)| krate.refs.iter().map(|r| world.foreign(c, r)).collect())
        .collect()
}

impl<'a> Scope<'a> {
    fn new(krate: &'a Crate) -> Scope<'a> {
        let n = krate.modules.len();
        let mut by_path: BTreeMap<&[String], ModId> = BTreeMap::new();
        for (id, module) in krate.modules.iter().enumerate() {
            by_path.entry(module.path.as_slice()).or_insert(id);
        }
        let mut parents = vec![None; n];
        let mut children: Vec<BTreeMap<String, Vec<ModId>>> = vec![BTreeMap::new(); n];
        for (id, module) in krate.modules.iter().enumerate() {
            if let Some((name, parent)) = module.path.split_last() {
                let parent = by_path.get(parent).copied();
                parents[id] = parent;
                if let Some(parent) = parent {
                    push_name(&mut children[parent], strip_raw(name), id);
                }
            }
        }
        let mut decls: Vec<BTreeMap<String, Vec<DeclId>>> = vec![BTreeMap::new(); n];
        let mut unique: BTreeMap<String, Vec<DeclId>> = BTreeMap::new();
        for (id, decl) in krate.decls.iter().enumerate() {
            let name = strip_raw(&decl.name);
            push_name(&mut decls[decl.module], name, id);
            push_name(&mut unique, name, id);
        }
        let key = |id: &DeclId| decl_key(krate, *id);
        for list in decls.iter_mut().flat_map(BTreeMap::values_mut) {
            list.sort_by_key(key);
        }
        Scope {
            krate,
            decls,
            values: value_index(krate),
            children,
            parents,
            unique,
        }
    }

    /// Finds the declaration a name resolves to, or the full path of a name
    /// from outside the crate. A bare name that no `use`, glob, or
    /// declaration of the module provides is the prelude's when the prelude
    /// has it, as in Rust, before any declaration in another module. A name
    /// unique across the target counts only after that, and only when no
    /// glob from another crate could have brought the name in. A name that
    /// may be a value finds a function, constant, or static only where no
    /// type of that name is found, and never by the unique-name fallback.
    fn lookup(&self, r: &'a TypeRef, tally: &mut Tally) -> Option<Res> {
        let first = r.path.first()?;
        if !r.global && (r.generics.contains(first) || first == "Self") {
            return None;
        }
        if r.global {
            return Some(Res::Outside(r.path.clone()));
        }
        let mut seen = Seen::default();
        match self.walk(r.module, &r.path, &mut seen, r.may_be_value) {
            Some(Hit::Decl(id)) => return Some(Res::Decl(id)),
            Some(Hit::Value(at)) => return Some(Res::Value(at)),
            Some(Hit::External(path)) => return Some(Res::Outside(path)),
            Some(Hit::Module(_)) => return None,
            None => {}
        }
        if r.path.len() == 1 {
            if prelude_path(first).is_some() {
                return Some(Res::Outside(r.path.clone()));
            }
            let unique = if seen.external_glob {
                None
            } else {
                self.unique.get(first).map(Vec::as_slice)
            };
            match unique {
                Some([only]) => return Some(Res::Decl(*only)),
                Some([_, _, ..]) => {
                    if !r.comment {
                        tally.ambiguous += 1;
                    }
                    return None;
                }
                _ => {}
            }
            if !r.comment && !seen.external_glob {
                tally.unresolved += 1;
            }
            return None;
        }
        if !r.comment {
            tally.unresolved += 1;
        }
        None
    }

    /// Walks a path from `module`; `None` means a local name was not found.
    /// With `may_be_value` set, the last name may be a function, constant, or
    /// static.
    fn walk(
        &self,
        module: ModId,
        path: &'a [String],
        seen: &mut Seen<'a>,
        may_be_value: bool,
    ) -> Option<Hit> {
        if path.is_empty() {
            return None;
        }
        let (mut current, rest, prefixed) = match path[0].as_str() {
            "crate" => (0, &path[1..], true),
            "self" => (module, &path[1..], true),
            "super" => {
                let (current, rest) = self.step_super(module, path)?;
                (current, rest, true)
            }
            _ => (module, path, false),
        };
        if rest.is_empty() {
            return Some(Hit::Module(current));
        }
        for (i, segment) in rest.iter().enumerate() {
            let last = i + 1 == rest.len();
            let found = self.lookup_in(current, segment, seen, may_be_value && last);
            let Some(found) = found else {
                return if i == 0 && !prefixed && rest.len() > 1 {
                    Some(Hit::External(rest.to_vec()))
                } else {
                    None
                };
            };
            if last {
                return Some(found);
            }
            match found {
                Hit::Module(next) => current = next,
                Hit::Decl(_) | Hit::Value(_) => return None,
                Hit::External(mut outside) => {
                    outside.extend(rest[i + 1..].iter().cloned());
                    return Some(Hit::External(outside));
                }
            }
        }
        None
    }

    /// Steps through leading `super` segments from `module`, returning the
    /// reached module and the remaining path segments.
    fn step_super<'p>(
        &self,
        mut module: ModId,
        path: &'p [String],
    ) -> Option<(ModId, &'p [String])> {
        let mut i = 0;
        while path.get(i).map(String::as_str) == Some("super") {
            module = self.parents[module]?;
            i += 1;
        }
        Some((module, &path[i..]))
    }

    /// Returns the `use` item in `module` that binds `name`, skipping a `use
    /// name::...;` beside a child module of the same name when `may_be_value`
    /// is not set.
    fn named_use(&self, module: ModId, name: &str, may_be_value: bool) -> Option<&'a Use> {
        let children = &self.children[module];
        self.krate.modules[module].uses.iter().find(|u| {
            let beside_module =
                !u.global && u.path.len() > 1 && u.path[0] == name && children.contains_key(name);
            u.name.as_deref() == Some(name) && (may_be_value || !beside_module)
        })
    }

    /// Looks up `name` in `module`'s own declarations, values (when
    /// `may_be_value` is set), and child modules.
    fn local(&self, module: ModId, name: &str, may_be_value: bool) -> Option<Hit> {
        if let Some(&id) = self.decls[module].get(name).and_then(|ids| ids.first()) {
            return Some(Hit::Decl(id));
        }
        if may_be_value {
            if let Some(&item) = self.values[module]
                .get(name)
                .and_then(|items| items.first())
            {
                return Some(Hit::Value(ValueRef { module, item }));
            }
        }
        self.children[module]
            .get(name)
            .and_then(|ids| ids.first())
            .map(|&id| Hit::Module(id))
    }

    /// Looks up one name in a module: its `use` items, then its globs, then
    /// its declarations, then, with `may_be_value` set, its functions,
    /// constants, and statics, then its child modules. Without
    /// `may_be_value`, a `use` that imports a value beside a module of the
    /// same name, as `use inner::inner;` does, is skipped, so the name finds
    /// the module. A name already looked up in this module during the same
    /// query is not found again, which stops `use` and glob cycles.
    fn lookup_in(
        &self,
        module: ModId,
        name: &'a str,
        seen: &mut Seen<'a>,
        may_be_value: bool,
    ) -> Option<Hit> {
        if !seen.done.insert((module, name, may_be_value)) {
            return None;
        }
        if let Some(u) = self.named_use(module, name, may_be_value) {
            if u.global {
                return Some(Hit::External(u.path.clone()));
            }
            return Some(
                self.walk(module, &u.path, seen, may_be_value)
                    .unwrap_or_else(|| Hit::External(u.path.clone())),
            );
        }
        for u in self.krate.modules[module]
            .uses
            .iter()
            .filter(|u| u.name.is_none())
        {
            match self.walk(module, &u.path, seen, false) {
                Some(Hit::Module(source)) if source != module => {
                    if let Some(found) = self.lookup_in(source, name, seen, may_be_value) {
                        return Some(found);
                    }
                }
                Some(Hit::External(_)) | None => seen.external_glob = true,
                Some(_) => {}
            }
        }
        self.local(module, name, may_be_value)
    }
}

impl<'a> World<'a> {
    fn foreign(&self, c: usize, r: &'a TypeRef) -> Option<CrossRef> {
        if r.decl().is_some() || r.value().is_some() || self.deps[c].is_empty() {
            return None;
        }
        let first = r.path.first()?;
        if !r.global && (r.generics.contains(first) || first == "Self") {
            return None;
        }
        let mut seen = CrossSeen::new();
        let may_be_value = r.may_be_value;
        let found = if r.global {
            self.extern_path(c, &r.path, &mut seen, may_be_value)
        } else {
            self.walk(c, r.module, &r.path, &mut seen, may_be_value)
        };
        match found? {
            Hop::Decl(krate, decl) if krate != c => Some(CrossRef {
                krate,
                reach: Reach::Decl(decl),
            }),
            Hop::Value(krate, value) if krate != c => Some(CrossRef {
                krate,
                reach: Reach::Value(value),
            }),
            _ => None,
        }
    }

    /// Walks a path whose first name is one of crate `c`'s dependencies.
    fn extern_path(
        &self,
        c: usize,
        path: &'a [String],
        seen: &mut CrossSeen<'a>,
        may_be_value: bool,
    ) -> Option<Hop> {
        let (first, rest) = path.split_first()?;
        let &dep = self.deps[c].get(first)?;
        self.follow(Hop::Module(dep, 0), rest, seen, may_be_value)
    }

    /// Walks a path from `module` of crate `c` as `resolve` does, except
    /// that a first name not found there may be a dependency, so any step
    /// can lead into another crate. With `may_be_value` set, the last name
    /// may be a function, constant, or static.
    fn walk(
        &self,
        c: usize,
        module: ModId,
        path: &'a [String],
        seen: &mut CrossSeen<'a>,
        may_be_value: bool,
    ) -> Option<Hop> {
        match path.first()?.as_str() {
            "crate" => self.follow(Hop::Module(c, 0), &path[1..], seen, may_be_value),
            "self" => self.follow(Hop::Module(c, module), &path[1..], seen, may_be_value),
            "super" => {
                let (current, rest) = self.scopes[c].step_super(module, path)?;
                self.follow(Hop::Module(c, current), rest, seen, may_be_value)
            }
            first => {
                match self.lookup_in(c, module, first, seen, may_be_value && path.len() == 1) {
                    Some(found) => self.follow(found, &path[1..], seen, may_be_value),
                    None => self.extern_path(c, path, seen, may_be_value),
                }
            }
        }
    }

    /// Looks up each name of `rest` in turn, starting from `at`.
    fn follow(
        &self,
        mut at: Hop,
        rest: &'a [String],
        seen: &mut CrossSeen<'a>,
        may_be_value: bool,
    ) -> Option<Hop> {
        for (i, name) in rest.iter().enumerate() {
            let Hop::Module(c, module) = at else {
                return None;
            };
            at = self.lookup_in(c, module, name, seen, may_be_value && i + 1 == rest.len())?;
        }
        Some(at)
    }

    /// Looks up one name in a module in the order of `Scope::lookup_in`, but
    /// across the crates of the run, and skipping a `use` that imports a
    /// value beside a module of the same name when `may_be_value` is not set,
    /// as it does.
    fn lookup_in(
        &self,
        c: usize,
        module: ModId,
        name: &'a str,
        seen: &mut CrossSeen<'a>,
        may_be_value: bool,
    ) -> Option<Hop> {
        if !seen.insert((c, module, name, may_be_value)) {
            return None;
        }
        let scope = &self.scopes[c];
        if let Some(u) = scope.named_use(module, name, may_be_value) {
            return if u.global {
                self.extern_path(c, &u.path, seen, may_be_value)
            } else {
                self.walk(c, module, &u.path, seen, may_be_value)
            };
        }
        for u in scope.krate.modules[module]
            .uses
            .iter()
            .filter(|u| u.name.is_none())
        {
            let source = if u.global {
                self.extern_path(c, &u.path, seen, false)
            } else {
                self.walk(c, module, &u.path, seen, false)
            };
            if let Some(Hop::Module(k, m)) = source {
                if (k, m) != (c, module) {
                    if let Some(found) = self.lookup_in(k, m, name, seen, may_be_value) {
                        return Some(found);
                    }
                }
            }
        }
        match scope.local(module, name, may_be_value)? {
            Hit::Decl(id) => Some(Hop::Decl(c, id)),
            Hit::Value(at) => Some(Hop::Value(c, at)),
            Hit::Module(id) => Some(Hop::Module(c, id)),
            Hit::External(_) => None,
        }
    }
}

fn push_name(map: &mut BTreeMap<String, Vec<usize>>, name: &str, id: usize) {
    if let Some(list) = map.get_mut(name) {
        list.push(id);
    } else {
        map.insert(name.to_owned(), vec![id]);
    }
}

/// Returns each module's functions, constants, and statics by name, as
/// indices into the module's items. Items that share a name, such as one
/// function under two `cfg`s, are ordered by their `cfg` lines, so a name
/// reaches the same one whatever order the source holds them in.
fn value_index(krate: &Crate) -> Vec<BTreeMap<String, Vec<usize>>> {
    krate
        .modules
        .iter()
        .map(|module| {
            let mut index: BTreeMap<String, Vec<usize>> = BTreeMap::new();
            for (at, item) in module.items.iter().enumerate() {
                let value = matches!(
                    item.kind,
                    ItemKind::Fn(_) | ItemKind::Const { .. } | ItemKind::Static { .. }
                );
                if value {
                    push_name(&mut index, strip_raw(&item.name), at);
                }
            }
            for list in index.values_mut() {
                list.sort_by_key(|&at| module.items[at].meta.cfgs.join(" "));
            }
            index
        })
        .collect()
}

/// Orders declarations that share a path, such as one type declared under
/// two `cfg`s, by their `cfg` lines and generics, so a name links to the
/// same one whatever order the source holds them in.
fn decl_key(krate: &Crate, id: DeclId) -> String {
    let decl = &krate.decls[id];
    format!(
        "{} {}",
        decl.meta.cfgs.join(" "),
        decl.generics.visible(&krate.refs)
    )
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::prelude::item_path;
    use crate::{collect, modtree};

    /// Resolves a crate made of one `lib.rs`.
    fn resolved(lib: &str) -> (Crate, Tally) {
        let dir = Path::new(".");
        let tree = modtree::walk_text(dir, "src/lib.rs", lib);
        let mut krate = collect::collect(tree, dir, "t", "t");
        let tally = resolve(&mut krate);
        (krate, tally)
    }

    #[test]
    fn glob_cycles_and_external_globs_end_quickly() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("lib.rs"), "pub mod a;\npub mod b;\npub mod c;\n").unwrap();
        fs::write(src.join("c.rs"), "pub struct Lone { pub gone: Gone }\n").unwrap();
        fs::write(
            src.join("a.rs"),
            "pub use crate::b::*;\nuse x::prelude::*;\nuse y::prelude::*;\nuse z::prelude::*;\n\
             pub struct Holder { pub found: Found, pub missing: Missing }\n",
        )
        .unwrap();
        fs::write(
            src.join("b.rs"),
            "pub use crate::a::*;\nuse w::prelude::*;\npub struct Found;\n",
        )
        .unwrap();
        let tree = modtree::walk(tmp.path(), "src/lib.rs").unwrap();
        let mut krate = collect::collect(tree, tmp.path(), "t", "t");
        let tally = resolve(&mut krate);
        let target = |name: &str| {
            krate
                .refs
                .iter()
                .find(|r| r.text == name)
                .and_then(TypeRef::decl)
        };
        assert_eq!(
            target("Found")
                .map(|d| krate.decls[d].name.clone())
                .as_deref(),
            Some("Found")
        );
        assert_eq!(target("Missing"), None);
        assert_eq!(target("Gone"), None);
        assert_eq!(
            tally.unresolved, 1,
            "only Gone counts; Missing may come from a glob"
        );
    }

    #[test]
    fn a_glob_from_another_crate_keeps_a_unique_name_from_resolving() {
        let (krate, tally) = resolved(
            "pub mod custom { pub struct Shown; }\n\
             pub mod globbed { use something::*; pub struct Starred { pub shown: Shown } }\n\
             pub mod plain { pub struct Bare { pub shown: Shown } }\n",
        );
        let targets: Vec<Option<DeclId>> = krate
            .refs
            .iter()
            .filter(|r| r.text == "Shown")
            .map(TypeRef::decl)
            .collect();
        let shown = krate.decls.iter().position(|d| d.name == "Shown");
        assert_eq!(targets, [None, shown], "the glob may bring its own Shown");
        assert_eq!(tally.unresolved, 0);
    }

    /// The declaration and the outside item that the first reference to
    /// `name` in `module` resolves to, as paths.
    fn found(krate: &Crate, module: &str, name: &str) -> (Option<String>, Option<String>) {
        let r = krate
            .refs
            .iter()
            .find(|r| krate.modules[r.module].path.join("::") == module && r.path == [name])
            .expect("the module names it");
        let decl = r.decl().map(|d| {
            let decl = &krate.decls[d];
            let mut path = krate.modules[decl.module].path.clone();
            path.push(decl.name.clone());
            path.join("::")
        });
        (decl, r.outside().and_then(item_path))
    }

    #[test]
    fn a_bare_prelude_name_never_resolves_to_a_declaration_in_another_module() {
        let (krate, tally) = resolved(
            "pub mod a { type Result<T> = std::result::Result<T, ()>; pub struct Vec; }\n\
             pub mod b { type Result<T> = std::result::Result<T, ()>; pub struct Config; }\n\
             pub mod c { pub struct C { pub r: Result<u8, String>, pub v: Vec<u8>, pub k: Config } }\n",
        );
        let prelude = |item: &str| (None, Some(item.to_owned()));
        assert_eq!(found(&krate, "c", "Result"), prelude("std::result::Result"));
        assert_eq!(found(&krate, "c", "Vec"), prelude("std::vec::Vec"));
        assert_eq!(
            found(&krate, "c", "Config"),
            (Some("b::Config".to_owned()), None),
            "a name outside the prelude still falls back to the one in the crate"
        );
        assert_eq!(tally, Tally::default());
    }

    #[test]
    fn a_declaration_a_use_or_a_glob_in_the_module_wins_over_the_prelude() {
        let (krate, tally) = resolved(
            "pub mod own { pub type Result<T> = std::result::Result<T, ()>; \
             pub struct O { pub r: Result<u8> } }\n\
             pub mod used { use crate::own::Result; pub struct U { pub r: Result<u8> } }\n\
             pub mod starred { use crate::own::*; pub struct S { pub r: Result<u8> } }\n",
        );
        for module in ["own", "used", "starred"] {
            assert_eq!(
                found(&krate, module, "Result"),
                (Some("own::Result".to_owned()), None),
                "{module}"
            );
        }
        assert_eq!(tally, Tally::default());
    }

    #[test]
    fn the_futures_of_the_2024_prelude_resolve_without_a_use() {
        let (krate, tally) =
            resolved("pub fn run<F: Future<Output = ()>, I: IntoFuture>(f: F, i: I) {}\n");
        let item = |name: &str| {
            krate
                .refs
                .iter()
                .find(|r| r.path.first().is_some_and(|first| first == name))
                .and_then(TypeRef::outside)
                .and_then(item_path)
        };
        assert_eq!(item("Future").as_deref(), Some("std::future::Future"));
        assert_eq!(
            item("IntoFuture").as_deref(),
            Some("std::future::IntoFuture")
        );
        assert_eq!(tally, Tally::default());
    }

    /// The first reference written as `text` in `module`.
    fn reference<'a>(krate: &'a Crate, module: &str, text: &str) -> &'a TypeRef {
        krate
            .refs
            .iter()
            .find(|r| krate.modules[r.module].path.join("::") == module && r.text == text)
            .expect("the module writes it")
    }

    /// Where a reference's value is, as `module::name`, and what kind it is.
    fn value_of(krate: &Crate, r: &TypeRef) -> Option<String> {
        let at = r.value()?;
        let module = &krate.modules[at.module];
        let item = &module.items[at.item];
        let kind = match item.kind {
            ItemKind::Fn(_) => "fn",
            ItemKind::Const { .. } => "const",
            ItemKind::Static { .. } => "static",
            _ => "other",
        };
        let mut path = module.path.clone();
        path.push(item.name.clone());
        Some(format!("{kind} {}", path.join("::")))
    }

    type ValueCheck = (&'static str, &'static str, Option<&'static str>);
    type ValueCase = (&'static str, &'static str, &'static [ValueCheck]);

    const VALUE_CASES: &[ValueCase] = &[
        (
            "re-export reaches fn, const, static",
            "pub mod tools { pub fn run() {} pub const LIMIT: u8 = 1; pub static TOTAL: u8 = 0; }\n\
             pub use tools::{run, LIMIT};\n\
             pub use tools::TOTAL as ALL;\n",
            &[
                ("", "tools::run", Some("fn tools::run")),
                ("", "tools::LIMIT", Some("const tools::LIMIT")),
                ("", "tools::TOTAL", Some("static tools::TOTAL")),
            ],
        ),
        (
            "re-export chain reaches defining module",
            "mod deep { pub fn run() {} }\n\
             mod middle { pub use crate::deep::run as go; }\n\
             pub use middle::go;\n\
             /// See [`go`] and [`crate::middle::go`].\n\
             pub struct Mark;\n",
            &[
                ("", "middle::go", Some("fn deep::run")),
                ("", "go", Some("fn deep::run")),
                ("", "crate::middle::go", Some("fn deep::run")),
            ],
        ),
        (
            "module and function namesake resolves to function",
            "pub mod parse { pub fn inner() {} }\n\
             pub fn parse() {}\n\
             pub mod user { pub use crate::parse; pub use crate::parse::inner; }\n",
            &[
                ("user", "crate::parse", Some("fn parse")),
                ("user", "crate::parse::inner", Some("fn parse::inner")),
            ],
        ),
        (
            "bare name in comment finds only value in scope",
            "pub mod near {\n\
             /// Calls [`helper`] and [`far_helper`].\n\
             pub fn caller() {}\n\
             pub fn helper() {}\n\
             }\n\
             pub mod far { pub fn far_helper() {} }\n",
            &[
                ("near", "helper", Some("fn near::helper")),
                ("near", "far_helper", None),
            ],
        ),
        (
            "raw identifier function found by plain name",
            "pub mod m { pub fn r#fn() {} }\npub use m::r#fn;\n",
            &[("", "m::r#fn", Some("fn m::r#fn"))],
        ),
    ];

    #[test]
    fn value_resolution_cases() {
        for &(label, lib, checks) in VALUE_CASES {
            let (krate, tally) = resolved(lib);
            for &(module, text, expected) in checks {
                assert_eq!(
                    value_of(&krate, reference(&krate, module, text)).as_deref(),
                    expected,
                    "{label}: {module}::{text}"
                );
            }
            assert_eq!(tally, Tally::default(), "{label}");
        }
    }

    #[test]
    fn a_type_wins_over_a_function_of_the_same_name() {
        let (krate, _) = resolved(
            "pub mod shapes { pub fn Shape() {} pub struct Shape { pub sides: u8 } }\n\
             pub use shapes::Shape;\n\
             pub mod only { pub fn Lone() {} }\n\
             pub use only::Lone;\n",
        );
        let both = reference(&krate, "", "shapes::Shape");
        assert!(both.decl().is_some(), "the type is preferred");
        assert_eq!(value_of(&krate, both), None);
        let lone = reference(&krate, "", "only::Lone");
        assert_eq!(lone.decl(), None);
        assert_eq!(value_of(&krate, lone).as_deref(), Some("fn only::Lone"));
    }

    #[test]
    fn an_import_of_a_function_beside_a_module_of_its_name_leaves_the_module_findable() {
        let (krate, tally) = resolved(
            "mod inner { pub struct Thing; pub fn inner() {} }\n\
             pub use inner::inner;\n\
             pub struct Holder { pub thing: inner::Thing }\n",
        );
        let import = reference(&krate, "", "inner::inner");
        assert_eq!(value_of(&krate, import).as_deref(), Some("fn inner::inner"));
        let thing = reference(&krate, "", "inner::Thing");
        let decl = thing.decl().expect("the module is found past the import");
        assert_eq!(krate.decls[decl].name, "Thing");
        assert_eq!(tally, Tally::default());
    }

    #[test]
    fn a_name_in_a_type_position_never_resolves_to_a_value() {
        let (krate, tally) = resolved(
            "pub mod tools { pub fn Gauge() {} }\n\
             pub use tools::Gauge;\n\
             pub struct Holder { pub gauge: Gauge }\n",
        );
        let field = krate
            .refs
            .iter()
            .find(|r| !r.comment && r.text == "Gauge")
            .expect("the field names it");
        assert_eq!((field.decl(), field.value()), (None, None));
        assert_eq!(
            tally.unresolved, 0,
            "Gauge is imported, so it is not counted"
        );
        let export = reference(&krate, "", "tools::Gauge");
        assert_eq!(value_of(&krate, export).as_deref(), Some("fn tools::Gauge"));
    }

    #[test]
    fn a_derive_name_never_resolves_to_a_value() {
        let (krate, _) = resolved("pub fn Clone() {}\n#[derive(Clone)]\npub struct S;\n");
        let derive = krate
            .refs
            .iter()
            .find(|r| r.text == "Clone")
            .expect("the derive writes it");
        assert_eq!(derive.value(), None);
        assert!(!derive.may_be_value);
    }

    #[test]
    fn functions_under_different_cfgs_resolve_to_the_same_one_in_any_order() {
        let first = "pub mod m {\n#[cfg(unix)]\npub fn f() {}\n#[cfg(windows)]\npub fn f() {}\n}\n\
                     pub use m::f;\n";
        let second = "pub mod m {\n#[cfg(windows)]\npub fn f() {}\n#[cfg(unix)]\npub fn f() {}\n}\n\
                      pub use m::f;\n";
        let cfg_of = |lib: &str| {
            let (krate, _) = resolved(lib);
            let at = reference(&krate, "", "m::f").value().expect("it resolves");
            krate.modules[at.module].items[at.item].meta.cfgs.clone()
        };
        assert_eq!(cfg_of(first), ["unix"]);
        assert_eq!(cfg_of(second), ["unix"]);
    }

    #[test]
    fn a_name_reaches_the_defining_function_through_two_other_crates() {
        let mut krates = Vec::new();
        for (name, lib) in [
            (
                "origin",
                "pub mod gauge { pub fn measure() {} pub const LIMIT: u8 = 1; }\n",
            ),
            ("relay", "pub use origin::gauge::{LIMIT, measure};\n"),
            (
                "front",
                "pub use relay::measure;\n/// See [`measure`] and [`relay::LIMIT`].\npub struct S;\n",
            ),
        ] {
            let dir = Path::new(name);
            let tree = modtree::walk_text(dir, "src/lib.rs", lib);
            let mut krate = collect::collect(tree, dir, name, name);
            resolve(&mut krate);
            krates.push(krate);
        }
        let deps = vec![
            BTreeMap::new(),
            BTreeMap::from([("origin".to_owned(), 0)]),
            BTreeMap::from([("relay".to_owned(), 1)]),
        ];
        link(&mut krates, &deps);
        let reached = |krate: usize, text: &str| {
            let r = krates[krate]
                .refs
                .iter()
                .find(|r| r.text == text)
                .expect("the crate writes it");
            let cross = r.foreign.expect("it reaches another crate");
            let Reach::Value(at) = cross.reach else {
                panic!("{text} does not reach a value");
            };
            let name = &krates[cross.krate].modules[at.module].items[at.item].name;
            (cross.krate, name.clone())
        };
        let origin = |name: &str| (0, name.to_owned());
        assert_eq!(reached(1, "origin::gauge::measure"), origin("measure"));
        assert_eq!(reached(2, "relay::measure"), origin("measure"));
        assert_eq!(reached(2, "measure"), origin("measure"));
        assert_eq!(reached(2, "relay::LIMIT"), origin("LIMIT"));
    }
}
