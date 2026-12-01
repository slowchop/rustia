# Offline match

The [entry](entry.luau) loads [combat](combat.luau) and one host-selected rules module, [ranked](ranked.luau) or [casual](casual.luau). Its retained advance closure resumes the match coroutine. The score lives in Luau and the opponent’s health lives in the Rust host. The [Cargo game](../EGM.md) declares both computed targets.
