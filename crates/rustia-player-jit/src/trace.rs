//! Lower straight-line edited functions that call through the VM.
use crate::{
    native::{compile_continuation, CodeBudget, NativeContinuation},
    scalar::compile_with_budget,
    CompileError, NativeScalar,
};
use rustia::{GeneratedExit, GeneratedFrame, GeneratedResult};
use rustia_vm::{Function, Instruction, Opcode, Program};
use std::sync::Arc;

const MAX_TRACE_INSTRUCTIONS: usize = 128;

/// Native code selected for one edited module's exported function.
pub enum NativeCode {
    /// A single numeric operation with no calls into the VM.
    Scalar(NativeScalar),
    /// A function with VM-managed calls and continuation boundaries.
    Trace(NativeTrace),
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
        let mut exit = None;
        self.0.call(pc, |next_pc, encoded| {
            match execute_instruction(frame, next_pc as usize, encoded) {
                Ok(None) => true,
                Ok(Some(result)) => {
                    exit = Some(Ok(result));
                    false
                }
                Err(error) => {
                    exit = Some(Err(error));
                    false
                }
            }
        });
        exit.unwrap_or_else(|| Err(frame.invalid_pc(pc)))
    }
}

pub(crate) fn compile(source: &[u8], budget: Arc<CodeBudget>) -> Result<NativeCode, CompileError> {
    match compile_with_budget(source, Arc::clone(&budget)) {
        Ok(scalar) => Ok(NativeCode::Scalar(scalar)),
        Err(CompileError::Unsupported) => compile_trace(source, budget).map(NativeCode::Trace),
        Err(error) => Err(error),
    }
}

fn compile_trace(source: &[u8], budget: Arc<CodeBudget>) -> Result<NativeTrace, CompileError> {
    let chunk = rustia_parser::parse_source_bytes(source).map_err(|_| CompileError::Unsupported)?;
    let program = rustia_compiler::compile(&chunk).map_err(|_| CompileError::Unsupported)?;
    let function = trace_body(&program)?;
    let instructions: Vec<_> = function
        .code
        .iter()
        .copied()
        .map(encode)
        .collect::<Result<_, _>>()?;
    compile_continuation(&instructions, budget).map(NativeTrace)
}

fn trace_body(program: &Program) -> Result<&Function, CompileError> {
    let [function] = program.functions.as_slice() else {
        return Err(CompileError::Unsupported);
    };
    let [closure, export, ..] = program.main.code.as_slice() else {
        return Err(CompileError::Unsupported);
    };
    if closure.op != Opcode::LoadFunction
        || closure.aux != 0
        || export.op != Opcode::Return
        || export.a != closure.a
        || export.b != 1
        || function.is_vararg
        || !function.upvalues.is_empty()
        || !function.captured_registers.is_empty()
        || function.code.len() > MAX_TRACE_INSTRUCTIONS
        || !function
            .code
            .last()
            .is_some_and(|ins| ins.op == Opcode::Return)
    {
        return Err(CompileError::Unsupported);
    }
    Ok(function)
}

fn encode(ins: Instruction) -> Result<u64, CompileError> {
    use Opcode::*;
    match ins.op {
        LoadConst | Move | ClearLocalCell | GetGlobal | GetImport | Return => {}
        LoadConstWide if ins.aux >= 0 => {}
        Call | FastCall if u8::try_from(ins.aux).is_ok() => {}
        CallMulti if ins.a < u8::MAX => {}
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

fn execute_instruction(
    frame: &mut GeneratedFrame<'_, '_, '_>,
    pc: usize,
    encoded: u64,
) -> GeneratedResult<Option<GeneratedExit>> {
    use Opcode::*;
    let [tag, a, b, c, x, y, z, w] = encoded.to_le_bytes();
    let aux = i32::from_le_bytes([x, y, z, w]);
    frame.checkpoint(pc)?;
    let next_pc = pc + 1;
    match Opcode::ALL.get(usize::from(tag)) {
        Some(LoadConst) => frame.load_const(a, usize::from(c))?,
        Some(LoadConstWide) => frame.load_const(a, aux as usize)?,
        Some(Move) => frame.copy(a, b)?,
        Some(ClearLocalCell) => frame.clear_local(a)?,
        Some(GetGlobal | GetImport) => {
            let done = if tag == GetGlobal as u8 {
                frame.get_global(a, aux)?
            } else {
                frame.get_import(a, aux)?
            };
            if !done {
                return Ok(Some(GeneratedExit::Pending { next_pc }));
            }
        }
        Some(Return) => return Ok(Some(GeneratedExit::Return { first: a, count: b })),
        Some(Call | FastCall) => {
            return Ok(Some(GeneratedExit::Call {
                next_pc,
                dst: a,
                count: 1,
                callee: b,
                args_start: c,
                args_len: aux as u8,
            }));
        }
        Some(CallMulti) => {
            return Ok(Some(GeneratedExit::Call {
                next_pc,
                dst: a,
                count: c,
                callee: a,
                args_start: a.checked_add(1).ok_or_else(|| frame.invalid_pc(pc))?,
                args_len: b,
            }));
        }
        _ => return Err(frame.invalid_pc(pc)),
    }
    Ok(None)
}

#[cfg(test)]
#[path = "coverage_tests.rs"]
mod coverage_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_call_requires_an_argument_base_even_with_no_arguments() {
        assert!(encode(Instruction::new(Opcode::CallMulti, 254, 0, 1)).is_ok());
        assert!(matches!(
            encode(Instruction::new(Opcode::CallMulti, 255, 0, 1)),
            Err(CompileError::Unsupported)
        ));
    }
    #[test]
    fn trace_input_inventory_covers_every_vm_opcode() {
        use Opcode::*;
        // Use zero operands to probe lowering. Separate tests exercise
        // operand restrictions on otherwise admitted opcodes.
        let admitted: Vec<_> = Opcode::ALL
            .into_iter()
            .filter(|&op| encode(Instruction::new(op, 0, 0, 0)).is_ok())
            .collect();
        let expected = [
            LoadConst,
            Move,
            Return,
            GetGlobal,
            Call,
            CallMulti,
            GetImport,
            FastCall,
            ClearLocalCell,
            LoadConstWide,
        ];
        assert_eq!(admitted.len(), expected.len());
        for opcode in expected {
            assert!(admitted.contains(&opcode), "{opcode:?}");
        }
        for opcode in Opcode::ALL {
            let tier = if admitted.contains(&opcode) {
                "vm-helper"
            } else {
                "unsupported"
            };
            println!("{opcode:?}\t{tier}");
        }
    }
}
