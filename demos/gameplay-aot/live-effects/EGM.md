# Live attack fixture

[The entry](entry.luau) loads the current revision of an editable [attack](combat/attack.luau) during initialization and calls it when an action starts. The [downstream test](../tests/live_edit_effects.rs) checks damage and error reporting from the edited body. A second scenario parks a compiled attack in a coroutine, applies and promotes a replacement, and resumes the original revision. It verifies the exact damage events, the original error and the release of the old code after collection. [Demo map](../EGM.md)
