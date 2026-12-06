//! Predecoded player code for targets without executable-memory allocation.
use crate::{
    lowering::{compile_program, lower_instruction, trace_body},
    CompileError,
};
use rustia::{
    GeneratedExit, GeneratedFrame, GeneratedInstruction, GeneratedResult, LiveActivation,
    LiveAotEdit, LiveAotMount, RuntimeStep, Rustia,
};
use std::{
    mem::size_of,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

/// Portable code for the returned function of one frozen player edit.
///
/// The host can compile it away from the VM and offer the result at an idle
/// boundary. The mount still owns revision validation and fallback.
pub struct PortableEdit {
    edit: LiveAotEdit,
    body: Box<[PortableInstruction]>,
}

struct PortableInstruction {
    operands: GeneratedInstruction,
    branch_target: Option<usize>,
}

/// Counts entries to an installed portable body, including continuation entries.
///
/// The counter records portable execution separately from the VM's aggregate
/// runtime-generated entry count. Holding it does not retain compiled code.
pub struct PortableEntries(Arc<AtomicUsize>);

impl PortableEntries {
    pub fn count(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

impl PortableEdit {
    /// Compile a frozen edit under a per-body limit on retained instruction bytes.
    pub fn compile(edit: LiveAotEdit, byte_limit: usize) -> Result<Self, CompileError> {
        let (chunk, program) = compile_program(edit.source())?;
        let function = trace_body(&chunk, &program)?;
        let count = function.code.len();
        if count == 0 {
            return Err(CompileError::Unsupported);
        }
        let bytes = count.saturating_mul(size_of::<PortableInstruction>());
        if bytes > byte_limit {
            return Err(CompileError::PortableLimit {
                bytes,
                limit: byte_limit,
            });
        }
        let body = function
            .code
            .iter()
            .copied()
            .enumerate()
            .map(|(pc, instruction)| {
                let lowered = lower_instruction(instruction, pc, count)?;
                let operands = GeneratedInstruction::decode(lowered.encoded).ok_or(
                    CompileError::UnsupportedInstruction {
                        pc,
                        opcode: instruction.op,
                    },
                )?;
                Ok(PortableInstruction {
                    operands,
                    branch_target: lowered.branch_target,
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { edit, body })
    }

    /// Offer the result to the exact mount and revision from which it compiled.
    pub fn activate(
        self,
        vm: &mut Rustia,
        mount: &mut LiveAotMount,
    ) -> rustia::Result<(LiveActivation, PortableEntries)> {
        let Self { edit, body } = self;
        let entries = Arc::new(AtomicUsize::new(0));
        let recorded = Arc::clone(&entries);
        let activation = mount.activate_generated(vm, &edit, move |frame, pc| {
            recorded.fetch_add(1, Ordering::Relaxed);
            run(&body, frame, pc)
        })?;
        Ok((activation, PortableEntries(entries)))
    }
}

fn run(
    body: &[PortableInstruction],
    frame: &mut GeneratedFrame<'_, '_, '_>,
    mut pc: usize,
) -> GeneratedResult<GeneratedExit> {
    loop {
        let step = body.get(pc).ok_or_else(|| frame.invalid_pc(pc))?;
        match frame.execute_lowered_instruction(pc, &step.operands)? {
            RuntimeStep::Next => pc += 1,
            RuntimeStep::Branch => pc = step.branch_target.ok_or_else(|| frame.invalid_pc(pc))?,
            RuntimeStep::Exit(exit) => return Ok(exit),
        }
    }
}
