# Browser player JIT example

[The main Wasm application](src/lib.rs) mounts a shipped gameplay bundle and runs allowed Luau edits in the VM immediately. The accepted edit owns the frozen source, revision token and opaque compiler request. Results can only be installed with that exact request. Its compiler emits a small Wasm module for the accepted exported function. Scalar multiplication uses an import-free leaf. Other admitted bodies use Wasm control flow and a scoped VM step import for instruction accounting, values and guest transfers. A continuation module splits large bodies into sections of at most 512 guest instructions. Its private dispatcher transfers between sections inside Wasm using the original VM program counter. Each generated module has an 8 MiB byte ceiling. [The browser harness](verify.html) instantiates the packaged application, sends the helper module to a worker for compilation and installs the exact export through the live mount. The VM owns the score and effect callback.

[The shared verification](verify.mjs) exercises two game instances. It checks interpreter execution immediately after a save, rejection of superseded, crossed and forged results, native Wasm entry for the current helper, unchanged score ownership and interpreter execution after a real browser Content Security Policy denial of worker creation. Callback IDs belong to the Wasm host and are released when their Rust owner drops. The fixture also exercises branches and backedges across sections of a large body, a generated numeric loop, a protected guest call, an error after an observable effect and a loop stopped by VM fuel. The step import borrows a VM frame only while the Wasm export runs synchronously. Whole-program browser coverage and deployment policy qualification are tracked in Rustia #237.

Build and stage browser files from this directory with an external Cargo target directory and wasm-bindgen CLI 0.2.125.

```sh
cargo build --locked --lib --target wasm32-unknown-unknown
wasm-bindgen --target web --out-name player --out-dir "$BROWSER_OUTPUT" \
  "$CARGO_TARGET_DIR/wasm32-unknown-unknown/debug/rustia_browser_player_example.wasm"
cp verify.html verify.mjs "$BROWSER_OUTPUT/"
```

Serve the staged directory with a local static server and open `verify.html`. Wait for the page to report a pass. [Gameplay demo map](../EGM.md)

[The lazy bundle](scripts/lazy.luau) loads the edited helper on its first hit. An accepted edit can prepare a separate initializer or selected prototype request. Each request keeps its target, its exact revision and its own entry count. The fixture checks first-load execution, early and late rejection, crossed requests and two compiled bodies sharing the same captured value.
