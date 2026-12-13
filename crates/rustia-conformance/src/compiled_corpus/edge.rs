//! Host bytecode contracts with no source witness in the pinned Luau denominator.
use super::*;
use rustia_vm::{Constant, ExtensionOp, Function, Instruction, OpCapability, Opcode, Opcode::*};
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
        vec![
            Function::new(vec![ins(Halt, 0, 0, 0)], 1),
            Function::new(vec![ins(Return, 0, 0, 0)], 1), // intentionally uncalled
        ],
    )
    .with_packaged_module(MODULE)
}

const HOST_OPCODES: [Opcode; 5] = [CallExtension, TableMaxN, TableFind, CheckMethod, Halt];

pub(super) fn check_shard(
    edge: Option<&Frozen>,
    mode: &str,
    shard: usize,
    count: usize,
    filtered: bool,
) -> Result<()> {
    if shard != 0 {
        if edge.is_some() {
            return Err(Error::new(
                "unexpected host opcode control outside shard zero",
            ));
        }
        return Ok(());
    }
    if filtered {
        return Ok(());
    }
    let frozen = edge.ok_or_else(|| Error::new("missing host opcode control in shard zero"))?;
    let [reference, generated] = check(frozen)?;
    println!("control\t{mode}\t{shard}/{count}\thost-opcodes\tinterpreter={reference}\tgenerated={generated}\tstrict-fallback=rejected\tomitted-uncalled=rejected");
    Ok(())
}

fn witness(census: &[(Opcode, u64)]) -> Result<String> {
    HOST_OPCODES
        .iter()
        .map(|op| {
            let hits = census
                .iter()
                .find(|(executed, _)| executed == op)
                .map_or(0, |(_, n)| *n);
            if hits != 1 {
                return Err(Error::new(format!(
                    "expected one execution of {op:?}, observed {hits}"
                )));
            }
            Ok(format!("{op:?}:{hits}"))
        })
        .collect::<Result<Vec<_>>>()
        .map(|counts| counts.join(","))
}

fn control_vm(profile: Profile) -> Result<Vm> {
    let mut vm = Vm::with_settings(
        profile,
        VmSettings {
            enable_opcode_census: true,
            ..VmSettings::default()
        },
    );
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
    Ok(vm)
}

fn control_case() -> Case<'static> {
    Case {
        line_number: 0,
        id: "host-opcode-control",
        category: "host",
        refs: vec![],
        profile: Profile::ReproducibleStandard,
        oracle: OracleStatus::RustiaOnly,
        expect: Expect::Number(42.),
        path: MODULE,
    }
}

pub(super) fn check_runtime(
    link: impl FnOnce(Program) -> std::result::Result<Program, String>,
) -> Result<[String; 2]> {
    let reference = program();
    let generated = link(reference.clone()).map_err(Error::new)?;
    if bundled_program::encode(&reference).map_err(Error::new)?
        != bundled_program::encode(&generated).map_err(Error::new)?
    {
        return Err(Error::new(
            "runtime host opcode control changed frozen bytecode",
        ));
    }
    let (_, receipts) = check_observations(
        &control_case(),
        &reference,
        &generated,
        EvidenceRequirement::RuntimeGenerated,
    )?;
    Ok(receipts)
}

fn check_observations(
    case: &Case<'_>,
    reference: &Program,
    generated: &Program,
    generated_requirement: EvidenceRequirement,
) -> Result<(Outcome, [String; 2])> {
    let run = |program, mode, requirement| {
        let mut vm = control_vm(case.profile)?;
        let (outcome, packaged, _) = observe(&mut vm, case, program, None, mode, requirement)?;
        if packaged != 2 {
            return Err(Error::new("legacy Halt prototype did not execute"));
        }
        let receipt = witness(
            &vm.opcode_census()
                .ok_or_else(|| Error::new("missing opcode census"))?,
        )?;
        Ok((outcome, receipt))
    };
    let (interpreted, reference_receipt) = run(
        reference,
        AotExecutionMode::InterpreterOnly,
        EvidenceRequirement::Interpreter,
    )?;
    let (compiled, generated_receipt) =
        run(generated, AotExecutionMode::Enabled, generated_requirement)?;
    if interpreted != compiled {
        return Err(Error::new(
            "host operand control changed on generated execution",
        ));
    }
    Ok((compiled, [reference_receipt, generated_receipt]))
}

fn check(frozen: &Frozen) -> Result<[String; 2]> {
    let case = control_case();
    let reference = program();
    if bundled_program::encode(&reference).map_err(Error::new)? != frozen.image {
        return Err(Error::new(
            "host opcode control image differs from the prescribed program",
        ));
    }
    let generated = frozen.install(MODULE, MODULE)?;
    let (observation, receipts) = check_observations(
        &case,
        &reference,
        &generated,
        EvidenceRequirement::PackagedAot,
    )?;
    // The second prototype was never called; installation must still require its body.
    if observation.entered.iter().any(|id| id.prototype == Some(1)) {
        return Err(Error::new(
            "omission control requires an uncalled prototype",
        ));
    }
    let omitted = Frozen {
        image: frozen.image,
        entries: &frozen.entries[..2],
    };
    if !matches!(omitted.install(MODULE, MODULE), Err(e) if e.to_string().contains("incomplete generated body table"))
    {
        return Err(Error::new(
            "omitted uncalled prototype escaped the installation check",
        ));
    }
    // Leave the initializer generated and remove only the invoked child's generated entry.
    let fallback = reference
        .with_generated_bodies(frozen.entries[0], &[None, frozen.entries[2]])
        .map_err(|e| Error::new(e.to_string()))?;
    let mixed = observe(
        &mut control_vm(case.profile)?,
        &case,
        &fallback,
        None,
        AotExecutionMode::Enabled,
        EvidenceRequirement::PackagedAot,
    );
    if !matches!(mixed, Err(e) if e.to_string() == format!("packaged {MODULE} prototype 0 (anonymous) entered the interpreter 1 time(s)"))
    {
        return Err(Error::new(
            "strict evidence did not identify the interpreted child",
        ));
    }
    Ok(receipts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_runtime_opcode_control_rejects_interpreter_fallback() {
        // An unchanged bytecode image can report the same values and opcode counts.
        let error = check_runtime(Ok).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("{MODULE} initializer fell back to the interpreter")
        );
    }

    #[test]
    fn missing_control_or_missing_execution_fails() {
        for mode in ["default", "reachability-exact"] {
            assert!(check_shard(None, mode, 0, 64, false)
                .unwrap_err()
                .to_string()
                .contains("missing host opcode control"));
            assert!(check_shard(None, mode, 0, 64, true).is_ok());
            assert!(check_shard(None, mode, 1, 64, false).is_ok());
            let fabricated = Frozen {
                image: &[],
                entries: &[],
            };
            assert!(check_shard(Some(&fabricated), mode, 1, 64, false).is_err());
            assert!(check_shard(Some(&fabricated), mode, 0, 64, false).is_err());
        }
        let hits = HOST_OPCODES.map(|op| (op, 1));
        assert!(witness(&hits).is_ok());
        for omitted in HOST_OPCODES {
            let partial: Vec<_> = hits
                .iter()
                .copied()
                .filter(|(op, _)| *op != omitted)
                .collect();
            assert!(witness(&partial)
                .unwrap_err()
                .to_string()
                .contains(&format!("{omitted:?}")));
        }
    }
}
