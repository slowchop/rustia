//! Frontend admission and control-flow lowering shared by player backends.
use crate::{CompileError, CompileTarget};
use rustia::GeneratedBuiltin;
use rustia_compiler::{
    compile_with_options, source_bundle::reload_initializer_shape, CompileOptions,
};
use rustia_parser::Chunk;
use rustia_vm::{Function, Instruction, Opcode, Program};

pub(crate) struct LoweredInstruction {
    pub encoded: u64,
    pub branch_target: Option<usize>,
}

pub(crate) fn lower_instruction(
    instruction: Instruction,
    pc: usize,
    body_len: usize,
) -> Result<LoweredInstruction, CompileError> {
    validate_operands(instruction).map_err(|_| CompileError::UnsupportedInstruction {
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
            let target = usize::try_from(instruction.aux)
                .ok()
                .filter(|target| *target < body_len)
                .ok_or(CompileError::Unsupported)?;
            Some(target)
        }
        _ => None,
    };
    Ok(LoweredInstruction {
        encoded: pack(instruction),
        branch_target,
    })
}

pub(crate) fn compile_program(source: &[u8]) -> Result<(Chunk, Program), CompileError> {
    let chunk = rustia_parser::parse_source_bytes(source).map_err(|_| CompileError::Unsupported)?;
    let options = CompileOptions::default().with_source_bytes("<player-jit>", source);
    let program = compile_with_options(&chunk, options).map_err(|_| CompileError::Unsupported)?;
    Ok((chunk, program))
}

pub(crate) fn select_body<'a>(
    chunk: &Chunk,
    program: &'a Program,
    target: CompileTarget,
) -> Result<&'a Function, CompileError> {
    if !reload_initializer_shape(chunk, program) {
        return Err(CompileError::Unsupported);
    }
    match target {
        CompileTarget::Export => trace_body(program),
        CompileTarget::Initializer => Ok(&program.main),
        CompileTarget::Prototype(index) => program
            .functions
            .get(index as usize)
            .ok_or(CompileError::Unsupported),
    }
}

fn trace_body(program: &Program) -> Result<&Function, CompileError> {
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

pub(crate) fn validate_operands(ins: Instruction) -> Result<(), CompileError> {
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
    Ok(())
}

fn pack(ins: Instruction) -> u64 {
    let [x, y, z, w] = ins.aux.to_le_bytes();
    u64::from_le_bytes([ins.op as u8, ins.a, ins.b, ins.c, x, y, z, w])
}
