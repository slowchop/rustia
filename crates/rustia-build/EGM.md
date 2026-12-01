# rustia-build

## Overview

This host-side crate implements the Cargo build step for gameplay callbacks and ordinary chunks. It reads package metadata, captures the entry, declared computed targets and their static dependencies, and emits Rust and versioned bytecode images in Cargo's output directory. [Parent map](../EGM.md)

## Interface

- [Cargo.toml](Cargo.toml) declares the build helper and optional native developer worker.
- [Build entry](src/lib.rs) provides `from_manifest()` for the application's build script.
- [Source map](src/EGM.md) describes input validation, code generation and developer compilation.

## Invariants

Source and graph fingerprints, matching fallback bytecode and linked callbacks come from the same frozen inputs. Source text is omitted from the bundle. Gameplay links admitted numeric callbacks. Chunk mode links complete generated bodies and keeps unsupported bodies in bytecode. Strict chunk mode requires generated Rust for every body in the static graph, including unused closures. The chosen bundle root encloses every imported file.

## Side effects

The build step reads the consumer's Cargo manifest and reachable Luau modules, writes only to the supplied Cargo output directory, and tells Cargo which paths to watch. Its build-only `rustia-aot-inventory.json` lists every emitted body and instruction alongside the range eligible for linked execution. The optional developer worker has its own scratch directory.

## Verification

Run `cargo test --locked -p rustia-build`. See the standalone consumer in [demos/gameplay-aot](../../demos/gameplay-aot).
