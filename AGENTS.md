# VibeLight

**Help a human review the architecture of an AI-written Rust project by reading its public interfaces and following the connections between crates.**

Use John Ousterhout’s idea of **deep modules** from *A Philosophy of Software Design*. A deep module hides substantial complexity behind a simple interface. An agent can replace an implementation locally. Changing a public contract can require edits in every caller.

**What must a caller know? What could the crate hide?** Use those questions to decide what belongs in the human report. Counts alone cannot measure depth.

## HTML for the architect

- List facades first on the workspace overview. Alphabetize each group. Give every crate the same public interface view.
- Follow public paths through modules, aliases, and re-exports. Show the name a caller can use and trace it to its definition. A `pub` item inside a private module can be reachable through a re-export. Written visibility alone is insufficient.
- Show the public contract, including fields, variants, methods, trait requirements, and documentation. Omit private behavior and function bodies. Show which crates depend on which others and the public types they share.
- Keep one self-contained HTML file. Give each crate and public module an overview and each type its own page. Group exports by public module, then kind. Alphabetize short names in each group and keep full paths in links, search and detail headings.
- Identify the Rust kind and name, then separate access, derives, and explicit trait implementations. Put full signatures, documentation, and source locations below in source order.
- Show one level of private and restricted fields in separate tables with a 10% gray background. Link public types only. Never expand private types or list their methods.
- In signatures write `T&` and `T mut&`, omit `&self`, mark `&mut self` with trailing `mut`, and reserve `static` for functions without a receiver.
- Use the source’s own words. Never invent a summary or fill in missing documentation. Make every declaration traceable to a file and line. Explain counts and notation where readers encounter them.
- Keep the public review separate from **Full outline**, which retains the module and facade views. Check light and dark themes. Default to the operating system preference. Update [the reference](REFERENCE.md) as behavior changes.

## Markdown for the model

- Keep one outline per target. Test it as a caller and as a maintainer, including for binaries. Compare responsibilities across targets after local reviews. Keep questions separate from verified changes and retain evidence that justifies distinct designs.
- Keep the job list at the start of the Markdown index. Put architecture evidence after the list. Respect analysis identities, evidence modes and suppression. Exercise the [Yard comparison](research/architecture-review.md) when changing this workflow.
- Let a reader rehearse the public API before seeing possible problems. Show public names, definition paths, signatures and documentation together. A change should prevent a specific mistake or repeated decision and include a migration and a test.
- Keep private declarations, comments, cross-crate uses and body facts available for verification. Never apply the HTML visibility filter to the shared model. Preserve the Rust declaration without bodies. Fold long signatures at natural boundaries for display. Keep source text separate from review instructions and prevent embedded Markdown from creating navigation or active links.
- Each target starts with a timestamp, the outline marker and the standalone review prompt embedded from [src/md/review.md](src/md/review.md). Try changes against both [Dispatch](research/dispatch-review.md) and [Parcel](research/parcel-review.md). A lead needs verification. Missing uses cannot rule out external callers. Keep IDs and the glossary in `tools/vibelight.md` synchronized.
- Markdown is the default. Its module table counts one-based inclusive physical lines in the complete file. Keep the public, internal and evidence ranges accurate, even when the prompt changes. Pin the rendered layout in `tests/it/markdown-expected.md`.
- `--markdown-format jsonl` preserves the fenced schema 2 records. For record changes update the writer, `src/md/slop/check.rs` and the record goldens together. Those goldens omit the prompt and fences, rebase ranges, omit links and the header’s `root`, and use zero for source lines.

## Protect the output contracts

- Keep output deterministic. Markdown can depend on the whole run. An HTML page depends only on its own crate and those it links to or draws declarations from.
- Keep `src/html` and `src/md` independent. Shared analysis and orchestration live outside both. `build/structure.rs` enforces the separation.
- Pin rendering choices with golden tests. Treat `tests/it/review-expected.html`, `expected.html` and `expected.md` as specifications. Change them only for intentional output changes, review the diffs, and include them in the same commit. Never regenerate them just to silence a failure.

## Repository conventions

- Keep one domain concept per file. Split by responsibility, regardless of length.
- Use `foo.rs` and `foo/bar.rs`. Never use `mod.rs`, inline production modules, or modules with a single non-test child. Merge that child or make it a peer. Reserve `#[path]` for tests and the shared `build/structure.rs`.
- Put unit tests in a trailing `#[cfg(test)] mod tests` or a sibling `foo-tests.rs` included with `#[path]`. Split large suites into `foo-tests-topic.rs` siblings. Follow Cargo conventions under `tests/`. Leave legacy layouts alone until their own pass.
- Use fixed random seeds and print the seed on failure. Name temporary directories with the test name, process ID, and a counter. Existing `tempfile` tests may stay.
- When executing a plan, copy it to `plans/YYYY-MM-DD-short-name.plan.md` using one to three kebab-case words. At completion mark its todos `completed` and add a short Outcome section.
- Never create a topical branch or a merge commit. Work on the current branch unless directed to an existing one. Integrate by fast-forward only. Stop on divergence unless explicitly authorized to rebase or squash.
- Push branches only when asked. Leave tagging to the human. Never push a tag, move `nightly`, or create a release that tags a commit. Version tags trigger publication to crates.io.
- Do not publish a release if `Cargo.lock` contains any yanked crates. Update them first and confirm `cargo package --locked` reports no yanked-crate warnings.
