# Cargo-generated library calls

[library.rs](library.rs) supplies the closed list of specialized library calls used by the [generated frame](../generated_frame.rs). Each builtin accepts register indices and returns a facade result. The underlying VM retains ownership of guest values and error payloads.
