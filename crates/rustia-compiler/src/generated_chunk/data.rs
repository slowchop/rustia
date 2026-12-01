//! Direct frame operations for table construction, indexing and iteration.
use super::{Instruction, Opcode, Step};

pub(super) fn lower(ins: Instruction, next: usize) -> Option<Result<Step, &'static str>> {
    use Opcode::*;
    let Instruction { op, a, b, c, aux } = ins;
    let step = match op {
        NewArray => Step::Plain(format!("new_array({a}, {b}, {c}, {aux})")),
        Neg => Step::MaySuspend(format!("negate({a}, {b})")),
        Len => Step::MaySuspend(format!("length({a}, {b})")),
        Concat => Step::MaySuspend(format!("concatenate({a}, {b}, {c})")),
        GetIndex => Step::MaySuspend(format!("get_index({a}, {b}, {c})")),
        SetIndex => Step::MaySuspend(format!("set_index({a}, {b}, {c})")),
        GetTableKs => Step::MaySuspend(format!("get_table_ks({a}, {b}, {c}, {aux})")),
        SetTableKs => Step::MaySuspend(format!("set_table_ks({a}, {b}, {c}, {aux})")),
        AppendCall | AppendCallVarargs | AppendVarargs => {
            if aux <= 0 {
                return Some(Err("table append requires a positive start index"));
            }
            if op == AppendVarargs {
                Step::Plain(format!("append_varargs({a}, {aux})"))
            } else {
                let with_varargs = op == AppendCallVarargs;
                Step::MaySuspend(format!("append_call({a}, {b}, {c}, {aux}, {with_varargs})"))
            }
        }
        // Expanded arguments share the multi-call state machine with other call sites.
        AppendCallExpand => Step::Call(format!("ExpandedCall {{ next_pc: {next} }}")),
        IpairsPrep | IpairsLoop | PairsPrep | PairsLoop | GenericCallPrep | GenericCallLoop
        | GeneralizedIterPrep | GeneralizedIterLoop => {
            return Some(iterator(ins, next));
        }
        _ => return None,
    };
    Some(Ok(step))
}

fn iterator(ins: Instruction, next: usize) -> Result<Step, &'static str> {
    use Opcode::*;
    let Instruction { op, a, b, c, aux } = ins;
    let target = usize::try_from(aux).map_err(|_| "negative iterator branch target")?;
    let backedge = matches!(
        op,
        IpairsLoop | PairsLoop | GenericCallLoop | GeneralizedIterLoop
    );
    let (advanced, exhausted) = if backedge {
        (target, next)
    } else {
        (next, target)
    };
    let method = match op {
        IpairsPrep => format!("ipairs_prep({a})"),
        IpairsLoop => format!("ipairs_loop({a})"),
        PairsPrep => format!("pairs_prep({a})"),
        PairsLoop => format!("pairs_loop({a})"),
        GenericCallPrep | GenericCallLoop => {
            format!("generic_iterator({a}, {b}, {c}, {target}, {backedge})")
        }
        GeneralizedIterPrep => format!("generalized_prep({a}, {b}, {c}, {target})"),
        GeneralizedIterLoop => format!("generalized_loop({a}, {b}, {c}, {target})"),
        _ => unreachable!("only iterator instructions reach this lowerer"),
    };
    let target = match op {
        IpairsPrep | IpairsLoop | PairsPrep | PairsLoop => format!("if frame.{method}? {{ {advanced} }} else {{ {exhausted} }}"),
        _ => format!("match frame.{method}? {{ Some(true) => {advanced}, Some(false) => {exhausted}, None => return Ok(__rustia::GeneratedExit::Pending {{ next_pc: {next} }}) }}"),
    };
    Ok(Step::Branch(target))
}
