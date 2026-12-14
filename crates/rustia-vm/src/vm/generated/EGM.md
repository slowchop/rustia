# Generated frame operations

[Generated frames](../generated.rs) retain the VM register file, captures, values and fuel across generated Rust entries and guest calls.

[data.rs](data.rs) implements table allocation, indexed reads and writes, constructor appends, unary operators, concatenation and iterator steps. The original iterator window and branch target are saved across deferred calls. The generated step shares the VM's non-yieldable iterator boundary.

[library.rs](library.rs) provides statically selected standard-library operations on a generated frame.

[runtime.rs](runtime.rs) executes a bytecode step selected by runtime-compiled code. It uses the same frame operations and returns the next edge, a guest transfer, or an exit.

The runtime entry accepts packed native operands or predecoded portable bodies.
The portable loop follows the branch operand in each instruction and returns to
the caller only at a VM transfer, exit or error. Both paths checkpoint each
original instruction before dispatching the shared operation.
