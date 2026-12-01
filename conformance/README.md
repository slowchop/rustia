# rustia conformance fixtures

This directory is the public conformance spine for rustia. Engine work should add or update fixtures here
before relying on unit tests in an individual crate.

## Target

- Luau release: `0.709`
- Commit: `b968ef742741bb2b703afc3b3c53f06608c87481`
- Surface: standalone luau.org runtime, vector width 3, flags-off
- Authoritative docs: `design/05-luau-target.md`, `design/50-conformance.md`

## Layout

- `MANIFEST.tsv` lists the fixtures the rustia harness executes.
- `REFS.tsv` declares every stable conformance topic a fixture may reference.
- `fixtures/` contains source files checked into this repo.
- `upstream/` holds provenance notes and the import plan for upstream Luau tests.
- `COMPETITOR-RUNS.md` records scoped exploratory runs against external Luau implementations.

## Local Runner

From the repository root, run the conformance manifest:

```sh
cargo run -p rustia-conformance -- .
```

List unresolved manifest rows without executing them:

```sh
cargo run -p rustia-conformance -- --list-pending
```

The same runner is used by `cargo test --workspace`; CI should call this crate rather than reimplementing
manifest parsing.

Manifest columns:

```text
id<TAB>category<TAB>refs<TAB>profile<TAB>oracle<TAB>expect<TAB>path
```

`profile` selects which rustia mode executes the fixture:

- `LuauCompat` - reference-Luau compatibility posture. Use this for fixtures that assert implementation-defined
  or unspecified Luau 0.709 behavior, such as hash-slot `pairs` order.
- `ReproducibleStandard` - public default profile. It is Luau-conformant, but uses rustia's reproducible choices
  for unspecified behavior, including insertion-ordered hash traversal.
- `DeterministicSim` - sandboxed deterministic subset for grabby/sim behavior. Use this for rustia-only
  deterministic invariants and narrow smoke fixtures that do not require Standard-only features.
- `Puc51Compat` - PUC Lua 5.1.5 compatibility profile: PUC table layout and `next()` order, PUC `auxsort`,
  and `%.14g` number formatting. Use this only for the `puc51-compat` differential corpus, whose
  expectations come from the offline PUC 5.1.5 oracle (see the regeneration section below).

`refs` is a comma-separated list of stable conformance topics from `design/50-conformance.md`.
It is deliberately required: fixtures are not generic regression tests; they prove named Luau behaviors.
Every ref must exist in `REFS.tsv`, so typos and one-off labels fail the harness.
Every `REFS.tsv` row must also be used by at least one manifest fixture.

Reference catalog columns:

```text
ref<TAB>category<TAB>source<TAB>status<TAB>summary
```

`status` has the same meaning as manifest `oracle` except that `pending-fixture` is also allowed for topics
that have been declared but do not yet have an executable fixture.
The catalog status must match its evidence source: `luau-0.709` refs cite pinned upstream evidence, while
`pending-oracle` refs remain design-sourced until their oracle is re-derived.

`oracle` tracks expectation provenance:

- `luau-0.709` - expectation was derived from the pinned oracle.
- `pending-oracle` - temporary P1 scaffold expectation; must be re-derived before the conformance row can be
  counted complete.
- `pending-impl` - provenance is known, but rustia does not implement enough of the fixture yet; the harness
  counts it but does not execute it.
- `rustia-only` - rustia-specific invariant outside Luau compatibility, such as a deterministic profile
  restriction. Prefer adding a Luau fixture too when possible.
- `puc-lua-5.1.5` - expectation was derived offline from the pinned PUC Lua 5.1.5 C sources
  (`third_party/lua-src` submodule). Only `Puc51Compat` profile rows in
  `conformance/fixtures/puc51-compat/` may use it.

The current pending manifest rows and pending catalog refs are exact-allowlisted in `rustia-conformance`
tests. The remaining `pending-impl` rows are also force-run in tests and matched against their current
missing-harness failures. Adding, removing, or promoting pending debt is allowed, but it must be a deliberate
test-reviewed change.
The upstream provenance TSVs are also mechanically checked for the pinned repo, commit, local path,
classification, license and the official C++ case selected for each source. The [upstream runtime receipt](upstream/luau-0.709/README.md#official-runtime-results) records which script runs reached the pinned return-value check.

Supported expectation atoms in the current harness:

- `number:<decimal>`
- `number_bits:<16-hex-u64>`
- `pass`
- `bool:true`
- `bool:false`
- `nil`
- `string`
- `string:<exact-utf8>`
- `string_hex:<hex-bytes>`
- `error_contains:<substring>`

## Whole-program AOT coverage

Use the [linked native corpus](#linked-native-corpus) to check generated execution. The following input census records the instructions emitted by the frontend and measures the behavior of VMs given packaged bytecode with no linked functions. Run it with the pinned toolchain and Cargo's default debug profile. Both VM runs use the same conformance prelude, profile, frozen source, and compiler settings as the ordinary corpus runner. The checked-in [summary](aot-coverage.tsv) records the baseline for the upstream limited-stack harness configuration. See [coverage notes](COVERAGE.md) for the release-profile distinction.

```sh
cargo run --locked -p rustia-conformance --features aot-evidence -- --check-aot-coverage .
cargo run --locked -p rustia-conformance --features aot-evidence -- --aot-coverage . > aot-detail.tsv
```

The summary counts observed classifications; an absent class has zero fixtures. The input digest covers the exact manifest bytes, including expected results, as well as in-scope source bytes, per-body opcode order, profiles and outcomes. The detailed TSV has four row types in addition to the summary. Each row starts with its type and compiler configuration.

- `case` gives the manifest ID, source path, VM profile and outcome. A valid chunk may raise an expected runtime error. An uncaught capability, hardened-surface, sealed-environment or host-dispatch policy error has its own class based on the structured VM error. A frontend rejection must match the manifest diagnostic. PUC, Rustia-only and pending fixtures appear outside the pinned Luau execution counts.
- `input` gives a fixture, body ID (`initializer` or zero-based prototype), whether the enabled run entered it, and its ordered opcodes; a position in that list is the program counter. These are all compiled bodies, including uncalled functions, before comparing the two executions.
- `execution` gives the fixture, execution mode, origin, escaped module name, body ID, generated entries and interpreter entries. Observation starts before the harness prelude runs. Its initializer and callbacks appear as `Harness` in both lanes when they execute. The fixture uses `Packaged`, and modules created from runtime source use `RuntimeSupplied`, even if a guest chooses the prelude's name. Dynamic chunks that share a display name and prototype key contribute to the same runtime counter. Shared VM or host operations contribute no guest body entries.
- `opcode` gives the canonical opcode name and number of emitted instructions across the fixture inputs for that compiler configuration. Zero records an opcode without a corpus witness. Neither the opcode count nor a compiled prototype proves native execution.

The runner verifies each lane against the manifest, then compares the observable return kind, primitive value (including number bits and string bytes), error text and instruction clock between lanes. For object returns the existing manifest only checks what the fixture asserts or exposes through that return kind. A strict pass also requires observed generated execution and zero interpreter entries in packaged code. The current corpus enters via the ordinary chunk initializer; the V1 callable bundle contract and its positive native execution control are exercised by the separate gameplay acceptance tests.

The report includes the default public compiler configuration and its corpus-tested, experimental reachability-exact O2 configuration. It excludes experimental dead-clear elision, which has a known weak-root failure. To intentionally refresh the compact baseline, inspect the full report and write `--aot-summary .` to `conformance/aot-coverage.tsv`.

## PUC 5.1.5 Differential Fixture Workflow

The `conformance/fixtures/puc51-compat/` corpus pins PUC Lua 5.1.5 behavior (spec Levels 1, 1.5, and 2:
table layout/`next()` order, `%.14g` formatting, and `auxsort`) for the `Puc51Compat` profile. Everything
CI runs is pure Rust — the C oracle is compiled only offline, outside the workspace build.

- Oracle source: `third_party/lua-src` submodule (mlua-rs/lua-src-rs @ `4518bd0`, verified byte-identical
  to the official `lua-5.1.5.tar.gz` modulo inert WASI guards plus one `ldo.c` stack-check hunk that
  `tools/puc51-oracle/build.sh` reverts before compiling).
- Oracle binary: `tools/puc51-oracle/build.sh` builds `tools/puc51-oracle/build/puc51-oracle` (gitignored)
  from the submodule sources with the host C compiler. It is never a workspace member and never built by
  CI.
- Generator: fixtures are self-contained scripts; deterministic op streams come from an in-guest
  Park–Miller MINSTD PRNG (`seed = (seed * 48271) % 2147483647`, exact in IEEE doubles in both PUC 5.1
  and rustia). Seed constants live at the top of each fixture (1001, 2002, 6006, 9009, 11011, 12012,
  13013, 14014, 15015).
- Oracle hygiene: every fixture returns a string serialized in-guest via `tostring` / `..` /
  `table.concat` / `string.format("%s")` — no number is ever formatted host-side. Tables with
  pointer-keyed entries (tables, functions, userdata) are excluded because PUC hashes them by address.
  Expectation capture runs under `LC_ALL=C`.
- Regenerate expectations (after editing or adding a fixture, then re-add its MANIFEST/REFS rows):

  ```sh
  git submodule update --init third_party/lua-src
  tools/puc51-oracle/emit-rows.sh /tmp/puc51-manifest-rows.tsv /tmp/puc51-refs-rows.tsv
  ```

  `emit-rows.sh` rebuilds the oracle if needed, captures each fixture's returned string via
  `capture-expectations.sh`, and prints complete MANIFEST.tsv and REFS.tsv rows.

## Upstream Luau Test Port Workflow

1. Use the pinned upstream commit only: `b968ef742741bb2b703afc3b3c53f06608c87481`.
2. Record provenance for every copied or translated file in `upstream/PROVENANCE.md` before committing it.
3. Keep Roblox-only tests excluded unless rewritten to standalone Luau semantics.
4. Classify each test as one of:
   - `api-native`
   - `core-language`
   - `parser`
   - `parser-runtime`
   - `runtime`
   - `stdlib`
   - `error-message`
   - `determinism`
   - `excluded`
5. Generate oracle expectations from the pinned Luau 0.709 oracle, not from rustia.
6. Store exact script-observable errors separately from rich host diagnostics.
7. Add rustia implementation only after a failing fixture exists, unless the fixture depends on syntax rustia
   cannot parse yet.

## Exclusion Policy

Excluded tests need a reason in the manifest or provenance notes:

- Roblox engine APIs, scheduler, `Instance`, `DataModel`, or `typeof` extensions outside standalone Luau.
- Analyzer/typechecker-only diagnostics not emitted by the runtime parser.
- Bytecode or VM-internal tests that depend on Luau's internal bytecode format.
- Tests for features deliberately removed in `DeterministicSim`; these must still run under
  `ReproducibleStandard` where Luau requires them.

## Completion Bar

The conformance goal is not complete until every row in `design/50-conformance.md` is backed by either:

- an executable fixture in this directory,
- an upstream Luau test mapped by provenance,
- or an explicit exclusion with a documented reason.

### Linked native corpus

From the repository root run `python3 tools/check-compiled-corpus.py --scratch PATH --jobs 2`. The driver compiles every Luau 0.709 manifest row in each supported optimizer configuration and runs each valid program against its manifest expectation in two independent VMs. One VM executes freshly compiled bytecode. The other executes Rust generated by the production bundle emitter from the frozen bytecode and logical instruction schedule. The privileged fixture prelude has its own packaged identity. Runtime-compiled inputs keep their own origin.

Every packaged prototype requires a linked function, including uncalled prototypes. Actual entry into the interpreter by packaged code fails the shard. The differential includes ordered returns and their arity, number bits, binary strings, vectors, buffers, table contents, cycles and aliases, guest error text and location, instruction counts, collections and the set of executed body identities. Each passing case logs the body paths its reference execution entered and the paths its generated execution entered. Guest fixtures exercise side effects and suspended computations. Each unfiltered shard-zero run must produce exactly one host-bytecode receipt for its optimizer. Each of the five opcode forms absent from the pinned Luau inputs must appear once in both VMs’ opcode counters. The same linked control must reject an omitted, uncalled prototype at installation and an interpreted, called prototype at execution. The low-level fallback and omitted-body controls run under `cargo test --locked -p rustia-conformance --features compiled-corpus --lib compiled_corpus`.

The driver retains a log per shard and `summary.json`; temporary sources and executables are removed after each shard. The driver prints the JSON receipt to the build log. It records the checkout commit and tree, whether there were local edits, manifest and error-phase digests, expected and observed outcomes, body counts, host controls and missing or unexpected entries. The [error phase catalog](compiled-error-phases.tsv) assigns every Luau error expectation to frontend rejection or guest execution. A runtime error must enter both VMs even when a compiler diagnostic contains the same words. The driver checks the catalog and receipts independently. Its regression tests run with `python3 tools/test-compiled-corpus.py`. Failed shards return a nonzero status. To rerun a case, select its manifest ID, for example `--mode default --case upstream.luau-0-709.pcall`. The driver resolves that row’s shard. Use `--profile release` with a separate scratch directory to run the actual optimized release harness, including upstream checks enabled when `limitedstack` is absent. Release preflight exercises the pinned calls, coroutine, pcall and errors fixtures in this configuration. The hosted [live upstream control](../fuzz/tests/upstream_compiler.rs) runs the very same strict round fixture as the linked Cargo game at Luau optimization levels 1 and 2. Both checks inspect complete return counts, trailing nils, the callback result and the global score. PUC-only rows stay in their separate conformance lane. The [module lifecycle controls](../demos/gameplay-aot/src/modules_main.rs) separately check cancellation, retry, cache cohorts, generated reentry after a yield and packaged calls through interpreted host modules.
