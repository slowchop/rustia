//! Lower edited functions with native control flow and VM-managed operations.
use crate::{
    native::{
        compile_continuation, CodeBudget, ContinuationInstruction, NativeContinuation, StepControl,
    },
    scalar::compile_with_budget,
    CompileError, NativeScalar,
};
use rustia::{GeneratedBuiltin, GeneratedExit, GeneratedFrame, GeneratedResult};
use rustia_compiler::{
    compile_with_options, source_bundle::reload_initializer_shape, CompileOptions,
};
use rustia_parser::Chunk;
#[cfg(test)]
use rustia_vm::vm::generated::RuntimeStep as EngineStep;
use rustia_vm::{Function, Instruction, Opcode, Program};
use std::sync::Arc;

const MAX_TRACE_INSTRUCTIONS: usize = 512;

/// Native code selected for one edited module's exported function.
pub enum NativeCode {
    /// A single numeric operation with no calls into the VM.
    Scalar(NativeScalar),
    /// A function with VM-managed calls and continuation boundaries.
    Trace(NativeTrace),
    /// A module chunk to install before the first require.
    Initializer(NativeTrace),
    /// One bytecode prototype within an edited module.
    Prototype { index: u32, body: NativeTrace },
}

/// Owns the executable body that drives the VM frame and its call exits.
pub struct NativeTrace(NativeContinuation);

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
        pc: usize,
        mut instruction: impl FnMut(usize, u64) -> Result<Step<T>, E>,
    ) -> Option<Result<T, E>> {
        let mut exit = None;
        self.0.call(pc, |next_pc, encoded| {
            match instruction(next_pc as usize, encoded) {
                Ok(Step::Next) => StepControl::Next,
                Ok(Step::Branch) => StepControl::Branch,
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
        exit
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
        Ok(scalar) => Ok(NativeCode::Scalar(scalar)),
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

fn compile_program(source: &[u8]) -> Result<(Chunk, Program), CompileError> {
    let chunk = rustia_parser::parse_source_bytes(source).map_err(|_| CompileError::Unsupported)?;
    let options = CompileOptions::default().with_source_bytes("<player-jit>", source);
    let program = compile_with_options(&chunk, options).map_err(|_| CompileError::Unsupported)?;
    Ok((chunk, program))
}

fn compile_body(function: &Function, budget: Arc<CodeBudget>) -> Result<NativeTrace, CompileError> {
    if function.code.len() > MAX_TRACE_INSTRUCTIONS {
        return Err(CompileError::BodyInstructionLimit {
            instructions: function.code.len(),
            limit: MAX_TRACE_INSTRUCTIONS,
        });
    }
    let instructions: Vec<_> = function
        .code
        .iter()
        .copied()
        .enumerate()
        .map(|(pc, instruction)| {
            let encoded =
                encode(instruction).map_err(|_| CompileError::UnsupportedInstruction {
                    pc,
                    opcode: instruction.op,
                })?;
            let branch_target = match instruction.op {
                Opcode::Jump
                | Opcode::JumpIf
                | Opcode::JumpIfNot
                | Opcode::ForPrep
                | Opcode::ForLoop
                | Opcode::IpairsPrep
                | Opcode::IpairsLoop
                | Opcode::PairsPrep
                | Opcode::PairsLoop
                | Opcode::GenericCallPrep
                | Opcode::GenericCallLoop
                | Opcode::GeneralizedIterPrep
                | Opcode::GeneralizedIterLoop => {
                    Some(usize::try_from(instruction.aux).map_err(|_| CompileError::Unsupported)?)
                }
                _ => None,
            };
            Ok(ContinuationInstruction {
                encoded,
                branch_target,
            })
        })
        .collect::<Result<_, _>>()?;
    compile_continuation(&instructions, budget).map(NativeTrace)
}

fn trace_body<'a>(chunk: &Chunk, program: &'a Program) -> Result<&'a Function, CompileError> {
    if !reload_initializer_shape(chunk, program) {
        return Err(CompileError::Unsupported);
    }
    // Live reload admits a sequence of local bindings and one final return of
    // a function literal. Read its prototype from the emitted return pair.
    let Some([closure, export]) = program
        .main
        .code
        .windows(2)
        .find(|pair| pair[1].op == Opcode::Return)
    else {
        return Err(CompileError::Unsupported);
    };
    let prototype = usize::try_from(closure.aux).map_err(|_| CompileError::Unsupported)?;
    let function = program
        .functions
        .get(prototype)
        .ok_or(CompileError::Unsupported)?;
    if closure.op != Opcode::LoadFunction || export.a != closure.a || export.b != 1 {
        return Err(CompileError::Unsupported);
    }
    Ok(function)
}

fn encode(ins: Instruction) -> Result<u64, CompileError> {
    use Opcode::*;
    match ins.op {
        LoadFunction if ins.aux >= 0 => {}
        Halt
        | GetLocalCell
        | SetLocalCell
        | LoadCurrentFunction
        | LoadVarargs
        | ReturnVarargs
        | CallVarargs
        | CallExpand
        | CallExpand2
        | CallExpand3
        | CallExpandVarargs
        | ReturnCallExpand
        | ReturnCallExpand2
        | ReturnCallExpandVarargs
        | ReturnCallExpand2Varargs
        | CheckMethod
        | NameCall
        | NewArray
        | Neg
        | Len
        | Concat
        | GetIndex
        | SetIndex
        | GetTableKs
        | SetTableKs
        | SetGlobal
        | AppendCallExpand => {}
        AppendCall | AppendCallVarargs | AppendVarargs if ins.aux > 0 => {}
        LoadConst | Move | ClearLocalCell | GetGlobal | GetImport | Return | Not | Jump
        | JumpIf | JumpIfNot | ForPrep | ForLoop | CoerceForNumber | Add | Sub | Mul | Div
        | FloorDiv | Mod | Pow | Equal | NotEqual | Less | LessEqual | Greater | GreaterEqual
        | IpairsPrep | IpairsLoop | PairsPrep | PairsLoop | GenericCallPrep | GenericCallLoop
        | GeneralizedIterPrep | GeneralizedIterLoop | GetUpvalue | SetUpvalue => {}
        LoadConstWide if ins.aux >= 0 => {}
        Call | FastCall if u8::try_from(ins.aux).is_ok() => {}
        CallMulti if ins.a < u8::MAX || ins.b == 0 => {}
        ReturnCall | ReturnCallVarargs if u16::try_from(ins.aux).is_ok() => {}
        builtin if GeneratedBuiltin::from_opcode_tag(builtin as u8).is_some() => {}
        _ => return Err(CompileError::Unsupported),
    }
    let [x, y, z, w] = ins.aux.to_le_bytes();
    Ok(u64::from_le_bytes([
        ins.op as u8,
        ins.a,
        ins.b,
        ins.c,
        x,
        y,
        z,
        w,
    ]))
}

#[cfg(test)]
#[path = "coverage_tests.rs"]
mod coverage_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_call_at_final_register_admits_only_empty_argument_windows() {
        assert!(encode(Instruction::new(Opcode::CallMulti, 254, 1, 1)).is_ok());
        assert!(encode(Instruction::new(Opcode::CallMulti, 255, 0, 1)).is_ok());
        assert!(matches!(
            encode(Instruction::new(Opcode::CallMulti, 255, 1, 1)),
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
            assert!(encode(Instruction::with_aux(opcode, 0, 0, 0, 1)).is_ok());
            for index in [0, -1] {
                assert!(encode(Instruction::with_aux(opcode, 0, 0, 0, index)).is_err());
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
                encode(Instruction::with_aux(opcode, 0, 0, 0, aux)).is_ok(),
                "{opcode:?} has no JIT lowering"
            );
            println!("{opcode:?}\tvm-helper");
        }
    }
}
