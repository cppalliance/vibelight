# VibeLight reference

This guide describes the current command and report formats. See the [README](README.md) for the design goals and a first review.

[Install](#install) · [Run](#run) · [Configuration](#vibelighttoml) · [Output files](#the-folder) · [Reading the reports](#what-the-output-looks-like) · [Warnings and exit codes](#warnings-and-exit-codes)

## Install

Every versioned release on [GitHub Releases](https://github.com/cppalliance/vibelight/releases) has a prebuilt archive for Linux (x86_64 and ARM64), macOS (Intel and Apple Silicon), and Windows (x86_64), each with a `.sha256` checksum. It also has install scripts that download the right archive for your machine and put `vibelight` in Cargo's bin folder.

On macOS or Linux:

```
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/cppalliance/vibelight/releases/latest/download/vibelight-installer.sh | sh
```

On Windows, in PowerShell:

```
powershell -ExecutionPolicy Bypass -c "irm https://github.com/cppalliance/vibelight/releases/latest/download/vibelight-installer.ps1 | iex"
```

To try the latest changes, use the [nightly](https://github.com/cppalliance/vibelight/releases/tag/nightly) prerelease. It is rebuilt once a day when `master` has new commits, for the same platforms, and each build replaces the one before. The nightly archive contains the standalone `vibelight` executable. Run `vibelight --version` for its commit and date. For the Cargo subcommand, use `cargo install vibelight`.

vibelight is also on crates.io, so `cargo install vibelight` builds and installs the latest published version. To build your own copy, run `cargo install --path .` in a checkout of this repository.

## Run

```
vibelight [<crate-dir-or-file.rs>...] [-o <dir>] [--markdown-format markdown|jsonl]
```

`cargo vibelight` and `vibelight` accept the same arguments. To review a neighboring crate in a separate output folder, run

```
cargo vibelight ../my-crate -o outline
```

`cargo install vibelight` installs both binaries together. Cargo invokes `cargo-vibelight`, which runs `vibelight` in the same folder and passes through its exit code. If the sibling is missing, the error names the expected path and gives the install command. If the file is present but cannot run, check the path and the operating system error before reinstalling.

When calling `cargo-vibelight` directly, spell a first path named `vibelight` as `./vibelight`. The shim consumes a leading bare `vibelight` as Cargo’s subcommand name. Both `cargo-vibelight ./vibelight` and `cargo vibelight vibelight` select that directory.

- With no arguments, vibelight reads the `vibelight.toml` in the current directory or the first parent that holds one, the way Cargo finds its files, and outlines the crates it chooses. When there is none, it writes one first (see [The first run](#the-first-run)).
- `<crate-dir-or-file.rs>` is a crate directory, with or without a `Cargo.toml`, the `Cargo.toml` itself, or a single `.rs` file, in place of the crates the config chooses. Several crates can be named at once. A crate named here is always outlined, even when the config's `exclude` matches it, and the config's `follow` and `exclude` still apply to the crates the run follows into. A single `.rs` file cannot be mixed with crates, and the config's globs pass it by.
- `-o` or `--out` sets the output folder. VibeLight writes `index.html` there and puts the target outlines and their index in its `md` subfolder.
- `--markdown-format markdown` selects the default [readable review](#markdown-review). Use `--markdown-format jsonl` for [schema 2 records](#json-lines-records). This flag changes only the target Markdown files and the sizes listed in their index. Use separate output folders to keep both formats.

A file whose content is the same as the one on disk is left alone; any other file of the same name is overwritten. vibelight prints the path of every file of the run on stdout, sorted, whether it wrote the file or the file was already current. For example, `vibelight ../my-crate -o outline` on a library crate named `my-crate` writes the one HTML file `outline/index.html`, which holds the overview, the crate's page, the search index, and the app, and the markdown files `outline/md/my_crate.md` and `outline/md/index.md`.

## The first run

When no crate is named and no `vibelight.toml` is found, vibelight finds the root of the repository: the nearest folder, at or above the current one, whose `Cargo.toml` has a `[workspace]` table, or else the nearest folder that holds a `Cargo.toml`. It writes `vibelight.toml` there, says so on stderr, and then runs. For a workspace like Runvil it looks like this:

```toml
# Written by vibelight. It chooses the crates a plain `vibelight` outlines:
# edit `exclude` to change which of them are analyzed.
workspace = true
follow = ["**"]
exclude = [
    "crates/build-ui",  # build tooling
    "crates/harness-internal/test-plugin",  # a test fixture or helper
]
out = ".vibelight"
```

It leaves out each workspace member that only supports development:

- a member that an alias in the root's `.cargo/config.toml` runs, through `-p`, `--package`, or `--manifest-path`;
- a member whose name or folder starts with the word `build` (names split at `-` and `_`, so `build-ui` counts and `builder` does not), or has `xtask` or `xtasks` as a word of its name or path, as build tooling;
- a member whose name, or a folder on its path, holds the word `fuzz`, `bench`, `example`, `test`, or `fixtures`, or one of their plurals and kin, reading names as words split at `-` and `_`;
- a member that other members depend on only as a build dependency or only as a dev dependency.

A repository that is one crate gets `crates = ["."]` in place of `workspace = true`. VibeLight announces the new file immediately, even if no selected crate can be outlined. Edit the selection and retry. Creation is exclusive and later runs leave the file alone. With no `Cargo.toml` at or above the current folder, the run stops with a usage error.

## Targets

In a crate directory, vibelight reads `Cargo.toml` for the package name and any `[lib]` and `[[bin]]` entries, and finds `src/lib.rs`, `src/main.rs`, `src/bin/*.rs`, and `src/bin/*/main.rs` the way Cargo does. Each target gets one Markdown outline and a page inside the shared HTML file.

- The library is named after the library target, with hyphens turned into underscores, so package `my-crate` gives `my_crate.md`.
- Each binary keeps its name as written. A binary with the same name as the library gets a `.bin` stem, so `foo.bin.md` sits beside `foo.md`.
- Without a manifest, the library and `src/main.rs` take the directory's name, each `src/bin/*.rs` takes its file stem, and each `src/bin/*/main.rs` takes its folder name.
- A single `.rs` file is named after its file stem.

The workspace reserves `index` for its Markdown index and HTML overview. A target named `index` gets `index.lib.md`, `index.bin.md` or `index.file.md` according to its kind. This also applies to spelling variants such as `Index.rs`, which produces `Index.file.md`. The target keeps its original display name.

Each outline must be a single file directly inside `md`. VibeLight rejects names containing path separators, colons or control characters before writing reports. Windows also rejects reserved device names and invalid filename characters. Spaces and punctuation such as `#` stay in the filename. Markdown links encode the destination, so `demo #1.md` has the link target `demo%20%231.md`.

Tests, benches, examples, `build.rs`, and doc tests are not outlined and get no records, but the markdown's census reads them: their qualified paths and the names they write count toward the facts and leads of the code they use. Code behind a plain `cfg(test)` is never in the catalog either. A root `Cargo.toml` with only a `[workspace]` table is not a crate, so point vibelight at a member crate's directory, or let the config choose the members.

## Several crates in one run

A run covers several crates, and every crate in it gets its files. The config chooses them in one of two ways:

- **`workspace = true`** reads the `[workspace] members` of the root `Cargo.toml`, found at the config's folder or the first one above it with a `[workspace]` table. Globs such as `crates/*` expand to the folders that hold a `Cargo.toml`, and the workspace's `exclude` takes folders out of the globs, while a member written out in full always counts. A root `Cargo.toml` that is also a package counts as one of the members.
- **`crates = [...]`** lists the crates, by path or by glob.

For named crates, the first crate’s workspace root sets the base for displayed directories and `follow` globs. Outside a workspace the first crate itself sets the base. Reordering the arguments preserves the result when the base stays the same. Changing the base can change which dependencies are included.

`follow` adds matching path dependencies recursively. The first run writes `follow = ["**"]`, so every path dependency below the root is outlined too, as context. `exclude` leaves crates out of whatever the run selected, whether by `workspace`, by `crates`, or by `follow`. Use forward slashes in globs on every platform. The `exclude` and `facades` globs use the config folder as their base. An excluded crate is not in the run: it is not read, it writes no files, its path dependencies are not followed on its account, and a type name that points at it stays plain text, as for any crate outside the run. If exclusion leaves no crate, the run stops with the error of an empty run.

Three cases get a `note:` line on stderr, which is not a warning, and the exit code stays 0. A crate that `crates` names and `exclude` also matches is left out, with a line that says so, because that is probably a mistake. A glob that matches no crate gets `note: exclude pattern <glob> matches no crate`, so a typo cannot quietly keep the build tools in; a run of named crates leaves this note out, since it never looks at the rest. And a crate in the run with nothing to outline, such as one with only tests, is skipped with a line that says why. A single named crate with nothing to outline is still an error. If two targets would write the same file, VibeLight names the conflict and stops before writing reports. On Windows and macOS this check ignores case.

In the HTML file, a type, trait, or re-export that resolves into another crate of the run links to that crate's page, as `index.html#runvil_model_client/full/type.runvil_model_client.model.ModelSet`. A re-exported function, constant, or static links the same way, however many crates re-export it on the way, as `index.html#runvil_engine/full/fn.runvil_engine.execute.perform_vfs_op`. vibelight finds the other crate through the `[dependencies]` and `[build-dependencies]` of `Cargo.toml`, the `[build_dependencies]` spelling Cargo still reads, and the same tables under every `[target.*]`, including `workspace = true` entries, `package = "..."` renames, and `[lib] name`, but only path dependencies. The dev tables, `[dev-dependencies]` and `[dev_dependencies]`, are never followed. A binary can also name its own package’s library by its crate name. An explicit dependency with that name takes precedence. HTML links and Markdown usage counts follow the same resolution. A type whose crate is outside the run stays plain text. In the markdown, an `external` record names each item of another crate that the declarations name, with how often and by what, and its doc summary when that crate is in the run.

The markdown is contextual to the run: its leads and facts count what every target and package of the run writes, so adding or excluding a crate can change another crate's markdown, and with it that file's stamp. A cross-crate lead prints in the markdown of every target it involves. An HTML page depends only on its own crate and the crates of the run it links to, and a facade's page also on the crates whose items it shows.

## vibelight.toml

The config has eight keys, and every path in it is relative to the folder that holds it, so the run is the same from any folder below it:

- `workspace = true` outlines every member of the workspace that holds the config's folder. `workspace = "<dir>"` starts the search from that directory instead.
- `crates = ["<path or glob>", ...]` lists the crates instead. A path names one crate. A single `.rs` file is reviewed on its own, even beside a manifest. As on the command line, it ignores `follow` and `exclude` and cannot be combined with other paths or matching crate folders. A glob such as `crates/*` adds each matching folder that holds a `Cargo.toml`, and skips one with nothing to outline with a `note:` line. Set `workspace` or `crates`, not both.
- `follow = ["<glob>", ...]` adds the path dependencies whose folders match.
- `exclude = ["<glob>", ...]` leaves crates out of the workspace, the `crates` list, and the followed dependencies alike.
- `out = "<dir>"` is the folder to write into. It defaults to `.vibelight` beside the config.
- `boilerplate = ["<text>", ...]` marks text that is meant to repeat, such as a sentence every crate doc ends with. Every doc detector leaves unread a doc passage, the lines up to a blank line, that holds one of the texts, with runs of white space compared as one space.
- `quiet = ["<lead-id>", "<lead-id>:<path-glob>", ...]` drops leads from the markdown. An id alone drops every lead of that id, and a glob after `:`, written with `::` between segments such as `forwarder:detail::*`, drops a lead of that id when it matches the path of one of its subjects below its crate root. The header of each markdown file counts the leads it dropped in `quieted`, and an entry that drops no lead is a `note:` line.
- `facades = ["<glob>", ...]` selects the libraries listed first in the workspace overview and sets the facades in **Full outline**. Only libraries whose folders match a glob qualify. An empty list disables detection. By default, a library qualifies when at least half its public items re-export items from other targets in the run. The count excludes modules and test support. VibeLight leaves a library in the second group if another facade reaches it, all its users belong to that facade’s family, and it re-exports a smaller share than that facade does.

A key vibelight does not know, or a value of the wrong type, is an error that names the key, such as ``unknown key `markdown` ``. Without `workspace` or `crates`, a run that names no crate is a usage error.

## The folder

The HTML goes in the folder as the one file `index.html`, and the markdown files and `index.md` go in its `md` folder:

```
.vibelight/
  index.html
  md/
    index.md
    <target>.md
  .gitignore
```

When the folder is vibelight's own, the config's or the default `.vibelight`, rather than one `-o` names, the run also keeps a `.gitignore` in it that holds `*.md`, `*.html`, and `*.js`, so no outline is ever committed. A `.gitignore` that holds only the first two lines, as earlier releases wrote it, is replaced with a note; any other `.gitignore` is left alone. The outlines carry source links and follow how the code is split across files, so they change whenever code moves; they are for reading, not for diffs.

Every Markdown outline and each page of Full outline starts with a stamp, the UTC time its content last changed, such as `*Updated 2026-01-01T00:00:00Z*` in markdown, an `<!-- Updated ... -->` comment that opens `index.html`, and a line at the top of each page's content. `index.md`, the `.gitignore`, the search index, and the app have none. A run rewrites a file only when its content changed, so the stamp moves only with the content. Inside `index.html` each page keeps its own stamp, so a page that did not change keeps its stamp when another page did, and the comment that opens the file moves with any change to it. The time comes from `SOURCE_DATE_EPOCH` when it is set, for reproducible builds, and otherwise from the clock; a value that is not a whole number of seconds stops the run before it writes anything.

After writing, VibeLight removes stale reports from the previous run and prints a `note:` for each one. A stamped file must carry a timestamp shaped like `2026-01-01T00:00:00Z` inside the exact Markdown or HTML stamp delimiters. Cleanup recognizes these files.

- In `md`, a stamped `.md` file must have the `<!-- vibelight-outline -->` marker or the legacy `vibelight-outline` header record on the second line. Older Markdown outlines can start with a crate anchor or put it after the stamp and a blank line.
- In the output folder, a stamped `.html` file must have the doctype immediately after its stamp comment.

The index in `md` and unrelated files stay in place. A run that names one crate leaves only that crate's reports. Use `-o` for a one-off outline of another crate.

Earlier releases wrote the markdown and `index.md` in the folder itself and the HTML in its `html` folder. A run removes what such a release left there, with one `note:` line that counts the files and says where the HTML and the markdown are now: in the folder, each markdown outline and an `index.md` that starts the way the index does; in `html`, the `.html` file, and the `.js` files that releases before it wrote beside it: a page's data file, whose first line is a `vibelightPage(` call, the search index, whose first line is a `vibelightSearch(` call, and the app, whose first line starts with `// vibelight: `. The `html` folder goes too when that leaves it empty. Any other file in either place is left alone.

`index.md` lists each outline of the run, with its crate's folder below the root, whether the run selected the crate or followed a path dependency to it, and its size in KB:

```
- [runvil_engine.md](runvil_engine.md): `crates/runvil-internal/engine`, selected, 436 KB
- [gamma.md](gamma.md): `vendor/gamma`, followed, 4 KB
```

When the production code of one outline uses items of another, a `## Uses between outlines` section follows the list. It has one line for each outline that uses another or that another uses: the outlines it uses, the outlines that use it, each with the number of distinct items, and its instability, `fan_out / (fan_in + fan_out)`, where `fan_out` counts the outlines it uses and `fan_in` the outlines that use it. Doc links do not count. A use counts for the crate that declares the item when the using crate depends on it, else for the first of its dependencies in the list that re-exports the item by name, directly or through other re-exports, else for the crate that declares it. A glob, or a re-export of a whole crate or module, even under another name, does not re-export its items by name. The public review shows these uses on crate pages. Full outline also shows them in the layers table. A line of the index reads:

```
- `runvil_engine` uses `runvil_lua` (50 items), `runvil_types` (34 items); used by `runvil` (12 items); instability 0.67
```

### Architecture in the Markdown index

The job list ends at the first `##` heading after `# Outlines`. The optional **Architecture** section follows the list and any **Uses between outlines** section. It appears in both Markdown formats when there is evidence to compare.

- **Items used by multiple targets** groups observed production users by the original definition, including uses through members and re-exports. The count can differ from the dependency totals above, which can credit a facade.
- **Public names defined in multiple targets** compares the final names of public paths to locally defined types, traits, functions and values. Paths to the same definition in one target count once per name. Test support and re-exports from other targets do not create a second owner.
- **Module cycle leads** lists modules in mutually reachable groups, including in binaries. `lexical` means at least one edge relies on qualified paths alone. `resolved` still needs source verification. The `quiet` configuration applies.

The index shows up to 24 rows per group, largest first, and eight sites per row. It reports omissions. Each outline carries the detailed evidence. Matching names, shared users and cycles suggest comparisons. None establishes a defect.

## Browsing the HTML

Open `.vibelight/index.html` directly in a browser with JavaScript enabled. The file contains the application, styles, compressed pages and search indexes. It works offline. **System** follows the operating system’s current theme, including changes while the report is open. Click the theme icon beside Search to cycle through **System** (monitor), **Light** (sun), and **Dark** (moon). The browser remembers your choice when local storage is available.

- Press `Ctrl+K` or `/` to search declarations across the run.
- Ctrl-click or middle-click a link to open another tab in the report. Back, Forward and reload use the address `index.html#<target>/<id>`.
- Function and method names in signatures link to their source. A macro-generated item links to its invocation. Ordinary links use the relative file path and a line fragment such as `#L42`. Browsers may ignore that fragment on raw source files.
- When reading a local report, use **Editor** to enter your editor's registered URL pattern, for example `editor://file{path}:{line}` with the scheme your editor supports. VibeLight fills in the absolute path (including its leading slash) and line number when displaying the report. The preference stays in browser storage when available. Clear it to restore ordinary links. Hosted reports keep their web links.

VibeLight parses Rust source with [syn](https://crates.io/crates/syn). It expands item-position invocations of the crate's own `macro_rules!` macros where it can. Other macros remain visible as marks. Check warnings for unresolved names and incomplete expansions.

## Public API review

The workspace lists **Facades** first, followed by **Other crates**. Each table is alphabetical. When there are no facades, a single **Targets** table lists everything. Every crate opens in the same public API view.

**Exports** counts public paths, including aliases and re-exports. **Uses** and **Used by** count distinct targets with observed production references in this run. On a crate page each linked target has a right-aligned count of distinct items, as in the [Markdown index](#the-folder). A missing reference is inconclusive, especially for method calls, dynamically dispatched calls, and uses outside the run.

Open a crate to browse its public exports. Each overview lists the names exported directly from that crate or module, alphabetically within each kind. A binary without a library interface can still have connections and a full outline.

When a crate has public modules, the sidebar groups its top-level items under **Crate**, above **Modules**. Click a module name to open its overview, or use + to expand and − to collapse it in place. A collapsed module counts symbols in its entire subtree. Expanding a parent hides its total. Leaf modules keep their counts. **Public exports** counts paths across the entire crate. Search and links retain the full path and expand the relevant groups automatically.

Drag the sidebar’s right edge to resize it, or focus the divider and use the left and right arrow keys. Double-click the divider to restore the default width. Both views share the width across tabs and remember it on reload when browser storage is available. Hover over a shortened name to read the full path. On narrow screens, open **Exports** and scroll sideways to read long paths.

Every type gets a page with its Rust kind, visibility, derives and explicitly implemented traits. In **Implements**, select a trait to read its contract. Links stay in the current crate when it exports the trait, then fall back to the defining crate. Traits without a public page in the report stay plain text.

Select a name in a synopsis table to reach its declaration, documentation and source. A synopsis uses the first sentence of the documentation. Private and restricted fields appear in shaded tables. Private types have no pages in this view.

A method limited to `Wrapper<String>` or requiring `T: Copy` shows its `impl` header in both the synopsis and the details. The public view and search omit specializations whose self type or type arguments resolve to private types. Full outline keeps those members. The analysis reads the declared constraints and leaves trait solving to Rust.

A method taking `&self` has no receiver marker. A trailing `mut` means `&mut self`. A function without a receiver on a type is `static`. A Rust `const fn` is `constexpr`. Shared and mutable references appear as `T&` and `T mut&`. The return type brightens on hover or when you select the detail.

Use **Full outline** for the module-level report and **Public API** to return. Search covers public names and members in the review and the full declaration index in the outline. A public type has an address such as `index.html#store/api.KeyStore`. Addresses in the full outline use `index.html#store/full/<id>`.

## Colors

The HTML file colors code the way an editor does. A link inside the page uses the link color, whether it goes to a type or to a function, constant, or static, and a link to another crate's page is yellow: a darker gold on the light theme and a lighter yellow on the dark theme, so it stays readable on both. On a facade's page, a link to an item that the page shows stays on the page, in the link color. A member name links to the line that declares it.

## What the output looks like

### Full outline

Select **Full outline** on the workspace page to see the original overview. It groups targets in three tables.
- **Facades**, each with its folder, the first sentence of its crate docs, how many items and modules its API has, how many of those items are unused, and the crates it re-exports from, with how many items from each.
- **Implementation crates**, grouped by the facade they sit behind, each with how many of its items that facade re-exports, and a warning when a crate outside the family uses it directly.
- **Other crates**, the libraries that no facade reaches and the binaries, grouped by folder.

**Layers** follow when one crate uses another: a table of how the crates stack, from the highest layer down. A crate's layer is 0 when it uses no other crate of the run, and otherwise one more than the highest layer among the crates it uses, so every use points down the table. A row has the crate's layer, the crates it uses, the crates that use it, each as a chip with the number of distinct items, and its instability. Every name has the color of its crate's role. Above the table, two lines say what a layer is and what instability measures, with a link to the page that defines it. The count beside the heading is the number of layers. The **Legend** of the notation closes the page (see [The HTML notation](#the-html-notation)), printed once for every page: a sample type first, then what each mark means.

Select a crate to open its documentation and module index. In Full outline, click the crate name for this overview or **Crate** for root declarations and re-exports. Expand **Crate** to browse root symbols when present. Both views indent each level of the sidebar, show short names and count symbols recursively.

Page headings identify the workspace, target or Rust item by kind and short name, such as `mod error` or `trait InferenceBroker`. Follow the breadcrumb above the title to return to any parent module or the crate. Search, links and browser history open the page containing the destination and expand the corresponding group. Function signatures start each parameter on a separate indented line. Empty parentheses stay together.

A facade shows the items its users can name. Open a module for an alphabetical table of its exports and their descriptions. A bold type in the sidebar has no incoming references from other exported declarations. These types can make good starting points for a review. Each item's page shows its public path, the definition and source location, its documentation and its declaration. Private data appears dim.

When other crates of the run use the facade, the page also says how much of the API they use. The `Defined in` line of an item ends with `unused` when none of those crates uses it, with how many of them use it when only some do, such as `2 of 4 use it`, and with nothing more when each of them does. The sidebar's list by module prints the name of an unused item dim, and the line under the crate docs says how many crates use the facade and how many of its items are unused, as in `4 crates here use runvil. 12 of its 122 items are unused.` The list of every symbol by name prints no name dim: it is for finding a symbol. A whole module re-exported from another crate shows as its `using` line.

A crate uses an item when its production code writes the item's name, or the name of one of its members, in a signature, a body, an impl header, or a re-export. It then also uses each item of the API that the code of that item names, and so on down that chain. A crate can build a value and never write the types of its fields, so a crate that writes `RunSetup` also uses `RunLimits`, the type of one of its public fields. A name in a type's private data does not count, and neither does a doc link. The rule reads names, not calls, so it can be wrong both ways: a method call writes no path, so a crate can use an item that it never names, and a crate that names a type counts as a user of everything the type's methods name, though it may call none of them. So a count is a place to look, not proof that an item is not needed.

**Named, not re-exported** lists items that the facade's public declarations refer to without exporting. For example, a caller may have to name a parameter type through another crate. Follow the link to the first facade that exports the item or to its defining crate. This list excludes references in comments and references outside the run.

Other crates include private modules and declarations. Their outlines also contain the following information.

- **Sidebar.** The names under each module are alphabetical. Public names appear in bold and functions end in `()`. Extern items and macros remain in the module's declaration block.
- **Macros.** The crate overview counts macros by kind and lists each one with a link to its declaration or module.
- **Public API.** For a library, follow each public path through modules, re-exports, globs and exported macros. Cross-crate links lead to the definition when its crate is present. The outline marks test support separately.
- **Module pages.** Each shows the module path, source, documentation, visibility, and item counts by visibility. **Used by** and **Uses** list linked modules with right-aligned item counts. Instability appears below the lists. The type index leads to individual pages. Access headings separate groups of declarations. Crate root groups re-exports by their written module path and sorts each group by exported name. A module's documentation appears above its entries when available.
- **Type pages.** Each shows the type's full declaration with its fields, methods and implementation notes. The definition link stays near the heading. Implementation locations and their member names appear in a list at the bottom.
- **Other impls:** impls with no declared type to attach to, such as blanket impls or impls for `&T` or `Box<T>`, as `implements: Trait for Type` lines.
- **Spellings:** each item from outside the crate that the source writes in more than one way, with every spelling (see [Spellings](#spellings)).

A section shows up only when it has something in it. Only the HTML file links type names.

### Markdown review

The per-target files in `md/` are standalone review prompts. Each starts with the update stamp and the `<!-- vibelight-outline -->` marker. VibeLight embeds [the review instructions](src/md/review.md) at compile time. A model can review one file without the workspace prompt. Give it source access to verify claims about behavior and callers. Each review covers both the external contract and the internal design. The external pass follows callers or invocations. The internal pass follows a maintenance change, even for a binary with no library exports.

For the whole workspace, give the agent [the companion prompt](tools/vibelight.md). The coordinator assigns a tagged instruction range in that file and a target. The same reviewer returns a caller example, then checks the prediction against the permitted evidence and reports both local results. A host without resume support combines these readings and notes the limitation. Schema 2 records interleave evidence, so that first reading counts as informed.

The coordinator groups questions by decision, tests for overlap independently and records the outcome for each origin under **Project Survey**. A verified cause earns one inventory entry. A fresh reviewer challenges public breaks, wire changes, ownership moves and disputes in one pass when needed. That pass evaluates proposals, not additional targets. Open investigations name the missing check.

To keep a separate record, ask the coordinator to save the architectural questions to a path you specify, such as `.vibelight/architecture.md`. Only the coordinator writes that file. Without the request the list stays in the response. The generator never creates a questions file.

For a first reading, search for **Caller view** above the module table. Give the reader just the indicated lines, from the timestamp through the public paths and declarations. Record an example and what the reader expects before showing internal declarations, body evidence or automated leads. This range guides a reading. It is not an access restriction.

Each populated table cell gives the first and last physical lines of one module’s section, including its heading. The links above it give the same ranges for the dependency list, references and leads when present. Count from the timestamp as line one. Select a range to jump to that section in a viewer that supports HTML anchors. The printed numbers also work in a text editor. The numbers at the left of Rust declarations are **source** lines. Resolve paths relative to the source root shown above the table, which is itself relative to the outline.

1. **Public paths** gives the names a caller can use. An arrow leads to the definition, which may live in a private module. A linked definition opens the API section of its defining module in another target’s Markdown file. Its source location belongs to that target. When available, the original documentation’s opening paragraph follows. A definition path may be private even when the import on the left is public.
2. **Public API** groups declarations by defining module, source file and owner. Split implementations in the same file appear together in source order. Method documentation sits above each signature in the Rust excerpt. Type documentation follows the declaration. A short field or variant comment sits beside its name. Shapes include nonpublic fields so a reader can see construction restrictions. The access column describes the module itself. A private module can have a populated API column through re-exports. Binaries and standalone files have a **Visible declarations** section because they lack a library export map.

   In a trait, `fn read();` requires an implementation and `fn flush() { ... }` supplies one. An associated constant with `= ...` has a default even when the expression is too complex to show. Constants show short literals, paths and simple formulas up to 100 characters. Read them as expressions, not evaluated values.
3. **Internal declarations** keeps internal types, functions and their comments. **Implementation and uses** gives the available evidence for both public and internal items. A size such as `3/40` means three statements and forty tokens. The following operations are observations from the body. The body itself stays out of the report. **Direct callers** covers resolved calls by path. **Used as value by** identifies bodies that pass, store or return a function as a value. Check those sites before changing its signature. A value use does not prove invocation. Method syntax, indirect calls and callers outside the run may be missing.
4. **Module dependencies**, **External references**, **Path spellings** and **Wire keys** appear when applicable. Dependency counts refer to distinct items. Open the using module’s **Evidence** cell for one example per outgoing dependency. Each `→` names a symbol and gives its definition site when available. VibeLight prefers a resolved use. In both the summary and the example, `[lexical]` marks an edge supported only by qualified path matches. A single resolved use clears the marker for the edge, even if other items matched only by spelling. Verify the call or reference in source. A spelling lists its observed uses and locations.
5. **Automated leads** groups hypotheses by detector and evidence mode. Each group quotes the [Rust rulebook](src/md/rust-rulebook.md) above its evidence or points to the first group that quoted the same advice. Check whether the advice fits the contract, the source and the limits printed with the lead. The [companion prompt](tools/vibelight.md) contains the detector glossary.

Readable Markdown adds five groups to the checks shared with JSON Lines: API signatures, documentation contracts, body idioms, traits and project settings. For example, a public function taking `&String` can trigger `borrowed-container`. The reviewer checks whether the function needs the container's capacity or whether it could accept a slice. Package-level checks appear once, in the library outline when one exists, otherwise in the package's first target. Manifest evidence names the entry; source lines refer to Rust files.

The marker `<!-- vibelight-markdown version="1" glossary="2" -->` identifies the layout and lead glossary. Rustdoc headings become labels within quotations. Examples and complex markup can remain literal comments to keep source text separate from the report’s own Markdown.

#### Editing the Rust rulebook

Edit [src/md/rust-rulebook.md](src/md/rust-rulebook.md) directly. VibeLight embeds this file at compile time. To associate advice with an existing detector, end a single-line, top-level bullet under a `##` heading with a comment naming one or more lead IDs:

```md
- Give getters no `get_` prefix. <!-- leads: getter-style-mix -->
```

Separate IDs with commas. Choose advice that makes sense on its own for the whole group. The outline quotes tagged bullets in book order with their section titles. Suppression with `quiet` happens before advice selection. Only visible groups can trigger a quote. Editing the book changes the advice; a new detection condition also needs a Rust detector, tests and a glossary entry.

Run `cargo test rulebook_coverage -- --nocapture` to audit the associations by section. The test checks that every detector has guidance and every annotation names registered detectors. Coverage counts detector IDs, not the proportion of the book that can be checked automatically.

### JSON Lines records

For record consumers, run `cargo vibelight --markdown-format jsonl -o .vibelight-records`. Read the lines between the opening `jsonl` fence and its closing fence. The review prompt and a short reading guide precede that block. Skipping only the timestamp is insufficient. The JSON records retain schema 2 and the following order.

- **Header:** a `vibelight-outline` record with the schema version, the crate's name, the kind of target (`lib`, `bin`, or `single-file`), `dir`, the crate's folder below the base of the run (left out for the base itself), `root`, the crate's folder from the markdown folder, and `quieted`, how many leads the config's `quiet` entries dropped from the file, when there are any.
- **Modules:** a `modules` record that is the module tree: each module's `path`, its written `vis` (left out for the root and for no keyword), its `eff` when the modules around it let it reach less than written, and its range of lines in the file, so a reader can open one module at a time.
- **Leads:** one `lead` record per place that looks like slop, with its `id`, its `subjects`, its `evidence`, its `locs`, and a `mode` that says whether the evidence is resolved, direct syntax, or lexical. A lead that rests on something vibelight did not see also lists its `limits`, the blind spots that could make it wrong. More than 5 leads of one id in one module become one summary record with a `module` and a `count` that names every site.
- **Surface:** for a library, one `surface` record per public path, with its kind and, when the path is a re-export, the item it names.
- **Dependencies:** one `deps` record per module whose production code uses items of other modules of the target, with `uses`, each such module's `path` and `n`, how many of its items are used, sorted by path. A module and a module inside it never depend on each other.
- **External:** one `external` record per item of another crate that the declarations name, with how often and by what, and its doc summary when that crate is in the run.
- **Spellings:** one `spelling` record per outside item written more than one way (see [Spellings](#spellings)).
- **Wire keys:** one `wire-keys` record per `serde` type, with the keys it reads or writes after renames and aliases.
- **The catalog:** every declaration, module by module in path order. A module's own `mod` record comes first, then its `use` records for re-exports, then every other record in source order. The other kinds are `struct`, `enum`, `union`, `trait`, `alias`, `fn`, `const`, `static`, `extern`, `impl`, `macro`, and `unsupported`, plus a `field` or `variant` record for each field or variant with a doc or comment of its own. The `mod` record counts what the module declares, each count left out at 0: `types` (structs, enums, unions, traits, and aliases), `functions`, `values` (constants and statics), and `reexports`, with extern items counted by their kind. `mix` counts the same items by written visibility, with `pub(self)` for no keyword, such as `{"pub":2,"pub(crate)":3,"pub(self)":4}`. `fan_in` counts the other modules that use its items, and `fan_out` the other modules whose items it uses, as the `deps` records show them, each left out at 0.
- **Docs:** a `doc` record right after the record it documents, with the same `path`.

Catalog records carry the facts vibelight observes across the run, each left out when there is nothing to say: `eff`, how far a declaration or module item reaches when a re-export makes that further than its module's reach narrowed by its own visibility; `named_by`, the declarations and modules whose signatures name a type; `reexported_by`, the modules that re-export it; `crates`, the other targets of the run whose code names it by path; `tests`, the kinds of test, bench, example, build, and doc test code that name it by path; `direct_callers`, the bodies whose direct calls by path resolve to a function; `body`, what a body holds, with no code; `ops`, the fields and parameters a body uses and the methods it calls on them; and `comments`, the comments inside a body. A `body` record holds `statements` and `tokens`; `loops` and `loop_depth` (shown above 1); `tries` (`?` operators), `errs` and `nones` (paths ending in `Err` and `None`); `awaits`; `panics`; `macros`, the sorted names of the macros the body invokes; `single`, what a one-statement body does; every field after `tokens` is left out at 0 or empty. A top-level record whose item a `macro_rules!` invocation of the crate wrote has `via`, the macro, such as `events!`, and its location is the invocation's. A missing fact is never proof: vibelight sees no other macro expansion, no generated code, dynamic dispatch, or code outside the run. Method-call syntax such as `section.level()` never fills `crates`, `tests`, or `direct_callers`, and the absence leads see it only as a bare name hit shared by every method of that name. The lead ids, such as `same-shape`, `direct-field-clusters`, `direct-impl-field-split`, and `no-observed-name-use`, are defined in the lead glossary of [`tools/vibelight.md`](tools/vibelight.md).

### Links to functions, constants, and statics

In the HTML file, each module-level function, constant, and static has an id on its name, `fn.<crate>.<module path>.<name>`, `const.<crate>.<module path>.<NAME>`, or `static.<crate>.<module path>.<NAME>`, written like the ids of types: parts joined with dots, case kept, and `r#` removed. A repeated id, such as a function declared twice under different `cfg`s, gets `-2`, `-3`, and so on. A method's name has an id under its type's, `fn.<crate>.<module path>.<Type>.<name>`, with `-2`, `-3`, and so on for a name its type repeats; on a facade's page it is the item's heading id and the name, such as `api.Error.new`. The items of `extern` blocks have no ids, and the markdown file has none of these ids.

A facade's page gives each item of its API a heading with the id `api.<module path>.<name>`, such as `api.vfs.Vfs`, and each module of its API the id `api.mod.<module path>`, or `api.mod` for the crate root. An item the facade itself defines keeps its own id on its heading the first time it shows, so links from other pages land on it. The search index lists the `api` headings beside every other id, and the search shows a facade's item before the crate that defines it. A facade's own declarations that its API does not show have no id, and a link to one prints as plain text.

A re-export line (`using ...`) links to a function, constant, or static of this crate, or of another crate of the run, through renames and chains of `pub use` items. A backticked name or an intra-doc link in a comment links the same way, when the name is in scope through a `use`, a glob, a path, or an item of the same module. When a type and a function have the same name, the link goes to the type. A function name is never found just because it is the only one of that name in the crate, which is how types are found, so a comment that names a function of another module needs a path or a `use`.

### JSON Lines notation

Inside the evidence block each line is one compact JSON object. Module ranges use one-based inclusive line numbers in the complete Markdown file, including the stamp, marker, prompt and opening fence. `k` names the kind of record, and `path` names its owner, an item path below the crate root, such as `contract::args::ArgDecl`, with `crate` for the root itself. The header's `schema` is 2. A reach is spelled from the node's own module: `pub` for anywhere, `pub(crate)` for the crate, `pub(self)` for the module itself, `pub(super)` for its parent, and `pub(in crate::a::b)` for another module around it.

A type's whole shape is one `rust` string, such as `pub struct Point { pub x: i32, pub y: i32, label: String }`, and a trait's `rust` is its header, with each trait item a record of its own. Each function's signature is one `sig` string with its `where` clause inline, and a trait impl's function also has `impl`, the impl header. An `impl` record is the impl header, with the `locs` of every block that writes it. A constant or static has a `value` only when its initializer is one literal of at most 100 characters. `attrs` lists the attributes that shape an API or its wire format, `derives` the derived traits, and `attributes` the attribute macros, with `cfgs` and `lints` beside them and `test_support` on test-support code. Plain comments above a declaration are in its `comment` field, comments with nothing after them in a module, type, or impl body are in `dangling`, and parameter comments are in `param_docs`.

A doc is a `doc` record of its own, never a field, because some tools cut long lines short. Its text is the doc as written, with its line breaks as `\n` and its fenced examples kept exactly. Every location is one string, `<file>:<line>`, with the file relative to the crate and written with forward slashes, such as `src/lib.rs:6`; `lead` and `impl` records have a `locs` array of them. A subject in another target of the run is written `::<stem>::<path>`, such as `::facade::Panel`, and a location there is `<stem>:<file>:<line>`, such as `facade:src/lib.rs:9`. A file never holds a colon, so a reader splits a location from the right and opens the file below the `root` of the outline of the target that holds it.

Since some tools cut long lines short, no line is longer than 900 characters. A record that would be keeps the fields that name it and as much of its widest field as fits, and `more` records right after it carry the rest. Each names its owner by `path`, or a lead by its first subject and its `id`, names the `field` it continues, such as `locs` or `spellings.3.locs` for one element's field, counts its `part` from 2, and holds either `items`, whole elements to add to that array, or `text`, a piece to add to that string. The `modules` ranges count these lines too.

This excerpt from the small `links` fixture shows a few records. The test snapshot omits the shared prompt and fences and adjusts the module ranges to match.

```text
*Updated 2026-01-01T00:00:00Z*
{"k":"vibelight-outline","schema":2,"crate":"links","target":"lib","root":"../.."}
{"k":"modules","items":[{"path":"crate","from":16,"to":33},{"path":"parts","from":34,"to":39}]}
{"k":"lead","id":"pub-off-surface","mode":"resolved","subjects":["parts::Gauge"],"evidence":"`pub`, but no public path from the crate root reaches it","locs":["src/parts.rs:12"],"limits":["macros"]}
```

```text
{"k":"mod","path":"crate","loc":"src/lib.rs:1","types":3,"mix":{"pub":3}}
{"k":"struct","path":"Engine","rust":"pub struct Engine { pub speed: u32 }","loc":"src/lib.rs:6"}
{"k":"doc","path":"Engine","text":"A type with an impl in another file."}
{"k":"impl","path":"Engine","rust":"impl Engine","locs":["src/lib.rs:10"]}
{"k":"fn","path":"Engine::start","sig":"pub fn start(&self)","loc":"src/lib.rs:12","body":{"statements":0,"tokens":2}}
{"k":"doc","path":"Engine::start","text":"Starts the engine."}
{"k":"struct","path":"Needle","rust":"pub struct Needle","loc":"src/lib.rs:30","via":"needle!"}
{"k":"doc","path":"Needle","text":"A needle the macro writes."}
```

In this snapshot the `modules` record says lines 16 to 33 hold the root module and lines 34 to 39 hold `parts`, counting the stamp as line 1, and `parts` has no `vis` because its `mod` line has no keyword. Line 16, the root's `mod` record, says the root declares three types, all `pub`. `Needle` is written by the `needle!` invocation on line 30. The run wrote into `out` inside the crate, so the outline sits in `out/md`, its `root` is `../..`, and `src/lib.rs:6` opens as `../../src/lib.rs` at line 6.

### The HTML notation

Every type prints as one block with its visibility as written and the members of all its inherent impls merged in. Here is a public type whose fields and methods are all private:

```
/// Holds the text the lexer is still reading.
pub struct Cursor
{
pub(self)
    text: String,
    pos: usize,

    static new(text: String) -> Cursor

    bump() mut

    into_text(self) -> String

    peek() -> Option<char>
}
```

The header uses the Rust declaration's own visibility and kind. For example, `struct Cursor` is module-private, `pub(crate) struct Cursor` is visible throughout the crate, and `pub struct Cursor` is declared public. Field and method visibility never changes the type's keyword.

The body lists first what has no visibility of its own: an enum's variants, a trait's items, and the type's macro marks. The data comes next, a struct's fields, and the other members follow, because the data is what a reviewer weighs first: should these fields be here, and are these the right types? Each of the two parts sorts its members into sections by visibility, the widest first: `pub`, then what reaches the whole crate, then what reaches a deeper module, so a `pub(super)` in a module just under the root sits beside `pub(crate)`, which it means.

The first group of members with a visibility gets an access label, as does each change of visibility. Adjacent fields and methods with the same access share a label. Private members use `pub(self)`. Tuple fields keep their access inline.

```
pub struct Run
{
pub(crate)
    id: RunId,

pub(self)
    cache: HashMap<Key, Value>,
    name: String,

pub
    static new() -> Run

pub(crate)
    advance() mut
}
```

A module's block of items uses the same labels, and prints each one. Its macro marks and its extern blocks come first, one extern block per ABI with its items labeled inside its braces, and then its re-exports, constants, statics, and functions, each under its label.

A node that reaches less far than its visibility says, because a module around it is narrower, gets a dim line above it, such as `reaches pub(crate)` above a `pub struct` in a private module: that is the widest place its path can be named from. A member or an item that reaches exactly as far as its type or module leaves the line out, since the type or the module already says it.

A module's coupling line reads the same uses as the markdown's `deps` records: it lists the modules that use the module's items and the modules whose items it uses, each with the number of distinct items used, and gives the module's instability, `fan_out / (fan_in + fan_out)`, with two decimals. It counts each use under the module where the code is written, so moving an impl block or other code to another module changes the line, as it changes source links.

The `fn` keyword and the bodies are gone. A method that takes `&self` gets no marker, a method that takes `&mut self` gets `mut` after its parameter list, a method that takes `self` in any other way keeps it as its first parameter, and only a function with no receiver is `static`. A bare `&` is read-only, as in Rust, and `mut` marks what can change, so `&str` prints as `str&` and `&mut T` as `T mut&`. The data keeps its declared order. Fields that are one line each follow one another with no blank line, and so do an enum's variants, so data with no comments reads as a table. A field or a variant with a comment, a `cfg` line, or an attribute line above it has a blank line on each side, which shows what the lines above it belong to. The other members are grouped (associated types, constants, special members, static functions, then member functions) and sorted by name inside each group, with a blank line between every two.

Comments stay with the declaration they describe. Documentation uses the page typeface. In a declaration block, a vertical rule and a contrasting background separate each comment from its signature. Markdown paragraphs, headings, emphasis, lists, quotes, tables and fenced examples are rendered in place. Inline code, examples and signatures use a monospace font. Raw HTML is escaped. Markdown links and images keep their labels. Only references resolved by VibeLight can link to other declarations.

A function link opens the page containing its signature and brings the preceding comment into view when both fit on screen. Attributes that shape the API or its wire format print as `[[...]]` at half contrast. A function or a field closes its line with them, such as `[[must_use]]`, `[[track_caller]]`, and `[[serde(rename = "id")]]`, and anything else gets them on lines above it, such as `[[non_exhaustive]]`, `[[repr(C)]]`, and `[[deprecated]]` on a variant. Other attributes stay hidden, and a signature has no semicolon. Each inherent impl's link in a `Source:` line is followed by the names of the members it adds.

A facade's page prints each item of its API the same way, but as the facade's users see it: its `pub` members, none marked `#[doc(hidden)]`, and no `reaches` lines. A type's header leaves out `pub`, as in `struct Run`, since every item of the page is public; a crate's own page keeps the word, which there tells a public type from a private one. An item re-exported under another name prints under that name, and its `Defined in` line names it as its crate does.

A facade groups fields that are restricted or hidden from documentation under `private`. It shows their names and types at half contrast so readers can judge what a value holds and what it costs to copy. Private tuple fields appear dim in the header, as in `struct RunId(i64)`. A type name in private data links only when the facade's API holds that type, and it counts neither for the bold types of the sidebar nor for `Named, not re-exported`:

```
struct Reading
{
pub
    The level read.
    level: u32,

private
    tries: u32,
    tap: Tap,
    marks: Vec<Mark>,
}
```

The overview ends with the Legend of this notation, so a reader of the HTML alone can follow it. The Legend opens with a sample: one type with a field and a function of every visibility and a member of every kind, such as a constant, the special members, a `static` function, and a `mut` method. vibelight holds the sample as Rust source and lays it out with the code that lays out every page, so the sample shows what the pages show. Below it, the Legend explains: facades and their families, the bold types, the counts of users, and the last section of a facade's page, the two views of each module, the module sections and the sidebar, the coupling line, which crate a use counts for, the keywords and visibility, `static` and the `() mut` marker, the base list, the labels and the order of a type's body and a module's items, the `reaches` line, `[[...]]`, `implements:`, `MACRO`, how comments print, and the links, search, and tabs.

Traits a type implements or derives print the C++ way. Only the C++ special member functions become members: `Default` is the default constructor, `From<T>` a converting constructor, and `Drop` the destructor, packed together under the type's own label, with `= default` when derived. Every other standard trait, `Clone` and the comparison traits included, goes in the base list by its short name, as in `struct Seed : Clone, Debug, Display`, and every other trait follows on its own line by its full path. A comment written above an impl goes with what the impl adds: above a trait impl, it prints over that trait in the base list, which then takes a line of its own, and above an inherent impl, it opens the type's body. A name counts as standard only when it really resolves to `std`, `core`, or `alloc`, so another crate's `Display`, the crate's own `Display`, or a `Display` that only comes through a glob import gets its own line. A derive from another crate keeps its bold **MACRO** line above the block.

## Spellings

The HTML's Spellings section lists each item from outside the crate that the declarations write in more than one way, such as `fmt::Debug` in one place and `std::fmt::Debug` in another, so you can pick one and change the rest. It covers `std`, `core`, `alloc`, and other crates, and counts the names in supertraits, bounds, `where` clauses, impl headers, and field, parameter, return, and generic argument types. A bare prelude name such as `Option` counts as `std::option::Option`, a `core::` or `alloc::` path counts as the `std` path that re-exports it, and a `use ... as` rename is one more spelling. Each entry gives every spelling with how often it is written. For a standard item, it also names the spelling to prefer: the bare name, as a base list prints it, such as `Debug` or `Cow`. That spelling shows only its count, and every other spelling also gets a link to each line:

```
- `std::fmt::Debug` is written 3 ways; prefer `Debug`:
  - `Debug`, 12 times
  - `fmt::Debug`, 2 times (source: [src/lib.rs:4](src/lib.rs#L4), [src/lib.rs:9](src/lib.rs#L9))
  - `std::fmt::Debug`, once (source: [src/lib.rs:12](src/lib.rs#L12))
```

When the bare name is not written anywhere yet, the entry says so. An item has no preferred spelling when the crate declares a type or trait with that bare name, when the crate uses another standard item with the same bare name (`fmt::Write` and `io::Write`), or when it comes from another crate. Its entry then says to pick one spelling and search for the rest.

Names of the crate's own items are left out, because `crate::model::X`, `X`, and `super::X` are all normal in different modules. So are names in comments, re-exports, `use` lines, and function bodies. Derive names are left out too, and so are those inside `cfg_attr`. A derive is written bare in practice, so it never matches a path in an impl header, a bound, or a type, and an entry that counted it would give you nothing to fix. A type that derives `Debug` next to an impl that writes `fmt::Debug` is not an entry. Glob imports such as `use std::fmt::*` are not followed, so a name that only comes through one is not counted.

The markdown has a `spelling` record for each of these items, with its preferred spelling and each spelling's count and locations, but it leaves out a bare spelling of a name the crate itself declares, since the crate needs the path wherever its own item of that name is in scope.

## Warnings and exit codes

When vibelight meets something it cannot fully handle, it keeps going and prints a warning on stderr, as `warning: <file>:<line>: <message>`, then a count at the end. Warnings cover files that do not parse, module files that cannot be found, module files that load themselves again, doc files that cannot be read, constructs it does not support (also marked UNSUPPORTED in the outline), invocations of the crate's own `macro_rules!` macros that cannot be expanded, as ``macro `name!` not expanded: <reason>``, and type names it cannot resolve or that are ambiguous, which stay plain text instead of links. When the markdown has spelling records, one more line, `warning: <count> items written more than one way; see spelling records`, counts the items those records name. In a run of several crates, warning paths start at the workspace root or the first crate. Paths outside that base are absolute so failures on the same line of two different files remain distinguishable.

A `note:` line is not a warning. Notes say that the run wrote `vibelight.toml` or the folder's `.gitignore`, that it skipped a crate with nothing to outline, that a crate the config lists is also excluded, that an `exclude` glob matches no crate, that a `quiet` entry matches no lead, or that it removed an outline no crate writes any more.

- `0` means success. Warnings and notes can accompany a successful report.
- `1` means the run failed. Check stderr for an unusable input, an invalid config or `SOURCE_DATE_EPOCH`, or a file that could not be read or written. The Cargo subcommand also returns 1 if it cannot find, inspect or launch the sibling executable.
- `2` means a usage error. Examples include an unknown flag, no input outside a Rust repository, and a config that specifies no selection.

## Requirements and license

- Minimum Rust version: 1.85
- License: BSL-1.0 (Boost Software License 1.0), in `LICENSE`
