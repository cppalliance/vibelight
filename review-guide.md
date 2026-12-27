# How to review a library

**How much functionality does this library make available, and how little must a caller know to use it correctly?**

A library is compressed expertise. Someone learned how to do a difficult thing, worked out where it can go wrong, and gave it a name. Every caller who can use that name without repeating the investigation benefits from the work.

John Ousterhout calls this a *deep module* in *A Philosophy of Software Design*. The depth comes from the work hidden behind the interface. A credential store might coordinate a platform keyring, an encrypted vault, and recovery after a partial failure. A caller might need to know only whether a credential was removed.

This matters even when a machine writes every line of code. A model has finite context. A program can outgrow any such limit. Good architecture lets the model select the small part of the program it needs to understand to make a correct change. A poor interface makes each new caller pay the cost of rediscovery.

## Try to use it

Begin with the public declarations and their comments. The Markdown **Caller view** includes private and restricted fields. Use them to see which values a caller can construct or edit directly. A private collection does not promise ordering, performance or persistence. Save private behavior and automated warnings for verification.

1. Describe the library’s responsibility in one sentence. Name the decisions it makes on behalf of its callers.
2. Pick a routine task, a failure to recover from, and a plausible change in requirements. Use real examples from callers or documentation when available.
3. Walk through each task. Which operation do you choose? What must be true before the call? What does each result mean? What should the caller do next?
4. Whenever you need to read an implementation, write down the exact question that sent you there. Keep your first answer, even if it turns out to be wrong.

That last step is especially useful for a model. Once it has seen the implementation, it can be hard to tell which facts the interface actually communicated. A question as precise as “Can I retry this operation after a partial failure?” gives the reviewer something to investigate.

## Six ways to examine the interface

| Quality | Question to ask | Evidence to collect |
| --- | --- | --- |
| Conceptual vocabulary | Which distinctions must a caller learn to complete one task? | List the concepts and the decisions that depend on each. Look for several names for one idea, or one name covering incompatible promises. |
| Discoverability | How does a caller choose the right operation? | Record the plausible alternatives and the public information that rules each one out. |
| Information hiding | Which facts about the implementation must a caller discover? | Identify a missing guarantee, an undocumented ordering rule, or a representation a caller must interpret. |
| Composition | What does it take to use two libraries together? | Follow one value across the boundary. Record the imports, conversions, error translations, and lifetime rules the caller supplies. |
| Locality of change | If one policy changes tomorrow, who must know? | Name the declarations, callers, and tests that would have to change together. Explain why the change crosses each boundary. |
| Amortization | Which hard decisions does the library settle once for everyone? | Compare independent callers. Look for repeated decisions about validation, defaults, retries, cleanup, or recovery. |

Use these observations to compare designs on the same tasks. A longer name can save a lookup. Two constructors can express a choice more clearly than one constructor with a flag. A single operation can impose a whole protocol on every caller. Count what the caller must understand and decide.

## Look for the principle behind the symptoms

Suppose three callers catch a storage error, classify it, and decide whether to try a fallback. Before proposing three cleanup patches, ask **who owns the fallback policy?**

If all three callers must follow the same rule, the store can enforce it once. If the choice depends on a promise each application makes to its users, the applications may need to retain control. The store can still take responsibility for carrying out the choice correctly.

Write down the principle you think applies. Try it against the most demanding caller and look for a case that would break it. A human architect can supply a principle the reviewer missed. A model can trace its consequences across many declarations and callers.

## Check the evidence

Now read the relevant implementation, tests, other crates, and automated leads. Compare the behavior you predicted with what you find. Distinguish a documented guarantee from an accident of the current implementation. Check whether the same public name reaches callers through a re-export.

Look for the strongest reason to keep the current design. Two types with identical fields may protect different invariants. A public function with no callers in the workspace may exist for an external consumer. Say what you could verify and where your evidence ends.

## Decide what to change

Rank proposed changes by the mistakes they prevent, the work they save across callers, and the cost of adoption. Put changes that remove a common source of friction together. Address the underlying decision once. Leave cosmetic work until the structural questions are settled.

For each recommendation, give the next engineer enough information to act.

- **Change.** Name the affected public declarations and state exactly what to add, remove, move, or clarify.
- **Evidence.** Show a caller’s task, the obstacle, and the source locations that establish it.
- **Payoff.** Repeat the task under the proposed design. Which decision, dependency, or opportunity for error disappears?
- **Tradeoff.** Identify what must remain possible, who must migrate, and what the change costs.
- **Verification.** Give a test or a concrete caller example that would demonstrate the improvement.

If the right answer depends on product intent, ask the smallest question that would settle it. If no proposal improves the caller’s situation enough to justify its cost, say so.

## Two decisions from a credential store

### Keep both constructors

An automated review flagged `runvil_keys::KeyStore::open_default()` and `KeyStore::in_memory()` because each takes no arguments and returns a store. Their comments tell a caller exactly how to choose. One opens the configured persistent store. The other creates a fresh store whose contents disappear when its last clone drops.

The distinction matters to a test that must leave the developer’s credentials alone. Merging the constructors would still leave that choice with the caller. Keep the names that explain it.

### Specify what successful removal means

A caller removes a custom endpoint that has no saved key. Can it tell the user that a credential was deleted?

In `runvil_keys`, the comment on `KeyStore::remove` says that removal also deletes a custom endpoint’s definition. The signature returns `Result<bool, Error>`. The comment leaves the meaning of the boolean open. Reading `crates-client/runvil-keys/src/store.rs` reveals the answer in `Ok(removed || custom)`. Removing the definition alone is enough to return `true`.

**Recommended change.** Document that `Ok(true)` means a stored key or a custom endpoint definition was removed. Explain that `Ok(false)` means a recognized built-in provider had no stored key. Keep the existing signature and behavior. A caller can now report that an entry was removed without claiming that a secret existed.

**Verification.** In an in-memory store, register a custom endpoint with no key. Assert that removing it returns `Ok(true)` and that lookup then fails. Check that removing a known built-in provider with no key returns `Ok(false)`. A reader should be able to predict both results from the revised comment alone.

If a real caller needs to distinguish those outcomes more precisely, bring that requirement back to the design review. It would justify considering a richer return type and the migration that comes with it.
