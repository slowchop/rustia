# Bundle build and developer compiler

## Overview

The [parent package](../EGM.md) exposes Cargo build integration and optional compilation on the native development machine.

## Interface

- [lib.rs](lib.rs) reads Cargo paths and coordinates one output file for all declared bundles.
- [manifest.rs](manifest.rs) validates typed bundle declarations, canonical module keys, exported Rust identifiers, and the gameplay, chunk and strict-chunk modes. Gameplay accepts directly bound editable helpers. Chunk mode accepts editable packaged imports for staged live mounts, including declared modules that load lazily.
- [generate.rs](generate.rs) freezes the entry and any explicitly declared computed-module candidates, follows direct relative literal imports throughout lexical scopes, passes frozen bytes to Rustia's compiler, and writes each bytecode image and native function.
- [inventory.rs](inventory.rs) writes `OUT_DIR/rustia-aot-inventory.json` for each successful build. Version 1 includes the VM opcode catalog, input and graph digests per bundle, each module's bytecode digest and mounted binding candidate, and the instructions of every emitted body. A null prototype identifies the chunk. Other prototype indexes match the bundled program. Array positions in `opcodes` are PCs. Values below `generated_prefix_len` are eligible for the linked callback if runtime admission succeeds. The remaining PCs are bytecode. General chunk bundles identify complete generated bodies by their full prefix length. For each omitted body, `unsupported` records every unlowered PC, opcode and reason. The bundle records its requested mode, declared computed-module keys and configuration-specific registry digest. This file records build coverage independently of runtime execution counts.
- [editable.rs](editable.rs) checks that each editable helper is captured by the returned callback and can be rebound on reload.
- [dev.rs](dev.rs) runs one native compiler per editable mount. A queue keeps the newest accepted revision for each module. Successful replies carry the edit token inside the artifact. [dev_tests.rs](dev_tests.rs) checks queue order and superseded revisions across two modules.
- [tests.rs](tests.rs) checks declaration errors, discovery, source omission, and bytecode behavior.
- [inventory_tests.rs](inventory_tests.rs) decodes the generated images and compares every reported body and PC, including unused closures, an unbound linked helper, changed PCs after an optimizing compiler pass, and complete generated table operations in uncalled dependency functions. The tests beside the [bundle generator](generate.rs) exercise mixed-body installation and strict diagnostics for an unsupported instruction operand in a nested function.

## Invariants

The compiler owns Luau parsing and dependency resolution. Cargo tracks reachable input files and each symlink used to reach them. Each lexical key is read once. Two distinct keys resolving to the same file produce a build error. Relative request spellings normalize at runtime. Static imports are eligible for replacement only when the entry's returned callback directly calls the captured alias. A source read is shared across graph analysis, fallback compilation and native lowering.

## Side effects

Cargo build output contains trusted generated files. Runtime edits do not enter that directory.

## Verification

Run `cargo test --locked -p rustia-build` and the gameplay AOT consumer.
