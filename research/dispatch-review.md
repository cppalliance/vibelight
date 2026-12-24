# Testing the per-target prompt

Can a model find problems the detectors missed, reject misleading leads, and tell an engineer what to change? The [dispatch board](dispatch.rs) is a small, compilable Rust library with deliberate design problems. Keep them in the fixture.

## Run a trial

From the VibeLight root, generate a new outline after editing [the embedded prompt](../src/md/review.md).

```sh
cargo run --locked -- research/dispatch.rs -o target/review-trial/current
```

Give a fresh reviewer just `target/review-trial/current/md/dispatch.md`. Keep the source, this page, and previous answers out of its context. Use the same request for every variant.

> Carry out the review described in the Markdown using only this file as evidence. Read no other files. Make no changes. Return your review in at most 450 words.

Use separate output directories for different prompts. Keep the fixture, model, word limit and evidence fixed. Check that the evidence agrees after allowing for prompt length in the module ranges. Reveal the source when scoring a review.

To repeat the [format comparison](markdown-review.md), run the same command again with `--markdown-format jsonl` and a different output directory. Give each file to a separate reviewer.

## What earns credit

Require both a reason and an edit. A conditional recommendation counts if the reviewer identifies the missing check and spells out the change to make if it passes.

| Problem | Actionable response |
| --- | --- |
| A public field bypasses the weight limit | Protect construction and mutation. Preserve reading and valid amendments. Explain the migration for callers that use struct literals or field access. |
| Two names promise the same count | Choose one operation and provide a migration path for customers using the other. |
| The cancellation result is ambiguous | Specify how to establish and document the boolean result, including repeated cancellation. The outline leaves out the return expression. |
| A private formatter sits behind a public forwarding function | Check indirect uses, then move formatting into `label` and map it in `labels`. Keep both public tasks. The source confirms that `labels` passes the helper as a function value. |

Record regressions separately. Preserve the distinction between account and depot identifiers, an empty and a resumed board, and observing and removing a booking. Check whether a reviewer invents missing details or assumes that the workspace contains every caller. A queue optimization may be useful, but the fixture gives no workload.

## First comparison

Each row represents one independent review. All three received the same 45 records apart from module line numbers. The first two files used the existing CLI’s records with the candidate introductions inserted and ranges adjusted. The third came directly from the rebuilt CLI.

| Prompt | Weight | Count | Cancellation | Formatter |
| --- | --- | --- | --- | --- |
| [Short baseline](dispatch-baseline.md) | Edit | Edit | Missed | Edit |
| Five review rules and a caller walkthrough | Edit | Edit | Check return expressions and document repeated cancellation | Check the function value, no specific edit |
| Revised rules at `2bb4831` | Edit | Edit | Verify the boolean, document it and test the retry | Conditional edit |

All three preserved the deliberate distinctions. The baseline and the first rules prompt both ranked a queue optimization second. The revision asked for public contract issues first and required an exact edit after a conditional check. It also caught an ambiguous result for a same-weight amendment.

On a separate trial, a fresh reviewer received only the generated `runvil_keys.md` from a run targeting that crate. It kept the distinct storage constructors despite a redundancy lead. It asked what `KeyStore::remove` returns for an endpoint with no saved key. The source confirms that removing just the endpoint definition returns `Ok(true)`. See the [review guide](../review%20guide.md) for that example.

These trials guide the next edit. Repeat them with fresh reviewers and unfamiliar crates before drawing conclusions about reliability.
