# demos

## Overview

Standalone Cargo consumers for browser embedding and gameplay bundles.

## Interface

- [gameplay-aot](./gameplay-aot/EGM.md) builds a source-free game and exercises developer-side native reload.
- [live-wasm](./live-wasm/EGM.md) contains the bare-Wasm standard-preset page and runner.
- [web-live](./web-live/EGM.md) contains the wasm-bindgen application, live services recipe, and seeded native/WebKit race demo.

## Invariants

- The demo packages are outside root Cargo workspace membership and remain unpublished.
- The JavaScript-services recipe is correctness-only; local timing remains prohibited.

## Side Effects

- Serving the demo opens a local HTTP endpoint; building produces a Wasm artifact.

## Verification

Run from repository root: follow the child maps for their locked builds. The pinned WebKit CI job builds and executes the JavaScript-services recipe.
