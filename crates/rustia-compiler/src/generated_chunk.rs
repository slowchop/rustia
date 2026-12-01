//! Generate build-time Rust for complete bytecode bodies of a frozen chunk.
//! Each body owns its branch destinations. Values and suspension stay in the VM.
mod data;
use crate::{CompileError, Result};
use rustia_vm::{liveness::ControlFlowGraph, Function, Instruction, Opcode, Program};
use std::fmt::Write;
mod library;

/// An instruction for which this backend cannot generate a complete body.
pub struct Gap {
    pub pc: usize,
    pub opcode: Opcode,
    pub reason: &'static str,
}

/// Code for the whole body, or the exact PCs that require an interpreted entry.
pub enum LoweredBody {
    Generated(String),
    Unsupported(Vec<Gap>),
}

// The same operation describes admission, its possible resume entry, and its emitted Rust.
enum Step {
    Plain(String),
    MaySuspend(String),
    Branch(String),
    Exit(String),
    Call(String),
}

/// Lower an initializer (slot 0) or nested prototype (slot = bytecode index + 1).
pub fn generate_body(program: &Program, prototype: Option<usize>) -> Result<LoweredBody> {
    let function = match prototype {
        None => &program.main,
        Some(i) => program
            .functions
            .get(i)
            .ok_or_else(|| CompileError::new("missing prototype"))?,
    };
    let slot = prototype.map_or(0, |i| i + 1);
    let mut steps = Vec::with_capacity(function.code.len());
    let mut gaps = Vec::new();
    for (pc, &ins) in function.code.iter().enumerate() {
        match lower(ins, pc + 1) {
            Ok(step) => steps.push(step),
            Err(reason) => gaps.push(Gap {
                pc,
                opcode: ins.op,
                reason,
            }),
        }
    }
    if !gaps.is_empty() {
        return Ok(LoweredBody::Unsupported(gaps));
    }
    let blocks = block_starts(program, function, &steps)?;
    Ok(LoweredBody::Generated(emit(slot, &steps, &blocks)))
}

fn lower(ins: Instruction, next: usize) -> std::result::Result<Step, &'static str> {
    if let Some(step) = data::lower(ins, next) {
        return step;
    }
    if let Some(step) = library::lower(ins) {
        return Ok(step);
    }
    use Opcode::*;
    let Instruction { op, a, b, c, aux } = ins;
    let step = match op {
        Halt => Step::Exit("Halt".into()),
        LoadConst => Step::Plain(format!("load_const({a}, {c})")),
        LoadConstWide => {
            let i = usize::try_from(aux).map_err(|_| "negative wide constant index")?;
            Step::Plain(format!("load_const({a}, {i})"))
        }
        Move => Step::Plain(format!("copy({a}, {b})")),
        ClearLocalCell => Step::Plain(format!("clear_local({a})")),
        LoadFunction => Step::Plain(format!("load_function({a}, {aux})")),
        LoadCurrentFunction => Step::Plain(format!("load_current_function({a})")),
        GetLocalCell => Step::Plain(format!("get_local_cell({a}, {b})")),
        SetLocalCell => Step::Plain(format!("set_local_cell({a}, {b})")),
        GetUpvalue => Step::Plain(format!("get_upvalue({a}, {aux})")),
        SetUpvalue => Step::Plain(format!("set_upvalue({a}, {aux})")),
        LoadVarargs => Step::Plain(format!("load_varargs({a}, {b})")),
        CheckMethod => Step::Plain(format!("check_method({a}, {b}, {c})")),
        NameCall => Step::MaySuspend(format!("name_call({a}, {b}, {}, {aux})", c == 1)),
        ReturnVarargs => Step::Exit(format!("ReturnVarargs {{ first: {a}, count: {b} }}")),
        ReturnCall | ReturnCallVarargs => {
            let args = u16::try_from(aux).map_err(|_| "invalid return-call argument window")?;
            let start = args >> 8;
            let count = args & 0xff;
            let append_varargs = op == ReturnCallVarargs;
            Step::Exit(format!("ReturnCall {{ next_pc: {next}, first: {a}, count: {b}, callee: {c}, args_start: {start}, args_len: {count}, append_varargs: {append_varargs} }}"))
        }
        CallVarargs => Step::Call(format!(
            "CallVarargs {{ next_pc: {next}, base: {a}, fixed_args: {b}, count: {c} }}"
        )),
        CallExpand | CallExpand2 | CallExpand3 | CallExpandVarargs => {
            Step::Call(format!("ExpandedCall {{ next_pc: {next} }}"))
        }
        ReturnCallExpand
        | ReturnCallExpand2
        | ReturnCallExpandVarargs
        | ReturnCallExpand2Varargs => Step::Exit(format!("ExpandedCall {{ next_pc: {next} }}")),
        Not => Step::Plain(format!("not({a}, {b})")),
        CoerceForNumber => Step::Plain(format!("coerce_for_number({a}, {b}, {c})")),
        GetGlobal => Step::MaySuspend(format!("get_global({a}, {aux})")),
        SetGlobal => Step::MaySuspend(format!("set_global({a}, {aux})")),
        GetImport => Step::MaySuspend(format!("get_import({a}, {aux})")),
        Jump => Step::Branch(aux.to_string()),
        JumpIf => Step::Branch(format!(
            "if frame.truthy({a})? {{ {aux} }} else {{ {next} }}"
        )),
        JumpIfNot => Step::Branch(format!(
            "if frame.truthy({a})? {{ {next} }} else {{ {aux} }}"
        )),
        ForPrep => Step::Branch(format!(
            "if frame.for_prep({a})? {{ {next} }} else {{ {aux} }}"
        )),
        ForLoop => Step::Branch(format!(
            "if frame.for_loop({a})? {{ {aux} }} else {{ {next} }}"
        )),
        Return => Step::Exit(format!("Return {{ first: {a}, count: {b} }}")),
        Call | FastCall | CallMulti => {
            let (callee, args_start, args_len, count) = if op == CallMulti {
                // At the final register, a zero-length argument window needs no read.
                let start = match a.checked_add(1) {
                    Some(start) => start,
                    None if b == 0 => 0,
                    None => return Err("invalid argument window"),
                };
                (a, start, b, c)
            } else {
                (
                    b,
                    c,
                    u8::try_from(aux).map_err(|_| "unrepresentable argument count")?,
                    1,
                )
            };
            Step::Call(format!("Call {{ next_pc: {next}, dst: {a}, count: {count}, callee: {callee}, args_start: {args_start}, args_len: {args_len} }}"))
        }
        _ => {
            let method = match op {
                Add => "add",
                Sub => "sub",
                Mul => "mul",
                Div => "div",
                FloorDiv => "floor_div",
                Mod => "modulo",
                Pow => "pow",
                Equal => "equal",
                NotEqual => "not_equal",
                Less => "less",
                LessEqual => "less_equal",
                Greater => "greater",
                GreaterEqual => "greater_equal",
                _ => return Err("no generated lowering for this opcode"),
            };
            Step::MaySuspend(format!("{method}({a}, {b}, {c})"))
        }
    };
    Ok(step)
}

fn block_starts(program: &Program, function: &Function, steps: &[Step]) -> Result<Vec<usize>> {
    let cfg =
        ControlFlowGraph::build(program, function).map_err(|e| CompileError::new(e.to_string()))?;
    let mut starts = vec![false; steps.len()];
    for block in cfg.blocks() {
        starts[block.start_pc] = true;
    }
    // A guest call (including a metamethod) may resume one instruction later.
    for (pc, step) in steps.iter().enumerate().take(steps.len().saturating_sub(1)) {
        if matches!(step, Step::MaySuspend(_) | Step::Call(_)) {
            starts[pc + 1] = true;
        }
    }
    Ok(starts
        .into_iter()
        .enumerate()
        .filter_map(|(pc, start)| start.then_some(pc))
        .chain(std::iter::once(steps.len()))
        .collect())
}

fn emit(slot: usize, steps: &[Step], blocks: &[usize]) -> String {
    let mut rust = format!("pub(super) struct Body{slot};\nimpl __rustia::AotGeneratedCode for Body{slot} {{\nfn execute(frame: &mut __rustia::GeneratedFrame<'_, '_, '_>, pc: usize) -> __rustia::GeneratedResult<__rustia::GeneratedExit> {{\n");
    let transitions = blocks
        .windows(2)
        .any(|b| !matches!(steps[b[1] - 1], Step::Exit(_) | Step::Call(_)));
    if transitions {
        rust.push_str("let mut pc = pc;\nloop {\n");
    }
    let return_prefix = if transitions { "return " } else { "" };
    rust.push_str("match pc {\n");
    for b in blocks.windows(2) {
        let (start, end) = (b[0], b[1]);
        writeln!(rust, "{start} => {{").unwrap();
        for (offset, step) in steps[start..end].iter().enumerate() {
            let pc = start + offset;
            writeln!(rust, "frame.checkpoint({pc})?;").unwrap();
            match step {
                Step::Plain(method) => writeln!(rust, "frame.{method}?;").unwrap(),
                Step::MaySuspend(method) => writeln!(rust, "if !frame.{method}? {{ return Ok(__rustia::GeneratedExit::Pending {{ next_pc: {} }}); }}", pc+1).unwrap(),
                Step::Branch(target) => writeln!(rust, "pc = {target};").unwrap(),
                Step::Exit(exit) | Step::Call(exit) => writeln!(rust, "{return_prefix}Ok(__rustia::GeneratedExit::{exit})").unwrap(),
            }
        }
        if matches!(steps[end - 1], Step::Plain(_) | Step::MaySuspend(_)) {
            writeln!(rust, "pc = {end};").unwrap();
        }
        rust.push_str("}\n");
    }
    writeln!(rust, "_ => {return_prefix}Err(frame.invalid_pc(pc)),\n}}").unwrap();
    if transitions {
        rust.push_str("}\n");
    }
    rust.push_str("}\n}\n");
    rust
}
