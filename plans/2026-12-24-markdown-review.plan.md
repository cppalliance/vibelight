# Readable API reviews

Start from local commit `2bb4831`. A reader should be able to work out the
contract from the first part of the report, then verify a proposed change
against the rest. Keep a stable way to obtain schema 2 for record consumers.

- [x] completed — Compare two readable layouts with the fenced JSON Lines outline. Write
  the scoring criteria for a fresh library before giving it to reviewers.
- [x] completed — Render Markdown from the same analysis as JSON Lines. Preserve source
  locations, comments, private evidence, cross-crate relationships and leads.
- [x] completed — Exercise both formats on Runvil Core. Measure reading cost, check the
  rendered structure and have fresh readers attempt the same reviews.
- [x] completed — Apply what the trials teach us, pin the result with tests, and bring
  the standalone and workspace instructions into agreement.
- [x] completed — Verify the local installation and regenerate both workspace reports.

## Outcome

Markdown is the default. The [comparison](../research/markdown-review.md)
records the review trials, limits and workspace measurements. Both formats
found all four problems in each final exercise. The Markdown reports used
19.7% fewer tokens across the 21 Runvil Core targets. The locally installed
build at `83df283` regenerated both workspaces. Existing record consumers
can select `--markdown-format jsonl`.
