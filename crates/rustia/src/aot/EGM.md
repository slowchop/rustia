# Staged AOT reload

[LiveAotMount](live.rs) starts from the shipped bundle. It stages exact bytes for declared editable paths and publishes a fresh cohort through the VM installation transaction. A clone of an older entry retains the cohort it started with. The new cohort resolves imports through the candidate module set and checks initializer shape before installation. Game state kept by a host callback is shared across revisions. Compiler inputs hold their frozen bytes and a mount revision identity. Activation resolves the completed import in the active cohort and rejects stale or duplicate replies. A mount charges pending sources and live edited resolver programs against its retention limit. It holds weak references to retired views so the VM can reclaim them when old closures and coroutines disappear. [Facade map](../EGM.md)

[ModDirectory](mod_dir.rs) implements Linux and macOS whole-path directory-handle lookup for explicitly granted packaged module paths. The mount checks roots in priority order and stages the exact bytes it reads. Lookup rejects redirected entries and bounds reads on the opened file.

The scalar callback and generated-body adapters share the active-revision and completed-import checks. A generated initializer can be attached to the active resolver program before its next uncached load. The mount rejects cached modules, in-progress loads and stale replies. Retention is reserved before allocating the generated entry table. The generated-body adapter uses the same [frame ABI](../generated_frame.rs) as build-generated code, including VM-owned errors and continuations.

Run `cargo test --locked -p rustia --features aot --lib live_mount_` to verify a helper-only edit, VM ownership, and rejection of an effectful importer.
