//! Tests the analysis view on small packages that are read, resolved, and
//! linked the way a run reads them: resolution from a binary into its own
//! library, call edges, the test contexts of the census, name-use counts,
//! validation, and determinism.

use std::fs;
use std::path::PathBuf;

use tempfile::{TempDir, tempdir};

use crate::analysis::{
    AnalysisRun, ItemId, ItemRef, PackageInfo, PathKind, TargetInfo, UseKind, inputs,
};
use crate::census::Context;
use crate::config::{FolderGlobs, Selection};
use crate::inputs::choose;
use crate::model::{Crate, CrossRef, Reach, Shape, ValueRef};
use crate::model_body::Role;
use crate::root::TargetKind;
use crate::{collect, modtree, pipeline, resolve, test_support};

/// The crates of a run and what analysis gathered beside them.
pub(crate) struct Fixture {
    _tmp: TempDir,
    krates: Vec<Crate>,
    targets: Vec<TargetInfo>,
    packages: Vec<PackageInfo>,
}

/// The manifest of a package named `t`.
pub(crate) const MANIFEST: (&str, &str) = ("Cargo.toml", "[package]\nname = \"t\"\n");

/// Writes a package and reads, resolves, and links it as a run does.
pub(crate) fn fixture(files: &[(&str, &str)]) -> Fixture {
    packages(files, &[])
}

/// Writes `files` under one folder, then reads, resolves, and links the
/// packages in `dirs` below it together as a run does, or the package at
/// the top when `dirs` is empty.
pub(crate) fn packages(files: &[(&str, &str)], dirs: &[&str]) -> Fixture {
    let tmp = tempdir().unwrap();
    for (rel, text) in files {
        let path = tmp.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let mut named: Vec<PathBuf> = dirs.iter().map(|dir| tmp.path().join(dir)).collect();
    if named.is_empty() {
        named.push(tmp.path().to_path_buf());
    }
    let (krates, targets, packages) = read(named);
    Fixture {
        _tmp: tmp,
        krates,
        targets,
        packages,
    }
}

fn read(named: Vec<PathBuf>) -> (Vec<Crate>, Vec<TargetInfo>, Vec<PackageInfo>) {
    let chosen = choose(
        &Selection::Named(named),
        &[],
        &FolderGlobs::default(),
        crate::manifest::Manifests::default(),
    )
    .unwrap();
    let listed = pipeline::targets(&chosen).unwrap();
    let mut krates = Vec::with_capacity(listed.len());
    for &(p, target) in &listed {
        let dir = &chosen.packages[p].input.dir;
        let tree = modtree::walk(dir, &target.root).unwrap();
        let mut krate = collect::collect(tree, dir, &target.crate_name, &target.title);
        test_support::mark(&mut krate);
        resolve::resolve(&mut krate);
        krates.push(krate);
    }
    let deps = pipeline::crate_map(&chosen, &listed);
    resolve::link(&mut krates, &deps);
    let (targets, packages) = inputs(&chosen, &listed, &krates, deps);
    (krates, targets, packages)
}

/// Builds and checks the analysis view of a fixture.
pub(crate) fn run(fixture: &Fixture) -> AnalysisRun<'_> {
    run_with(fixture, &[])
}

/// Builds and checks the analysis view of a fixture whose config marks
/// `boilerplate` texts.
pub(crate) fn run_with<'f>(fixture: &'f Fixture, boilerplate: &[String]) -> AnalysisRun<'f> {
    let run = AnalysisRun::build(
        &fixture.krates,
        &fixture.targets,
        &fixture.packages,
        boilerplate,
    );
    run.validate().unwrap();
    run
}

/// The item of target `t` at `path`: a module value, a declaration, or a
/// member of one.
fn item(run: &AnalysisRun<'_>, t: usize, path: &str) -> ItemId {
    let krate = &run.krates[t];
    let mut all: Vec<ItemRef> = (0..krate.decls.len()).map(ItemRef::Decl).collect();
    for (m, module) in krate.modules.iter().enumerate() {
        let values =
            (0..module.items.len()).map(|k| ItemRef::Value(ValueRef { module: m, item: k }));
        all.extend(values);
    }
    for (d, decl) in krate.decls.iter().enumerate() {
        all.extend(run.members(t, d).map(|(member, _)| member));
        if let Shape::Enum(variants) = &decl.shape {
            all.extend((0..variants.len()).map(|k| ItemRef::Variant(d, k)));
        }
    }
    all.into_iter()
        .map(|item| ItemId { target: t, item })
        .find(|&id| run.name(id).is_some() && run.path(id).join("::") == path)
        .unwrap_or_else(|| panic!("{path} exists"))
}

/// Shows an item as its target and path, such as `0:Table::new`.
fn shown(run: &AnalysisRun<'_>, item: ItemId) -> String {
    format!("{}:{}", item.target, run.path(item).join("::"))
}

/// Asserts the edges out of the body of `owner`: each path and what it reaches.
fn assert_edges(run: &AnalysisRun<'_>, owner: ItemId, want: &[(&str, Option<&str>)], label: &str) {
    let body = run.body_of(owner).expect("it has a body");
    let facts = &run.krates[owner.target].bodies[body].facts;
    let got: Vec<_> = run
        .edges_from(owner.target, body)
        .iter()
        .map(|edge| {
            let path = match edge.kind {
                PathKind::Call(_) => &facts.calls[edge.fact].path,
                PathKind::Construct => &facts.constructs[edge.fact].path,
                PathKind::Pattern => &facts.patterns[edge.fact].path,
            };
            (path.join("::"), edge.item.map(|item| shown(run, item)))
        })
        .collect();
    let want: Vec<_> = want
        .iter()
        .map(|&(p, r)| (p.into(), r.map(Into::into)))
        .collect();
    assert_eq!(got, want, "{label}");
}

const TABLE: &str = "pub struct Table;\n\
    impl Table { pub fn new() -> Table { Table } pub fn make() -> Self { Self::new() } }\n\
    impl Default for Table { fn default() -> Self { Self::new() } }\n\
    pub trait Shape { fn area(&self) -> u8; fn twice(&self) -> u8 { Self::area(self) * 2 } }\n\
    pub enum Mode { Fast }\n\
    impl Mode { pub fn fast() -> Self { Self::Fast } }\n\
    impl Default for Mode { fn default() -> Self { Self::Fast } }\n\
    pub fn build() -> Table { Table::new() }\npub fn fallback() -> Table { Table::default() }\n\
    pub fn spread(s: &dyn Shape) -> u8 { Shape::area(s) }\n\
    pub fn pick() -> fn() -> Table { Table::new }\npub fn pick_mode() -> Mode { Mode::Fast }\n\
    fn hidden() {}\n";

const TABLE_EDGES: &[(&str, &str, Option<&str>)] = &[
    ("build", "Table::new", Some("0:Table::new")),
    ("Table::make", "Self::new", Some("0:Table::new")),
    ("pick", "Table::new", Some("0:Table::new")),
    ("Table::default", "Self::new", None),
    ("Shape::twice", "Self::area", None),
    ("fallback", "Table::default", None),
    ("spread", "Shape::area", None),
    ("pick_mode", "Mode::Fast", Some("0:Mode::Fast")),
    ("Mode::fast", "Self::Fast", Some("0:Mode::Fast")),
    ("Mode::default", "Self::Fast", Some("0:Mode::Fast")),
];

type Corrupt = fn(&mut AnalysisRun<'_>);

const BROKEN_VIEWS: &[(&str, Corrupt, &str)] = &[
    ("unsorted edges", |r| r.edges.reverse(), "edges"),
    ("unsorted uses", |r| r.uses.reverse(), "observed uses"),
    (
        "missing path",
        |r| r.uses.retain(|u| !matches!(u.kind, UseKind::Path(_))),
        "edge",
    ),
    (
        "phantom decl",
        |r| r.census.declarations.extend([("phantom".into(), 1)]),
        "phantom",
    ),
    (
        "bad edges_in",
        |r| r.edges_in.values_mut().next().unwrap().push(999),
        "indexed",
    ),
];

#[test]
fn a_binary_uses_the_links_to_its_own_library_for_body_edges() {
    let fx = fixture(&[
        ("Cargo.toml", "[package]\nname = \"gauge\"\n"),
        (
            "src/lib.rs",
            "pub struct Dial;\nimpl Dial { pub fn new() -> Dial { Dial } }\npub fn measure() -> u8 { 1 }\n",
        ),
        (
            "src/main.rs",
            "fn main() {\n    let _dial = gauge::Dial::new();\n    let _level = gauge::measure();\n}\n",
        ),
    ]);
    let run = run(&fx);
    let kinds: Vec<TargetKind> = run.targets.iter().map(|t| t.kind).collect();
    assert_eq!(kinds, [TargetKind::Lib, TargetKind::Bin]);
    assert!(run.targets[0].deps.is_empty(), "no self dependency");
    assert_eq!(run.targets[1].deps.get("gauge"), Some(&0));
    let main = item(&run, 1, "main");
    assert_edges(
        &run,
        main,
        &[
            ("gauge::Dial::new", Some("0:Dial::new")),
            ("gauge::measure", Some("0:measure")),
        ],
        "main",
    );
    let body = run.body_of(main).expect("main has a body");
    let binary = &run.krates[1];
    let calls = &binary.bodies[body].facts.calls;
    let measure = item(&run, 0, "measure");
    let full = calls[1].full_ref;
    assert_eq!(binary.refs[full].foreign.unwrap().krate, 0);
    assert_eq!(run.item_of_ref(1, full), Some(measure));
    assert_eq!(
        run.observed(measure).targets,
        [1].into(),
        "the binary uses it"
    );
    let dial = item(&run, 0, "Dial");
    let prefix = calls[0].prefix_ref.unwrap();
    assert_eq!(
        binary.refs[prefix].foreign,
        Some(CrossRef {
            krate: 0,
            reach: Reach::Decl(0),
        })
    );
    assert_eq!(run.decl_of_ref(1, prefix), Some((0, 0)));
    assert!(
        run.uses_of(dial)
            .iter()
            .any(|u| matches!(u.kind, UseKind::Qualifier(_)))
    );
}

#[test]
fn an_explicit_dependency_can_take_the_sibling_library_name() {
    let fx = packages(
        &[
            (
                "gauge/Cargo.toml",
                "[package]\nname = 'gauge'\n[lib]\nname = 'dial_lib'\n\
                 [dependencies]\ndial-lib = { package = 'meter', path = '../meter' }\n",
            ),
            ("gauge/src/lib.rs", "pub struct Dial;\n"),
            ("gauge/src/main.rs", "pub fn read(_: dial_lib::Dial) {}\n"),
            ("meter/Cargo.toml", "[package]\nname = 'meter'\n"),
            ("meter/src/lib.rs", "pub struct Dial;\n"),
        ],
        &["gauge", "meter"],
    );
    let run = run(&fx);
    let stems: Vec<_> = run.targets.iter().map(|info| info.stem.as_str()).collect();
    assert_eq!(stems, ["dial_lib", "gauge", "meter"]);
    assert_eq!(run.targets[1].deps.get("dial_lib"), Some(&2));
    assert_eq!(run.item_of_ref(1, 0), Some(item(&run, 2, "Dial")));
    assert_eq!(run.crate_graph[1], [(2, 1)].into());
}

#[test]
fn a_local_module_shadows_the_sibling_library_except_on_a_global_path() {
    let fx = fixture(&[
        MANIFEST,
        ("src/lib.rs", "pub struct Dial;\n"),
        (
            "src/main.rs",
            "mod t { pub struct Dial; }\nfn read(_: t::Dial, _: ::t::Dial) {}\n",
        ),
    ]);
    let run = run(&fx);
    assert_eq!(run.item_of_ref(1, 0), Some(item(&run, 1, "t::Dial")));
    assert_eq!(run.krates[1].refs[0].foreign, None);
    assert_eq!(run.item_of_ref(1, 1), Some(item(&run, 0, "Dial")));
}

#[test]
fn type_variant_and_self_paths_resolve_or_stay_unresolved() {
    let fx = fixture(&[MANIFEST, ("src/lib.rs", TABLE)]);
    let run = run(&fx);
    for &(owner, path, reached) in TABLE_EDGES {
        assert_edges(&run, item(&run, 0, owner), &[(path, reached)], owner);
    }
    let pick = item(&run, 0, "pick");
    let escapes = run.edges_from(0, run.body_of(pick).unwrap());
    assert_eq!(escapes[0].kind, PathKind::Call(Role::ValueEscape));
    assert_eq!(run.edges_to(item(&run, 0, "Table::new")).count(), 3);
    assert_eq!(run.edges_to(item(&run, 0, "Mode::Fast")).count(), 3);
    let default = item(&run, 0, "Table::default");
    assert!(matches!(default.item, ItemRef::TraitImpl(..)));
    let prefix = run.edges_from(0, run.body_of(default).unwrap())[0].prefix;
    assert_eq!(prefix.map(|p| shown(&run, p)).as_deref(), Some("0:Table"));
    let members: Vec<String> = run
        .members(0, 0)
        .map(|(item, _)| shown(&run, ItemId { target: 0, item }))
        .collect();
    assert_eq!(
        members,
        ["0:Table::new", "0:Table::make", "0:Table::default"]
    );
    assert!(
        run.on_surface(item(&run, 0, "Table"))
            && run.on_surface(item(&run, 0, "Table::new"))
            && run.on_surface(item(&run, 0, "Mode::Fast"))
            && !run.on_surface(item(&run, 0, "hidden"))
    );
}

const PROBE: &str = "/// Reads the level.\n\
    ///\n\
    /// ```\n\
    /// let level = probe::reading();\n\
    /// ```\n\
    ///\n\
    /// ```ignore\n\
    /// probe::ignored();\n\
    /// ```\n\
    pub fn reading() -> u8 { 1 }\n\
    pub fn spare() -> u8 { 2 }\n\
    #[cfg(test)]\n\
    mod tests {\n\
    #[test]\n\
    fn inline() { assert_eq!(super::reading(), 1); }\n\
    }\n\
    #[cfg(test)]\n\
    mod outside;\n";

fn probe() -> Fixture {
    fixture(&[
        ("Cargo.toml", "[package]\nname = \"probe\"\n"),
        ("src/lib.rs", PROBE),
        (
            "src/outside.rs",
            "#[test]\nfn loaded() { assert_eq!(crate::reading(), 1); }\n",
        ),
        (
            "tests/it.rs",
            "#[test]\nfn external() { assert_eq!(probe::reading(), 1); }\n",
        ),
    ])
}

#[test]
fn test_modules_test_files_package_tests_and_doc_tests_are_their_own_contexts() {
    let fx = probe();
    let run = run(&fx);
    let census = &run.census;
    let places: Vec<(&str, Context)> = census
        .paths_ending("reading")
        .map(|p| (census.sources[p.source].rel.as_str(), p.context))
        .collect();
    assert_eq!(
        places,
        [
            ("src/lib.rs", Context::Test),
            ("src/outside.rs", Context::Test),
            ("tests/it.rs", Context::Test),
            ("src/lib.rs", Context::Doctest),
        ]
    );
    let reading = item(&run, 0, "reading");
    let doctest = census
        .sources
        .iter()
        .find(|s| s.context == Context::Doctest)
        .unwrap();
    assert_eq!(Some(doctest.line), run.loc(reading).map(|loc| loc.line));
    assert!(
        census.token_hits("ignored").is_empty(),
        "an ignored block is no doc test"
    );
    let observed = run.observed(reading);
    assert_eq!(observed.contexts, [Context::Test, Context::Doctest].into());
    assert!(
        run.uses_of(reading)
            .iter()
            .all(|u| matches!(u.kind, UseKind::Qualified(_)))
    );
    assert_eq!(run.uses_of(item(&run, 0, "spare")), []);
    let count = run.name_count(reading).unwrap();
    let by = |target, context| count.by_place.get(&(0, target, context)).copied();
    assert_eq!(by(Some(0), Context::Production), Some(1), "the declaration");
    assert_eq!(
        by(Some(0), Context::Test),
        Some(2),
        "the test module and file"
    );
    assert_eq!(by(None, Context::Test), Some(1), "the package test");
    assert_eq!(by(Some(0), Context::Doctest), Some(1));
}

#[test]
fn a_name_use_count_leaves_out_one_hit_per_declaration() {
    let fx = fixture(&[
        MANIFEST,
        (
            "src/lib.rs",
            "pub fn alpha() -> u8 { 1 }\npub fn beta() -> u8 { alpha() }\n\
             pub mod inner { pub fn alpha() -> u8 { 2 } }\n",
        ),
    ]);
    let run = run(&fx);
    let count = |name: &str| {
        let c = run.census.count(name);
        (c.total(), c.declared, c.uses())
    };
    assert_eq!(count("alpha"), (3, 2, 1));
    assert_eq!(count("beta"), (1, 1, 0));
    assert_eq!(count("inner"), (1, 1, 0));
    assert_eq!(count("u8"), (3, 0, 3));
    let alpha = item(&run, 0, "inner::alpha");
    assert_eq!(run.name_count(alpha).map(|c| c.uses()), Some(1));
}

#[test]
fn a_broken_view_fails_validation() {
    let fx = fixture(&[MANIFEST, ("src/lib.rs", TABLE)]);
    let build = || AnalysisRun::build(&fx.krates, &fx.targets, &fx.packages, &[]);
    build().validate().unwrap();
    for &(label, corrupt, expected) in BROKEN_VIEWS {
        let mut run = build();
        corrupt(&mut run);
        let err = run.validate().unwrap_err();
        assert!(err.contains(expected), "{label}: {err}");
    }
}

#[test]
fn the_view_is_the_same_wherever_and_however_often_it_is_built() {
    let (first, second) = (probe(), probe());
    let shown = |fx: &Fixture| {
        format!(
            "{:?}",
            AnalysisRun::build(&fx.krates, &fx.targets, &fx.packages, &[])
        )
    };
    assert_eq!(shown(&first), shown(&second));
    assert_eq!(shown(&first), shown(&first));
}
