# Live edit fixture

[combat.luau](combat.luau) imports [damage.luau](damage.luau), suspends a swing, then reports the result through the host's damage callback. The Cargo bundle declares only the helper editable. The [downstream test](../tests/live_reload.rs) mounts the generated bundle in two VMs and publishes a filesystem edit in one of them. [Demo map](../EGM.md)

[lazy.luau](lazy.luau) declares an editable chunk module that is required on the first action. Its [native initializer test](../tests/live_reload.rs) checks the generated path and require cache.
