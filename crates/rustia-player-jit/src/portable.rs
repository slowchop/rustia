//! Predecoded player code for targets without executable-memory allocation.
use crate::{
    lowering::{compile_program, lower_instruction, select_body},
    CompileError, CompileTarget,
};
use rustia::{
    GeneratedFrame, GeneratedInstruction, LiveActivation, LiveAotEdit, LiveAotMount, RuntimeStep,
    Rustia,
};
use rustia_vm::{Function, Instruction};
use std::{
    mem::size_of,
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
    body: Box<[PortableInstruction<GeneratedInstruction>]>,
}

struct PortableInstruction<T> {
    operands: T,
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
        let entries = Arc::new(AtomicUsize::new(0));
        let recorded = Arc::clone(&entries);
        let execute = move |frame: &mut GeneratedFrame<'_, '_, '_>, pc| {
            recorded.fetch_add(1, Ordering::Relaxed);
            run(&body, pc, |pc, operands| {
                frame
                    .execute_lowered_instruction(pc, operands)
                    .map(|step| match step {
                        RuntimeStep::Next => Step::Next,
                        RuntimeStep::Branch => Step::Branch,
                        RuntimeStep::Exit(exit) => Step::Exit(exit),
                    })
            })
            .unwrap_or_else(|| Err(frame.invalid_pc(pc)))
        };
        let activation = match target {
            CompileTarget::Export => mount.activate_generated(vm, &edit, execute),
            CompileTarget::Initializer => mount.activate_generated_initializer(vm, &edit, execute),
            CompileTarget::Prototype(index) => {
                mount.activate_generated_prototype(vm, &edit, index, execute)
            }
        }?;
        Ok((activation, PortableEntries(entries)))
    }
}

fn compile_body<T>(
    function: &Function,
    byte_limit: usize,
    mut decode: impl FnMut(Instruction, u64, usize) -> Result<T, CompileError>,
) -> Result<Box<[PortableInstruction<T>]>, CompileError> {
    let count = function.code.len();
    if count == 0 {
        return Err(CompileError::Unsupported);
    }
    let bytes = count.saturating_mul(size_of::<PortableInstruction<T>>());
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
            Ok(PortableInstruction {
                operands: decode(instruction, lowered.encoded, pc)?,
                branch_target: lowered.branch_target,
            })
        })
        .collect()
}

enum Step<T> {
    Next,
    Branch,
    Exit(T),
}

fn run<I, T, E>(
    body: &[PortableInstruction<I>],
    mut pc: usize,
    mut execute: impl FnMut(usize, &I) -> Result<Step<T>, E>,
) -> Option<Result<T, E>> {
    loop {
        let step = body.get(pc)?;
        match execute(pc, &step.operands) {
            Ok(Step::Next) => pc += 1,
            Ok(Step::Branch) => pc = step.branch_target?,
            Ok(Step::Exit(exit)) => return Some(Ok(exit)),
            Err(error) => return Some(Err(error)),
        }
    }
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
    use rustia_vm::vm::generated::{RuntimeGeneratedBody, RuntimeStep as EngineStep};

    let mut remaining = byte_limit;
    let mut compile = |function: &Function| -> Result<RuntimeGeneratedBody, CompileError> {
        let body = compile_body(function, remaining, |instruction, _, _| Ok(instruction))?;
        remaining -= std::mem::size_of_val(body.as_ref());
        Ok(Arc::new(move |frame, pc| {
            run(&body, pc, |pc, &instruction| {
                frame
                    .execute_lowered_instruction(pc, instruction)
                    .map(|step| match step {
                        EngineStep::Next => Step::Next,
                        EngineStep::Branch => Step::Branch,
                        EngineStep::Exit(exit) => Step::Exit(exit),
                    })
            })
            .unwrap_or_else(|| Err(frame.invalid_pc(pc)))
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
