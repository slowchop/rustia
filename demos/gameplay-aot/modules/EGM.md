# Declared module fixtures

[The Cargo game](../EGM.md) declares two bundles rooted here. [The router](router/entry.luau) combines a static side-effecting import with a zone chosen by the host. The north [zone](zones/north.luau) loads [its bonus](zones/north_bonus.luau) only from inside a function and conditional branch. The bonus and [south zone](zones/south.luau) import the shared [scale](scale.luau). The south zone also requests scale through an alias of `require` with an equivalent path. Scale counts its initializations so that a second evaluation changes the expected score. The [side-effecting initializer](router/record.luau) returns zero results.

[The import callback](import.luau) can load [state.luau](state.luau) or invoke a host-supplied module that calls back into the packaged registry. The package tests exercise a yielding initializer, concurrent ownership, cycle recovery and cached table and closure identity. [Host and tests](../src/modules_main.rs)

A fresh evidence window around coroutine resume proves reentry into the suspended module initializer and its caller. Closing the previous owner releases its loading claim. A separate control distinguishes both interpreted host-source entries from the packaged calls they make.
