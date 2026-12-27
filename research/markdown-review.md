# Can people and models read the same API review?

On two small libraries, reviewers found the same problems in both formats.
Markdown puts the comments next to the API and used fewer tokens on a real
workspace. We made it the default and kept fenced JSON Lines for tools that
need exact records.

## What changed

We tried a compact list of declarations, then grouped numbered signatures
under their Rust types. Keeping the `impl` header makes it possible to tell
which trait supplies a method. Putting ordinary documentation in paragraphs
beside a signature makes it easier to spot a promise the signature can't keep.
A module table lets a reader jump from the public API to private declarations
or evidence without reading every line. A re-export links to its defining
module when that target is present.

The [prompt](../src/md/review.md) asks reviewers to follow two different
callers through success, failure and the next action. A recommendation needs
an edit, a migration and a test. Adding a name needs evidence of a caller or
a promise the current API cannot meet.

## What the reviewers found

[Dispatch](dispatch-review.md) and [Parcel](parcel-review.md) each have four
deliberate problems and several capabilities worth keeping. A fresh reviewer
received one generated file, no source or rubric, and a 450-word limit.
We checked each answer against the source. A diagnosis alone earned no credit.

| Prompt and presentation | Dispatch | Parcel |
| --- | ---: | ---: |
| Original prompt, fenced JSON Lines | 4/4 | 2/4 |
| Original prompt, first readable layout | 4/4 | 2/4 |
| Six detailed checks, Markdown | 2/4 | 4/4 |
| Brief questions, Markdown | 3/4 | 4/4 |
| Final prompt, fenced JSON Lines | 4/4 | 4/4 |
| Final prompt, grouped Markdown | 4/4 | 4/4 |

The original prompt came from `2bb4831`, with reading instructions adapted
for each format. Both early Parcel reviews centralized display fallback but
left editors unable to tell a failed load from an absent translation. Both
suggested a default write operation that still failed for read-only catalogs.
Asking what callers do next and which operations a provider cannot support
exposed both problems.

The detailed checks missed Dispatch's duplicate count and shared formatter.
The shorter questions missed the formatter. Asking reviewers to trace indirect
uses helped them spot that a batch operation might pass the formatter as a
function value. The source confirms it does. In the final comparison all four
reviewers preserved the controls in the rubrics.

Each cell is one review. We iterated on these examples, and the early layouts
and prompts evolved together. Only the last two rows compare the final prompt
across formats. A tie on these examples gives us a reason to try the more
readable format on unfamiliar code. It tells us little about reliability.

## Follow-up: one place to read a type

On the same [Dispatch](dispatch-review.md) and [Parcel](parcel-review.md) tasks, we compared `2289c70` with the trait notation and grouped methods. The prompt stayed fixed. Putting method docs inside the Rust excerpt cut Dispatch from 244 lines to 220 and Parcel from 148 to 138. The whole outlines went from 2,203 to 2,173 and 1,595 to 1,590 tokens respectively with `o200k_base`. Both fresh reviewers still scored 4/4, as did the two baseline readers. This is a modest space saving. The more important change is that a reader can compare neighboring promises and find methods from separated implementations in one place.

We also asked a reader restricted to public declarations which members a sink implementor had to supply and how the byte limit was defined. The original reader could identify private state and wire aliases but could not answer those two questions. A fresh reader distinguished required members from defaults and quoted the formula after the notation change. The [regression cases](../src/md/slop/markdown-tests.rs) cover both questions and a split implementation with private and restricted fields. These are individual trials, not estimates of reliability.

## Follow-up: predict a result before reading the body

The first revision asked for a prediction and tried to minimize new operations. Dispatch scored 4/4, but Parcel fell to 3/4. The proposed fallible helper was private. Display clients could recover from a load failure, while editors still saw a missing translation. We changed the question to ask what each caller can distinguish through the operation it actually uses. A fresh Parcel reader made exact lookup fallible for editors and kept display fallback separate. Both new readings scored 4/4. The final outlines used 2,165 and 1,575 tokens respectively.

In a separate pair of Dispatch readings, we asked which bodies need inspection before changing `batch_label`. With direct callers alone the reader could only suspect `labels`. With function-value evidence the reader identified `label` as a caller and `labels` as a value user, leaving the invocation to source verification. In the full review a reader went further and inferred a callback. The source confirms that inference here, but storing a function pointer would produce the same evidence.

The [Yard trial](architecture-review.md) also exposed a reading-order problem. A reader saw the entire outline while looking for the table. The generator now prints the inclusive end of the caller view. Pass that range to the reviewer before verification. The first reading still shows private fields.

## A check against real code

A reviewer who saw only the `runvil_keys` outline asked what `KeyStore::remove`
returns when a custom endpoint exists without a key. The documentation
mentions both the key and the definition. The signature offers one boolean.

We tried three calls through the public API with an in-memory backend on
Runvil Core `318823b0`. The source at `src/store.rs` lines 315–324 confirms
the results.

| Call | Observed result |
| --- | --- |
| Remove a custom endpoint created without a key | `Ok(true)` |
| Immediately repeat that call | `Err` because the endpoint no longer exists |
| Remove a built-in provider's absent key | `Ok(false)` |

Document what the boolean means and add those three cases to the tests.
That recommendation adds no public names.

A second reviewer had source access. The decoder tells users to clear damaged
settings. We saved one role, replaced the in-memory settings record with
invalid data and called `replace_roles` with an empty map. It returned the
same decoding error. Even replacement starts by reading the damaged record.

A recovery operation should be able to discard damaged settings without
reading them. Test that saving a new role succeeds afterward and unrelated
keys survive. Before exposing a reset, specify what happens to credentials
when a custom endpoint ID is reused. We left Runvil Core unchanged.

## What it costs to read

We generated both formats with `83df283` against all 21 targets in Runvil
Core at `318823b0`, including the build helper. The prompt is included once
per target. The workspace index and HTML are excluded.

| Input | Fenced JSON Lines | Markdown | Reduction |
| --- | ---: | ---: | ---: |
| `runvil_keys` | 21,956 | 16,892 | 23.1% |
| `runvil_runtime` | 135,737 | 106,408 | 21.6% |
| Whole workspace | 1,096,776 | 880,678 | 19.7% |

Counting tokens in a complete file estimates reading cost. A reviewer can
usually do better by using the module ranges. For a repeatable comparison,
use the same source revision, manifest list, output depth and
`SOURCE_DATE_EPOCH` for both runs. Pass `--markdown-format markdown` for one
and `--markdown-format jsonl` for the other. Point this Python snippet at the
output directories. It uses `tiktoken` with UTF-8 text and LF line endings.

```python
from pathlib import Path
import sys
import tiktoken

encoding = tiktoken.get_encoding("o200k_base")
for directory in sys.argv[1:]:
    files = (Path(directory) / "md").glob("*.md")
    counts = {f.stem: len(encoding.encode_ordinary(f.read_text(encoding="utf-8")))
              for f in files if f.name != "index.md"}
    print(directory, len(counts), sum(counts.values()))
```

## What we checked

- All 597 module ranges started on the expected heading. All 391 links across
  targets and 21 index links resolved in a Markdown renderer with tables and
  HTML anchors enabled. Other readers may strip anchors.
- Normalized text checks found all 5,870 documentation records and 3,678
  signatures in their target files. A substring check cannot prove that each
  comment is attached to the right declaration. The layout tests cover examples.
- We joined continuation records and adjusted module ranges for the prompt
  length. All 17,294 JSON records matched the previous build. With a fixed
  timestamp the HTML matched byte for byte across formats on the workspace
  and all 54 individual fixture directories.
