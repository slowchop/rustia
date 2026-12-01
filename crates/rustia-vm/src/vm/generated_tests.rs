use super::*;
use crate::bytecode::InstructionSource;
use crate::ProgramLogicalUnits;

fn yielding(frame: &mut GeneratedFrame<'_, '_>, mut pc: usize) -> Result<GeneratedExit> {
    loop {
        frame.checkpoint(pc)?;
        match pc {
            0 => {
                if !frame.get_import(0, 2)? {
                    return Ok(GeneratedExit::Pending { next_pc: 1 });
                }
            }
            1 => frame.load_const(1, 3)?,
            2 => {
                return Ok(GeneratedExit::Call {
                    next_pc: 3,
                    dst: 0,
                    count: 1,
                    callee: 0,
                    args_start: 1,
                    args_len: 1,
                })
            }
            3 => frame.load_const(1, 4)?,
            4 => {
                if !frame.add(0, 0, 1)? {
                    return Ok(GeneratedExit::Pending { next_pc: 5 });
                }
            }
            5 => return Ok(GeneratedExit::Return { first: 0, count: 2 }),
            _ => return Err(frame.invalid_pc(pc)),
        }
        pc += 1;
    }
}

#[test]
fn generated_coroutine_resumes_at_next_pc_with_return_values_in_its_registers() {
    let program = Program::new(
        Function::new(
            vec![
                Instruction::with_aux(Opcode::GetImport, 0, 2, 0, 2),
                Instruction::new(Opcode::LoadConst, 1, 0, 3),
                Instruction::with_aux(Opcode::Call, 0, 0, 1, 1),
                Instruction::new(Opcode::LoadConst, 1, 0, 4),
                Instruction::new(Opcode::Add, 0, 0, 1),
                Instruction::new(Opcode::Return, 0, 2, 0),
            ],
            2,
        ),
        vec![
            Constant::String(b"coroutine".to_vec()),
            Constant::String(b"yield".to_vec()),
            Constant::Import(vec![0, 1]),
            Constant::Number(7.),
            Constant::Number(1.),
        ],
    )
    .with_packaged_module("yield.luau")
    .with_generated_bodies(Some(yielding), &[])
    .unwrap();
    for mode in [AotExecutionMode::Enabled, AotExecutionMode::InterpreterOnly] {
        let mut vm = Vm::new(Profile::ReproducibleStandard);
        let globals = vm.retain_globals().unwrap();
        let entry = vm.retain_program_entry(program.clone(), &globals).unwrap();
        let library = vm.get_global_value("coroutine").unwrap();
        let create = vm.create_retained_string_bytes(b"create").unwrap();
        let resume = vm.create_retained_string_bytes(b"resume").unwrap();
        let create = vm
            .raw_table_get_value(library, create.value(&vm).unwrap())
            .unwrap();
        let resume = vm
            .raw_table_get_value(library, resume.value(&vm).unwrap())
            .unwrap();
        let thread = vm
            .call_retained_function(create, &[entry.value(&vm).unwrap()])
            .unwrap()[0];
        vm.start_aot_evidence(mode);
        let yielded = vm.call_retained_function(resume, &[thread]).unwrap();
        assert_eq!(yielded[0].as_bool(), Some(true));
        assert_eq!(yielded[1].as_number(), Some(7.));
        let returned = vm
            .call_retained_function(resume, &[thread, Value::number(21.)])
            .unwrap();
        assert_eq!(returned.len(), 3);
        assert_eq!(returned[0].as_bool(), Some(true));
        assert_eq!(returned[1].as_number(), Some(22.));
        assert_eq!(returned[2].as_number(), Some(1.));
        let report = vm.take_aot_evidence().unwrap();
        let counts = report.bodies().values().next().unwrap();
        assert_eq!(report.bodies().len(), 1);
        if mode == AotExecutionMode::Enabled {
            assert_eq!(counts.generated, 2);
            assert_eq!(counts.interpreted, 0);
        } else {
            assert_eq!(counts.generated, 0);
            assert_eq!(counts.interpreted, 2);
        }
    }
}

fn store(frame: &mut GeneratedFrame<'_, '_>, mut pc: usize) -> Result<GeneratedExit> {
    loop {
        frame.checkpoint(pc)?;
        match pc {
            0 => frame.load_const(0, 1)?,
            1 => {
                if !frame.set_global(0, 0)? {
                    return Ok(GeneratedExit::Pending { next_pc: 2 });
                }
            }
            2 => return Ok(GeneratedExit::Return { first: 0, count: 0 }),
            _ => return Err(frame.invalid_pc(pc)),
        }
        pc += 1;
    }
}

#[test]
fn generated_quota_stop_matches_interpreter_before_effect_and_inside_fold() {
    let program = Program::new(
        Function::new(
            vec![
                Instruction::new(Opcode::LoadConst, 0, 0, 1),
                Instruction::with_aux(Opcode::SetGlobal, 0, 0, 0, 0),
                Instruction::new(Opcode::Return, 0, 0, 0),
            ],
            1,
        )
        .with_source_map(vec![
            InstructionSource {
                pc: 0,
                line: 12,
                span: None,
            },
            InstructionSource {
                pc: 1,
                line: 13,
                span: None,
            },
        ]),
        vec![Constant::String(b"effect".to_vec()), Constant::Number(42.)],
    )
    .with_source_name(Some("effect.luau".to_owned()))
    .with_packaged_module("effect.luau")
    .with_logical_units(Some(
        ProgramLogicalUnits::new(vec![3, 1, 1], vec![]).unwrap(),
    ))
    .with_generated_bodies(Some(store), &[])
    .unwrap();

    for mode in [AotExecutionMode::Enabled, AotExecutionMode::InterpreterOnly] {
        for (budget, stopped_pc, line) in [(2, 0, 12), (3, 1, 13)] {
            let mut vm = Vm::with_settings(
                Profile::ReproducibleStandard,
                VmSettings {
                    initial_fuel: Some(budget),
                    ..VmSettings::default()
                },
            );
            vm.start_aot_evidence(mode);
            let error = vm.run(&program).unwrap_err();
            assert!(matches!(error.kind, ErrorKind::FuelExhausted{limit} if limit==budget));
            assert_eq!(error.pc, Some(stopped_pc));
            assert_eq!(error.location.unwrap().line, line);
            assert_eq!(vm.executed_instructions(), budget);
            assert_eq!(
                vm.get_global_value("effect").unwrap().kind(),
                ValueKind::Nil
            );
            assert_eq!(
                vm.take_aot_evidence()
                    .unwrap()
                    .require_packaged_aot()
                    .is_ok(),
                mode == AotExecutionMode::Enabled
            );
        }
    }
}
