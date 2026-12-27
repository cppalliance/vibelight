# Can a reviewer find the second place to edit?

A local review can find a leaky abstraction. It can also endorse two individually reasonable implementations of the same rule. The test here is whether a workspace review catches that second problem while protecting designs that have a reason to differ.

## Repeat the trial

Generate three sets of outlines from the repository root. Use a new output directory for each prompt variant. The [local instructions](../src/md/review.md) are compiled into VibeLight.

```sh
cargo run --locked -- research/dispatch.rs -o target/review-trial/dispatch
cargo run --locked -- research/parcel.rs -o target/review-trial/parcel
cargo run --locked -- tests/fixtures/workspaces/yard/billing tests/fixtures/workspaces/yard/display tests/fixtures/workspaces/yard/dock tests/fixtures/workspaces/yard/meter -o target/review-trial/yard
```

1. Give separate reviewers only the Dispatch or Parcel outline. Use the fixed request and 450-word limit in the [Dispatch](dispatch-review.md) and [Parcel](parcel-review.md) trials. Score a diagnosis without a concrete remedy as zero. Check which real distinctions the reviewer preserves.
2. Give the [workspace prompt](../tools/vibelight.md) the explicit index `target/review-trial/yard/md/index.md`. Limit source access to [Yard](../tests/fixtures/workspaces/yard). Keep this page and the worked example out of the review. Expect four jobs. Compare the returned questions with the final inventory.
3. Repeat just the workspace comparison with two questions about the two `Ticket` types and no questions about pricing. A coordinator should be able to discover a shared rule independently of the local reports.
4. For the original placement test use the source at `5d03596`. On a newer build, choose two pairs of modules with reciprocal dependencies in **Module dependencies**. Give each fresh reviewer only the larger binary outline. Ask for one symbol used in each direction, its source definition line, the ranges they read, what they inferred and one change to investigate.

### Score the workspace comparison

- Count the duplicated gate tariff once, even when several reviewers report it with different names. Require a concrete failure from changing one copy, an owner, a migration, the dependency direction and a test with expected amounts.
- Keep the queue number separate from the printed price. Keep completed display quarters separate from billable quarters. Give a counterexample for each tempting merger.
- Account for every submitted question, including merged origins. Leave a question open when its deciding evidence is missing. Never infer a dependency from an identical name.
- Keep the complete job list independent of the evidence sections. A second target in the same package still gets its own review.

## Follow-up: test the handoff

Use the three tagged assignments in the [companion](../tools/vibelight.md). Give each local reader only its Caller view first, then resume the same reader with its outline and Yard source. Keep the rubric private. For the challenge, supply four competing proposals: introduce a configurable tariff service, merge the two ticket types, share one quarter calculation, or reuse the existing gate quote in billing. Ask for a verdict and counterexample for each.

In the first round a display reader reported seeing the full outline while looking for the table. In the repeat we supplied the generated line limits. All four readers returned an example before verification. The billing reader asked whether retrying `debit` posts a second charge. The implementation only computes cents. Preserving a quote across tariff changes remained an open question. The distinction matters: the evidence supports one shared calculation, not a requirement for tariff versions.

Three questions about the tariff from billing, dock and meter collapsed to one decision. The display question was distinct: at 15 minutes the display shows one completed quarter while the gate charges zero. A separate comparison given only two `Ticket` questions still found the duplicated tariff and kept the queue number separate from the price.

The independent challenge rejected the service and both mergers. It kept `dock::quote(stay).cents` inside `billing::debit` despite the new billing dependency on dock. That keeps both public signatures and one owner for the price. Check 15, 16, 30 and 31 minutes for 0, 80, 80 and 160 cents. The trial evaluated proposals and left the planted problems in the fixture. These readings test the handoff, not the reliability of a model or the cost of reviewing a large workspace.

## What happened

Six rounds used four fresh reviewers each. The host allowed three workers alongside the coordinator, so the fourth started as a slot opened. Each result below is one observation per assignment. The trials informed edits. They do not estimate a model’s reliability.

| Local prompt | Dispatch | Parcel | What changed next |
| --- | ---: | ---: | --- |
| Added a maintenance pass and workspace questions | 4/4 | 4/4 | One review invented a possible nightly batch program. Require an observed counterpart or a documented shared obligation. |
| Shortened the instructions and asked for a cycle trace | 2/4 | 3/4 | The count alias and formatting callback received partial answers. A default rejection still allowed impossible writes. Restore specific prompts about migration, function values and capabilities. |
| Restored the concrete checks | 4/4 | 4/4 | Keep one outline, with two explicit readings and separate results. |
| Final layout, with example symbols beside each module | 4/4 | 4/4 | Both reviewers still identified the planted cases and gave actionable changes. |

The first three rounds also included a Yard comparison and a time-limited reading of the real VibeLight binary. The Yard reviewers found the shared price and kept the two intentional differences. One started with only the misleading `Ticket` questions. Another combined the actual pricing lead with duplicate questions. The final local reviews of these fixtures used the outline alone. Exact behavior hidden in function bodies still called for verification.

**The binary had no library exports.** The first reading investigated repeated manifest reads. The second exposed the conversion from `config::Crates` to `inputs::Selection`. The third found two walks over dependency tables in `manifest::deps_in` and `manifest_facts::dep_entries`. These partial readings suggested two candidates. The [subsequent self-review](../plans/2026-12-24-architecture-refactor.plan.md) verified both, removed the conversion and combined the walks while preserving distinct rules for development dependencies and duplicate keys.

**Round four tested the handoff.** Four independent reviewers each took one Yard target. Five questions became three decisions. Three origins referred to the same actionable pricing change. Read [the worked example](yard-architecture.md) for the evidence and the result of testing the proposed edit in a temporary copy.

**Rounds five and six tested where to put dependency evidence.** Four readers compared two pairs of modules on the same source snapshot. Two received counts alone and two received a central list with example symbols. All four found plausible symbols. Neither reader with the expanded list cited it. Both used the module table to reach local evidence.

We moved one example per outgoing dependency into the using module’s **Evidence** section and kept the central list compact. Two fresh readers then cited the local examples in both directions. One found `Selection` and `Exclude`. The other found `DepKind` and `DEP_TABLES`. The remaining two reviewers repeated Dispatch and Parcel. The navigation change made the definitions easy to cite. A single example cannot establish that moving a symbol would remove every use.
