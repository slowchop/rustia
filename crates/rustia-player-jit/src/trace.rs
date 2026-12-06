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
use rustia_vm::{Function, Instruction, Opcode, Program};
use std::sync::Arc;

const MAX_TRACE_INSTRUCTIONS: usize = 128;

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
        let mut exit = None;
        self.0.call(pc, |next_pc, encoded| {
            match execute_instruction(frame, next_pc as usize, encoded) {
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
    if !reload_initializer_shape(chunk, program) || program.main.code.len() > MAX_TRACE_INSTRUCTIONS
    {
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
        return Err(CompileError::Unsupported);
    }
    let instructions: Vec<_> = function
        .code
        .iter()
        .copied()
        .map(|instruction| {
            let encoded = encode(instruction)?;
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
        | AppendCallExpand
        | TableCreate
        | ConcatArgs => {}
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

enum Step {
    Next,
    Branch,
    Exit(GeneratedExit),
}

fn execute_instruction(
    frame: &mut GeneratedFrame<'_, '_, '_>,
    pc: usize,
    encoded: u64,
) -> GeneratedResult<Step> {
    use Opcode::*;
    let [tag, a, b, c, x, y, z, w] = encoded.to_le_bytes();
    let aux = i32::from_le_bytes([x, y, z, w]);
    frame.checkpoint(pc)?;
    let next_pc = pc + 1;
    let opcode = Opcode::ALL
        .get(usize::from(tag))
        .ok_or_else(|| frame.invalid_pc(pc))?;
    let done = match opcode {
        LoadConst => {
            frame.load_const(a, usize::from(c))?;
            true
        }
        LoadConstWide => {
            frame.load_const(a, aux as usize)?;
            true
        }
        LoadFunction => {
            frame.load_function(a, aux)?;
            true
        }
        LoadCurrentFunction => {
            frame.load_current_function(a)?;
            true
        }
        LoadVarargs => {
            frame.load_varargs(a, b)?;
            true
        }
        CheckMethod => {
            frame.check_method(a, b, c)?;
            true
        }
        NameCall => frame.name_call(a, b, c == 1, aux)?,
        GetLocalCell => {
            frame.get_local_cell(a, b)?;
            true
        }
        SetLocalCell => {
            frame.set_local_cell(a, b)?;
            true
        }
        Halt => return Ok(Step::Exit(GeneratedExit::Halt)),
        SetUpvalue => {
            frame.set_upvalue(a, aux)?;
            true
        }
        GetUpvalue => {
            frame.get_upvalue(a, aux)?;
            true
        }
        Move => {
            frame.copy(a, b)?;
            true
        }
        ClearLocalCell => {
            frame.clear_local(a)?;
            true
        }
        Not => {
            frame.not(a, b)?;
            true
        }
        CoerceForNumber => {
            frame.coerce_for_number(a, b, c)?;
            true
        }
        TableCreate => {
            frame.library_call(GeneratedBuiltin::TABLE_CREATE, a, b, c, aux)?;
            true
        }
        ConcatArgs => {
            frame.library_call(GeneratedBuiltin::CONCAT_ARGS, a, b, c, aux)?;
            true
        }
        NewArray => {
            frame.new_array(a, b, c, aux)?;
            true
        }
        Neg => frame.negate(a, b)?,
        Len => frame.length(a, b)?,
        Concat => frame.concatenate(a, b, c)?,
        GetIndex => frame.get_index(a, b, c)?,
        SetIndex => frame.set_index(a, b, c)?,
        GetTableKs => frame.get_table_ks(a, b, c, aux)?,
        SetTableKs => frame.set_table_ks(a, b, c, aux)?,
        AppendVarargs => {
            frame.append_varargs(a, aux as usize)?;
            true
        }
        AppendCall | AppendCallVarargs => {
            frame.append_call(a, b, c, aux as usize, *opcode == AppendCallVarargs)?
        }
        GetGlobal => frame.get_global(a, aux)?,
        SetGlobal => frame.set_global(a, aux)?,
        GetImport => frame.get_import(a, aux)?,
        Add => frame.add(a, b, c)?,
        Sub => frame.sub(a, b, c)?,
        Mul => frame.mul(a, b, c)?,
        Div => frame.div(a, b, c)?,
        FloorDiv => frame.floor_div(a, b, c)?,
        Mod => frame.modulo(a, b, c)?,
        Pow => frame.pow(a, b, c)?,
        Equal => frame.equal(a, b, c)?,
        NotEqual => frame.not_equal(a, b, c)?,
        Less => frame.less(a, b, c)?,
        LessEqual => frame.less_equal(a, b, c)?,
        Greater => frame.greater(a, b, c)?,
        GreaterEqual => frame.greater_equal(a, b, c)?,
        Jump => return Ok(Step::Branch),
        JumpIf | JumpIfNot => {
            return Ok(if frame.truthy(a)? == (*opcode == JumpIf) {
                Step::Branch
            } else {
                Step::Next
            });
        }
        ForPrep | IpairsPrep | PairsPrep | ForLoop | IpairsLoop | PairsLoop | GenericCallPrep
        | GenericCallLoop | GeneralizedIterPrep | GeneralizedIterLoop => {
            let advanced = match opcode {
                ForPrep => Some(frame.for_prep(a)?),
                ForLoop => Some(frame.for_loop(a)?),
                IpairsPrep => Some(frame.ipairs_prep(a)?),
                IpairsLoop => Some(frame.ipairs_loop(a)?),
                PairsPrep => Some(frame.pairs_prep(a)?),
                PairsLoop => Some(frame.pairs_loop(a)?),
                GenericCallPrep | GenericCallLoop => {
                    frame.generic_iterator(a, b, c, aux as usize, *opcode == GenericCallLoop)?
                }
                GeneralizedIterPrep => frame.generalized_prep(a, b, c, aux)?,
                GeneralizedIterLoop => frame.generalized_loop(a, b, c, aux as usize)?,
                _ => unreachable!("only iterator instructions reach this arm"),
            };
            let backedge = matches!(
                opcode,
                ForLoop | IpairsLoop | PairsLoop | GenericCallLoop | GeneralizedIterLoop
            );
            return Ok(match advanced {
                Some(advance) if advance == backedge => Step::Branch,
                Some(_) => Step::Next,
                None => Step::Exit(GeneratedExit::Pending { next_pc }),
            });
        }
        ReturnVarargs => {
            return Ok(Step::Exit(GeneratedExit::ReturnVarargs {
                first: a,
                count: b,
            }))
        }
        ReturnCall | ReturnCallVarargs => {
            let window = u16::try_from(aux).map_err(|_| frame.invalid_pc(pc))?;
            let [args_start, args_len] = window.to_be_bytes();
            return Ok(Step::Exit(GeneratedExit::ReturnCall {
                next_pc,
                first: a,
                count: b,
                callee: c,
                args_start,
                args_len,
                append_varargs: *opcode == ReturnCallVarargs,
            }));
        }
        CallVarargs => {
            return Ok(Step::Exit(GeneratedExit::CallVarargs {
                next_pc,
                base: a,
                fixed_args: b,
                count: c,
            }));
        }
        CallExpand
        | CallExpand2
        | CallExpand3
        | CallExpandVarargs
        | ReturnCallExpand
        | ReturnCallExpand2
        | ReturnCallExpandVarargs
        | ReturnCallExpand2Varargs
        | AppendCallExpand => {
            return Ok(Step::Exit(GeneratedExit::ExpandedCall { next_pc }));
        }
        Return => return Ok(Step::Exit(GeneratedExit::Return { first: a, count: b })),
        Call | FastCall => {
            return Ok(Step::Exit(GeneratedExit::Call {
                next_pc,
                dst: a,
                count: 1,
                callee: b,
                args_start: c,
                args_len: aux as u8,
            }));
        }
        CallMulti => {
            return Ok(Step::Exit(GeneratedExit::Call {
                next_pc,
                dst: a,
                count: c,
                callee: a,
                args_start: match a.checked_add(1) {
                    Some(start) => start,
                    None if b == 0 => 0,
                    None => return Err(frame.invalid_pc(pc)),
                },
                args_len: b,
            }));
        }
        _ => return Err(frame.invalid_pc(pc)),
    };
    if done {
        Ok(Step::Next)
    } else {
        Ok(Step::Exit(GeneratedExit::Pending { next_pc }))
    }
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
            Not,
            Jump,
            JumpIf,
            JumpIfNot,
            ForPrep,
            ForLoop,
            CoerceForNumber,
            Add,
            Sub,
            Mul,
            Div,
            FloorDiv,
            Mod,
            Pow,
            Equal,
            NotEqual,
            Less,
            LessEqual,
            Greater,
            GreaterEqual,
            IpairsPrep,
            IpairsLoop,
            PairsPrep,
            PairsLoop,
            GenericCallPrep,
            GenericCallLoop,
            GeneralizedIterPrep,
            GeneralizedIterLoop,
            GetUpvalue,
            SetUpvalue,
            LoadFunction,
            GetLocalCell,
            SetLocalCell,
            Halt,
            LoadCurrentFunction,
            LoadVarargs,
            ReturnVarargs,
            CallVarargs,
            CallExpand,
            CallExpand2,
            CallExpand3,
            CallExpandVarargs,
            ReturnCall,
            ReturnCallVarargs,
            ReturnCallExpand,
            ReturnCallExpand2,
            ReturnCallExpandVarargs,
            ReturnCallExpand2Varargs,
            CheckMethod,
            NameCall,
            NewArray,
            Neg,
            Len,
            Concat,
            GetIndex,
            SetIndex,
            GetTableKs,
            SetTableKs,
            SetGlobal,
            AppendCallExpand,
            TableCreate,
            ConcatArgs,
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
