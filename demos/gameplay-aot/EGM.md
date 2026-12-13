# Gameplay AOT consumer

## Interface

A standalone, MIT OR Apache-2.0, unpublished Cargo game using the public build and runtime APIs. [Cargo.toml](Cargo.toml) declares combat, numeric counter, round and declared-module bundles. [build.rs](build.rs) generates descriptors. The [gameplay sources](scripts) include the editable damage helper and host-calling combat tick. The [counter](counter/score.luau) retains numeric state. The [host](src/EGM.md) selects a directory and native development policy for each match. The [README](README.md) includes the copyable Cargo workflow.

The [browser player example](browser-player/EGM.md) promotes an accepted scalar edit to generated Wasm from a browser worker.

## Verification

The [live attack fixture](live-effects/EGM.md) verifies that guest failure preserves one completed damage event and that the next revision continues with the same enemy state.

With `player-jit,aot-evidence`, [live_reload.rs](tests/live_reload.rs) requires the edited helper's exact prototype to enter runtime-generated code under ordinary VM fuel and memory limits. It replays the same input with interpreter-only observation and checks the strict diagnostic, damage and score. Loop cases compare native and interpreted nested numeric loops and generic iterators. They check short-circuit branches, native resumption after iterator calls and source spans at fuel exhaustion. A lazy chunk bundle checks actual Cranelift initializer entry on first require, cache reuse, stale rejection and late activation after bytecode initialization. [live_edit_effects.rs](tests/live_edit_effects.rs) requires runtime-generated entries for the attack and its continuation after the damage event.

The [desktop package check](../../tools/check-player-package.py) copies the built live-edit game and attack tests into an isolated install. The game checks a blocked loopback connection, then verifies the two VM execution tiers, state, stale reply and code retirement. The installer runs the interpreted attack, compiled attack and suspended compiled revision cases as separate exact test invocations.

The [live edit fixture](live-edit/EGM.md) checks a real mod-directory edit through the downstream Cargo bundle and public staged API. Run `cargo test --locked --test live_reload` on Linux or macOS.

The `round` strict bundle and [chunk host](src/chunk_main.rs) exercise compiled initialization, calls, loops and multiple live results. The package check also runs this binary without script inputs and requires generated execution throughout the round. The strict [closure bundle](counter/closures.luau) and its [downstream test](tests/closure_calls.rs) exercise untyped calls, environments, cells, coroutine suspension, result adjustment and recursion limits across generated and interpreter-only runs.

The [suspension bundle](counter/suspension.luau) and [tests](tests/suspension.rs) check resumed guest frames, host effects, errors and calls through runtime-compiled source in two independent VMs.

The [data fixture](counter/data.luau) checks table identity, mutation, metamethods and iterator suspension in strict chunk mode. The [data tests](src/data_tests.rs) compare the public generated and interpreter-only execution modes. The [library fixture](counter/library.luau) and [public API test](tests/library_operations.rs) check math, binary strings, buffers, vectors, a sort comparator and userdata metamethods, including their guest-visible side effects.

[Module fixtures](modules/EGM.md) exercise computed selection, installation-scoped dependencies, runtime-source reentry and resumed module initializers. The package check launches a separate executable that runs two VMs and their selected initializers after its source directory is removed.

The [execution policy tests](tests/execution_policies.rs) run the same [packaged callbacks](counter/policy.luau) with the compiler enabled and disabled. They check effects and source locations on failed allocation and coroutine resumption, weak collection, service selection and numeric bits. The [stateless decision](counter/decision.luau) exercises every fuel boundary, record limits and reset through the typed hardened host API. Its [negative control](counter/global_write.luau) attempts forbidden global mutation.

From this directory run `cargo test --locked --features native-dev,aot-evidence`. The same linked callback runs in generated and interpreter-only modes, and a forced interpreter entry identifies the packaged module. The [package check](../../tools/check-gameplay-aot.js) executes source-free release packages. Build output belongs to Cargo's target directory. A development session reads only permitted override paths and writes compiler output to its scratch directory. [Demo map](../EGM.md)

The [offline match](match/EGM.md) exercises two host-selected rulesets from one bundle. The [package check](../../tools/check-gameplay-aot.js) removes the sources, runs the original and rebuilt packages, and compares the individual hits delivered to each VM’s Rust host. The [platform receipt](../../design/offline-match-2026-12-01.json) records the tested binaries and execution environments. The [physical iPad receipt](../../design/offline-match-ipados-2026-12-01.json) records the separate device builds, offline launches and connectivity checks.

[The portable player test](tests/portable_player.rs) runs a live loop immediately, rejects a superseded portable result and promotes the exact new revision without replacing its VM state. It checks backend-specific entries and the same host damage listener. The packaged test also checks that the suspended revision retains its instruction array until the attack finishes and the revision can be collected.

The portable initializer test verifies one first require, rejects a late initializer and enters two promoted prototypes sharing the loaded revision's captured value.

The standalone player also builds for Arm64 Android with the NDK linker. Running it from an isolated directory checks the same bundled stock rules, confined editable directory, interpreter-to-native promotion and executable retirement. Android emulator execution and physical-device qualification are recorded separately in #236.

## iOS portable player acceptance

Build the portable test executable from a clean checkout with the iOS SDK and an external Cargo target directory:

```sh
cargo test --locked --release --target aarch64-apple-ios \
  --manifest-path demos/gameplay-aot/Cargo.toml --features player-jit \
  --test portable_player --no-run --message-format=json
```

Select the single `portable_player` executable from Cargo's artifact output and record its SHA-256. Use the existing [mobile signing and launch procedure](../../design/96-browser-platform-acceptance.md#reproduce-native-mobile-contracts) to build and verify a development app with no loose Luau files. Require the physical device's connectivity check before and during the offline launch. Run `packaged_portable_edit_preserves_two_matches_and_a_suspended_call` as an exact test. Its host writes the test's embedded edit into the temporary app sandbox, reads and stages that file, and verifies immediate execution, portable promotion and continued execution of a suspended old revision. The second VM keeps the shipped rules and its own damage log. Packaging or simulator builds do not qualify physical-device execution.

The opt-in `macos-hardened-jit` feature selects the allowlisted JIT writer on Arm64 and keeps the ordinary publisher on Intel. Run `python3 tools/check-player-package.py --target aarch64-apple-darwin --macos-hardened-jit` from the repository root on native Arm64 macOS, or select `x86_64-apple-darwin` on native Intel. The acceptance script ad-hoc signs fresh copies and verifies offline promotion. On Arm64 it also checks refusal when either required JIT entitlement is omitted. The Intel copies are signed with Hardened Runtime and no JIT entitlements. Developer ID signing and notarization use a separate acceptance process.
