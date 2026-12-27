//! Tests the leads of small packages that are read, resolved, and linked
//! the way a run reads them: the summary rule, the checks that reject a
//! broken lead, the glossary in `tools/vibelight.md`, and that the leads
//! are the same however often they are found. The detectors' own cases are
//! in the test file of each detector group.

use std::fs;
use std::path::Path;

use crate::analysis::tests::{MANIFEST, fixture, run, run_with};
use crate::analysis::{AnalysisRun, ItemId, ItemRef};
use crate::md::leads::{self, Lead, Mode, SUMMARY_ABOVE, Subject, Summary};

/// Shows a lead's subjects joined by `, `, each as its path below its
/// crate's root, after its target's index when the run has several.
fn shown(run: &AnalysisRun<'_>, lead: &Lead) -> String {
    let several = run.targets.len() > 1;
    let subjects: Vec<String> = (lead.subjects.iter())
        .map(|subject| {
            let path = subject.path.join("::");
            if several {
                format!("{}:{path}", subject.target)
            } else {
                path
            }
        })
        .collect();
    subjects.join(", ")
}

/// Calls `check` with the run and the checked leads of a package made of
/// `files`.
pub(crate) fn with_leads(files: &[(&str, &str)], check: impl FnOnce(&AnalysisRun<'_>, &[Lead])) {
    let fx = fixture(files);
    let run = run(&fx);
    let leads = leads::find(&run, &[]).leads;
    leads::validate(&leads, &run).unwrap();
    check(&run, &leads);
}

/// Returns each checked lead of a package made of `files`, as its id and
/// its shown subjects.
pub(crate) fn leads_in(files: &[(&str, &str)]) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    with_leads(files, |run, leads| {
        out = (leads.iter())
            .map(|lead| (lead.id, shown(run, lead)))
            .collect();
    });
    out
}

/// Returns the shown subjects of each lead with `id` of a package made of
/// `files`.
pub(crate) fn found(files: &[(&str, &str)], id: &str) -> Vec<String> {
    (leads_in(files).into_iter())
        .filter(|(lead, _)| *lead == id)
        .map(|(_, subjects)| subjects)
        .collect()
}

/// Returns the shown subjects of each lead with `id` of a library made of
/// one `lib.rs`.
pub(crate) fn lib(source: &str, id: &str) -> Vec<String> {
    found(&[MANIFEST, ("src/lib.rs", source)], id)
}

/// Asserts what `id` finds in a library and that it finds nothing in a
/// close one.
pub(crate) fn finds(id: &str, positive: &str, expected: &[&str], negative: &str) {
    assert_eq!(lib(positive, id), expected, "{id} on its case");
    assert_eq!(
        lib(negative, id),
        Vec::<String>::new(),
        "{id} on the close case"
    );
}

/// Asserts what `id` finds in a package made of `files` and that it finds
/// nothing in a close one.
pub(crate) fn finds_in(
    id: &str,
    positive: &[(&str, &str)],
    expected: &[&str],
    negative: &[(&str, &str)],
) {
    assert_eq!(found(positive, id), expected, "{id} on its case");
    assert_eq!(
        found(negative, id),
        Vec::<String>::new(),
        "{id} on the close case"
    );
}

/// Asserts the mode, limits, and evidence of the one lead with `id` in a
/// library.
pub(crate) fn shows(source: &str, id: &str, mode: Mode, limits: &[&str], evidence: &str) {
    with_leads(&[MANIFEST, ("src/lib.rs", source)], |_, leads| {
        let lead = leads.iter().find(|l| l.id == id).unwrap();
        assert_eq!((lead.mode, lead.limits.as_slice()), (mode, limits), "{id}");
        assert_eq!(lead.evidence, evidence, "{id}");
    });
}

/// Returns the ids and shown subjects of the checked leads of a library
/// made of one `lib.rs`, whose config marks `boilerplate` texts.
pub(crate) fn lib_with(source: &str, boilerplate: &[&str]) -> Vec<(&'static str, String)> {
    let fx = fixture(&[MANIFEST, ("src/lib.rs", source)]);
    let texts: Vec<String> = boilerplate.iter().map(|t| (*t).to_owned()).collect();
    let run = run_with(&fx, &texts);
    let leads = leads::find(&run, &[]).leads;
    leads::validate(&leads, &run).unwrap();
    (leads.iter())
        .map(|lead| (lead.id, shown(&run, lead)))
        .collect()
}

/// A library that many detectors find something in.
const SAMPLE: &str = "pub struct Config { pub verbose: Option<bool>, pub status: String }\n\
    pub enum Only { One }\n\
    pub enum Event { Start(u64), Stop(u64) }\n\
    pub fn paint(red: bool, green: bool, blue: bool) {}\n\
    pub fn bounds() -> (u32, u32) { (0, 0) }\n\
    pub fn checksum_bytes(data: &[u8], seed: u32) -> u32 { seed }\n\
    #[allow(dead_code)]\n\
    fn legacy_reset_for_test(_unused: u8) {}\n";

#[test]
fn only_a_module_subject_moves_from_its_home_to_its_parent() {
    let fx = fixture(&[
        MANIFEST,
        (
            "src/lib.rs",
            "mod gauge { pub struct Dial; }\nimpl gauge::Dial { pub fn read(&self) {} }\n",
        ),
    ]);
    let run = run(&fx);
    let at = |item| ItemId { target: 0, item };
    let gauge = run.krates[0].decls[0].module;
    let module = at(ItemRef::Module(gauge));
    assert_ne!(gauge, 0);
    assert_eq!(run.home(module), gauge);
    assert_eq!(leads::module_of(&run, module), 0);
    assert_eq!(leads::module_of(&run, at(ItemRef::Module(0))), 0);
    for item in [at(ItemRef::Decl(0)), at(ItemRef::Inherent(0, 0))] {
        assert_eq!(run.home(item), gauge);
        assert_eq!(leads::module_of(&run, item), gauge);
    }
}

#[test]
fn same_line_cfg_definitions_produce_one_jsonl_lead_per_subject() {
    let source = "#[cfg(windows)] pub fn a(x: Option<bool>) {} pub fn b(x: Option<bool>) {} \
                  #[cfg(not(windows))] pub fn a(x: Option<bool>) {}";
    let fx = fixture(&[MANIFEST, ("src/lib.rs", source)]);
    let run = run(&fx);
    let found = leads::find_for(&run, &[], crate::md::Format::Jsonl);
    leads::validate(&found.leads, &run).unwrap();
    let flags: Vec<_> = found
        .leads
        .iter()
        .filter(|l| l.id == "option-as-flag")
        .map(|l| shown(&run, l))
        .collect();
    assert_eq!(flags, ["a", "b"]);
}

#[test]
fn same_line_cfg_leads_count_once_but_keep_distinct_sites_and_evidence() {
    let source = "\
        #[cfg(windows)] pub fn a(x: Option<bool>) {} #[cfg(not(windows))] pub fn a(x: Option<bool>) {}\n\
        #[cfg(windows)] pub fn b(x: Option<bool>) {}\n\
        #[cfg(not(windows))] pub fn b(x: Option<bool>) {}\n\
        #[cfg(windows)] pub fn c(x: Option<bool>) {} #[cfg(not(windows))] pub fn c(y: Option<bool>) {}\n";
    let fx = fixture(&[MANIFEST, ("src/lib.rs", source)]);
    let run = run(&fx);
    for format in [crate::md::Format::Markdown, crate::md::Format::Jsonl] {
        let found = leads::find_for(&run, &[], format);
        leads::validate(&found.leads, &run).unwrap();
        let flags: Vec<_> = found
            .leads
            .iter()
            .filter(|l| l.id == "option-as-flag")
            .map(|l| (l.locs[0].line, l.evidence.as_str()))
            .collect();
        assert_eq!(
            flags,
            [
                (1, "`x: Option<bool>`"),
                (2, "`x: Option<bool>`"),
                (3, "`x: Option<bool>`"),
                (4, "`x: Option<bool>`"),
                (4, "`y: Option<bool>`"),
            ]
        );
        let quiet = leads::find_for(&run, &["option-as-flag".into()], format);
        assert_eq!(quiet.quieted, [5]);
    }
}

#[test]
fn more_than_five_leads_of_one_id_in_one_module_become_one_summary() {
    let flags = |n: usize| {
        let fields = (0..n).map(|i| format!("pub flag_{i}: Option<bool>"));
        fields.collect::<Vec<_>>().join(",\n")
    };
    let source = format!(
        "pub struct Many {{ {} }}\npub mod few {{ pub struct Few {{ {} }} }}\n",
        flags(SUMMARY_ABOVE + 2),
        flags(SUMMARY_ABOVE)
    );
    with_leads(&[MANIFEST, ("src/lib.rs", &source)], |_, leads| {
        let flags: Vec<&Lead> = leads.iter().filter(|l| l.id == "option-as-flag").collect();
        assert_eq!(flags.len(), 1 + SUMMARY_ABOVE, "one summary and five leads");
        let summary = flags.iter().find(|l| l.summary.is_some()).unwrap();
        let counted = summary.summary.map(|s| (s.target, s.module, s.count));
        assert_eq!(counted, Some((0, 0, SUMMARY_ABOVE + 2)));
        let names: Vec<&str> = summary
            .subjects
            .iter()
            .map(|s| s.path[1].as_str())
            .collect();
        let expected: Vec<String> = (0..SUMMARY_ABOVE + 2)
            .map(|i| format!("flag_{i}"))
            .collect();
        assert_eq!(names, expected, "sorted by name");
        assert_eq!(summary.locs.len(), SUMMARY_ABOVE + 2);
        assert!(
            summary
                .evidence
                .contains("`flag_0: Option<bool>`; `flag_1: Option<bool>`")
        );
        let rest = flags.iter().filter(|l| l.summary.is_none());
        assert!(rest.clone().all(|l| l.subjects[0].path[0] == "few"));
        assert_eq!(rest.count(), SUMMARY_ABOVE, "five leads stay leads");
    });
}

#[test]
fn quiet_entries_drop_their_leads_before_the_summary_and_count_them() {
    let fx = fixture(&[MANIFEST, ("src/lib.rs", SAMPLE)]);
    let run = run(&fx);
    let all = leads::find(&run, &[]);
    assert!(all.quieted == [0] && all.notes.is_empty());
    let quiet = [
        "option-as-flag".to_owned(),
        "same-type-params:pa*".to_owned(),
        "tuple-return:Config::*".to_owned(),
    ];
    let found = leads::find(&run, &quiet);
    leads::validate(&found.leads, &run).unwrap();
    let ids = |leads: &[Lead], id: &str| leads.iter().filter(|l| l.id == id).count();
    assert!(ids(&all.leads, "option-as-flag") > 0 && ids(&all.leads, "same-type-params") == 1);
    assert_eq!(ids(&found.leads, "option-as-flag"), 0);
    assert_eq!(
        ids(&found.leads, "same-type-params"),
        0,
        "`paint` matches `pa*`"
    );
    let dropped = ids(&all.leads, "option-as-flag") + 1;
    assert_eq!(found.leads.len() + dropped, all.leads.len());
    assert_eq!(found.quieted, [dropped]);
    assert_eq!(
        found.notes,
        ["quiet entry tuple-return:Config::* matches no lead"]
    );
}

type LeadMutation = fn(&mut Vec<Lead>);

const BROKEN_LEAD_CASES: &[(&str, LeadMutation, &str)] = &[
    ("reversed-order", |l| l.reverse(), "order"),
    ("unknown-id", |l| l[0].id = "no-such-lead", "registry"),
    ("empty-subjects", |l| l[0].subjects.clear(), "subject"),
    ("bad-target-file", |l| l[0].target_files.push(9), "targets"),
    ("unknown-limit", |l| l[0].limits.push("telepathy"), "limit"),
    ("zero-line-loc", |l| l[0].locs[0].line = 0, "location"),
    (
        "absence-mode-mismatch",
        |l| {
            l[0].id = "pub-off-surface";
            l[0].mode = Mode::Resolved;
        },
        "absence",
    ),
    (
        "small-summary-count",
        |l| {
            l[0].summary = Some(Summary {
                target: 0,
                module: 0,
                count: 2,
            });
        },
        "summarizes",
    ),
];

#[test]
fn a_broken_lead_fails_validation() {
    let files = [
        MANIFEST,
        (
            "src/lib.rs",
            "pub struct S { pub a: Option<bool>, pub b: Option<()> }\n",
        ),
    ];
    with_leads(&files, |run, good| {
        for &(label, mutate, expected) in BROKEN_LEAD_CASES {
            let mut leads = good.to_vec();
            mutate(&mut leads);
            let err = leads::validate(&leads, run).unwrap_err();
            assert!(err.contains(expected), "{label}: {err}");
        }
    });
}

#[test]
fn the_leads_are_the_same_wherever_and_however_often_they_are_found() {
    let files = [
        MANIFEST,
        ("src/lib.rs", SAMPLE),
        (
            "src/main.rs",
            "fn checksum_bytes(data: &[u8], seed: u32) -> u32 { seed }\nfn main() {}\n",
        ),
    ];
    let first = leads_in(&files);
    assert_eq!(first, leads_in(&files));
    let ids: Vec<&str> = leads::ids().collect();
    let ranks: Vec<usize> = (first.iter())
        .map(|(id, _)| ids.iter().position(|known| known == id).unwrap())
        .collect();
    assert!(
        ranks.windows(2).all(|w| w[0] <= w[1]),
        "grouped by id in registry order"
    );
    assert!(first.len() >= 8, "the sample finds leads of several ids");
    with_leads(&files, |run, leads| {
        assert_eq!(leads, leads::find(run, &[]).leads.as_slice());
        let twice: Vec<&Lead> = leads.iter().filter(|l| l.target_files.len() > 1).collect();
        assert!(!twice.is_empty(), "a lead across targets prints in both");
    });
}

/// Reads the lines between the glossary's tags: a blank line first and
/// last, `####` group headings, and one `- **<id>**: <rule>` bullet per id
/// with exactly a `  - Wrong when: ` and a `  - Verify: ` child, each a
/// sentence without an em dash or a double dash. Returns the ids in order,
/// or the first line that breaks the form.
fn glossary_ids<'t>(body: &[&'t str]) -> Result<Vec<&'t str>, String> {
    if body.first() != Some(&"") || body.last() != Some(&"") {
        return Err("the tags have no blank line beside them".to_owned());
    }
    let mut entries: Vec<(&str, Vec<&str>)> = Vec::new();
    for &line in body {
        if let Some(rest) = line.strip_prefix("- **") {
            let (id, rule) = rest.split_once("**: ").ok_or(line)?;
            entries.push((id, vec![rule]));
        } else if line.starts_with("  - ") {
            entries.last_mut().ok_or(line)?.1.push(line);
        } else if !line.is_empty() && !line.starts_with("#### ") {
            return Err(line.to_owned());
        }
    }
    let sentence =
        |text: &str| text.ends_with('.') && !text.contains('\u{2014}') && !text.contains("--");
    for (id, parts) in &entries {
        let [rule, wrong, verify] = parts.as_slice() else {
            return Err(format!(
                "{id} needs one `Wrong when:` and one `Verify:` line"
            ));
        };
        let children = wrong.starts_with("  - Wrong when: ") && verify.starts_with("  - Verify: ");
        if !children || ![rule, wrong, verify].into_iter().all(|text| sentence(text)) {
            return Err(format!("{id} is not in the glossary's form"));
        }
    }
    Ok(entries.into_iter().map(|(id, _)| id).collect())
}

#[test]
fn the_glossary_in_the_lens_gives_every_registered_id_one_bullet_in_order() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tools")
        .join("vibelight.md");
    let text = fs::read_to_string(path).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let at = |wanted: &str| {
        let found: Vec<usize> = (lines.iter().enumerate())
            .filter(|(_, line)| line.starts_with(wanted))
            .map(|(n, _)| n)
            .collect();
        assert_eq!(found.len(), 1, "{wanted} is on one line of its own");
        found[0]
    };
    let open = at("<lead-glossary");
    assert_eq!(lines[open], "<lead-glossary schema=\"2\">");
    let close = at("</lead-glossary>");
    assert!(at("<slop-lens>") < open && close < at("</slop-lens>"));
    let body = &lines[open + 1..close];
    assert_eq!(glossary_ids(body), Ok(leads::ids().collect::<Vec<_>>()));
    let headings: Vec<_> = body
        .iter()
        .filter(|line| line.starts_with("#### "))
        .collect();
    assert_eq!(
        headings.len(),
        leads::groups(crate::md::Format::Markdown).count()
    );
    let shared = leads::groups(crate::md::Format::Jsonl).count();
    assert_eq!(shared, 7, "schema 2 detector groups");
    for (i, heading) in headings.iter().enumerate() {
        assert_eq!(
            heading.ends_with("(Markdown only)"),
            i >= shared,
            "{heading}"
        );
    }
    let entry = [
        "",
        "#### Shapes",
        "",
        "- **option-as-flag**: An `Option<bool>` field.",
        "  - Wrong when: the callers need three states.",
        "  - Verify: read the readers.",
        "",
    ];
    assert_eq!(glossary_ids(&entry), Ok(vec!["option-as-flag"]));
    for dropped in [4, 5] {
        let mut broken = entry.to_vec();
        broken.remove(dropped);
        assert!(glossary_ids(&broken).is_err(), "a missing child fails");
    }
    let mut dashed = entry.to_vec();
    dashed[5] = "  - Verify: read the readers -- all of them.";
    assert!(glossary_ids(&dashed).is_err(), "a double dash fails");
}

fn quiet_lead(id: &'static str, paths: &[(usize, &str)]) -> Lead {
    let mut lead = Lead::new(id, Mode::DirectSyntax, "seen");
    for &(target, path) in paths {
        lead.subjects.push(Subject {
            target,
            module: 0,
            path: path.split("::").map(str::to_owned).collect(),
        });
        if !lead.target_files.contains(&target) {
            lead.target_files.push(target);
        }
    }
    lead
}

fn apply_quiet_cases(entries: &[&str]) -> (Vec<&'static str>, Vec<usize>, Vec<String>) {
    let mut leads = vec![
        quiet_lead("forwarder", &[(0, "detail::parse_error_from_inner")]),
        quiet_lead("forwarder", &[(0, "parse::run")]),
        quiet_lead("repeated-number", &[(0, "fence::is_lua"), (1, "lua::open")]),
        quiet_lead("papercut", &[(1, "crate")]),
    ];
    let entries: Vec<String> = entries.iter().map(|e| (*e).to_owned()).collect();
    let (counts, notes) = super::apply_quiet(&mut leads, &entries, 2);
    (leads.iter().map(|l| l.id).collect(), counts, notes)
}

type QuietCase = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
    &'static [usize],
    &'static [&'static str],
);

const QUIET_CASES: &[QuietCase] = &[
    (
        "id-and-prefix-glob",
        &["repeated-number", "forwarder:detail::*"],
        &["forwarder", "papercut"],
        &[2, 1],
        &[],
    ),
    (
        "recursive-glob",
        &["forwarder:**"],
        &["repeated-number", "papercut"],
        &[2, 0],
        &[],
    ),
    (
        "crate-root-subject",
        &["papercut:crate"],
        &["forwarder", "forwarder", "repeated-number"],
        &[0, 1],
        &[],
    ),
    (
        "unmatched-entries-become-notes-in-order",
        &["forwarder:fence::*", "no-such-lead", "papercut"],
        &["forwarder", "forwarder", "repeated-number"],
        &[0, 1],
        &[
            "quiet entry forwarder:fence::* matches no lead",
            "quiet entry no-such-lead matches no lead",
        ],
    ),
];

#[test]
fn quiet_entries_drop_matching_leads_and_note_unmatched_entries() {
    for &(label, entries, expected_kept, expected_counts, expected_notes) in QUIET_CASES {
        let (kept, counts, notes) = apply_quiet_cases(entries);
        assert_eq!(kept, expected_kept, "{label}");
        assert_eq!(counts, expected_counts, "{label}");
        assert_eq!(notes, expected_notes, "{label}");
    }
}
