<!-- vibelight-markdown version="1" glossary="2" -->

## Library crate `alpha`

Source root `../../crates/alpha` · directory `crates/alpha`

Caller view: lines 1 to 89. Table links use outline lines. Access describes the module. Rust margins show source lines. Shapes include private fields. · [External references 103–110](#external-references) · [Automated leads 112–171](#automated-leads)

| Module | Access | API | Internal | Evidence |
| --- | --- | --- | --- | --- |
| `crate` | root | [55–89](#api-0) | — | [95–101](#evidence-0) |

## Public paths

- `Meter` struct
- `Reads` trait

## Public API

### `crate` <a id="api-0"></a>

`src/lib.rs`

```rust
1  // module crate
```

> Alpha: a crate that names types of its dependencies.

**`Meter`** · `src/lib.rs`

```rust
 6  pub struct Meter { pub gauge: Gauge, pub valve: b::parts::Valve,
        pub stray: delta::Stray, pub vendored: gamma::Vendored }
```

> A meter that reads a gauge of beta.

- 8 `pub gauge: Gauge` — Through a use of the re-export at beta's root.
- 10 `pub valve: b::parts::Valve` — Through beta's module path.
- 12 `pub stray: delta::Stray` — A crate outside the run stays plain.
- 14 `pub vendored: gamma::Vendored` — A crate that no follow glob allows stays plain.

**`Reads`** · `src/lib.rs`

```rust
18  pub trait Reads
```

> A trait other crates implement.

```rust
19      fn read(&self) -> u32;
```

## Implementation and uses

Body sizes count statements and tokens. For example, `3/40` means three statements and forty tokens. Direct callers can omit method calls and indirect uses.

### `crate` <a id="evidence-0"></a>

```text
crate  src/lib.rs:1 | types 2 | mix pub 2
Meter  src/lib.rs:6 | re-exported by ::facade | observed in facade
Reads  src/lib.rs:18 | re-exported by ::facade | observed in facade
```

## External references

```text
b::Gauge | uses 1 | named by Meter | summary A gauge.
b::parts::Valve | uses 1 | named by Meter | summary A valve.
delta::Stray | uses 1 | named by Meter
gamma::Vendored | uses 1 | named by Meter
```

## Automated leads

Verify each hypothesis against the contract and its callers.

### `one-observed-trait-impl` · resolved

**Rust rulebook §6. API design and semver:** Before replacing a trait with its only observed implementation, check whether downstream crates implement it or callers rely on the smaller interface.

```text
Reads, ::facade::Panel
  one impl in the run: `impl alpha::Reads for Panel`
  src/lib.rs:18, facade:src/lib.rs:8, facade:src/lib.rs:13
  limits external-impls, macros
```

### `no-observed-name-use` · lexical

**Rust rulebook §7. Modules, files, and visibility:** Check macro expansions and generated code before treating a name as unused. For public items, check consumers outside the scanned workspace too.

```text
Meter::gauge
  no hit of `gauge` in the scanned sources beyond its 1 declaration
  src/lib.rs:8
  limits external-consumers, generated-code, macros
Meter::stray
  no hit of `stray` in the scanned sources beyond its 1 declaration
  src/lib.rs:12
  limits external-consumers, generated-code, macros
Meter::valve
  no hit of `valve` in the scanned sources beyond its 1 declaration
  src/lib.rs:10
  limits external-consumers, generated-code, macros
Meter::vendored
  no hit of `vendored` in the scanned sources beyond its 1 declaration
  src/lib.rs:14
  limits external-consumers, generated-code, macros
```

### `no-observed-field-read` · lexical

**Rust rulebook §4. Ownership and borrowing:** Check what a field keeps alive before removing it. A guard can hold a lock until drop, and `PhantomData` can tie a handle to its owner's lifetime without a read.

```text
Meter::gauge
  0 struct literals of `Meter` set it, and no `.gauge` access or pattern reads it
  src/lib.rs:8
  limits external-consumers, generated-code, macros
Meter::stray
  0 struct literals of `Meter` set it, and no `.stray` access or pattern reads it
  src/lib.rs:12
  limits external-consumers, generated-code, macros
Meter::valve
  0 struct literals of `Meter` set it, and no `.valve` access or pattern reads it
  src/lib.rs:10
  limits external-consumers, generated-code, macros
Meter::vendored
  0 struct literals of `Meter` set it, and no `.vendored` access or pattern reads it
  src/lib.rs:14
  limits external-consumers, generated-code, macros
```
