# VibeLight

[![CI](https://github.com/cppalliance/vibelight/actions/workflows/ci.yml/badge.svg?branch=master)](https://github.com/cppalliance/vibelight/actions/workflows/ci.yml) [![crates.io](https://img.shields.io/crates/v/vibelight)](https://crates.io/crates/vibelight) [![Latest release](https://img.shields.io/github/v/release/cppalliance/vibelight)](https://github.com/cppalliance/vibelight/releases/latest) [![License](https://img.shields.io/github/license/cppalliance/vibelight)](LICENSE) [![Minimum Rust version](https://img.shields.io/badge/rust-1.85%2B-orange)](Cargo.toml)

**See the architecture of a Rust codebase through its public interfaces.**

An AI coding agent can write a thousand lines in the time it takes you to review a handful. Which handful would you choose?

Suppose you ask the agent to add a fallback to a credential store. The tests pass. The diff spans twenty files. Before you open the first one, ask a design question.

**Who has to know there’s a fallback?**

If the store handles it, you can change the policy tomorrow in one place. If every caller has to choose a backend, interpret a failure, and decide when to retry, the policy now lives in every caller. Both designs can pass the same tests.

VibeLight is a Cargo subcommand that puts the public names, declarations, and documentation of your crates in one browsable report. You can follow a type from the crate that defines it to the interfaces that expose it, without reading a single function body.

## Deep modules

In *A Philosophy of Software Design*, John Ousterhout calls a module **deep** when it offers substantial functionality through a simple interface. A good credential store can hide platform keyrings, file formats, retries, and migration behind a handful of operations. Its value lies in how much its callers can afford to forget.

That’s where a little human attention goes a long way. You can ask an agent to rewrite the inside of a crate tomorrow. Once twenty other crates depend on its choices, changing your mind means changing all twenty.

Every crate deserves the same scrutiny. Even a library used by just one other crate has a public interface. A type that crosses that boundary, a field a caller can write, or an error a caller must understand can tie the two crates together. Follow those connections and you can see where a design makes change cheap and where it makes change expensive.

## Try it on your workspace

Install VibeLight with Cargo and run it from the root of a Rust repository.

```sh
cargo install vibelight
cargo vibelight
```

Open **`.vibelight/index.html`** in your browser. The whole report fits in one file. VibeLight reads source directly, so you can review a fresh clone or a change that doesn’t compile yet. The analysis runs offline without building the project.

If there’s no configuration yet, VibeLight writes `vibelight.toml` to record which crates to include. To focus on one crate and keep the workspace report intact, give it a separate output folder.

```sh
cargo vibelight crates/my-crate -o review
```

Open `review/index.html`. The configuration’s `follow` setting still applies to path dependencies.

## Read it like an architect

Pick a crate you know well. Read its public names and their comments. Try to explain what the crate does in one sentence. Then follow a type across a crate boundary.

- **Responsibility.** Which decisions does the crate make for its callers? Which decisions does every caller have to make again?
- **Surface area.** Why are there three ways to open the store? What would break if a field became private?
- **Coupling.** Does the caller need to know which backend the store uses? How many crates would have to change if you replaced it?
- **Contract.** Can you tell what happens when a key is missing without opening a function body?

One function that forces every caller to coordinate retries can be harder to use than five that handle failure consistently. Count the decisions a caller has to make.

The workspace opens with **Facades** first. These crates bring together APIs from across the workspace and give you a place to start reading. **Uses** and **Used by** show how many other targets connect to each crate. Open any crate to see those connections, then pick a public name.

Each type has its own page. Scan the alphabetical tables of names and descriptions, then follow a row to the signature, the full comment, and its source. A shaded table shows the data a type keeps to itself. You can see that the store holds a fallback without having to read the fallback’s implementation.

Press `/` to search. The report follows your system theme unless you choose **Light** or **Dark**. **Full outline** opens the detailed module view when you want to investigate the implementation.

## Give the model a different job

Give an agent one **`.vibelight/md/<target>.md`** file and ask it to carry out the review. The [opening prompt](src/md/review.md) asks it to try two callers’ jobs. What happens on success? What should each caller do after a failure? Could a caller break a promise without doing anything Rust forbids?

You can follow the same review yourself. Read the public names, signatures and comments first. Follow a re-export to its definition. When a promise seems unclear, use the module table to jump to private declarations, observed callers and facts about the implementation. Automated leads come last.

Ask for a ranked list of changes. Each one should name the caller’s problem, point to the source, describe the edit and migration, and give a test with an expected result. A missing guarantee may take one sentence and a test to fix. A convenience method needs a reason to exist.

For a **workspace review**, run `cargo vibelight` in the repository you want to review. Attach the [companion prompt](tools/vibelight.md) to your coding agent there and ask it to **follow the prompt**. No crate list is needed.

The prompt reads `.vibelight/md/index.md` and gives each indexed file its own reviewer, including followed dependencies. Up to five reviewers run at once. Each time one finishes, the next starts. You get one Cleanup Plan with verified changes, migrations and tests. The review leaves the repository untouched.

The [library review guide](review%20guide.md) explains the principles behind both workflows. For scripts that read the previous schema, run `cargo vibelight --markdown-format jsonl`.

## Reference

The [VibeLight reference](REFERENCE.md) covers installation, configuration, report formats, and warnings. If you downloaded a binary archive, the reference and companion prompt are available in the [source repository](https://github.com/cppalliance/vibelight).

Requires Rust 1.85 or later to build. Distributed under the [Boost Software License 1.0](LICENSE).
