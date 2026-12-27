//! The workspace survey is evidence for comparison. It never adds jobs.

use std::fs;
use std::path::Path;

use crate::config::MEMBERS;
use crate::support::{scratch, vibelight_default, workspace_copy, write_crate};

fn index(repo: &Path, format: &str) -> String {
    let result = vibelight_default()
        .current_dir(repo)
        .args(["--markdown-format", format, "-o", "out"])
        .output()
        .expect("run the outline generator");
    assert!(result.status.success(), "{result:?}");
    fs::read_to_string(repo.join("out/md/index.md")).expect("read the workspace index")
}

#[test]
fn review_assignments_have_unique_separate_instruction_ranges() {
    let companion = include_str!("../../tools/vibelight.md");
    let mut previous = 0;
    for role in ["caller", "analysis", "challenge"] {
        let name = format!("slop-{role}-instructions");
        let open = format!("<{name}>");
        let close = format!("</{name}>");
        let tags: Vec<_> = companion
            .lines()
            .enumerate()
            .filter(|(_, line)| line.contains(&open) || line.contains(&close))
            .collect();
        assert_eq!(tags.len(), 2, "{name}");
        let [(start, first), (end, last)] = [tags[0], tags[1]];
        assert_eq!((first, last), (open.as_str(), close.as_str()));
        assert!(previous < start && start + 1 < end);
        assert!(
            companion.lines().take(start).any(|l| l.contains(&name)),
            "missing assignment for {name}"
        );
        previous = end;
    }
}

#[test]
fn shared_inputs_and_similar_names_are_distinct_evidence() {
    let (_tmp, repo) = workspace_copy("yard", MEMBERS);
    let report = index(&repo, "markdown");
    let (jobs, evidence) = report.split_once("## Architecture\n").unwrap();
    assert_eq!(jobs.matches("- [").count(), 4);
    assert_eq!(
        evidence,
        "\nCompare responsibilities before proposing a change. Paths identify definitions within each target. Production uses include re-exports and member uses. A shared name or dependency alone cannot establish duplication. Check cycle edges in the target outline.\n\n\
        ### Items used by multiple targets\n\n\
        - `meter::Stay` (`src/lib.rs:3`) used by `billing`, `display`, `dock`\n\n\
        ### Public names defined in multiple targets\n\n\
        - `Ticket` — `display::Ticket` (`src/lib.rs:4`), `dock::Ticket` (`src/lib.rs:5`)\n"
    );
    assert_eq!(report, index(&repo, "markdown"));
    let records = index(&repo, "jsonl");
    assert_eq!(records.split_once("## Architecture\n").unwrap().1, evidence);
    let outline = fs::read_to_string(repo.join("out/md/dock.md")).unwrap();
    assert!(outline.contains("## External review"));
    assert!(outline.contains("## Internal review"));
    assert!(outline.contains("## Questions for the workspace"));
}

#[test]
fn reexporting_an_item_does_not_create_a_second_owner() {
    let (_tmp, repo) = workspace_copy("yard", MEMBERS);
    fs::write(
        repo.join("display/src/lib.rs"),
        "pub use meter::Stay;\npub use meter::Stay as Ticket;\n",
    )
    .unwrap();
    let report = index(&repo, "markdown");
    assert!(report.contains("`meter::Stay`"), "{report}");
    assert!(!report.contains("Public names defined"), "{report}");
}

#[test]
fn cycle_leads_work_for_an_isolated_binary_and_respect_quiet() {
    let tmp = scratch("cycle-index");
    let repo = tmp.path();
    write_crate(
        repo,
        "solo",
        "",
        &[(
            "src/main.rs",
            "mod a { use crate::b::Bee; pub struct Ay; }\nmod b { use crate::a::Ay; pub struct Bee; }\nfn main() {}\n",
        )],
    );
    fs::write(repo.join("vibelight.toml"), "crates = ['.']\n").unwrap();
    let report = index(repo, "markdown");
    assert!(!report.contains("## Uses between outlines"));
    assert!(report.contains("### Module cycle leads"), "{report}");
    assert!(report.contains("`solo` (lexical) — `a`, `b`"), "{report}");
    let target = fs::read_to_string(repo.join("out/md/solo.md")).unwrap();
    assert!(target.contains("## Internal declarations"));
    assert!(target.contains("## Internal review"));
    assert!(
        target.contains("a uses b (1) [lexical]\nb uses a (1) [lexical]"),
        "{target}"
    );
    assert!(
        target.contains("→ b::Bee  src/main.rs:2  [lexical]"),
        "{target}"
    );
    assert!(
        target.contains("→ a::Ay  src/main.rs:1  [lexical]"),
        "{target}"
    );
    // Ant appears first but is only imported. Prefer the type used in
    // the signature as the example, while still counting both items.
    fs::write(
        repo.join("src/main.rs"),
        "mod a { use crate::b::Ant; pub struct Ay; pub fn take(_: crate::b::Bee) {} }\n\
         mod b { pub struct Ant; pub struct Bee; pub fn take(_: crate::a::Ay) {} }\nfn main() {}\n",
    )
    .unwrap();
    let resolved = index(repo, "markdown");
    let target = fs::read_to_string(repo.join("out/md/solo.md")).unwrap();
    let (local, graph) = target.split_once("## Module dependencies\n").unwrap();
    let (a, b) = local.split_once("### `b` <a id=\"evidence-").unwrap();
    assert!(a.contains("→ b::Bee  src/main.rs:2\n"));
    assert!(!a.contains("→ b::Ant"));
    assert!(b.contains("→ a::Ay  src/main.rs:1\n"));
    assert!(graph.contains("a uses b (2)\nb uses a (1)\n"));
    assert!(!graph.contains("→ b::Bee"));
    assert!(target.contains("[Module dependencies "));
    assert!(!target.contains("`a` uses `b`"));
    index(repo, "jsonl");
    let records = fs::read_to_string(repo.join("out/md/solo.md")).unwrap();
    assert!(records.contains("`a` uses `b`"));
    assert!(!records.contains("\"example\":"));
    assert!(
        resolved.contains("`solo` (resolved) — `a`, `b`"),
        "{resolved}"
    );
    fs::write(
        repo.join("vibelight.toml"),
        "crates = ['.']\nquiet = ['module-cycle']\n",
    )
    .unwrap();
    let quiet = index(repo, "markdown");
    assert!(!quiet.contains("## Architecture"), "{quiet}");
}
