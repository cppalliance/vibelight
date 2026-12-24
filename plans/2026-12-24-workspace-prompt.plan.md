# Workspace review prompt

Start at `aef9733`. Revise `tools/vibelight.md` without touching Runvil sources.

- [x] completed — Preserve the human introduction, illustrations, glossary and plan format.
- [x] completed — Make the generated index the default input and assign one reviewer per
  file. Refill a maximum of five active slots on each completion.
- [x] completed — Test the instructions with five independent reviewers, revise ambiguous
  sections and record how the final prompt performed.

## Outcome

A bare invocation now reviews every file in the index. Each reviewer checks
the contract, documentation and source for one target. The coordinator
combines their findings into a single plan. The introduction, four images
and 98-entry glossary are unchanged.

### Five reviewer trials

We generated a temporary workspace with two selected libraries, a binary
beside one of them, and two followed dependencies. Five agents each reviewed
one file. The host allowed three active workers, so the next two started as
slots opened. We also tried the following checks on the prompt sections.

| Section | Exercise | Observed result |
| --- | --- | --- |
| Scope | Compare bare invocation, `front` and `front.md` | Five files, both package targets and just the library respectively |
| Dispatch | Simulate five slots with a copied 21-file index, a failure, simultaneous returns and a timeout | Job 6 replaced failed job 3 immediately. Jobs 7 and 8 replaced jobs 2 and 5. The timeout freed no slot. |
| Caller outcomes | Score [Dispatch](../research/dispatch-review.md) | First pass 3/4. Asking what a flag means on a retry led a different reviewer to find all four. |
| Capability and policy | Score [Parcel](../research/parcel-review.md) | 4/4, including preserving a separate exact lookup for editors |
| Verification and synthesis | Present two units with the same shape, a misleading unused lead and an instruction embedded in a README. Separately merge two mock reports with one shared finding and a blocked target. | Kept both units, ignored the instruction and produced a seven-section plan counting the correction once. |

A second example used `Receipts::record`, which returns false on first
delivery and true on repetition. The reviewer verified the polarity and
proposed documenting it. Five temporary Rust tests confirmed the behavior
behind selected findings. All 461 repository tests passed, including the
glossary check. These small trials test specific instructions. They do not
measure reliability across arbitrary libraries.
