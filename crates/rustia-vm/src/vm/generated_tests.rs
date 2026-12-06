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
fn runtime_generated_body_follows_prototype_lifetime_and_execution_policy() {
    let program = Program::with_functions(
        Function::new(
            vec![
                Instruction::with_aux(Opcode::LoadFunction, 0, 0, 0, 0),
                Instruction::new(Opcode::Return, 0, 1, 0),
            ],
            1,
        ),
        vec![Constant::String(b"effect".to_vec()), Constant::Number(42.)],
        vec![Function::new(
            vec![
                Instruction::new(Opcode::LoadConst, 0, 0, 1),
                Instruction::with_aux(Opcode::SetGlobal, 0, 0, 0, 0),
                Instruction::new(Opcode::Return, 0, 0, 0),
            ],
            1,
        )],
    );
    let mut vm = Vm::new(Profile::ReproducibleStandard);
    let closure = vm.run(&program).unwrap();
    let root = vm.retain_value(closure).unwrap();
    let entries = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let lifetime = Arc::downgrade(&entries);
    let counter = entries.clone();
    assert!(vm
        .attach_runtime_generated(
            &root,
            Arc::new(move |frame, pc| {
                counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                store(frame, pc)
            }),
        )
        .unwrap());
    assert!(!vm.attach_runtime_generated(&root, Arc::new(store)).unwrap());

    vm.start_aot_evidence(AotExecutionMode::InterpreterOnly);
    vm.call_retained_function(closure, &[]).unwrap();
    assert_eq!(entries.load(std::sync::atomic::Ordering::Relaxed), 0);
    vm.take_aot_evidence().unwrap();

    vm.start_aot_evidence(AotExecutionMode::Enabled);
    vm.call_retained_function(closure, &[]).unwrap();
    assert_eq!(entries.load(std::sync::atomic::Ordering::Relaxed), 1);
    let report = vm.take_aot_evidence().unwrap();
    let counts = report.bodies().values().next().unwrap();
    assert_eq!((counts.generated, counts.interpreted), (1, 0));
    assert_eq!(
        vm.get_global_value("effect").unwrap().as_number(),
        Some(42.)
    );

    drop(entries);
    vm.collect_garbage();
    assert!(lifetime.upgrade().is_some());
    drop(root);
    vm.collect_garbage();
    assert!(lifetime.upgrade().is_none());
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

#[test]
fn scoped_host_calls_into_another_packaged_program_with_the_outer_fuel() {
    // Equivalent plain bytecode is installed alongside both linked Rust entries.
    // The outer function receives the dispatcher, the nested function, a table and its key.
    fn outer(frame: &mut GeneratedFrame<'_, '_>, pc: usize) -> Result<GeneratedExit> {
        frame.checkpoint(pc)?;
        match pc {
            0 => Ok(GeneratedExit::Call {
                next_pc: 1,
                dst: 1,
                count: 1,
                callee: 0,
                args_start: 1,
                args_len: 3,
            }),
            1 => Ok(GeneratedExit::Return { first: 1, count: 2 }),
            _ => Err(frame.invalid_pc(pc)),
        }
    }
    fn inner(frame: &mut GeneratedFrame<'_, '_>, pc: usize) -> Result<GeneratedExit> {
        match pc {
            0 => {
                frame.checkpoint(0)?;
                if !frame.get_index(0, 0, 1)? {
                    return Ok(GeneratedExit::Pending { next_pc: 1 });
                }
            }
            1 => {}
            _ => return Err(frame.invalid_pc(pc)),
        }
        frame.checkpoint(1)?;
        Ok(GeneratedExit::Return { first: 0, count: 1 })
    }
    struct Bridge {
        budgets: Vec<u64>,
    }
    impl VmHostDispatcher for Bridge {
        fn invoke(
            &mut self,
            _: &mut Vm,
            _: &(dyn std::any::Any + Send + Sync),
            _: &[Value],
        ) -> Result<Vec<Value>> {
            unreachable!("the scoped dispatcher owns guest re-entry")
        }
        fn invoke_scoped(
            &mut self,
            call: &mut VmHostCall<'_>,
            _: &(dyn std::any::Any + Send + Sync),
            args: &[Value],
        ) -> Result<Vec<Value>> {
            let site = call.source_location().cloned();
            assert_eq!(
                site.as_ref()
                    .map(|location| (location.source.as_ref(), location.line)),
                Some(("outer.luau", 11)),
            );
            self.budgets
                .push(call.with_parts(|_, state, _| state.fuel_remaining().unwrap()));
            call.with_parts(|vm, _, _| vm.collect_garbage());
            let result = call.call(self, args[0], &args[1..]);
            assert_eq!(call.source_location(), site.as_ref());
            self.budgets
                .push(call.with_parts(|_, state, _| state.fuel_remaining().unwrap()));
            call.with_parts(|vm, _, _| vm.collect_garbage());
            result
        }
    }
    let caller = Program::new(
        Function::with_params(
            vec![
                Instruction::with_aux(Opcode::Call, 1, 0, 1, 3),
                Instruction::new(Opcode::Return, 1, 2, 0),
            ],
            4,
            4,
        )
        .with_source_map(vec![crate::bytecode::InstructionSource {
            pc: 0,
            line: 11,
            span: None,
        }]),
        vec![],
    )
    .with_source_name(Some("outer.luau".into()))
    .with_packaged_module("outer.luau")
    .with_generated_bodies(Some(outer), &[])
    .unwrap();
    let nested = Program::new(
        Function::with_params(
            vec![
                Instruction::new(Opcode::GetIndex, 0, 0, 1),
                Instruction::new(Opcode::Return, 0, 1, 0),
            ],
            2,
            2,
        ),
        vec![],
    )
    .with_packaged_module("inner.luau")
    .with_generated_bodies(Some(inner), &[])
    .unwrap();
    for mode in [AotExecutionMode::Enabled, AotExecutionMode::InterpreterOnly] {
        // One outer Call, a host cost of 3, two inner instructions, one outer Return.
        for limit in [5, 6, 7] {
            let mut vm = Vm::with_settings(
                Profile::ReproducibleStandard,
                VmSettings {
                    initial_fuel: Some(limit),
                    ..VmSettings::default()
                },
            );
            let host = vm
                .register_host_function(HostFunctionOp::dispatched(
                    "bridge",
                    3,
                    OpCapability::Pure,
                    Arc::new(()),
                ))
                .unwrap();
            let globals = vm.retain_globals().unwrap();
            let outer = vm.retain_program_entry(caller.clone(), &globals).unwrap();
            let inner = vm.retain_program_entry(nested.clone(), &globals).unwrap();
            vm.start_aot_evidence(mode);
            let mut dispatcher = Bridge { budgets: vec![] };
            let mut state = vm.begin_execution();
            // Only the VM frame and active call own roots during the collections.
            let packet = vm.array_table(&[Value::number(42.)]);
            let key = Value::number(1.);
            let result = vm.call_retained_function_in(
                outer.value(&vm).unwrap(),
                &[host, inner.value(&vm).unwrap(), packet, key],
                &mut state,
                &mut dispatcher,
            );
            assert_eq!(dispatcher.budgets, [limit - 4, limit.saturating_sub(6)]);
            assert_eq!(state.fuel_remaining(), Some(0));
            if limit == 7 {
                let values = result.unwrap();
                assert_eq!(values.len(), 2);
                assert_eq!(values[0].as_number(), Some(42.));
                assert_eq!(values[1].as_table(), packet.as_table());
                assert_eq!(
                    vm.raw_table_get_value(values[1], key).unwrap().as_number(),
                    Some(42.)
                );
            } else {
                assert!(
                    matches!(result.unwrap_err().kind, ErrorKind::FuelExhausted {limit: used} if used == limit)
                );
            }
            let evidence = vm.take_aot_evidence().unwrap();
            assert_eq!(evidence.bodies().len(), 2);
            for (key, counts) in evidence.bodies() {
                assert!(matches!(key.module.as_str(), "outer.luau" | "inner.luau"));
                if mode == AotExecutionMode::Enabled {
                    assert!(counts.generated > 0 && counts.interpreted == 0);
                } else {
                    assert!(counts.interpreted > 0 && counts.generated == 0);
                }
            }
        }
    }
}

#[test]
fn metered_generated_coverage_and_collection_follow_each_original_instruction() {
    let body = Function::new(
        vec![
            Instruction::new(Opcode::LoadConst, 0, 0, 1),
            Instruction::with_aux(Opcode::SetGlobal, 0, 0, 0, 0),
            Instruction::new(Opcode::Return, 0, 0, 0),
        ],
        1,
    )
    .with_source_map(
        (0..3)
            .map(|pc| InstructionSource {
                pc,
                line: 12 + pc as u32,
                span: None,
            })
            .collect(),
    );
    let source = Program::with_functions(
        Function::new(
            vec![
                Instruction::with_aux(Opcode::LoadFunction, 0, 0, 0, 0),
                Instruction::new(Opcode::Return, 0, 1, 0),
            ],
            1,
        ),
        vec![Constant::String(b"effect".to_vec()), Constant::Number(42.)],
        vec![body],
    )
    .with_source_name(Some("policy.luau".into()))
    .with_packaged_module("policy.luau")
    .with_logical_units(Some(
        ProgramLogicalUnits::new(vec![1, 1], vec![vec![3, 1, 1]]).unwrap(),
    ))
    .with_generated_bodies(None, &[Some(store)])
    .unwrap();
    for profile in [
        Profile::LuauCompat,
        Profile::ReproducibleStandard,
        Profile::DeterministicSim,
        Profile::Puc51Compat,
    ] {
        for budget in 0..=5 {
            for mode in [AotExecutionMode::Enabled, AotExecutionMode::InterpreterOnly] {
                let mut vm = Vm::with_settings(
                    profile,
                    VmSettings {
                        deterministic_gc_interval: NonZeroU64::new(2).unwrap(),
                        enable_conformance_coverage: true,
                        enable_opcode_census: true,
                        ..VmSettings::default()
                    },
                );
                let function = vm.run(&source).unwrap();
                let root = vm.retain_value(function).unwrap();
                vm.reset_opcode_census();
                vm.start_aot_evidence(mode);
                let before = vm.executed_instructions();
                let mut execution = vm.begin_transactional_execution_with_fuel(Some(budget));
                let outcome = vm.call_retained_function_in(
                    root.value(&vm).unwrap(),
                    &[],
                    &mut execution,
                    &mut RejectHostDispatcher,
                );
                assert_eq!(execution.fuel_used(), budget);
                assert_eq!(vm.executed_instructions(), before + budget);
                assert_eq!(
                    vm.next_deterministic_collection_instruction(),
                    ((before + budget) / 2 + 1) * 2
                );
                assert_eq!(
                    vm.deterministic_collection_count(),
                    if profile.is_deterministic_sim() {
                        (before + budget) / 2
                    } else {
                        0
                    }
                );
                let executed = usize::try_from(budget.saturating_sub(2)).unwrap();
                let mut hits: Vec<_> = vm
                    .coverage_hits
                    .iter()
                    .map(|(site, &count)| (site.line, count))
                    .collect();
                hits.sort();
                let expected: Vec<_> = (0..executed).map(|i| (12 + i as u32, 1)).collect();
                assert_eq!(hits, expected);
                let counts = vm.opcode_census().unwrap();
                assert_eq!(counts.len(), executed);
                for op in [Opcode::LoadConst, Opcode::SetGlobal, Opcode::Return]
                    .iter()
                    .take(executed)
                {
                    assert!(counts.contains(&(*op, 1)));
                }
                let report = vm.take_aot_evidence().unwrap();
                assert_eq!(report.bodies().len(), 1);
                assert_eq!(
                    report.require_packaged_aot().is_ok(),
                    mode == AotExecutionMode::Enabled
                );
                if budget < 5 {
                    let err = outcome.unwrap_err();
                    assert!(matches!(err.kind, ErrorKind::FuelExhausted{limit} if limit == budget));
                    assert_eq!(err.pc, Some(executed));
                    assert_eq!(err.location.unwrap().line, 12 + executed as u32);
                } else {
                    assert!(outcome.unwrap().is_empty());
                }
                assert_eq!(
                    vm.get_global_value("effect").unwrap().as_number(),
                    (budget >= 4).then_some(42.)
                );
            }
        }
    }
}
