# Conformance Source

## Overview

[lib.rs](./lib.rs) reads the manifest/reference catalog, validates fixture metadata, runs all or selected fixtures, and returns reports. [main.rs](./main.rs) exposes full-run, case-selection, and pending-list commands.

## Interface

- [aot_coverage.rs](aot_coverage.rs) compares the same fixture in independent interpreter-only and AOT-enabled VMs. It inventories initializer and prototype instructions with their post-lowering PCs, records the harness prelude separately from packaged fixtures and runtime-supplied code, and includes the manifest's exact expectations in the input digest.
- `run_repository` returns fixture and oracle-status counts.
- `run_repository_with_experimental_o2` runs fixtures with explicit compiler rewrite options.
- `run_repository_case` runs a unique fixture selector; `list_repository_pending` returns pending cases.
- `bundled_repository` and `repository_from_crate_manifest` locate the included corpus.

## Invariants

- An empty manifest is rejected.
- A case selector must match exactly one ID or source path.
- Oracle status and cross-references are taken from the repository manifest/catalog, not inferred from a pass count.

- [error_phases.rs](error_phases.rs) validates the [expected error phases](../../../conformance/compiled-error-phases.tsv) against every Luau manifest error and checks the compiler outcome for both AOT reports.
- [compiled_corpus.rs](compiled_corpus.rs) freezes the frontend Programs, uses the Cargo bundle emitter for every initializer and prototype, and checks a linked shard against a fresh interpreter. [Detail](compiled_corpus/EGM.md)
- [emit_corpus.rs](emit_corpus.rs) writes a partition's Rust and program images to a caller-selected output directory. The [driver](../../../tools/check-compiled-corpus.py) compiles each shard against the matching conformance crate.

## Side Effects

The library reads manifests, catalogs, and fixture source from disk and executes guest programs. The binary prints to stdout/stderr; its runner thread uses a 128 MiB stack.

## Verification

From the repository root, run `cargo test --locked -p rustia-conformance`.

The native coroutine-depth test runs the 200-entry boundary on a dedicated large-stack thread, including debug builds.
