# Bundle build and developer compiler

## Overview

The [parent package](../EGM.md) exposes Cargo build integration and optional compilation on the native development machine.

## Interface

- [lib.rs](lib.rs) reads Cargo paths and coordinates one output file for all declared bundles.
- [manifest.rs](manifest.rs) validates typed bundle declarations, canonical module keys, and exported Rust identifiers.
- [generate.rs](generate.rs) discovers reachable static imports, passes frozen bytes to Rustia's compiler, and writes each bytecode image and native function.
- [editable.rs](editable.rs) checks that each editable helper is captured by the returned callback and can be rebound on reload.
- [dev.rs](dev.rs) runs one native compiler per editable mount. A queue keeps the newest accepted revision for each module. Successful replies carry the edit token inside the artifact. [dev_tests.rs](dev_tests.rs) checks queue order and superseded revisions across two modules.
- [tests.rs](tests.rs) checks declaration errors, discovery, source omission, and bytecode behavior.

## Invariants

The compiler owns Luau parsing and dependency resolution. Cargo tracks reachable input files and each symlink used to reach them. Static imports are eligible for replacement only when the entry's returned callback directly calls the captured alias. A source read is shared across graph analysis, fallback compilation and native lowering.

## Side effects

Cargo build output contains trusted generated files. Runtime edits do not enter that directory.

## Verification

Run `cargo test --locked -p rustia-build` and the gameplay AOT consumer.
