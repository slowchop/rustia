# Desktop player JIT

The [scalar backend](src/scalar.rs) accepts only a Luau module that returns a one-argument function multiplying its argument by a numeric literal. It emits a host-C-ABI machine-code leaf and returns a safe Rust owner. Other source stays interpreted. The current backend builds for Arm64 and x86-64 on macOS and Linux. The pinned Windows memory provider requests a writable and executable mapping during setup. Windows needs an independently reviewed allocator before enabling this backend there.

The callable and the finalized Cranelift owner travel together. Code memory can be released only through the owner's final drop. The callable exposes no function pointer, mutable compilation state, guest pointers or host callbacks. The root lint exception applies only to the ABI conversion and explicit executable release in the scalar module.

[PlayerCompiler](src/worker.rs) holds one active compilation or completed reply and queues mount IDs in order. The host supplies the current frozen input when its mount is dispatched. Unregistering a mount discards its obsolete reply. The scheduler bounds input bytes separately from executable mappings. Because the pinned scalar backend emits a single blob without relocations, it reserves the page-rounded size before mapping, and drops the charge after freeing the allocation.

Run `cargo test --locked -p rustia-player-jit` on a native host. The tests hold a callable across retirement and count the release of an unpublished result. The gameplay demo's `player-jit` test compiles a real accepted edit in the background and counts actual native entry.
