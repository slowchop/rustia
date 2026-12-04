# Desktop player JIT

The [scalar backend](src/scalar.rs) accepts only a Luau module that returns a one-argument function multiplying its argument by a numeric literal. It emits a host-C-ABI machine-code leaf and returns a safe Rust owner. Other source stays interpreted.

The callable and the finalized Cranelift owner travel together. Code memory can be released only through the owner's final drop. The callable exposes no function pointer, mutable compilation state, guest pointers or host callbacks. The root lint exception applies only to the ABI conversion and explicit executable release in the scalar module.

Run `cargo test --locked -p rustia-player-jit` on a native host. The tests hold a callable across retirement and count the release of an unpublished result. The gameplay demo's `player-jit` test compiles a real accepted edit in the background and counts actual native entry.
