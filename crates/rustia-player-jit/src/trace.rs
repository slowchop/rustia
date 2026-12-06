//! Lower edited functions with native control flow and VM-managed operations.
use crate::{
    lowering::{compile_program, lower_instruction, trace_body},
    native::{
        compile_continuation, CodeBudget, ContinuationInstruction, NativeContinuation, StepControl,
    },
    scalar::compile_with_budget,
    CompileError, NativeScalar,
};
use rustia::{GeneratedExit, GeneratedFrame, GeneratedResult};
use rustia_compiler::source_bundle::reload_initializer_shape;
use rustia_parser::Chunk;
#[cfg(test)]
use rustia_vm::vm::generated::RuntimeStep as EngineStep;
#[cfg(test)]
use rustia_vm::Opcode;
use rustia_vm::{Function, Instruction, Program};
use std::{collections::BTreeMap, sync::Arc};

const SEGMENT_INSTRUCTIONS: usize = 512;

/// Native code selected for one edited module's exported function.
pub enum NativeCode {
    /// A single numeric operation with no calls into the VM.
    Scalar(Box<NativeScalar>),
    /// A function with VM-managed calls and continuation boundaries.
    Trace(NativeTrace),
    /// A module chunk to install before the first require.
    Initializer(NativeTrace),
    /// One bytecode prototype within an edited module.
    Prototype { index: u32, body: NativeTrace },
}

/// Owns the executable body that drives the VM frame and its call exits.
pub struct NativeTrace {
    segments: Vec<NativeSegment>,
    instructions: usize,
}

struct NativeSegment {
    entry: NativeContinuation,
    external_branches: BTreeMap<usize, usize>,
}

impl NativeTrace {
    /// Execute from the VM's current continuation PC. The VM dispatches calls
    /// and installs their results before re-entering this body at the next PC.
    pub fn execute(
        &self,
        frame: &mut GeneratedFrame<'_, '_, '_>,
        pc: usize,
    ) -> GeneratedResult<GeneratedExit> {
        self.execute_with(pc, |pc, encoded| {
            frame
                .execute_runtime_instruction(pc, encoded)
                .map(|step| match step {
                    rustia::RuntimeStep::Next => Step::Next,
                    rustia::RuntimeStep::Branch => Step::Branch,
                    rustia::RuntimeStep::Exit(exit) => Step::Exit(exit),
                })
        })
        .unwrap_or_else(|| Err(frame.invalid_pc(pc)))
    }

    #[cfg(test)]
    fn execute_engine(
        &self,
        frame: &mut rustia_vm::GeneratedFrame<'_, '_>,
        pc: usize,
    ) -> rustia_vm::Result<rustia_vm::GeneratedExit> {
        self.execute_with(pc, |pc, encoded| {
            frame
                .execute_runtime_instruction(pc, encoded)
                .map(|step| match step {
                    EngineStep::Next => Step::Next,
                    EngineStep::Branch => Step::Branch,
                    EngineStep::Exit(exit) => Step::Exit(exit),
                })
        })
        .unwrap_or_else(|| Err(frame.invalid_pc(pc)))
    }

    fn execute_with<T, E>(
        &self,
        mut pc: usize,
        mut instruction: impl FnMut(usize, u64) -> Result<Step<T>, E>,
    ) -> Option<Result<T, E>> {
        while pc < self.instructions {
            let segment_index = pc / SEGMENT_INSTRUCTIONS;
            let segment_start = segment_index * SEGMENT_INSTRUCTIONS;
            let segment = &self.segments[segment_index];
            let mut exit = None;
            let mut transfer = None;
            segment.entry.call(pc - segment_start, |local_pc, encoded| {
                let global_pc = segment_start + local_pc as usize;
                match instruction(global_pc, encoded) {
                    Ok(Step::Next) if local_pc as usize + 1 == SEGMENT_INSTRUCTIONS => {
                        transfer = Some(global_pc + 1);
                        StepControl::Stop
                    }
                    Ok(Step::Next) => StepControl::Next,
                    Ok(Step::Branch) => match segment.external_branches.get(&global_pc) {
                        Some(&target) => {
                            transfer = Some(target);
                            StepControl::Stop
                        }
                        None => StepControl::Branch,
                    },
                    Ok(Step::Exit(result)) => {
                        exit = Some(Ok(result));
                        StepControl::Stop
                    }
                    Err(error) => {
                        exit = Some(Err(error));
                        StepControl::Stop
                    }
                }
            });
            let Some(target) = transfer else {
                return exit;
            };
            pc = target;
        }
        None
    }
}

enum Step<T> {
    Next,
    Branch,
    Exit(T),
}

#[cfg(test)]
pub(crate) fn compile_program_bodies(
    program: Program,
    code_limit: usize,
) -> Result<Program, CompileError> {
    use rustia_vm::vm::generated::RuntimeGeneratedBody;

    let budget = Arc::new(CodeBudget::new(code_limit));
    let compile = |function: &Function| -> Result<RuntimeGeneratedBody, CompileError> {
        let body = compile_body(function, Arc::clone(&budget))?;
        Ok(Arc::new(move |frame, pc| body.execute_engine(frame, pc)))
    };
    let main = compile(&program.main)?;
    let functions = program
        .functions
        .iter()
        .map(|function| compile(function).map(Some))
        .collect::<Result<Vec<_>, _>>()?;
    program
        .with_runtime_generated_bodies(Some(main), functions)
        .map_err(|e| CompileError::Backend(e.to_string()))
}

pub(crate) fn compile(source: &[u8], budget: Arc<CodeBudget>) -> Result<NativeCode, CompileError> {
    match compile_with_budget(source, Arc::clone(&budget)) {
        Ok(scalar) => Ok(NativeCode::Scalar(Box::new(scalar))),
        Err(CompileError::Unsupported) => compile_trace(source, budget).map(NativeCode::Trace),
        Err(error) => Err(error),
    }
}

fn compile_trace(source: &[u8], budget: Arc<CodeBudget>) -> Result<NativeTrace, CompileError> {
    let (chunk, program) = compile_program(source)?;
    compile_body(trace_body(&chunk, &program)?, budget)
}

pub(crate) fn compile_initializer(
    source: &[u8],
    budget: Arc<CodeBudget>,
) -> Result<NativeCode, CompileError> {
    let (chunk, program) = compile_program(source)?;
    compile_body(initializer_body(&chunk, &program)?, budget).map(NativeCode::Initializer)
}

pub(crate) fn compile_prototype(
    source: &[u8],
    budget: Arc<CodeBudget>,
    index: u32,
) -> Result<NativeCode, CompileError> {
    let (chunk, program) = compile_program(source)?;
    if !reload_initializer_shape(&chunk, &program) {
        return Err(CompileError::Unsupported);
    }
    let function = program
        .functions
        .get(index as usize)
        .ok_or(CompileError::Unsupported)?;
    let body = compile_body(function, budget)?;
    Ok(NativeCode::Prototype { index, body })
}

fn initializer_body<'a>(chunk: &Chunk, program: &'a Program) -> Result<&'a Function, CompileError> {
    if !reload_initializer_shape(chunk, program) {
        return Err(CompileError::Unsupported);
    }
    Ok(&program.main)
}

fn compile_body(function: &Function, budget: Arc<CodeBudget>) -> Result<NativeTrace, CompileError> {
    let instructions = function.code.len();
    if instructions == 0 {
        return Err(CompileError::Unsupported);
    }
    let segments = function
        .code
        .chunks(SEGMENT_INSTRUCTIONS)
        .enumerate()
        .map(|(index, chunk)| {
            compile_segment(
                chunk,
                index * SEGMENT_INSTRUCTIONS,
                instructions,
                Arc::clone(&budget),
            )
        })
        .collect::<Result<_, _>>()?;
    Ok(NativeTrace {
        segments,
        instructions,
    })
}

fn compile_segment(
    chunk: &[Instruction],
    start: usize,
    body_len: usize,
    budget: Arc<CodeBudget>,
) -> Result<NativeSegment, CompileError> {
    let mut external_branches = BTreeMap::new();
    let instructions: Vec<_> = chunk
        .iter()
        .copied()
        .enumerate()
        .map(|(local_pc, instruction)| {
            let pc = start + local_pc;
            let lowered = lower_instruction(instruction, pc, body_len)?;
            let encoded = lowered.encoded;
            let branch_target = lowered.branch_target.and_then(|target| {
                if (start..start + chunk.len()).contains(&target) {
                    Some(target - start)
                } else {
                    external_branches.insert(pc, target);
                    None
                }
            });
            Ok(ContinuationInstruction {
                encoded,
                branch_target,
            })
        })
        .collect::<Result<_, _>>()?;
    let entry = compile_continuation(&instructions, budget)?;
    Ok(NativeSegment {
        entry,
        external_branches,
    })
}

#[cfg(test)]
#[path = "coverage_tests.rs"]
mod coverage_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lowering::validate_operands;

    #[test]
    fn segmented_code_routes_edges_and_releases_partial_reservations() {
        let edge = SEGMENT_INSTRUCTIONS;
        let mut code = vec![Instruction::new(Opcode::Move, 0, 0, 0); edge + 2];
        code[0] = Instruction::with_aux(Opcode::Jump, 0, 0, 0, (edge + 1) as i32);
        code[edge + 1] = Instruction::with_aux(Opcode::Jump, 0, 0, 0, (edge - 1) as i32);
        code[edge] = Instruction::new(Opcode::Return, 0, 0, 0);
        let function = Function::new(code, 1);
        let budget = Arc::new(CodeBudget::new(1024 * 1024));
        let compiled = compile_body(&function, Arc::clone(&budget)).unwrap();
        let mut visits = Vec::new();
        let execute = |pc, encoded: u64| -> Result<Step<usize>, ()> {
            visits.push(pc);
            let tag = encoded.to_le_bytes()[0];
            Ok(match Opcode::from_tag(tag).unwrap() {
                Opcode::Jump => Step::Branch,
                Opcode::Return => Step::Exit(pc),
                _ => Step::Next,
            })
        };
        assert_eq!(compiled.execute_with(0, execute), Some(Ok(edge)));
        assert_eq!(visits, [0, edge + 1, edge - 1, edge]);
        assert!(compiled
            .execute_with::<(), ()>(edge + 2, |_, _| { panic!("executed outside the body") })
            .is_none());

        let short = Arc::new(CodeBudget::new(budget.used() - 1));
        assert!(compile_body(&function, Arc::clone(&short)).is_err());
        assert_eq!(short.used(), 0);
        drop(compiled);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn multi_call_at_final_register_admits_only_empty_argument_windows() {
        assert!(validate_operands(Instruction::new(Opcode::CallMulti, 254, 1, 1)).is_ok());
        assert!(validate_operands(Instruction::new(Opcode::CallMulti, 255, 0, 1)).is_ok());
        assert!(matches!(
            validate_operands(Instruction::new(Opcode::CallMulti, 255, 1, 1)),
            Err(CompileError::Unsupported)
        ));
    }
    #[test]
    fn table_append_requires_positive_destination_index() {
        for opcode in [
            Opcode::AppendCall,
            Opcode::AppendCallVarargs,
            Opcode::AppendVarargs,
        ] {
            assert!(validate_operands(Instruction::with_aux(opcode, 0, 0, 0, 1)).is_ok());
            for index in [0, -1] {
                assert!(validate_operands(Instruction::with_aux(opcode, 0, 0, 0, index)).is_err());
            }
        }
    }

    #[test]
    fn explicit_prototypes_use_live_initializer_admission() {
        let budget = Arc::new(CodeBudget::new(64 * 1024));
        let local = b"return function(x) local score = x; local function add() score += 1; return score end; return add() end";
        let module = b"local score = 0; return function() local function add() local function write() score += 1; return score end; return write() end; return add() end";
        assert!(matches!(
            compile_prototype(local, Arc::clone(&budget), 1),
            Ok(NativeCode::Prototype { index: 1, .. })
        ));
        assert!(matches!(
            compile_prototype(module, budget, 2),
            Err(CompileError::Unsupported)
        ));
    }

    #[test]
    fn trace_input_inventory_covers_every_vm_opcode() {
        use Opcode::*;
        // The append forms require a positive table index. Zero is an
        // accepted representative operand for the other encoder guards.
        for opcode in Opcode::ALL {
            let aux = i32::from(matches!(
                opcode,
                AppendVarargs | AppendCall | AppendCallVarargs
            ));
            assert!(
                validate_operands(Instruction::with_aux(opcode, 0, 0, 0, aux)).is_ok(),
                "{opcode:?} has no JIT lowering"
            );
            println!("{opcode:?}\tvm-helper");
        }
    }
}
