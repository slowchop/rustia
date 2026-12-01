//! Host bytecode contracts with no source witness in the pinned Luau denominator.
use super::*;
use rustia_vm::{Constant, ExtensionOp, Function, Instruction, OpCapability, Opcode::*};
const MODULE: &str = "@rustia/host-operand-control";

pub(super) fn program() -> Program {
    let ins = Instruction::new;
    let aux = Instruction::with_aux;
    let main = Function::new(
        vec![
            ins(LoadConst, 0, 0, 0),
            ins(NewArray, 1, 0, 1),
            aux(TableFind, 2, 1, 0, 2),
            ins(TableMaxN, 3, 1, 0),
            aux(LoadFunction, 4, 0, 0, 0),
            ins(CheckMethod, 4, 1, 0),
            aux(Call, 5, 4, 0, 0),
            aux(CallExtension, 0, 2, 2, 0),
            ins(Return, 0, 1, 0),
        ],
        6,
    );
    Program::with_functions(
        main,
        vec![Constant::Number(7.)],
        vec![Function::new(vec![ins(Halt, 0, 0, 0)], 1)],
    )
    .with_packaged_module(MODULE)
}

pub(super) fn check(frozen: &Frozen) -> Result<()> {
    let case = Case {
        line_number: 0,
        id: "host-opcode-control",
        category: "host",
        refs: vec![],
        profile: Profile::ReproducibleStandard,
        oracle: OracleStatus::RustiaOnly,
        expect: Expect::Number(42.),
        path: MODULE,
    };
    let reference = program();
    let generated = frozen.install(MODULE, MODULE)?;
    let mut observations = Vec::new();
    for (mode, p) in [
        (AotExecutionMode::InterpreterOnly, &reference),
        (AotExecutionMode::Enabled, &generated),
    ] {
        let mut vm = fixture_vm(case.profile, case.path);
        let index = vm
            .register_extension_op(ExtensionOp::new("add_40", 3, OpCapability::Pure, |v| {
                Ok(Value::number(
                    40. + v[0].as_number().unwrap() + v[1].as_number().unwrap(),
                ))
            }))
            .map_err(|e| Error::new(e.to_string()))?;
        if index != 0 {
            return Err(Error::new(
                "host opcode control expected first extension slot",
            ));
        }
        let row = observe(vm, &case, p, None, mode, mode == AotExecutionMode::Enabled)?;
        if row.1 != 2 {
            return Err(Error::new("legacy Halt prototype did not execute"));
        }
        observations.push(row);
    }
    if observations[0] != observations[1] {
        return Err(Error::new(
            "host operand control changed on generated execution",
        ));
    }
    println!("control\thost-opcodes\tCallExtension,TableMaxN,TableFind,CheckMethod,Halt");
    Ok(())
}
