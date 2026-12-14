# Rustia — current state

Updated: 2026-12-01 (Australia/Hobart).

This is the single authority for implemented state and active project constraints.
[GitHub Issues](https://github.com/slowchop/rustia/issues) owns development work,
priority and progress. Detailed design contracts and the pinned oracle remain the
specification; dated records explain decisions
and evidence. When an older status statement disagrees, this file wins.

## Status and permissions

Rustia is a from-scratch Rust interpreter for pinned standalone **Luau 0.709**.
The experimental interpreter became public on 20 November 2026 under MIT OR Apache-2.0.
The workspace remains at **`0.0.1`** with **all 10 blocked by publish=false**.
The **0.2.0 interpreter preview** shipped on 28 November 2026
as six crates.io packages and a [GitHub prerelease](https://github.com/slowchop/rustia/releases/tag/v0.2.0).
The tag and all six archives identify
[release commit `c89abc1`](https://github.com/slowchop/rustia/commit/c89abc121b5233d29353846217d2db95b93e8a34).
See the [published crate](https://crates.io/crates/rustia/0.2.0),
[versioned API docs](https://docs.rs/rustia/0.2.0/rustia/), and
[publication record](90-release-readiness.md#rustia-020-interpreter-preview).
The release freeze on `main` is lifted. Stable APIs, full Luau parity, consumer
rollout and supported releases have separate acceptance gates.

- **`slowchop/rustia-historic`** retains the original private evidence. The
  operations sibling **`rustia-ops`** and private benchmark infrastructure stay private.
- [GitHub Issues](https://github.com/slowchop/rustia/issues) is the maintainer
  backlog. Public bug reports and focused pull requests are welcome under the
  [contribution policy](../CONTRIBUTING.md#contributing).
- [Report a vulnerability privately](https://github.com/slowchop/rustia/security/advisories/new).

Both GitHub-hosted workflows passed on the public launch commit `e54fd4e`.
The [launch record](public-source-activation.md) links the runs and lists the platforms exercised.

The dispatch-only [`quick.yml`](https://github.com/slowchop/rustia/issues/98)
and `bulk.yml` workflows are the hosted checks dispatched by the CI controller.
Both use protected `main` policy, read-only hosted runners and exact candidate
commits. Quick runs the early checks. Bulk runs Quick and the dependency audit
together, then runs portable and differential checks if both pass. The full
platform, corpus and preflight suite follows. Bulk uses protected license policy and the RustSec
database to check the candidate's Cargo dependencies. The main ruleset requires
the `Rustia Bulk` status through the merge queue.

The [manual GitHub release workflow](../.github/workflows/github-release.yml)
checks the archive checksum and exact commit for every published crate before
creating the Git tag and release. The [0.2.0 verification run](https://github.com/slowchop/rustia/actions/runs/46109369868)
verified all six archives and left the existing tag and release unchanged.

## Website

[website/](../website/README.md) builds the static Rustia homepage and browser playground from this checkout. The browser workers use bounded Rustia sessions for console and sprite projects. Site rollout is tracked in [issue #84](https://github.com/slowchop/rustia/issues/84).

## Error locations and Luau type syntax

A metamethod can use `error(message, 2)` to blame the expression that called it.
For example, an error raised by `__add` points to the line containing `a + b`,
including when the metamethod was defined in another source file. The host
diagnostic uses the selected caller's source. [Issue #18](https://github.com/slowchop/rustia/issues/18)
and the [diagnostics contract](79-script-diagnostics.md) cover the details.

Scoped VM host dispatchers can borrow the same available source name and line
for a successful operation. A native invocation without a guest source site
reports no location. See [the embedding contract](75-embedded-api.md).

Rustia accepts `export type`, generic function types such as `<T>(T) -> T`,
and type assertions such as `value :: T`. Types are erased. As in Luau, asserting
the type of a call selects one return value, even when the function returns several.
The parser checks the syntax inside `typeof(...)` without executing the expression.
The [four-profile regressions](../crates/rustia/tests/issue_18_19.rs) and
[type grammar cases](../crates/rustia/tests/type_grammar.rs) cover
[issue #19](https://github.com/slowchop/rustia/issues/19) and later fixes.
Rustia also parses and erases [type function declarations](https://github.com/slowchop/rustia/issues/74),
including exported declarations. A type function can use its own locals and globals.
Capturing a local from outside the declaration is a parse error. Its body never
runs in the interpreter. Rustia does not provide a static type checker.

Function and method calls follow Luau's newline rule. An opening argument parenthesis
on a later line is ambiguous. String and table arguments can start on the next line.
The [call syntax fixture](../conformance/fixtures/upstream-luau-0.709/newline_call_suffix_rejected.luau)
covers both forms.

Rustia validates function attributes and preserves their source spans. The interpreter ignores the hints.
Explicit type arguments can also appear on values, including before indexing. The
[pinned parser inventory](../conformance/upstream/luau-0.709/README.md#parser-tests) records the tests,
previous coverage and exclusions for every upstream parser case. The
[lexer inventory](../conformance/upstream/luau-0.709/README.md#lexer-tests) maps all 28 lexer cases
to Rustia’s token, span and interpolation tests.
The [compiler inventory](../conformance/upstream/luau-0.709/README.md#compiler-tests) covers all 200 upstream
declarations. Hosted CI compares guest results and compile-time rejections with Luau 0.709.

## Issue #21 memory recovery

Failed-call traceback state is released at the public execution boundary; saved
traceback/coroutine debug frames keep debug metadata without rooting discarded
registers. The next allocating call can reclaim failed-call garbage without a
second OOM or reset, while published globals, captured locals and external roots
remain live. Ordinary protected OOM remains catchable; transactional OOM remains
a hard abort. Host reports identify the stopped instruction without changing the
bare guest `not enough memory` message. Cross-profile regressions are in
`crates/rustia/tests/error_recovery.rs`. Full acceptance uses the repository
preflight and PR CI gates.

## Transferable consumer and facade slices

The lower-level VM has an opt-in `send` ownership mode for scheduler-owned
interpreters. It replaces local `Rc`/`RefCell` ownership with checked shared
owners and requires transferable service captures and `Send + Sync` payloads;
the default local mode and its weaker bounds remain unchanged. A VM still has
one exclusive executor at a time and may move only at an idle ownership
boundary—this does not permit concurrent calls into one interpreter.

The same slice adds compiler-supplied capture names; rooted function,
environment and capture inspection; idle capture edits; bounded raw table
inspection; retained compiled entries; owned object hooks; and a scoped host
call seam that re-enters with the unchanged fuel, depth and dispatcher. The
saved-caller driver releases bytecode frames before synchronous host dispatch
and restores their diagnostic context, roots and continuations afterward.
These are low-level `rustia-vm` contracts used by the Luvy integration. The
application facade now offers an opt-in `send` Cargo feature under
[issue #53](https://github.com/slowchop/rustia/issues/53) that makes
the interpreter and live handles movable between workers with stricter service
and object bounds. Execution remains exclusively borrowed, and the default
facade remains thread-affine. Luvy still uses the lower-level VM/compiler/parser
boundary because capture migration, broader owned hooks and scoped re-entry are
not yet exposed ergonomically. Borrowed scopes, broader typed hooks, and the
sync/resumable API split remain tracked in issues #56, #54, and #55 respectively.
Issue #63 provides the bounded facade slice needed by Luvy: typed
`ObjectType::length` and reset-safe generalized `ObjectType::iterator` hooks.

Synchronous native callbacks now use one explicit non-yieldable boundary in
both saved-caller and borrowed/direct execution. `tostring`, function-based
`string.gsub`, `table.foreach` and `table.foreachi` callbacks report
`coroutine.isyieldable() == false`; `coroutine.yield` raises the pinned Luau
boundary error at the attempted yield, so an inner `pcall`/`xpcall` can catch it.
The boundary belongs to the callback's coroutine: a child coroutine resumed by
that callback remains independently yieldable, and the parent boundary is
restored when the child returns. Native callback and coroutine depth is counted
separately from the host's guest recursion budget. At depth 200 Luau raises a
catchable overflow. An active native `xpcall` target retains the fault depth for
its handler, with a final cutoff at 225. A scheduled or resumed Luau target's
handler starts at the coroutine's current native base. Native callbacks remain
synchronous.

## Implemented contracts

| Area | Current behavior and detailed contract |
| --- | --- |
| Engine | Luau 0.709, vector-3, flags-off, f64-only; one native/Wasm engine and public-workspace `unsafe_code = "forbid"`. The default facade/handles are thread-affine; opt-in `rustia/send` and lower-level `rustia-vm/send` permit idle ownership transfer with one exclusive executor. [Target](05-luau-target.md), [architecture](30-architecture.md). |
| Embedding | Facade-owned settings/errors; typed owned conversions and Serde; rooted VM/epoch-safe live values, including quota-atomic host-created tables and immutable vectors ([issue #58](https://github.com/slowchop/rustia/issues/58)); composable chunks, custom environments, compiled modules, atomic installation and host-owned replacement. Lower-level embedders can retain program entries and inspect/migrate rooted captures without executing guest code. [Embedding API](75-embedded-api.md). |
| Host integration | Synchronous functions, capability declarations, borrowed invocation context, shared fuel, bounded ordered records and typed Rust objects/methods. The low-level scoped dispatcher can re-enter with the active budget/depth; host objects support optional owned field/metamethod hooks, including typed facade length and generalized iteration. [Host bridge](70-host-bridge-contract.md), [functions](78-host-functions.md), [objects](83-rust-objects.md). |
| Services and modules | Explicit output/clock/entropy providers and native/WASI/browser adapters. `require` needs a host resolver; core has no ambient filesystem. Module ABI v3 supports yieldable loads and coroutine-owned loading state. Each installation has a fresh dependency-cache cohort; older rooted functions retain theirs. [Services](72-host-services.md), [embedding API](75-embedded-api.md). |
| Lifetime and limits | Ordinary objects/programs are reclaimed and generation-safely reused; rooted public values stay alive. Maintained logical-live quota accounting, telemetry, atomic OOM recovery and decision reset are implemented. Mixed-heap native/Node-V8 correctness checks cover bounded reuse. Rust payload/capture allocations and process RSS are outside that quota. [Architecture](30-architecture.md), [memory protocol](57-memory-benchmarking.md). |
| Diagnostics and CLI | Structured compile/runtime errors, bounded source reports; file/stdin/eval/REPL and version output. [Diagnostics](79-script-diagnostics.md), [error/fuzzing contract](82-error-behaviour-fuzzing.md). |
| Hardened decisions | An allowlisted layer on DeterministicSim, with mandatory memory limit, direct compiled-entry invocation and reset after success or failure. This narrows the same engine. [Hardened leaf contract](77-hardened-leaf-environment.md). |

### Environment selection

- **`standard()` / ReproducibleStandard:** reproducible defaults, including
  insertion-order iteration, pinned RNG and deterministic clock fallbacks; explicit
  nondeterministic providers/capabilities are permitted.
- **`deterministic()` / DeterministicSim:** rejects nondeterministic providers and
  forbidden host capabilities; deterministic output/clock/entropy providers are
  supported. Its collection schedule uses executed instruction counts.
- **`live()`:** first-class live clocks, entropy, output and runtime compilation;
  deliberately makes no replay guarantee. The default `platform-adapters` feature
  provides system entropy and JavaScript host adapters. Bare Wasm can use `live()`
  with app-supplied clocks and entropy. Both presets share the advanced embedding API.
- **LuauCompat** selects Luau-style hash iteration with the Standard service
  surface. **Puc51Compat** separately targets tested PUC Lua 5.1.5 table/order,
  sorting and formatting behavior with reproducible host-service rules.

All profiles schedule automatic full collections by executed instruction count.
Standard scripts can pause and restart automatic collection. DeterministicSim keeps
the schedule fixed. HardenedLeaf further restricts the DeterministicSim environment.
Ordinary builder defaults have no fuel or accounted-memory limit: set budgets explicitly.
[Services](72-host-services.md) and [architecture](30-architecture.md) define these contracts.

### Failure and reuse boundaries

Ordinary execution keeps completed guest writes after an error. Installation
adds a guest-state savepoint and publishes candidate exports only on success.
Typed invocation publishes staged records only on outer success; it does not
roll back guest writes by itself. A failed callback discards its own staged
suffix; earlier completed records can survive a later error caught by `pcall`.
Hardened entry execution automatically resets decision-local guest state.

Reset invalidates guest handles and preserves configured host definitions,
services and settings. Neither reset nor installation undoes host I/O, callback
captures, `HostMut` changes or Rust payload mutation. Reset drops guest object
instances; it does not restore payload contents. A contained host panic poisons
execution until successful reset; containment requires an unwinding build.
Ordinary script errors do not imply poisoning. [Rustdoc guide](../crates/rustia/src/lib.rs).

### Optimization boundary

Caches, shared constants, HotIR and plain executable tape are implemented. Fuel,
logical clocks and deterministic collection must preserve the logical-unit schedule;
memory-limited/instrumented paths retain required scalar checks. Experimental O2
stays **default-off**; dead-clear elision is blocked on liveness-aware root scans.
Corpus-green rewrites still need per-workload measurement. [VM Core 2](58-vm-core2.md)
records these gates. Wasm JIT/AOT spikes remain research.

[Rustia #89](https://github.com/slowchop/rustia/issues/89) has a development-only
generated-Rust experiment for a single module returning a one-argument numeric
closure. It recognizes a literal numeric capture, at most one capture assignment
and scalar arithmetic, with a bounded source and token stream. The closure must
read or write the declared capture. The generated function accepts and returns
the numeric state explicitly and follows the VM's f64 NaN canonicalization. It does not
enter the VM's execution or budget machinery. The experiment is currently
limited to explicitly opted-in calls outside VM policy. Rooted capture
integration, dynamic values and a generally supported execution backend remain
separate work.

The same issue now has an experimental compiler-owned source boundary. An
embedder supplies canonical project-relative module keys and immutable source
bytes; Rustia preserves the existing live compiler/host SHA-256 over sorted
paths and exact source bytes, then builds and separately fingerprints a
dependency-first graph from reachable top-level literal `require` declarations.
The default resolver accepts relative `./` and `../` requests, while callers with
different path policy provide an explicit resolver. Missing modules, parse
failures, resolver failures and cycles identify the importing module and byte
span. Unreachable invalid source remains part of the accepted-source identity
without blocking an unrelated entry graph. Filesystem discovery, dynamic
`require`, build scheduling and artifact publication remain host-owned.

The same source boundary can conservatively admit a reachable graph of pure
function modules. File-scope declarations are limited to direct imports and
literal scalars; bodies reject mutable captures, host effects, indirect calls,
nested closures and unsupported control flow with module identity and a source
span. This policy is now shared compiler behavior, but it does not claim that
every backend implements every admitted expression. Embedders still choose
interpreter fallback and the point when an artifact becomes active.

A second opt-in experiment emits Rust for a bounded zero-argument callback
with calls through named captures, local bindings and conditional control
flow. The host initializes the captures with the interpreter and implements
the emitted call interface against the same runtime values. The generated
callback has no interpreter instruction metering. The compiler rejects
unsupported source before emitting code. The wider hosted Rust emitter adds
an adapter checkpoint before every loop body. Trusted embedders can debit
those units from the same `VmExecution` budget used by interpreter calls.
Loop units bound compiled control flow. Exact bytecode fuel, instruction
clock accounting and allocation limits for hosted Rust remain separate.

## Cargo gameplay bundles

The experimental [live-edit path](101-live-luau-edits.md) stages declared overrides per mount and keeps suspended actions on their original module view. The optional desktop worker can promote the edited scalar helper or a bounded straight-line function with VM-managed calls. The attack regression verifies the same guest error and single completed host effect in both tiers. Packaged offline acceptance remains tracked in [#218](https://github.com/slowchop/rustia/issues/218).

The source workspace's `rustia-build` crate and opt-in `rustia/aot` feature support named Cargo bundles. The game can ship matching bytecode and linked numeric callbacks without original module text. A per-VM mount selects editable direct helpers and applies compatible replacements at idle boundaries. The native developer worker uses the developer's rustc and a versioned artifact receipt. The optional built-in desktop player compiler lowers eligible edits to Cranelift without the player's Rust toolchain. [Desktop verification](https://github.com/slowchop/rustia/issues/214) · [Full JIT roadmap](https://github.com/slowchop/rustia/issues/232)

An attached allocation-free live JIT scalar body can enter under ordinary VM fuel and memory limits. The VM charges the admitted bytecode's exact fuel cost and logical instruction count. It uses the original interpreter checkpoints when the available budget cannot cover the body or execution would reach collection. [Scalar metering](https://github.com/slowchop/rustia/issues/229)

On targets using the portable player tier, `PortableEdit` predecodes a bounded
instruction array for the accepted body. Branch targets occupy the existing
instruction operand, and the VM selects successors within the body entry.
Its observation handle reports retained
instruction bytes without retaining the array itself. The count includes branch
targets and clears after the last callable owner drops. A suspended old revision
can therefore continue to contribute to the count until its work drains.
[Portable tier qualification](https://github.com/slowchop/rustia/issues/235).

The [standalone Cargo game](../demos/gameplay-aot/README.md) calls a Rust damage operation from a Luau combat tick and checks the same score closure through interpreted edits, native activation and restoration. The surrounding combat tick executes as bytecode. Eligible arithmetic helpers and bounded numeric entries can execute natively. Profile, budget and collection guards retain the interpreter at observably sensitive boundaries. The published 0.2.0 preview has a separate API surface. [V1 tracking issue](https://github.com/slowchop/rustia/issues/155)

Cargo also writes `rustia-aot-inventory.json` to `OUT_DIR`. It lists packaged initializers, nested prototypes and emitted opcodes. For chunk bundles it identifies linked bodies and any unsupported instruction by program counter and reason. For V1 numeric callbacks it records the eligible instruction prefix. The optional `aot-evidence` feature observes which packaged or runtime-supplied bodies actually entered generated code or the interpreter. A strict report requires a positive generated entry and rejects an interpreted packaged body. The [input census](../conformance/aot-coverage.tsv) records emitted instructions and fallback when the VM receives bytecode alone. The [linked corpus](../conformance/README.md#linked-native-corpus) runs the generated functions and checks whole-program AOT.

Cargo bundles may set `mode = "chunk"` or `"strict-chunk"` to build ordinary Luau initializers and nested functions. Generated Rust handles supported branches, loops and returns, and reenters the same VM frame after a helper call. Strict builds reject a missing operation even in an uncalled function. `AotBundle::run` returns every value from a fresh installation. The [round example](../demos/gameplay-aot/src/chunk_main.rs) runs its compiled initializer and returned function with its Luau files removed. [Chunk compiler scope](https://github.com/slowchop/rustia/issues/166)

Generated chunks charge the VM's logical instructions, use its collector and follow the active service policy. The downstream game compares the same compiled and interpreted functions across fuel failure, collection during suspension, memory exhaustion, rollback and recovery. A host can pass a validated `bundle.stateless_entry()?` to `invoke_entry_into` for a hardened decision with the same record limits and reset lifecycle. [Execution policy tests](../demos/gameplay-aot/tests/execution_policies.rs) · [Hardened stateless entries](77-hardened-leaf-environment.md#stateless-compiled-entries)

Generalized loops prepare a single call or vararg expression from its first three results. A returned table follows the same iteration rules as a local table. A returned iterator function receives its state and initial control. See [generic for conformance](50-conformance.md).

Generated chunks use the VM's table operations, captured values, library calls and iterator continuations. The [data fixture](../demos/gameplay-aot/counter/data.luau) checks all four constructor append forms, suspended iterators, read-only writes and instruction accounting. The [library fixture](../demos/gameplay-aot/counter/library.luau) checks a packaged sort comparator and userdata metamethods alongside numeric, binary-string, vector and buffer operations. The [linked corpus gate](../conformance/README.md#linked-native-corpus) checks the applicable pinned fixtures in both optimizer configurations. The report checks each [expected error phase](../conformance/compiled-error-phases.tsv) and requires shard zero to record execution of the five host opcode controls in both VMs. It also checks that strict mode detects a missing uncalled prototype and a fallback to interpreted code. The [module lifecycle tests](../demos/gameplay-aot/src/modules_main.rs) compare cache identity, failed and cancelled loads, suspended module and importer reentry, and packaged calls through runtime-supplied code. Remaining target acceptance is tracked under [whole-program AOT](https://github.com/slowchop/rustia/issues/164).

A bundle can declare extra canonical `modules` for computed relative imports. Cargo freezes every declared candidate and its direct relative literal imports, including those inside functions and conditional branches. Relative aliases share the requesting installation’s cached result. Unknown requests still use the game’s configured resolver. The [two-VM package](../demos/gameplay-aot/src/modules_main.rs) runs different selected initializers from the same source-free executable. [Module packaging](https://github.com/slowchop/rustia/issues/171)

The [source-free match](../demos/gameplay-aot/README.md#ship-the-compiled-match) exercises strict compiled initialization, host-selected modules, stored closures and coroutine resumption in two VMs. The original and rebuilt games ran on Arm64 macOS, x86-64 macOS under translation, x86-64 Ubuntu, Node WASI, offline Chromium, an iOS simulator, a physical iPad and an Android emulator. The [dated package receipt](offline-match-2026-12-01.json) identifies ten game binaries and their execution environments. The [iPadOS receipt](offline-match-ipados-2026-12-01.json) records the two device binaries and their scores. Both ran with Wi-Fi off and no external route. Physical Android hardware, other desktop systems and consoles need separate runs. [Ubuntu execution](https://github.com/slowchop/rustia/actions/runs/46597489155/job/142470320210) · [Language and package acceptance](https://github.com/slowchop/rustia/issues/164)

Hosts can identify a live nested closure below a retained installer, then
recreate it in an idle candidate VM using that installer's environment and
candidate-owned capture values or shared cells. Same-shaped siblings can
survive unrelated edits when their retained source slices match in order. [Runtime-created closures](75-embedded-api.md#runtime-created-closures)

## Validation and benchmark scope

The executable corpus has **737 fixtures**, **526 refs**, **0 pending-oracle**
and **0 pending-impl**: 719 fixtures use Luau 0.709 and 18 use offline PUC Lua 5.1.5.
This proves the named [coverage denominator](../conformance/COVERAGE.md), not the entire language.

Retained-handle stateful fuzzing now checks replacement, rollback, collection and
reset against an independent host model in all four profiles, within the existing
input/fuel/memory bounds. This is correctness coverage, not a new remote campaign
or runtime change. [Coverage record](82-error-behaviour-fuzzing.md#retained-exports-and-functions-2026-10-30).

The source workflows run lints, workspace and external-package checks,
Rustdoc/examples, bounded fuzz/differential smoke, native Linux x86-64 and
macOS ARM64, Node/V8 and headless WebKit goldens, and cross-builds on standard
GitHub-hosted VMs. Windows
native, real Firefox and longer fuzz campaigns remain manual. Cross-builds
establish compilation for their targets.

The 2026-11-13 type-grammar candidate executed shared contracts on native Linux
ARM64, a physical iPad, an ARM64 Android emulator and local real Firefox/Safari.
A former private manual-only job ran real Firefox with checksum-pinned official
Mozilla binaries in the existing Docker correctness pool. Its 2026-11-13
immutable candidate executed all 96 browser contracts with matching goldens;
the exact head and raw job evidence are recorded separately. Physical iPad Safari
27.0.1 also executed all 96 browser contracts on the 2026-11-14 candidate, with
goldens matching fresh native references. These scoped results do not establish
final-candidate acceptance. On 2026-11-15, the user explicitly deferred native
Intel Mac execution (#39) and remote desktop Safari execution (#40) from #31.
Both remain unverified, open follow-ups and future release gates; the delivered
local Safari and physical-iPad results do not substitute for remote execution.
The former private opt-in Safari dispatch used the Apple Silicon pool
and required an already logged-in runner desktop. Two attempts failed that
prerequisite before any browser tests ran; adding the route is not execution
acceptance. No runner or browser permissions were changed. [Evidence](96-browser-platform-acceptance.md).

Install the checkout-local hook with `just install-hooks`. Both `git push`
and `just validated-push` run bounded local checks for whitespace, formatting,
shared copy, and crate metadata against the exact clean commit. The one-shot route
creates no reusable receipt and accepts only exact normal or observed-tip leased
pushes. The full preflight remains available locally and runs in hosted correctness
CI before merge. [97 — Validation](97-validation-workflow.md) defines the checks. The public
[launch run](public-source-activation.md) executed the native macOS arm64 tests.

**Never run performance measurements locally.** The source correctness profile gives
correctness jobs no timing authority. Public per-commit/history automation,
landscape refresh and publication remain **paused**. A separate private maintainer
bridge admits reviewed, manually dispatched exact-cohort runtime comparisons
on `ci-bench`, plus the separately reviewed immutable #33 harness-lifetime
repeatability controls. Independently review raw data and retain it privately.
The profile selects a one-time approved aggregate for the expanded Linux
website charts.
[Selected profile](public-source-profile.json), [operations](81-benchmark-operations.md).

The harness has **20 workload entries including cross-adapter `string_building` source coverage**.
The [claim gate](../bench/CLAIMS.md) **approves no blanket speed headline**; claims
remain per workload/target/protocol and tied to retained history.

The graph publication-order fix and evidence-retention changes are delivered.
Identical-binary repeatability remains **unresolved**, including the roughly 27%
closure-process outlier. Replays and the approved counter capture did not identify
its cause; prior security policy was restored and verified. The harness now destroys its
cold-start probe before preparing the steady-state workload, removing a demonstrated
live-object overlap. A destructor-order regression covers fixed-N and calibrated paths.
A separately reviewed private A/A protocol evaluates the changed harness with
counterbalanced old/fixed blocks, one timed attempt per pass and retained partial
attempt files. Its observations remain private and do not establish the historical
outlier's cause, accepted calibration or a performance claim. Shared-host capacity pressure is not proven causality. Further privileged diagnostics require separate
approval. Preserve observations and thresholds. [99 — History integrity](99-benchmark-history-integrity.md).

## Development backlog

[GitHub Issues](https://github.com/slowchop/rustia/issues) is the primary work queue.
Issue bodies, discussions and linked PRs carry acceptance criteria and progress;
this section is a navigation index, not a duplicate checklist or priority order.
The [maintainer workflow](../CONTRIBUTING.md#issue-driven-development) explains
selection, coordination, review and closure.

The [open issue list](https://github.com/slowchop/rustia/issues?q=is%3Aissue%20is%3Aopen) shows current work.
The issue descriptions and linked pull requests track delivery and acceptance.

Use the launch decision above for source visibility. Package publication, measurements
and private infrastructure actions require their own authorization.

## Reading path and retained history

For users: [README](../README.md) → crate Rustdoc → runnable examples. Practical
library guides belong in the [Rustdoc introduction](../crates/rustia/src/lib.rs),
with method details beside methods. Browser build/loading instructions live beside
its [tested demo](../demos/web-live/README.md), linked from README/Rustdoc. Callback,
failure, hardened-decision and introductory example guidance are implemented.
A hosted live editor and examples are deferred. A public `Thread` handle, async callbacks,
mlua-style `Scope` and a migration shim remain caller-driven optional layers,
not first-release gates.

The [race recording](../demos/web-live/README.md#record-the-race) runs two seeds
on native Rustia and headless WebKit/Wasm. The recorder checks every recorded
distance before rendering the MP4. The [live editor](../demos/web-live/README.md#edit-a-running-race)
keeps one VM while replacing its Luau movement rule; its recording checks
continued motion across successful and rejected edits. The WebKit CI job
retains both clips in the same artifact.

For maintainers: [AGENTS](../AGENTS.md) → this file → [pillars](02-pillars.md) → the
relevant contract in the [design index](README.md). Keep built-state facts here and
work status in GitHub Issues. Put completed chronology, run counts and detailed
results in dated records.

The [pre-compaction snapshot](CURRENT-2026-10-30-snapshot.md) preserves previous
CURRENT text verbatim; its old authority/workflow statements are historical.
The [2026-10-18 progress view](progress.html) is also a dated snapshot.
