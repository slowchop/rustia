# Generated chunk operation lowerers

[The chunk emitter](../generated_chunk.rs) compiles a frozen bytecode body into Rust control flow and records unsupported instructions.

[data.rs](data.rs) emits typed table, unary, concatenation and iterator operations. Generated iterator branches distinguish an available result, an exhausted iterator and a suspended call.

[library.rs](library.rs) selects the corresponding generated operation for specialized library instructions.
