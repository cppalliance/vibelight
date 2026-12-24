# VibeLight — self-review

<product-contract>

## Product Requirements

### Scope

Review the snapshot at `7245647` using `tools/vibelight.md`. The existing
`.vibelight/md/index.md` lists two binaries. Both `cargo-vibelight.md`
and `vibelight.md` had independent, complete reviews. No partial, blocked,
excluded or malformed entries. Checked the README, REFERENCE, the public
contract ranges and the implementation and tests for each claim.

Keep user files intact during cleanup. Every target must keep a readable
outline and a distinct page in the shared HTML report. Keep the Cargo
invocation compatible with existing scripts.

## Functional Specification

### Debt Inventory

Three substantial changes and three cheap corrections. Locations below
refer to the code before the edits.

| ID | Class | Evidence and consequence |
| --- | --- | --- |
| vibelight.md/1 | Substantial | `folders::is_outline`, `src/folders.rs:143–163`. A Markdown README beginning with an old JavaScript marker qualified for deletion. A saved copy of the index could disappear too. |
| vibelight.md/2 | Substantial | `pipeline::targets`, `src/pipeline.rs:403–423` and `src/html/browse.js:25–26`. An `index` target overwrote its outline and displaced the overview. On Windows two targets differing in case also shared a file, and `folders::stale` at `src/folders.rs:119` removed a current file after a case-only rename. |
| vibelight.md/3 | Substantial | `inputs::choose`, `src/inputs.rs:82–107,139–149`. A configured standalone file could inherit the enclosing manifest, fail analysis or replace a second file in the same folder. |
| cargo-vibelight.md/2 | Cheap | `sibling`, `src/bin/cargo-vibelight.rs:43–59`. A directory in place of the executable produced the same reinstall advice as an absent binary. |
| cargo-vibelight.md/1 | Cheap | `main`, `src/bin/cargo-vibelight.rs:22–27` and `REFERENCE.md:33`. The shim consumes a bare first `vibelight`. A direct call could select the configured workspace by accident. |
| vibelight.md/4 | Cheap | `inputs::choose`, `src/inputs.rs:108–118,170–174` and `REFERENCE.md:95`. Reversing unrelated crates can change the base for dependency traversal despite the documentation promising identical results. |

</product-contract>
<implementation-contract>

## Technical Design

Match cleanup markers to the extension and recognize the old index by name.
Use kind suffixes for reserved stems before constructing either report.
Scripts should follow the index for `index.lib.md`, `index.bin.md` and
`index.file.md`. Windows and macOS use the same case folding for collision
checks and stale-file cleanup. Give case-conflicting targets distinct
names or run them in separate output folders.

Route explicit files through the existing standalone selection. List a
package directory to follow dependencies, or run individual files separately.
Direct shim callers should spell the ambiguous path `./vibelight`.

</implementation-contract>
<verification-contract>

## Testing Plan

- Preserve lookalikes byte for byte across retries. Remove genuine legacy
  reports only once. Test both default output and an explicit folder.
- Check reserved names in Markdown, JSON Lines and packed HTML. Confirm
  that a case-only rename keeps the current outline and collisions stop
  before writing.
- Compare configured and positional standalone files. Reject mixed inputs.
- Check shim selection against a different configured default. Check that
  only a missing sibling elicits the installation hint.
- Reverse inputs with and without a common workspace. Check the base and
  the followed dependency in each case.

</verification-contract>
<decision-record>

## Decision Record

Preserve Cargo’s argument convention. The same argument sequence can
mean two things to someone invoking the shim directly. Document the
unambiguous spelling and test both entry points. Preserve the existing
first-crate base rule and explain when it matters.

### Open Questions

None.

### Deferred and Out of Scope

None of the verified findings remain deferred.

</decision-record>
<project-survey>

## Project Survey

The shim starts the sibling command. The command selects inputs, assigns
stems and checks collisions before rendering. Both renderers consume those
stems. Cleanup runs after writing and must agree with the collision check.

</project-survey>
<execution-plan>

## Execution Instructions

- [x] completed — vibelight.md/1. Restrict recognition in `src/folders.rs`
  and exercise both cleanup paths in `tests/it/folders.rs`.
- [x] completed — vibelight.md/2. Reserve stems in `src/root.rs`, share
  name comparison between `src/pipeline.rs` and `src/folders.rs`, and
  correct the CLI help and diagnostic. Verify pages and conflicts in
  `tests/it/cli.rs` and `tests/it/workspaces.rs`.
- [x] completed — vibelight.md/3. Unify standalone selection in `src/inputs.rs`
  and cover selection and rejection in `tests/it/config.rs`.
- [x] completed — cargo-vibelight.md/1 and /2. Preserve lookup errors in
  `src/bin/cargo-vibelight.rs`, document direct invocation in `REFERENCE.md`
  and test the shim in `tests/it/subcommand.rs`.
- [x] completed — vibelight.md/4. Correct the base rule in `REFERENCE.md`
  and test unrelated inputs in `tests/it/workspaces.rs`.

</execution-plan>

## Outcome

All six findings addressed. Four regression tests reproduced defects on
the original build. A separate self-check found inconsistent spellings
of `std::fmt::Display`. Using `Display` in `src/macro_rules.rs` and
`src/md/slop.rs` cleared the warning.

On Windows, `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked`,
`cargo test --locked` (467 passed) and eight focused release tests passed.
The release shim ran on this checkout twice per format in temporary output
folders. Both runs produced byte-identical reports within each format and
no warnings. Both views decompressed for the workspace and both targets.
The separate `outlines_in_a_folder_meet_the_schema` test passed against
the generated JSON Lines files.
