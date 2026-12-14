# rustia Facade Source

## Overview

This directory implements the application API. [lib.rs](./lib.rs) privately composes the modules and selectively re-exports public facade types; internal module files are not automatically public API.

## Interface

- [generated_frame.rs](generated_frame.rs) adapts Cargo-generated bodies to VM frame operations through register numbers and typed control-flow exits. [Library operations](generated_frame/EGM.md) pass statically selected builtins through this boundary. Generated entries use VM-owned closure cells, method dispatch and vararg call continuations. `AotBundle::run` starts a fresh chunk environment and retains every returned value. `AotBundle::stateless_entry` validates the packaged top-level body for a hardened decision. `Rustia::invoke_entry_into` runs it with per-call fuel, a bounded record journal and the usual decision reset.

- The optional [execution evidence API](aot_evidence.rs) observes one VM. It identifies packaged and runtime-supplied bodies, distinguishes runtime-generated entries from build-generated entries, and can disable both for an interpreter reference run. The same feature exposes a failing bytecode instruction index for execution parity checks.

- Portable bodies cross the generated-frame facade once per entry or resume. The VM
  checks each predecoded instruction and returns a typed exit through the same facade.
- With the `aot` feature, [aot_bundle.rs](./aot_bundle.rs) and `bundles!` expose immutable generated stock code, complete fallback bytecode and direct imports. [aot.rs](./aot.rs) mounts a fresh module environment and cohort, observes the actual required values and holds the gameplay closure in the owning VM. `reload` polls one declared path at an idle boundary. Startup and reload accept regular override files of up to 256 KiB. Reload commits the module cache and capture changes together and preserves prior state on failure. Only the current mount's frozen edit token can promote its helper. The ordinary function and host invocation APIs execute that same closure.

- `Rustia` and `RustiaBuilder`: construct and operate a VM through facade-owned settings and errors. The crate Rustdoc opens with the README’s runnable example and a short task index. The task index leads into guides to table ownership, callbacks, and recovery after errors. The crate displays the project comparison and links to the website performance charts. The `Rustia` type documents thread ownership.
- `Chunk`: named source, optional rooted lexical environment, then `eval`, `eval_live`, `eval_serde`, `exec`, or transactional `install`.
- `OwnedValue`/`IntoRustia`/`FromRustia`: owned data conversions; `Value` and `Table`: rooted live guest values. `Rustia::create_vector` creates an immutable rooted Luau vector without broadening the owned snapshot model.
- `Function`/`Exports` and `HostFunction`: retained script calls and reusable host callbacks.
- `HostSchema`, `HostContext`, `HostModule`, and `Invocation`: borrowed typed invocation context, capability-scoped callbacks, shared fuel, and bounded ordered output records.
- `ObjectType`, `Object`, and `NewObject`: typed Rust payload registration and guest method handles. `ObjectType::length` and `ObjectType::iterator` provide the bounded typed collection-hook slice; other owned field/metamethod hooks remain a `rustia-vm` integration seam.
- `Profile`, `GuestSurface`, `Settings`, facade errors, runtime errors, and diagnostic types expose application policy and reporting.
- Other implementation modules: [extension_api.rs](./extension_api.rs) (builder/services and module-cohort cache contracts), [value.rs](./value.rs) and [serde_value.rs](./serde_value.rs) (conversions), [object_context.rs](./object_context.rs)/[object_method.rs](./object_method.rs) (typed method adapters), and [source_map.rs](./source_map.rs) (diagnostic mapping).
- Remaining source roles: [chunk.rs](./chunk.rs) (chunk builder and terminals), [invocation.rs](./invocation.rs) (typed host schema and call journal), [diagnostic.rs](./diagnostic.rs) and [diagnostic_data.rs](./diagnostic_data.rs) (bounded reports/snapshots, documented byte/line units and source omission), [error.rs](./error.rs), [runtime_error.rs](./runtime_error.rs), and [source_error.rs](./source_error.rs) (facade error types and runtime failure/recovery guidance), [settings.rs](./settings.rs) and [profile.rs](./profile.rs) (configuration), [function.rs](./function.rs) and [host_function.rs](./host_function.rs) (script/host function handles), [live_value.rs](./live_value.rs) (live handles), [object.rs](./object.rs), [object_conversion.rs](./object_conversion.rs), and [object_context.rs](./object_context.rs) (typed Rust objects), [macros.rs](./macros.rs) (declarative sugar), [brand_contract.rs](./brand_contract.rs) (doctest contract), and [source_map.rs](./source_map.rs) (source mapping). [engine_boundary_tests.rs](./engine_boundary_tests.rs) contains tests only and is excluded from the production interface.

A Cargo AOT bundle routes its static imports and declared relative module requests through its own immutable registry. Equivalent spellings share a canonical module identity. The next configured resolver handles unmatched requests. The requesting VM owns loading, suspension, rollback and cached values within its current installation cohort. [Bundle resolver](aot.rs)

- [Live AOT mounts](aot/EGM.md) stage host-supplied module bytes and publish a separate installation cohort.

## Invariants

- The facade does not expose raw VM `Value`, bytecode, heap identity, or GC lifetimes.
- Owned values are acyclic snapshots; live handles preserve identity and are bound to the creating VM and decision epoch.
- Reset requires an idle VM, preserves settings and persistent registrations, and invalidates prior live handles.
- `install` is guest-state transactional; `eval`/`exec` leave completed guest mutations in place on failure.
- Invocation callbacks only receive their declared capability views. Captured Rust state remains an embedder trust boundary.
- Typed object iterator factories hold only a scoped read borrow and create one opaque owned state per loop; steps mutate only that state. Iterator controls/results use the normal typed conversion and host diagnostics.
- With `send`, service closures require `Send`, entropy providers require `Fn + Send + Sync`, object payloads require `Send + Sync`, and the facade/live handles may move only as an idle exclusively owned graph; calls continue to require `&mut Rustia`.
- Deterministic invocation records have one dense sequence and bounded logical record bytes; host publication is all-or-nothing on escaping failure.

## Side Effects

Chunk execution mutates guest state and can call configured services or host callbacks. `install` stages guest changes for rollback. Host I/O, resolver access, and mutable Rust payload changes happen outside guest rollback. `reset_decision()` clears decision-local VM state and advances the epoch.

## Verification

From the repository root, run `cargo test --locked -p rustia` and `cargo test --locked -p rustia --doc`.
