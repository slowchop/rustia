//! Predecoded player code for targets without executable-memory allocation.
use crate::{
    lowering::{compile_program, lower_instruction, select_body},
    CompileError, CompileTarget,
};
use rustia::{
    GeneratedFrame, GeneratedInstruction, LiveActivation, LiveAotEdit, LiveAotMount, Rustia,
};
use rustia_vm::{Function, Instruction};
use std::{
    mem::{size_of, size_of_val},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

/// Portable code for one body of a frozen player edit.
///
/// The host can compile it away from the VM and offer the result at an idle
/// boundary. The mount still owns revision validation and fallback.
pub struct PortableEdit {
    edit: LiveAotEdit,
    target: CompileTarget,
    body: Box<[GeneratedInstruction]>,
}

struct PortableStatistics {
    entries: AtomicUsize,
    retained_instruction_bytes: AtomicUsize,
}

struct ActivePortableBody {
    instructions: Box<[GeneratedInstruction]>,
    statistics: Arc<PortableStatistics>,
}

impl ActivePortableBody {
    fn enter(&self) -> &[GeneratedInstruction] {
        self.statistics.entries.fetch_add(1, Ordering::Relaxed);
        &self.instructions
    }
}

impl Drop for ActivePortableBody {
    fn drop(&mut self) {
        drop(std::mem::take(&mut self.instructions));
        self.statistics
            .retained_instruction_bytes
            .store(0, Ordering::Release);
    }
}

/// Observes an installed portable body without retaining its instructions.
pub struct PortableEntries(Arc<PortableStatistics>);

impl PortableEntries {
    /// Count entries to the body, including entries after a continuation.
    pub fn count(&self) -> usize {
        self.0.entries.load(Ordering::Relaxed)
    }

    /// Bytes in this body's retained instruction array, including branch targets in their operand words.
    ///
    /// This measures the same payload as the compile byte limit. Allocator
    /// overhead, VM state and executable pages are outside the count. A stale
    /// or ineligible activation returns zero. A live body remains counted while
    /// any active or suspended call retains it.
    pub fn retained_instruction_bytes(&self) -> usize {
        self.0.retained_instruction_bytes.load(Ordering::Acquire)
    }
}

impl PortableEdit {
    /// Compile the exported function under a per-body instruction byte limit.
    pub fn compile(edit: LiveAotEdit, byte_limit: usize) -> Result<Self, CompileError> {
        Self::compile_target(edit, CompileTarget::Export, byte_limit)
    }

    /// Compile the requested body of this frozen edit under the byte limit.
    pub fn compile_target(
        edit: LiveAotEdit,
        target: CompileTarget,
        byte_limit: usize,
    ) -> Result<Self, CompileError> {
        let (chunk, program) = compile_program(edit.source())?;
        let function = select_body(&chunk, &program, target)?;
        let body = compile_body(function, byte_limit, |instruction, encoded, pc| {
            GeneratedInstruction::decode(encoded).ok_or(CompileError::UnsupportedInstruction {
                pc,
                opcode: instruction.op,
            })
        })?;
        Ok(Self { edit, target, body })
    }

    /// Offer the result to the exact mount and revision from which it compiled.
    pub fn activate(
        self,
        vm: &mut Rustia,
        mount: &mut LiveAotMount,
    ) -> rustia::Result<(LiveActivation, PortableEntries)> {
        let Self { edit, target, body } = self;
        let statistics = Arc::new(PortableStatistics {
            entries: AtomicUsize::new(0),
            retained_instruction_bytes: AtomicUsize::new(size_of_val(body.as_ref())),
        });
        let active = ActivePortableBody {
            instructions: body,
            statistics: Arc::clone(&statistics),
        };
        let execute = move |frame: &mut GeneratedFrame<'_, '_, '_>, pc| {
            frame.execute_lowered_body(pc, active.enter())
        };
        let activation = match target {
            CompileTarget::Export => mount.activate_generated(vm, &edit, execute),
            CompileTarget::Initializer => mount.activate_generated_initializer(vm, &edit, execute),
            CompileTarget::Prototype(index) => {
                mount.activate_generated_prototype(vm, &edit, index, execute)
            }
        }?;
        Ok((activation, PortableEntries(statistics)))
    }
}

fn compile_body<T>(
    function: &Function,
    byte_limit: usize,
    mut decode: impl FnMut(Instruction, u64, usize) -> Result<T, CompileError>,
) -> Result<Box<[T]>, CompileError> {
    let count = function.code.len();
    if count == 0 {
        return Err(CompileError::Unsupported);
    }
    let bytes = count.saturating_mul(size_of::<T>());
    if bytes > byte_limit {
        return Err(CompileError::PortableLimit {
            bytes,
            limit: byte_limit,
        });
    }
    function
        .code
        .iter()
        .copied()
        .enumerate()
        .map(|(pc, instruction)| {
            let lowered = lower_instruction(instruction, pc, count)?;
            decode(instruction, lowered.encoded, pc)
        })
        .collect()
}

#[cfg(all(
    test,
    any(
        all(
            any(target_arch = "aarch64", target_arch = "x86_64"),
            any(target_os = "linux", target_os = "macos")
        ),
        all(target_arch = "aarch64", any(target_os = "android", target_os = "ios")),
        all(
            any(target_arch = "aarch64", target_arch = "x86_64"),
            target_os = "windows"
        )
    )
))]
pub(crate) fn compile_program_bodies(
    program: rustia_vm::Program,
    byte_limit: usize,
) -> Result<rustia_vm::Program, CompileError> {
    use rustia_vm::vm::generated::RuntimeGeneratedBody;

    let mut remaining = byte_limit;
    let mut compile = |function: &Function| -> Result<RuntimeGeneratedBody, CompileError> {
        let body = compile_body(function, remaining, |instruction, _, _| Ok(instruction))?;
        remaining -= std::mem::size_of_val(body.as_ref());
        Ok(Arc::new(move |frame, pc| {
            frame.execute_lowered_body(pc, |pc| body.get(pc).copied())
        }))
    };
    let main = compile(&program.main)?;
    let functions = program
        .functions
        .iter()
        .map(|function| compile(function).map(Some))
        .collect::<Result<Vec<_>, _>>()?;
    program
        .with_runtime_generated_bodies(Some(main), functions)
        .map_err(|error| CompileError::Backend(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_share_the_compact_instruction_budget() {
        let (chunk, program) =
            compile_program(b"return function(n) while n > 0 do n -= 1 end return n end").unwrap();
        let function = select_body(&chunk, &program, CompileTarget::Export).unwrap();
        let count = function.code.len();
        assert!(function.code.iter().copied().enumerate().any(|(pc, ins)| {
            lower_instruction(ins, pc, count)
                .unwrap()
                .branch_target
                .is_some()
        }));

        let bytes = count * size_of::<Instruction>();
        let decode = |_, encoded, _| Ok(GeneratedInstruction::decode(encoded).unwrap());
        let instructions = compile_body(function, bytes, decode).unwrap();
        assert_eq!(size_of_val(instructions.as_ref()), bytes);
        assert!(matches!(
            compile_body(function, bytes - 1, decode),
            Err(CompileError::PortableLimit { bytes: actual, limit })
                if actual == bytes && limit == bytes - 1
        ));
    }
}
