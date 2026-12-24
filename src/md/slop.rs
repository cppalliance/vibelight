//! Builds the shared evidence for both target formats, before impls are attached.
//! Keep the presentation independent of what the analysis retains. The JSON
//! Lines writer splits large records only after the Markdown writer branches off.

#[cfg(test)]
mod check;
mod contract;
mod facts;
mod items;
pub(crate) mod lists;
mod markdown;
mod prose;
mod split;
mod wire;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use anyhow::{Result, bail};
use serde_json::Value;

use crate::access::{Accesses, spell, spelled, written};
use crate::analysis::AnalysisRun;
use crate::md::leads::Lead;
use crate::md::slop::facts::{Facts, module_path};
use crate::md::slop::split::{LINE_CAP, Node};
use crate::model::{self, Crate, ModId, Vis, path_order};
use crate::root::TargetKind;
use crate::stamp;

/// The schema version the outline header carries.
pub(crate) const SCHEMA: u32 = 2;

/// Kept separate from the record schema so the review can evolve on its own.
const REVIEW_PROMPT: &str = include_str!("review.md");
const JSONL_GUIDE: &str = include_str!("jsonl.md");

pub(crate) const MARKER: &str = "<!-- vibelight-outline -->";

fn preamble() -> String {
    format!(
        "{MARKER}\n\n{}\n\n{}\n\n```jsonl\n",
        REVIEW_PROMPT.trim(),
        JSONL_GUIDE.trim()
    )
}

/// A source line, written as one string: `<file>:<line>`, or
/// `<stem>:<file>:<line>` for a file of another target of the run. The
/// file is relative to the crate, with forward slashes, and holds no
/// colon, so a reader splits the string from the right.
#[derive(Clone, Debug, Default)]
pub(crate) struct Loc {
    /// The outline stem of the other target of the run that holds the file.
    pub(crate) stem: Option<String>,
    pub(crate) file: String,
    pub(crate) line: u32,
}

impl fmt::Display for Loc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(stem) = &self.stem {
            write!(f, "{stem}:")?;
        }
        write!(f, "{}:{}", self.file, self.line)
    }
}

/// Builds a JSON object whose keys print in insertion order, skipping
/// optional fields when empty or absent.
pub(crate) struct Obj(Vec<(String, Node)>);

impl Obj {
    /// Starts an empty object.
    pub(crate) fn empty() -> Obj {
        Obj(Vec::new())
    }

    /// Starts a record object tagged with `"k": kind`.
    pub(crate) fn new(kind: &str) -> Obj {
        let mut obj = Obj::empty();
        obj.str("k", kind);
        obj
    }

    /// Adds a required string field.
    pub(crate) fn str(&mut self, key: &str, value: impl Into<String>) -> &mut Self {
        self.0.push((key.to_owned(), Node::Text(value.into())));
        self
    }

    /// Adds an optional string field when present.
    pub(crate) fn opt_str(&mut self, key: &str, value: Option<impl Into<String>>) -> &mut Self {
        if let Some(value) = value {
            self.str(key, value);
        }
        self
    }

    /// Adds a required scalar number field.
    pub(crate) fn num(&mut self, key: &str, value: impl Into<Value>) -> &mut Self {
        self.0.push((key.to_owned(), Node::Scalar(value.into())));
        self
    }

    /// Adds an optional count field when present.
    pub(crate) fn opt_num(&mut self, key: &str, value: Option<usize>) -> &mut Self {
        if let Some(value) = value {
            self.num(key, value);
        }
        self
    }

    /// Adds a boolean flag field only when `set` is true.
    pub(crate) fn flag(&mut self, key: &str, set: bool) -> &mut Self {
        if set {
            self.0
                .push((key.to_owned(), Node::Scalar(Value::Bool(true))));
        }
        self
    }

    /// Adds a required location string field.
    pub(crate) fn loc(&mut self, key: &str, loc: &Loc) -> &mut Self {
        self.str(key, loc.to_string())
    }

    /// Adds a required list of location strings.
    pub(crate) fn locs(&mut self, key: &str, locs: &[Loc]) -> &mut Self {
        let items = locs.iter().map(|loc| Node::Text(loc.to_string())).collect();
        self.0.push((key.to_owned(), Node::List(items)));
        self
    }

    /// Adds an optional list of location strings when non-empty.
    pub(crate) fn opt_locs(&mut self, key: &str, locs: &[Loc]) -> &mut Self {
        if !locs.is_empty() {
            self.locs(key, locs);
        }
        self
    }

    /// Adds a required list of strings.
    pub(crate) fn strs(
        &mut self,
        key: &str,
        items: impl IntoIterator<Item = impl Into<String>>,
    ) -> &mut Self {
        let list = items.into_iter().map(|s| Node::Text(s.into())).collect();
        self.0.push((key.to_owned(), Node::List(list)));
        self
    }

    /// Adds an optional list of strings when non-empty.
    pub(crate) fn opt_strs(
        &mut self,
        key: &str,
        items: impl IntoIterator<Item = impl Into<String>>,
    ) -> &mut Self {
        let list: Vec<Node> = items.into_iter().map(|s| Node::Text(s.into())).collect();
        if !list.is_empty() {
            self.0.push((key.to_owned(), Node::List(list)));
        }
        self
    }

    /// Adds a required list of nodes.
    pub(crate) fn list(&mut self, key: &str, items: Vec<Node>) -> &mut Self {
        self.0.push((key.to_owned(), Node::List(items)));
        self
    }

    /// Adds an optional list of nodes when non-empty.
    pub(crate) fn opt_list(&mut self, key: &str, items: Vec<Node>) -> &mut Self {
        if !items.is_empty() {
            self.list(key, items);
        }
        self
    }

    /// Adds an optional child node when present.
    pub(crate) fn opt_node(&mut self, key: &str, value: Option<Node>) -> &mut Self {
        if let Some(value) = value {
            self.0.push((key.to_owned(), value));
        }
        self
    }

    /// Adds an optional string-to-count map when non-empty.
    pub(crate) fn opt_counts(&mut self, key: &str, map: &BTreeMap<String, usize>) -> &mut Self {
        if !map.is_empty() {
            let entries = (map.iter())
                .map(|(k, &v)| (k.clone(), Node::Scalar(v.into())))
                .collect();
            self.0.push((key.to_owned(), Node::Map(entries)));
        }
        self
    }

    /// Finishes the object into a [`Node::Map`].
    pub(crate) fn build(self) -> Node {
        Node::Map(self.0)
    }
}

/// One target of the run's analysis view.
#[derive(Clone, Copy)]
pub(crate) struct AnalysisTarget<'a> {
    pub(crate) run: &'a AnalysisRun<'a>,
    pub(crate) target: usize,
}

/// What one target's markdown is rendered from: the target's analysis view
/// and the run's leads, and what depends on where the run writes, which the
/// analysis view never holds.
pub(crate) struct RenderInput<'a> {
    pub(crate) format: super::Format,
    pub(crate) analysis_target: AnalysisTarget<'a>,
    /// Every lead of the run; the outline prints those it is named in.
    pub(crate) leads: &'a [Lead],
    /// How many leads the config's `quiet` entries dropped from this
    /// outline.
    pub(crate) quieted: usize,
    pub(crate) stamp: &'a str,
    pub(crate) target_kind: TargetKind,
    /// The crate's folder below the base of the run, `.` for the base.
    pub(crate) shown_dir: String,
    /// The crate's folder from the markdown folder, with forward slashes.
    pub(crate) root: String,
}

/// Where a record sorts in its module: the module's own record first, then
/// its re-exports by their text, since rustfmt reorders `use` items, then
/// the rest by file and line.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rank {
    Own,
    /// A re-export, under its text.
    Reexport(String),
    Item {
        file: String,
        line: u32,
    },
}

/// One record of the catalog and the `doc` record after it, with where it
/// sorts in its module.
struct Entry {
    /// Show this declaration with the API, before other declarations and body facts.
    public: bool,
    module: ModId,
    rank: Rank,
    records: Vec<Node>,
}

/// A target's outline while its records are built.
pub(crate) struct Outline<'a> {
    pub(crate) target: AnalysisTarget<'a>,
    pub(crate) facts: Facts<'a>,
    entries: Vec<Entry>,
    /// Splitting API from internal declarations can separate an inherent
    /// method from the exact impl header it belongs to.
    include_inherent_headers: bool,
}

impl<'a> Outline<'a> {
    /// Returns the crate of this outline's target.
    pub(crate) fn krate(&self) -> &'a Crate {
        &self.target.run.krates[self.target.target]
    }

    /// Returns a source line of target `target` as this outline writes it,
    /// in a real file: a line an expansion wrote is its invocation's.
    pub(crate) fn loc(&self, target: usize, loc: model::Loc) -> Loc {
        let run = self.target.run;
        let krate = &run.krates[target];
        let loc = krate.real_loc(loc);
        Loc {
            stem: (target != self.target.target).then(|| run.targets[target].stem.clone()),
            file: krate.files[loc.file].rel.replace('\\', "/"),
            line: loc.line,
        }
    }

    /// Returns a source line of this outline's target.
    pub(crate) fn own(&self, loc: model::Loc) -> Loc {
        self.loc(self.target.target, loc)
    }

    /// Returns the macro whose invocation wrote a location of this outline's
    /// target, such as `events!`, or `None` for a location in a real file.
    pub(crate) fn via(&self, loc: model::Loc) -> Option<&'a str> {
        self.krate().via(loc.file)
    }

    /// Adds a catalog record of module `module`, written at `at`, with its
    /// doc text, when it has one, in a `doc` record after it. A record an
    /// expansion wrote sorts at its invocation.
    pub(crate) fn push(
        &mut self,
        module: ModId,
        at: model::Loc,
        public: bool,
        record: Node,
        doc: Doc<'_>,
    ) {
        let krate = self.krate();
        let at = krate.real_loc(at);
        let rank = Rank::Item {
            file: krate.files[at.file].rel.replace('\\', "/"),
            line: at.line,
        };
        self.push_ranked(rank, module, public, record, doc);
    }

    /// Adds a catalog record of module `module` that sorts at `rank`, with
    /// its doc text, when it has one, in a `doc` record after it.
    pub(crate) fn push_ranked(
        &mut self,
        rank: Rank,
        module: ModId,
        public: bool,
        record: Node,
        doc: Doc<'_>,
    ) {
        let mut records = vec![record];
        if let Some(text) = doc.text {
            let mut obj = Obj::new("doc");
            obj.str("path", doc.path).str("text", text);
            records.push(obj.build());
        }
        self.entries.push(Entry {
            public,
            module,
            rank,
            records,
        });
    }
}

/// The doc text of a record, under the record's path.
#[derive(Clone, Copy)]
pub(crate) struct Doc<'d> {
    pub(crate) path: &'d str,
    pub(crate) text: Option<&'d str>,
}

/// Renders one target's markdown outline, with `stamp` on its first line.
///
/// # Errors
/// Returns an internal error when a record cannot be written as JSON, or
/// when the modules record finds no line count that its ranges agree with.
pub(crate) fn render(input: &RenderInput<'_>) -> Result<String> {
    let target = input.analysis_target;
    let mut outline = Outline {
        target,
        facts: Facts::new(target),
        entries: Vec::new(),
        include_inherent_headers: input.format == super::Format::Markdown,
    };
    let krate = outline.krate();
    let order = sorted_modules(krate);
    let mut records = lists::leads(&outline, input.leads);
    records.extend(lists::surface(&outline));
    records.extend(lists::deps(&outline, &order));
    records.extend(lists::external(&outline));
    records.extend(lists::spellings(&outline));
    records.extend(wire::wire_keys(&outline));
    items::modules(&mut outline);
    items::decls(&mut outline);
    items::impls(&mut outline);
    let mut rank = vec![0; krate.modules.len()];
    for (place, &m) in order.iter().enumerate() {
        rank[m] = place;
    }
    let mut entries = outline.entries;
    entries.sort_by(|a, b| (rank[a.module].cmp(&rank[b.module])).then_with(|| a.rank.cmp(&b.rank)));
    let target_name = match input.target_kind {
        TargetKind::Lib => "lib",
        TargetKind::Bin => "bin",
        TargetKind::SingleFile => "single-file",
    };
    if input.format == super::Format::Markdown {
        return Ok(markdown::render(
            input,
            target_name,
            &order,
            &entries,
            &records,
        ));
    }
    let mut listed = Vec::new();
    for record in records {
        listed.extend(lines(record)?);
    }
    let mut catalog = Vec::new();
    let mut spans: Vec<Option<(usize, usize)>> = vec![None; krate.modules.len()];
    for entry in entries {
        for record in entry.records {
            let first = catalog.len();
            catalog.extend(lines(record)?);
            let span = &mut spans[entry.module];
            *span = Some((span.map_or(first, |(from, _)| from), catalog.len() - 1));
        }
    }
    let mut header = Obj::new("vibelight-outline");
    header
        .num("schema", SCHEMA)
        .str("crate", &krate.name)
        .str("target", target_name)
        .opt_str(
            "dir",
            (input.shown_dir != ".").then_some(input.shown_dir.as_str()),
        )
        .str("root", &input.root)
        .opt_num("quieted", (input.quieted > 0).then_some(input.quieted));
    let header = serde_json::to_string(&header.build())?;
    let accesses = &target.run.accesses[target.target];
    let mut out = stamp::markdown(input.stamp);
    out.push('\n');
    out.push_str(&preamble());
    let before_catalog = out.lines().count() + 1 + listed.len();
    let modules = modules(krate, accesses, &order, &spans, before_catalog)?;
    for line in [&header]
        .into_iter()
        .chain(&modules)
        .chain(&listed)
        .chain(&catalog)
    {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("```\n");
    Ok(out)
}

/// Writes a record as lines, none wider than [`LINE_CAP`] characters.
///
/// # Errors
/// Returns an internal error when the record cannot be written as JSON, or
/// when a cut leaves a line wider than the cap.
fn lines(record: Node) -> Result<Vec<String>> {
    let lines = split::lines(record)?;
    if let Some(line) = lines.iter().find(|line| line.chars().count() > LINE_CAP) {
        let end = line.char_indices().nth(80).map_or(line.len(), |(i, _)| i);
        let start = &line[..end];
        bail!("internal error: a record line is wider than {LINE_CAP} characters: {start}");
    }
    Ok(lines)
}

/// Writes the modules record, whose ranges count the lines it takes
/// itself. `spans` holds each module's first and last line in the catalog,
/// counted from 0. `before_catalog` excludes the modules record itself.
fn modules(
    krate: &Crate,
    accesses: &Accesses,
    order: &[ModId],
    spans: &[Option<(usize, usize)>],
    before_catalog: usize,
) -> Result<Vec<String>> {
    let reach: Vec<_> = (order.iter()).map(|&m| reach(krate, accesses, m)).collect();
    let mut taken = 1;
    for _ in 0..8 {
        let before = before_catalog + taken;
        let items = (order.iter().zip(&reach))
            .map(|(&m, (vis, eff))| {
                let mut item = Obj::empty();
                item.str("path", module_path(krate, m))
                    .opt_str("vis", vis.as_deref())
                    .opt_str("eff", eff.as_deref())
                    .opt_num("from", spans[m].map(|(from, _)| before + from + 1))
                    .opt_num("to", spans[m].map(|(_, to)| before + to + 1));
                item.build()
            })
            .collect();
        let mut record = Obj::new("modules");
        record.list("items", items);
        let lines = lines(record.build())?;
        if lines.len() == taken {
            return Ok(lines);
        }
        taken = lines.len();
    }
    bail!("internal error: the modules record takes no settled number of lines")
}

/// Returns a module's written visibility, left out when it has no keyword,
/// and how far it reaches when that is less than written, spelled from its
/// parent; neither for the root.
fn reach(
    krate: &Crate,
    accesses: &Accesses,
    m: ModId,
) -> (Option<Cow<'static, str>>, Option<Cow<'static, str>>) {
    let module = &krate.modules[m];
    let Some(parent) = module.parent else {
        return (None, None);
    };
    let vis = (module.vis != Vis::Private).then(|| spelled(krate, module.vis));
    let eff = accesses.modules[m];
    let eff = (eff != written(krate, module.vis, parent)).then(|| spell(krate, eff, parent));
    (vis, eff)
}

/// Returns every module of a crate in path order.
fn sorted_modules(krate: &Crate) -> Vec<ModId> {
    let modules = &krate.modules;
    let mut out: Vec<ModId> = (0..modules.len()).collect();
    out.sort_by(|&x, &y| path_order(&modules[x].path, &modules[y].path).then(x.cmp(&y)));
    out
}

#[cfg(test)]
#[path = "slop-tests.rs"]
mod tests;
