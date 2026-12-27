//! Outlines the crates of a run in two phases: every crate is read and
//! resolved against one fixed crate map, then each target's markdown is
//! rendered from the run's analysis view and each crate's HTML document is
//! built and rendered, a facade's as its public API, all in memory, ready
//! to write, with the index of the markdown and the one HTML file, which
//! holds every page.

use std::collections::BTreeMap;
use std::fs;
use std::iter;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};

use crate::config::Plan;
use crate::html::document::Document;
use crate::html::layout::Block;
use crate::html::render_html::Anchors;
use crate::html::{browse, document, facade_page, layout, order, render_html, review, root_page};
use crate::inputs::{self, Chosen};
use crate::md::slop::{AnalysisTarget, RenderInput};
use crate::md::{Format, leads, slop};
use crate::model::{Crate, Loc, Warning};
use crate::root::{Target, TargetKind};
use crate::source_links::LinkBase;
use crate::{
    access, analysis, attach, collect, index, manifest, modtree, module_graph, resolve, roles,
    spellings, surface, test_support,
};

/// What a run would write and what it reports.
#[derive(Debug, Default)]
pub(crate) struct Outcome {
    /// Each file the run writes, with its text: for each target in output
    /// stem order its markdown outline, then the markdown index, and the
    /// one HTML file, which holds every target's page.
    pub(crate) files: Vec<(PathBuf, String)>,
    pub(crate) warnings: Vec<Warning>,
    pub(crate) unresolved: usize,
    pub(crate) ambiguous: usize,
    /// How many items the markdown's spelling records name, over every
    /// target: the outside items written more than one way.
    pub(crate) spelled: usize,
    /// A note for each `quiet` entry of the config that drops no lead.
    pub(crate) notes: Vec<String>,
}

/// The HTML document for a target, with the base its source links are
/// measured from.
struct Built {
    doc: Document,
    link_base: LinkBase,
}

/// Outlines every target of the chosen crates in memory: a markdown file
/// for analysis and an HTML file for browsing, each in its own folder. No
/// output depends on the order the crates are processed in: targets are
/// handled in output stem order, and each crate resolves against the same
/// map. Every outline carries `stamp` on its first line.
///
/// # Errors
/// Returns an error when two targets would write the same file or a crate
/// cannot be read.
pub(crate) fn outline(
    chosen: &Chosen,
    plan: &Plan,
    stamp: &str,
    format: Format,
) -> Result<Outcome> {
    let markdown = plan.markdown_dir();
    let html_dir = plan.base();
    let targets = targets(chosen)?;
    let mut outcome = Outcome::default();
    let mut krates = Vec::new();
    for &(p, target) in &targets {
        let dir = &chosen.packages[p].input.dir;
        let tree = modtree::walk(dir, &target.root)?;
        let mut krate = collect::collect(tree, dir, &target.crate_name, &target.title);
        test_support::mark(&mut krate);
        let tally = resolve::resolve(&mut krate);
        outcome.unresolved += tally.unresolved;
        outcome.ambiguous += tally.ambiguous;
        krates.push(krate);
    }
    let deps = crate_map(chosen, &targets);
    resolve::link(&mut krates, &deps);
    let analyzed = analyze(chosen, &targets, &krates, deps, plan, stamp, format)?;
    let texts = analyzed.texts;
    outcome.spelled = analyzed.spelled;
    outcome.notes = analyzed.notes;
    let mut docs: Vec<Built> = Vec::with_capacity(targets.len());
    let per_target = (krates.iter_mut().zip(&targets))
        .zip(&analyzed.surfaces)
        .zip(analyzed.stamps)
        .zip(&analyzed.graph);
    for ((((krate, &(p, _)), surface), stamps), graph) in per_target {
        access::apply_stamps(krate, stamps);
        let others = attach::attach(krate);
        let spellings = spellings::find(krate);
        let blocks: Vec<Block> = (0..krate.decls.len())
            .map(|d| layout::decl::decl_block(krate, d))
            .collect();
        let order = order::order(krate, &blocks);
        let link_base = LinkBase::new(&chosen.packages[p].input.dir, html_dir)
            .context("cannot resolve the crate and output directories")?;
        let doc = document::build(
            krate,
            &others,
            &order,
            &blocks,
            &spellings,
            surface,
            graph,
            Some(&link_base),
        );
        docs.push(Built { doc, link_base });
    }
    let kinds: Vec<TargetKind> = targets.iter().map(|(_, target)| target.kind).collect();
    let named: Option<Vec<bool>> = plan.facades.as_ref().map(|facades| {
        (targets.iter())
            .map(|&(p, _)| facades.names(&chosen.packages[p].dir))
            .collect()
    });
    let roles = roles::of(
        &kinds,
        &analyzed.surfaces,
        &analyzed.crate_graph,
        named.as_deref(),
    );
    for ((page, role), surface) in docs.iter_mut().zip(&roles.each).zip(&analyzed.surfaces) {
        if *role == roles::Role::Facade {
            facade_page::keep_public(&mut page.doc, surface);
        }
    }
    let run: Vec<Anchors> = (targets.iter().zip(&docs))
        .map(|(&(_, target), page)| Anchors {
            file: format!("{}.html", target.stem),
            ids: page.doc.decl_ids.clone(),
            values: page.doc.value_ids.clone(),
        })
        .collect();
    let links: Vec<Box<dyn Fn(Loc) -> String + '_>> = (krates.iter().zip(&docs))
        .map(|(krate, page)| {
            Box::new(move |loc: Loc| {
                let loc = krate.real_loc(loc);
                page.link_base
                    .target(&krate.files[loc.file].rel, Some(loc.line))
            }) as Box<dyn Fn(Loc) -> String + '_>
        })
        .collect();
    let owners: Vec<facade_page::Owner<'_>> = (targets.iter().zip(&krates).zip(&docs).zip(&links))
        .map(|(((&(_, target), krate), page), link)| facade_page::Owner {
            krate,
            doc: &page.doc,
            links: Some(&**link),
            file: format!("{}.html", target.stem),
        })
        .collect();
    let facades: Vec<facade_page::Facade<'_>> = (0..owners.len())
        .filter(|&t| roles.each[t] == roles::Role::Facade)
        .map(|t| facade_page::Facade {
            index: t,
            owners: &owners,
            surface: &analyzed.surfaces[t],
            run: &run,
            used_by: (0..owners.len())
                .filter(|&user| analyzed.crate_graph[user].contains_key(&t))
                .collect(),
            users: &analyzed.users,
        })
        .collect();
    let exports = facade_page::exports(&facades);
    let mut entries = Vec::new();
    let mut rows = Vec::new();
    let mut api = Vec::new();
    let mut unused = Vec::new();
    let mut pages = Vec::new();
    let per_target = (targets.iter().enumerate())
        .zip(&docs)
        .zip(&krates)
        .zip(texts);
    for ((((t, &(p, target)), page), krate), text) in per_target {
        let stem = |other: usize| targets[other].1.stem.clone();
        let uses = (analyzed.crate_graph[t].iter())
            .map(|(&other, &items)| (stem(other), items))
            .collect();
        let used_by = (analyzed.crate_graph.iter().enumerate())
            .filter_map(|(other, edges)| Some((stem(other), *edges.get(&t)?)))
            .collect();
        let dir = shown(&chosen.base, &chosen.packages[p].dir);
        let prefix = (chosen.packages.len() > 1 && dir != ".").then(|| dir.replace('\\', "/"));
        let dashed = target.title.replace('_', "-");
        let titles = [
            target.title.as_str(),
            target.crate_name.as_str(),
            dashed.as_str(),
        ];
        rows.push(root_page::Row {
            stem: target.stem.clone(),
            title: target.title.clone(),
            dir: dir.clone(),
            summary: root_page::summary(page.doc.crate_docs.as_ref(), &page.doc.refs, &titles),
        });
        entries.push(index::Entry {
            stem: target.stem.clone(),
            dir,
            followed: chosen.packages[p].followed,
            bytes: text.len(),
            uses,
            used_by,
        });
        let path = markdown.join(format!("{}.md", target.stem));
        outcome.files.push((path, text));
        let made = if let Some(facade) = facades.iter().find(|facade| facade.index == t) {
            facade_page::fragment(facade, &exports, stamp)
        } else {
            let own = &owners[t];
            facade_page::Rendered {
                content: render_html::fragment(own.doc, own.links, &run, stamp),
                headings: Vec::new(),
                unused: 0,
            }
        };
        api.push(made.headings);
        unused.push(made.unused);
        pages.push((target.stem.clone(), page.doc.title.clone(), made.content));
        outcome
            .warnings
            .extend(krate.warnings.iter().map(|warning| Warning {
                file: match &prefix {
                    Some(prefix) => format!("{prefix}/{}", warning.file),
                    None => warning.file.clone(),
                },
                line: warning.line,
                message: warning.message.clone(),
            }));
    }
    let mut catalog = index::render(&entries);
    catalog.push_str(&analyzed.workspace_evidence);
    outcome.files.push((markdown.join(index::FILE), catalog));
    let name = chosen.base.file_name().map_or_else(
        || "Outlines".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let overview = root_page::Overview {
        name: &name,
        rows: &rows,
        roles: &roles,
        declarations: (run.iter())
            .flat_map(|page| page.ids.iter().chain(page.values.values()))
            .filter(|id| !id.is_empty())
            .count(),
        entries: &entries,
        unused: &unused,
    };
    let review = review::render(&overview, &owners, &analyzed.surfaces, &kinds);
    let content = root_page::fragment(&overview, stamp);
    let overview = browse::Page {
        stem: browse::INDEX,
        title: &name,
        content: &content,
    };
    let pages: Vec<browse::Page<'_>> = iter::once(overview)
        .chain(pages.iter().map(|(stem, title, content)| browse::Page {
            stem,
            title,
            content,
        }))
        .collect();
    let path = html_dir.join(browse::FILE);
    let old = fs::read_to_string(&path).ok();
    let search = browse::search(&run, &api);
    let text = browse::file(stamp, &pages, &search, &review, old.as_deref());
    outcome.files.push((path, text));
    Ok(outcome)
}

/// What the analysis of a run yields beside the HTML.
struct Analyzed {
    /// Cross-target comparisons and cycle leads for the Markdown index.
    workspace_evidence: String,
    /// Each target's markdown, in target order.
    texts: Vec<String>,
    /// How many items the spelling records name.
    spelled: usize,
    /// A note for each `quiet` entry that drops no lead.
    notes: Vec<String>,
    /// Each target's public surface, empty for a target that is no library.
    surfaces: Vec<Vec<surface::Entry>>,
    /// How far each target's nodes reach, for the HTML.
    stamps: Vec<access::Stamps>,
    /// Each target's module graph, for the HTML.
    graph: module_graph::Graph,
    /// For each target, the other targets whose items it uses, each with
    /// how many distinct items, for the index.
    crate_graph: Vec<BTreeMap<usize, usize>>,
    /// The other targets that use each item, for the facades' pages.
    users: module_graph::Users,
}

/// Builds the run's analysis view from its resolved, unattached crates and
/// its packages with `deps`, the crate map that resolution used, and the
/// plan's boilerplate texts, finds its leads less those the plan's quiet
/// entries drop, and renders each target's markdown from them for the
/// plan's markdown folder, in target order. Debug builds check the facts,
/// the view, and the leads first.
///
/// # Errors
/// Returns an internal error when a fact, the view, or a lead breaks an
/// invariant, or a record cannot be written; and an error when a crate's
/// folder or the markdown folder cannot be resolved.
fn analyze(
    chosen: &Chosen,
    targets: &[(usize, &Target)],
    krates: &[Crate],
    deps: Vec<BTreeMap<String, usize>>,
    plan: &Plan,
    stamp: &str,
    format: Format,
) -> Result<Analyzed> {
    let markdown = &plan.markdown_dir();
    if cfg!(debug_assertions) {
        for krate in krates {
            collect::check::validate_body_facts(krate)?;
        }
        for package in &chosen.packages {
            collect::check::validate_package_facts(package)?;
        }
    }
    let (infos, packages) = analysis::inputs(chosen, targets, krates, deps);
    let run = analysis::AnalysisRun::build(krates, &infos, &packages, &plan.boilerplate);
    if cfg!(debug_assertions) {
        run.validate().map_err(|why| {
            anyhow!("internal error: the analysis of the run breaks an invariant: {why}")
        })?;
    }
    let found = leads::find_for(&run, &plan.quiet, format);
    let leads = found.leads;
    if cfg!(debug_assertions) {
        leads::validate(&leads, &run).map_err(|why| {
            anyhow!("internal error: the leads of the run break an invariant: {why}")
        })?;
    }
    let mut texts = Vec::new();
    for (t, &(p, target)) in targets.iter().enumerate() {
        let link_base = LinkBase::new(&chosen.packages[p].input.dir, markdown)
            .context("cannot resolve the crate and output directories")?;
        let input = RenderInput {
            format,
            analysis_target: AnalysisTarget {
                run: &run,
                target: t,
            },
            leads: &leads,
            quieted: found.quieted[t],
            stamp,
            target_kind: target.kind,
            shown_dir: shown(&chosen.base, &chosen.packages[p].dir),
            root: link_base.root(),
        };
        texts.push(
            slop::render(&input).context("internal error: a markdown record cannot be written")?,
        );
    }
    let spelled = (0..targets.len())
        .map(|t| slop::lists::spelled(&run, t).len())
        .sum();
    let stamps = (0..targets.len())
        .map(|t| access::stamps(&run, t))
        .collect();
    let users = module_graph::users(&run);
    let workspace_evidence = slop::workspace_evidence(&run, &users, &leads);
    let analysis::AnalysisRun {
        surfaces,
        graph,
        crate_graph,
        ..
    } = run;
    Ok(Analyzed {
        workspace_evidence,
        texts,
        spelled,
        notes: found.notes,
        surfaces,
        stamps,
        graph,
        crate_graph,
        users,
    })
}

/// Shows a crate folder below the base of the run with forward slashes,
/// the base itself as `.`, and a folder outside it in full.
fn shown(base: &Path, dir: &Path) -> String {
    match manifest::relative(base, dir) {
        Some(rel) if rel.is_empty() => ".".to_owned(),
        Some(rel) => rel,
        None => dir.display().to_string(),
    }
}

/// Lists every target of the run in output stem order, each with the index
/// of its crate, and fails when two targets would write the same file.
pub(crate) fn targets(chosen: &Chosen) -> Result<Vec<(usize, &Target)>> {
    let mut targets: Vec<(usize, &Target)> = chosen
        .packages
        .iter()
        .enumerate()
        .flat_map(|(p, package)| package.input.targets.iter().map(move |t| (p, t)))
        .collect();
    targets.sort_by(|a, b| a.1.stem.cmp(&b.1.stem).then(a.0.cmp(&b.0)));
    let mut outputs = BTreeMap::new();
    for &(second, target) in &targets {
        let name = |p: usize| inputs::shown(&chosen.base, &chosen.packages[p].dir);
        if !crate::folders::valid_stem(&target.stem) {
            bail!(
                "{} has invalid output name {:?}: expected a single file name",
                name(second),
                target.stem
            );
        }
        let file = format!("{}.md", target.stem);
        let key = crate::folders::output_key(Path::new(&file));
        if let Some((first, previous)) = outputs.insert(key, (second, file.clone())) {
            if previous != file {
                bail!(
                    "{} and {} have conflicting output names md/{previous} and md/{file}",
                    name(first),
                    name(second)
                );
            }
            bail!(
                "{} and {} would both write md/{file} and use the same page in index.html",
                name(first),
                name(second)
            );
        }
    }
    Ok(targets)
}

/// Maps, for each target, every dependency name it may write to the index
/// of that dependency's library target in the run. A binary can also name
/// its package's library unless an explicit dependency takes that name.
pub(crate) fn crate_map(
    chosen: &Chosen,
    targets: &[(usize, &Target)],
) -> Vec<BTreeMap<String, usize>> {
    let libs: BTreeMap<&Path, usize> = targets
        .iter()
        .enumerate()
        .filter(|(_, (_, target))| target.kind == TargetKind::Lib)
        .map(|(i, &(p, _))| (chosen.packages[p].dir.as_path(), i))
        .collect();
    targets
        .iter()
        .map(|&(p, target)| {
            let package = &chosen.packages[p];
            let mut deps: BTreeMap<_, _> = package
                .deps
                .iter()
                .filter(|dep| dep.dir != package.dir)
                .filter_map(|dep| {
                    let &lib = libs.get(dep.dir.as_path())?;
                    let name = if dep.renamed {
                        dep.key.replace('-', "_")
                    } else {
                        targets[lib].1.crate_name.clone()
                    };
                    Some((name, lib))
                })
                .collect();
            if let (TargetKind::Bin, Some(&lib)) = (target.kind, libs.get(package.dir.as_path())) {
                deps.entry(targets[lib].1.crate_name.clone()).or_insert(lib);
            }
            deps
        })
        .collect()
}
