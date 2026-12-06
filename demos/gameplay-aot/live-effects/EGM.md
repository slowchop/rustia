# Live attack fixture

[The entry](entry.luau) loads the current revision of an editable [attack](combat/attack.luau) during initialization and calls it when an action starts. The [downstream test](../tests/live_edit_effects.rs) checks damage and error reporting from one invocation of the edited body. [Demo map](../EGM.md)
