# Vibelight — VibeLight at `5d03596`

<product-contract>

## Product Requirements

### Scope

Run `cargo vibelight` in VibeLight. Follow [the workspace prompt](../tools/vibelight.md) with the full `.vibelight/md/index.md`. Two isolated reviewers completed both readings of `cargo-vibelight.md` and `vibelight.md`. No partial, blocked, malformed or excluded files. The main binary has one visible module. Its reviewer read the CLI contract and chose internal ranges and detector examples for verification. This was not an exhaustive audit of every body. Check the README, reference, manifests, tests and nightly workflow.

Protect user files and preserve the CLI, public HTML and schema 2 contracts. Show which APIs a caller actually has. Remove repeated interpretation of the inputs. Locations below refer to the checkpoint.

## Functional Specification

### Debt Inventory

Eight substantial changes and four cheap fixes. `V` denotes `vibelight.md/` and `C` denotes `cargo-vibelight.md/`. The coordinator added A1 through A3.

| ID | Class | Evidence and cost |
| --- | --- | --- |
| V1 | Substantial | `src/stamp.rs:106` and `src/folders.rs:167` let a human “Updated yesterday” comment authorize deletion. |
| V2 | Substantial | `src/pipeline.rs:211,415` joins unchecked names. `src/index.rs:56` writes literal destinations. A name can escape the folder or lose the link to its outline. |
| V3 | Substantial | `src/attach.rs:51–81` and `src/html/review.rs:755` lose impl conditions. The public report offers operations requiring a hidden specialization. |
| V4 | Substantial | `src/pipeline.rs:226` and `src/main.rs:154` collapse identical warnings from unrelated crates. |
| V5 | Substantial | `src/scaffold.rs:55` and `src/main.rs:98–116` can create a config silently on failure and replace a file created since lookup. |
| V6 | Substantial | `src/manifest.rs:265` and `src/manifest_facts.rs:159` each interpret dependency tables. `src/inputs.rs:225` rereads the same manifests for different consumers. |
| A1 | Substantial | `src/pipeline.rs:440` omits the library that `src/analysis.rs:1885` adds back for binaries. The graph counts a reference that HTML leaves unlinked. |
| A2 | Substantial | `src/config.rs:29,283` translates the same variants into `src/inputs.rs:37`. Every new configuration choice needs a matching translation and both modules depend on each other. |
| A3 | Cheap | `src/config.rs:205` and `src/roles.rs:76` separately decide how a glob names a folder. Config depends on role analysis for this comparison. Exclusions need all matches. Facades need only the first. |
| V7 | Cheap | `src/module_graph.rs:77` and `src/md/leads/census.rs:297` independently decide the home module for an item. |
| C1 | Cheap | `src/bin/cargo-vibelight.rs:29–60` can exit 1 before reading input. `REFERENCE.md:407–409` omitted launch failures. |
| C2 | Cheap | `tests/it/subcommand.rs:21–55` chooses a version twice. `src/main.rs:57` accepts a nightly override. |

</product-contract>
<implementation-contract>

## Technical Design

Give selection and folder matching to config, dependency interpretation to manifest, and item ownership to analysis. Keep the selection policies for explicitly named, listed and globbed inputs. Preserve development facts while excluding development paths from traversal. Resolve each binary against its library before either renderer runs, keeping explicit dependency names authoritative. Share impl accessibility before attachment. Keep private behavior out of the public report. Keep literal filenames on disk and encode link destinations.

</implementation-contract>
<verification-contract>

## Testing Plan

Check each failure on a small fixture and run `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets`, `cargo test --locked` and `cargo build --release --locked`. Run with a nightly override too. Generate self reports twice, validate JSON Lines with the ignored schema test, unpack the HTML and check the two original cycles. Check both output formats, public and full views, and unchanged retries.

</verification-contract>
<decision-record>

## Decision Record

### Open Questions

None.

### Deferred and Out of Scope

Keep the current nightly archive contents. Revisit only if the distribution contract calls for a Cargo subcommand. Leave cycles with no demonstrated second edit alone. This change covers the repository build. Runvil and the installed tool remain untouched.

</decision-record>
<project-survey>

## Project Survey

| Origin | Decision and evidence |
| --- | --- |
| `cargo-vibelight.md/Q1` | **Distinct.** `.github/workflows/nightly.yml:94–101` stages the standalone tool. Cargo installation supplies the sibling required at `src/bin/cargo-vibelight.rs:45`. Document the distinction. |
| `vibelight.md/Q1` | **Distinct.** `src/bin/cargo-vibelight.rs:21` owns Cargo's prefix and passes through status. `src/main.rs:82` owns option parsing. A literal first path named `vibelight` demonstrates why the two entry points differ. |
| Independent comparison | **Verified, C2.** A nightly build printed its override correctly but failed both forwarding tests. Compare the shim with the actual sibling. Inside the main binary, A1 and A2 remove duplicated resolution and selection rules. The first rerun exposed the remaining path through role classification. For A3, a folder matching two patterns demonstrates why only exclusion needs to track each match. |

</project-survey>
<execution-plan>

## Execution Instructions

- [x] completed — V1, V2 — Require stamped markers, confine filenames, encode report links. Verify genuine stale files disappear once, lookalikes survive and valid names round-trip through Markdown, HTML navigation and search.
- [x] completed — V4, V5, C1, C2 — Qualify external warnings, announce exclusive config creation immediately, document launch failures and compare both invocation forms. Test failure, repair and retry.
- [x] completed — A2, A3, V6 — Remove the extra config enum and move config-relative folder matching out of roles. Read package facts and path dependencies from shared manifest data. Exercise inherited aliases, feature union, dev and target policies.
- [x] completed — A1, V7 — Use one dependency map and one item home. Check sibling links, explicit names, actual use sites and parent grouping.
- [x] completed — V3 — Retain impl conditions for reachable methods. Verify hidden specializations are still in Full outline and absent from the public page and search.

</execution-plan>

## Outcome

Implemented all twelve inventory items. A second self-review run showed one-way dependencies from `inputs` to `config` and from `manifest_facts` to `manifest`. The large group of mutually dependent modules fell from 20 to 16. Five cycle groups remain. Each would need a concrete maintenance problem to justify an edit.

The release build reproduced the selected examples with the corrections. Two broken files produced two diagnostics. Repairing one left one. An unrelated HTML note survived both runs. A binary’s library type gained its link and the index still counted one use. Chrome displayed the constrained methods in both themes and opened a filename containing `#` and a literal percent escape inside the report. The public page omitted the private specialization and Full outline retained it. Visibility uses resolved references and does not solve arbitrary trait bounds.

Formatting, Clippy, 311 unit tests, 174 integration tests, a separate schema check, eight nightly-override tests, Rust 1.85 all-target checking and the release build passed. Both self-report formats were stable on repeat runs, all 159 module ranges resolved, and the HTML payloads agreed across formats. Dispatch, Parcel and Yard generated successfully. The reviewed snapshot stays in `.vibelight`. The post-change run used `target/self-review-check/markdown` and `target/self-review-check/jsonl`.
