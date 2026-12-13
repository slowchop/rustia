# Gameplay host

[chunk_main.rs](chunk_main.rs) runs the strict round bundle, exercises its returned function and checks result arity. Its differential test runs the same installed code with generated execution enabled and disabled.

[modules_main.rs](modules_main.rs) selects a different declared module in two VMs and checks runtime-source calls into packaged code, cached exports, yielding, cancelled owners, cycles and failed-import retry. A fresh evidence window observes the suspended importer and module resuming.

The `aot-evidence` controls in [tests.rs](tests.rs) check engine entries for both the counter and the real host-calling combat tick. The stock two-VM regression verifies independent scores, enemy health, host damage events and native helper entries from the same shipped combat bundle.

[main.rs](main.rs) selects a stock hit or the two-match development loop. [game.rs](game.rs) instantiates the bundle, owns the enemy and registers its damage operation. [developer.rs](developer.rs) polls compiler replies and activates each accepted artifact with its own edit token. [native.rs](native.rs) verifies the revision and source receipt before calling the locally built library. [tests.rs](tests.rs) checks host writes and native entry counts. [dev_tests.rs](dev_tests.rs) covers failed and superseded builds, receipt mismatches and compiler teardown. [Game map](../EGM.md)

[data_tests.rs](data_tests.rs) compares strict generated table reads, writes, callbacks, iterator yield boundaries, constructor resumption and read-only errors with the same program running in the interpreter.

[offline_main.rs](offline_main.rs) interleaves two matches in separate VMs, registers host damage, retains the advance closure and checks compiled execution on each tick.

[player_main.rs](player_main.rs) runs [the installed player-edit example](player.rs). It changes only one mount's filesystem overrides, checks the original suspended swing and stock AOT VM, and observes native promotion, stale reply rejection and code-budget release.

The Windows x86-64 installed player stages the exact bytes from its trusted edit producer with `LiveAotMount::stage`. The producer writes the edited file in a fresh test directory. macOS and Linux stage from the confined directory scan. Both routes use the same revision and promotion checks.
