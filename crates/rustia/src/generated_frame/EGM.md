# Cargo-generated library calls

[library.rs](library.rs) supplies the closed list of specialized library calls used by the [generated frame](../generated_frame.rs). Each builtin accepts register indices and returns a facade result. The underlying VM retains ownership of guest values and error payloads.

Runtime compilers look up the same generated library entries by the pinned bytecode opcode tag using [library.rs](library.rs).
