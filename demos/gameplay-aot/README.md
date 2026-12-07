# Shipped gameplay and native development reload

This Cargo game runs a Luau combat tick in two independent Rustia VMs. The tick imports a damage function, calls a Rust host operation to remove health from an enemy, and keeps its score in a Luau closure. Cargo links eligible gameplay functions into the stock executable. A developer can also opt one match into interpreted edits and background native compilation.

## Run the stock game

From this directory:

```sh
cargo run --release --locked
```

The stock hit prints `stock score=10 enemy_hp=490 helper_calls=1`. The last field counts actual entries into the linked damage helper. Ship the executable from Cargo's release target directory. The Rust compiler runs on the build machine. The stock runtime dependency tree includes the Rustia interpreter and its Luau frontend. The native development worker and library loader are optional. Original Luau text is optional to distribute. Stock module setup and the combat tick use prebuilt bytecode, and the pure arithmetic damage helper executes as linked Rust. A second bundle demonstrates a stateful numeric closure that runs natively.

## Run a compiled chunk

The `round` bundle uses `mode = "strict-chunk"`. Cargo generates Rust for the initializer and all its nested functions. If a body contains an unsupported operation, the build reports its module, body and instruction. To permit an unsupported body to execute in the interpreter, use `mode = "chunk"`. Chunk bundles can list packaged imports in `moddable` when the host uses a staged live mount. Use `modules` to declare allowed computed imports.

```sh
cargo run --locked --release --bin rustia-chunk-example --features aot-evidence
```

The output is `round score=22 award=6 results=3`. The host calls `game_scripts::ROUND.run(&mut vm)?` and receives every return value, including the stored award function and a trailing nil. It calls that function after initialization and checks the execution report before printing the score. [Luau chunk](counter/round.luau) · [Rust host](src/chunk_main.rs)

## Edit one running match

Use a directory you control for the overrides. From this directory, start the native development example with:

```sh
mkdir -p mods
cargo run --locked --features native-dev -- mods
```

Each tick hits one enemy in each match. Both start from the shipped bundle. Only the second match checks `mods/damage.luau`. While the game is running, save this file there:

```lua
return function(base)
    return base * 2
end
```

The second match interprets the accepted edit on the next tick. Its developer worker runs the local rustc in the background and reports the active native revision when ready. The score stays in the same running closure. Each enemy has 500 hit points, and the host caps the score gained by the health actually removed. Defeated enemies respawn on the next tick so you can keep editing with the same score. Delete the override to restore stock damage with the current score. Use Ctrl-C to stop the game. Running `cargo run --locked -- mods` enables the same interpreted edits without starting the native developer worker.

## Wire this into your game

1. Use matching source revisions for the `rustia` runtime and the `rustia-build` build dependency. Enable `rustia/aot` in the runtime. This workflow is available from the source checkout. The published 0.2.0 interpreter preview predates it. [Cargo.toml](Cargo.toml)
2. Declare a bundle. The root is relative to your Cargo package. The entry and permitted replacements are relative to that root.

   ```toml
   [package.metadata.rustia.bundles.gameplay]
   root = "scripts"
   entry = "combat.luau"
   moddable = ["damage.luau"]
   ```

3. Call `rustia_build::from_manifest()` in `build.rs`. Put `rustia::bundles!(game_scripts);` in the app. The macro includes the build output as a module, and a declaration named `gameplay` exports `game_scripts::GAMEPLAY`. Cargo watches the build inputs. [Build script](build.rs)
4. Register the bundle with `RustiaBuilder::standard().aot_bundle(&GAMEPLAY)`. Instantiate `GAMEPLAY.mount(&mut vm, None)` for a stock match. Pass `Some(override_dir)` for a match that accepts declared replacement files. Hold the returned entry function and call it normally. The mutable state belongs to that VM. [Match and host operation](src/game.rs)
5. Call `mount.reload(&mut vm, "damage.luau")` at an idle point when the host observes a save or polls the path. A newly accepted edit returns a build token. A matching original file or a removed override selects stock code. An unchanged accepted file starts no new build. Replacement files must be regular files of at most 256 KiB. The host can report a rejected edit while keeping the previous revision active.
6. For native development, submit that token to `rustia_build::dev::DevCompiler`. Poll for completion between ticks, check the current token, validate the native artifact and activate its typed callable. Use a developer-controlled toolchain and private build directory. The standalone host owns dynamic library loading and keeps the library alive for every call. [Worker integration](src/developer.rs) · [Native host adapter](src/native.rs)

## Select packaged modules at runtime

List possible targets of a computed `require(path)` under `modules`. All keys are relative to the bundle root and end in `.luau`. Cargo follows direct relative literal imports in the entry and each listed module, including calls inside functions and conditional branches. It respects lexical shadowing. Calls through an alias of `require` use this same candidate list when the target is absent from the caller’s literal imports. The build neither runs the initializers nor scans the directory.

```toml
[package.metadata.rustia.bundles.zones]
root = "modules"
entry = "router/entry.luau"
mode = "strict-chunk"
modules = ["router/record.luau", "zones/north.luau", "zones/south.luau"]
```

Build each VM with `.aot_bundle(&ZONES)`, set its choice, then call `ZONES.run(&mut vm)`. From `router/entry.luau`, both `../zones/north` and `../zones/./north.luau` identify the same module. Its initializer runs on first use. Repeated imports in that installation share its result, including a table or closure. A fresh installation has its own cache. Unlisted computed targets pass to the host resolver configured before `.aot_bundle()`. With no host resolver, Rustia reports the missing request at its Luau call site. Editable V1 callbacks keep their direct bindings. [Two-VM example](src/modules_main.rs)

Run `cargo run --locked --bin rustia-modules-example --features aot-evidence` to verify two VMs choose different zones and execute the selected initializers as generated Rust.

## Fix a bundle build error

Cargo reports bundle errors while running the game's build script. If you spell `moddable` as `modable`, the error names the unknown key and lists the accepted bundle keys. Correct the key in the bundle's Cargo table. If `require("./missing")` fails with `module "missing.luau"`, check the path relative to the importing module and include the file under the declared bundle root. For malformed Luau, use the reported module and source span to locate the syntax error, then rerun `cargo build`.

## Coverage

To see why the current game qualifies for partial AOT, run `cargo test --locked --features aot-evidence`. The tests run the same shipped counter with generated execution enabled and disabled. They also exercise the host-calling combat tick and identify the body that ran in the interpreter. The build writes `rustia-aot-inventory.json` in Cargo's `OUT_DIR`, including bodies that were never called.

V1 links eligible arithmetic functions and bounded, single-capture numeric entries. Editable files are declared, directly imported one-argument helpers. A valid edit outside native coverage can keep running as bytecode. Undeclared files cannot replace modules through this mount. Guest tables, active stack frames and arbitrary module layouts require separate support. The mount accepts the unbranded Rustia VM and Luau table-construction semantics. Use the existing invocation API for branded host schemas. The VM uses the interpreter for calls that need its fuel, memory, instrumentation or collection behavior. Built-in compilation of player edits is tracked separately from the developer toolchain.

Stock execution has been checked on Arm64 macOS, x86-64 macOS under translation, and WASI Preview 1. The native developer handoff has been exercised on Arm64 macOS and x86-64 macOS under translation using the installed Rust compiler for the matching target. Mobile devices and consoles need their own target evidence.

To reproduce the two-match handoff and verify host effects and native entry counts:

```sh
cargo test --locked --features native-dev -- --nocapture
```

The combat test checks both matches at 30, then B at 50 using the interpreter and 70 through its rebuilt native helper. The same retained hit function also handles reverting to stock. Additional checks cover the compiler and invalidation cases. The repository's `node tools/check-gameplay-aot.js` check builds stock and edited releases from a disposable game source tree, removes it, and launches both packages with an empty tool search path. [V1 tracker](https://github.com/slowchop/rustia/issues/155)

## Ship the compiled match

Run the example from this Cargo project.

```sh
cargo run --locked --release --features aot-evidence --bin rustia-offline-match
```

For a standalone game, place your app beside a checkout named `rustia` at a revision with AOT support. Both Cargo dependencies below use that checkout. The published 0.2.0 preview predates this API.

`Cargo.toml`

```toml
[package]
name = "rules-game"
version = "0.1.0"
edition = "2021"

[dependencies]
rustia = { path = "../rustia/crates/rustia", features = ["aot"] }

[build-dependencies]
rustia-build = { path = "../rustia/crates/rustia-build" }

[package.metadata.rustia.bundles.game]
root = "scripts"
entry = "main.luau"
mode = "strict-chunk"
modules = ["ranked.luau", "casual.luau"]
```

`build.rs`

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    rustia_build::from_manifest()
}
```

`src/main.rs`

```rust
rustia::bundles!(game_scripts);

fn main() -> rustia::Result<()> {
    let bundle = &game_scripts::GAME;
    let mut vm = rustia::RustiaBuilder::standard().aot_bundle(bundle).build()?;
    vm.insert_global("rules_path", "./ranked")?;
    let values = bundle.run(&mut vm)?;
    assert_eq!(values[0].as_number(&vm)?, Some(6.0));
    Ok(())
}
```

Put `return require(rules_path)` in `scripts/main.luau`, `return 6` in `scripts/ranked.luau`, and `return 3` in `scripts/casual.luau`. Run `cargo run --release`. Cargo compiles the declared rule modules and the entry. The one-line macro includes the generated bundle, and the VM selects the ranked module when it runs. Ship the resulting binary for your target. Use the optional `aot-evidence` feature in tests to check which bodies executed.

The bundle contains the modules named in the manifest and their statically discovered dependencies. An unknown computed import goes to the host’s configured resolver or raises an error. Shipping editable Luau, installing a resolver for extra files and enabling reload are separate host choices. Runtime-supplied source uses the interpreter.

Each VM selects its rules module at runtime. The entry returns a stored closure that resumes a combat coroutine. Luau keeps the score. Rust applies damage to that match’s opponent. The host checks the selected initializers at startup and the generated advance, tick and damage bodies on both turns. The game’s sources are build inputs. A developer can distribute editable source separately.

From the repository root, run `node tools/check-gameplay-aot.js` to build the stock match, change the ranked damage multiplier from two to three and build again. The check deletes the game source tree and runs each delivered binary from an empty working directory with an empty tool search path. The ranked score changes from 14 to 21. Both casual matches finish at 7.

### Run the package on another target

Install the Rust target and its platform linker, then run the following commands from the repository root. The package directory must be new. The builder removes its temporary copy of the source and leaves a single executable per version.

```sh
node tools/package-offline-match.js wasm32-wasip1 ./match-wasi
node tools/run-offline-match.js wasi ./match-wasi
```

Use `native` for a desktop binary. For the browser, install the pinned dependencies in `tools/browser` and its Playwright browser, then use `chromium` in place of `wasi`. The browser runs the delivered WASI module offline with an empty environment and only output and exit services. The Node WASI host provides no preopened directories.

Every listed host returned the expected scores and damage. The dated receipt identifies the ten macOS, Wasm and mobile artifacts by SHA-256 and records their execution environments. The Ubuntu CI job records the outputs of its own two builds. [Execution receipt](../../design/offline-match-2026-12-01.json)

| Executed host | Game target | Verified |
| --- | --- | --- |
| Arm64 macOS | Native Arm64 | Stock and rebuilt binaries |
| Arm64 macOS | macOS x86-64 | Both binaries under translation |
| Ubuntu 24.04 on x86-64 | Linux x86-64 | Both binaries ran in [hosted release preflight](https://github.com/slowchop/rustia/actions/runs/46597489155/job/142470320210) |
| Node WASI Preview 1 and offline Chromium | Wasm32 WASI | Both modules |
| iOS 26.4.1 simulator | Arm64 iOS Simulator | Both installed app bundles |
| iPadOS 27.2.1 on a physical iPad | Arm64 iOS | Both installed app bundles ran with Wi-Fi off. [Device receipt](../../design/offline-match-ipados-2026-12-01.json) |
| Android 15 emulator, API 35 | Arm64 Android | Both installed APKs |

For iOS, package `aarch64-apple-ios-sim` and pass the booted simulator identifier and package directory to `python3 tools/run-ios-offline-match.py`. For Android, package `aarch64-linux-android` with the NDK linker, then pass the booted emulator serial and package directory to `python3 tools/run-android-offline-match.py`. The Android verifier uses SDK platform 35, Build Tools 35.0.0 and a JDK. Both verifiers uninstall their test apps.

On the physical iPad, a connection to the same address succeeded before and after the offline test. The OS reported no network route before, between and after the two games. The simulator run covered app launch and scores. Physical Android devices, macOS on Intel hardware, Windows and other browsers need their own execution receipts for this game. Console targets also need authorized SDK access, target integration and execution on authorized hardware before a support claim. [Offline package acceptance](https://github.com/slowchop/rustia/issues/173)
