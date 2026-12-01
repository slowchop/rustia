# rustia-vm Package

## Overview

`rustia-vm` is the lower-level execution engine and runtime representation crate. It exposes bytecode, errors, profiles, extension hooks, numeric helpers, and VM operations. The `rustia` facade is the application-facing boundary.

Package metadata: [Cargo.toml](./Cargo.toml).

## Interface

- [`src/EGM.md`](./src/EGM.md) documents the crate source boundary and execution internals.
- `Vm` executes `Program` bytecode with explicit settings, services, fuel, and guest transactions. Rooted table, string and immutable vector constructors admit heap storage and external roots under the logical-live quota.
- Public engine modules include bytecode, errors, extensions, instruction facts, liveness, numeric operations, profiles, and VM.

The optional `bundled-program` feature reads and writes trusted compiled bytecode for the Cargo bundler. [Codec](src/bundled_program.rs)

The opt-in `aot` feature installs trusted generated entries for the chunk and supported prototypes, preserving the original VM registers, budgets, and continuations. [Generated frame](src/vm/generated.rs)

The opt-in `aot-evidence` feature provides engine-owned execution reports for packaged-code acceptance. A host can run the same program with generated callbacks enabled or suppressed. [Execution evidence](src/aot_evidence.rs)

## Invariants

- One portable engine serves targets; no target-specific semantic engine is implied. The opt-in `send` feature changes ownership and bounds, not guest language policy; default local providers and payloads remain supported.
- Deterministic numeric operations canonicalize NaN values and normalize numeric table keys.
- Fuel and recursion exhaustion are structured runtime errors; memory quota is logical VM-owned memory, not process RSS.
- `DeterministicSim` and `HardenedLeaf` are distinct policy dimensions; hardened leaves impose a restricted guest surface.
- Low-level engine `Value`/`Vm` are not the facade's rooted `Value`/`Rustia` API contract.

## Side Effects

VM execution mutates the owned, explicitly traced guest heap and execution counters, may collect, and may call configured host functions, module resolvers, clocks, entropy providers, or stdout sinks.

## Verification

From the repository root, run `cargo test --locked -p rustia-vm` and `cargo test --locked -p rustia-vm --features send`.
