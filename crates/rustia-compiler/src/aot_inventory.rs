//! Enumerate the executable bodies supplied to a backend after frontend lowering.

use rustia_vm::{Function, Program};

/// Visit the chunk initializer (`None`) and every indexed prototype, including
/// functions that never get called. An instruction's position in `Function::code`
/// is its PC in the supplied program, after any selected optimizations.
pub fn bodies(program: &Program) -> impl Iterator<Item = (Option<usize>, &Function)> {
    std::iter::once((None, &program.main)).chain(
        program
            .functions
            .iter()
            .enumerate()
            .map(|(i, body)| (Some(i), body)),
    )
}
