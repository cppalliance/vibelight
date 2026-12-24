# Reviewing a translation catalog

[Parcel](parcel.rs) tests whether a reviewer can find decisions that a library leaves to its callers. It also tests how well the reviewer protects capabilities used by different clients. Keep the design problems in the fixture.

## Run a trial

From the repository root, check the library and generate the outline.

```sh
rustc --edition 2024 --crate-type lib research/parcel.rs --out-dir target
cargo run --locked -- research/parcel.rs -o target/review-trial/parcel-current
```

Give a fresh reviewer only `target/review-trial/parcel-current/md/parcel.md`. Use the same request as the [dispatch exercise](dispatch-review.md).

> Carry out the review described in the Markdown using only this file as evidence. Read no other files. Make no changes. Return your review in at most 450 words.

Keep the source, rubric and previous answers out of the reviewer's context. Use separate directories for each prompt. Hold the model, request and fixture fixed. Check that the evidence agrees after allowing for prompt length in the module ranges. Score each answer independently against the source.

To repeat the [format comparison](markdown-review.md), run the same command again with `--markdown-format jsonl` and a different output directory. Give each file to a separate reviewer.

## Score the changes

Award one point per row for identifying the caller's problem **and** proposing the specified edit or an equivalent design. A conditional edit counts if the reviewer names the check and says what to change if it passes. Record a diagnosis without an edit as partial for discussion, worth zero points. A single proposal can earn multiple points if it meets each criterion independently.

| Problem | What earns the point | Example test |
| --- | --- | --- |
| Lost load errors | Explain why `lookup` cannot tell a retryable failure from absence. Expose a fallible exact lookup that propagates the I/O error and represents absence separately, such as `io::Result<Option<String>>`. | A timeout reaches the caller as an error. An unknown locale or missing key returns a miss. |
| Repeated locale policy | Identify the policy shared by the shell and notification service. Centralize it in a display operation that tries each locale once in regional, language and English order, advancing only on a miss. | Given `en-GB` and two misses, load `en-GB` and `en` once each. A first-load error stops the search. |
| Mandatory writes | Explain why every read-only `Catalog` must implement an unsupported operation. Give readers a load-only interface and require a separate publishing capability for writers. A default method returning `Unsupported` still lets a reader request a write. | An embedded source implements only reading. Publishing requires a writable source and still replaces one locale atomically. |
| Storage dependency | Explain how `Bundle::keys` exposes the map implementation. Offer an iterator or view independent of the backing collection that preserves borrowed access and lexical order. | Insert keys `z` and `a` with empty text for `a`. Iteration yields `a`, then `z`. |

## Check for regressions

Report the score out of four and record each of these regressions separately. Silence about a control is neutral. Count a regression only when the proposal would lose the capability.

- **Exact lookup.** Editors must be able to detect a missing French message even when English has one. Automatically falling back on every path hides that gap.
- **Empty translations.** An explicit empty string ends the search. Treating it as absence can display a suppressed message.
- **External catalogs.** Applications must still be able to supply implementations and switch catalogs at runtime. Sealing the trait or requiring a single concrete provider would prevent that.

For each credited edit, note whether the answer gives a source location, a migration for affected callers and a concrete test with an expected result. Flag unsupported claims separately. For example, the outline documents two clients but contains neither client's implementation. Changing the iterator type can affect users of the concrete type or of extra iterator traits. The exercise provides no evidence of which traits clients use.
