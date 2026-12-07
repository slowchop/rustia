use super::*;
use crate::{vm::AotCallback, Constant, Function, Instruction, Opcode, Profile, Value, Vm};
use std::sync::Arc;

fn factory(body: Function, constants: Vec<Constant>) -> Program {
    Program::with_functions(
        Function::new(
            vec![
                Instruction::with_aux(Opcode::LoadFunction, 0, 0, 0, 0),
                Instruction::new(Opcode::Return, 0, 1, 0),
            ],
            1,
        ),
        constants,
        vec![body],
    )
    .with_packaged_module("combat.luau")
}

#[test]
fn strict_runtime_evidence_rejects_mixed_execution() {
    let module =
        Program::new(Function::new(vec![], 1), vec![]).with_source_name(Some("edit.luau".into()));
    for (second, expected) in [
        (Executor::Interpreter, "fell back to the interpreter"),
        (Executor::Generated, "entered build-generated code"),
    ] {
        let mut report = AotEvidence::new(AotExecutionMode::Enabled);
        report.record(&module, None, Executor::RuntimeGenerated);
        assert!(report.require_runtime_generated("edit.luau", None).is_ok());
        report.record(&module, None, second);
        assert_eq!(
            report
                .require_runtime_generated("edit.luau", None)
                .unwrap_err(),
            format!("edit.luau initializer {expected}")
        );
    }
}

#[test]
fn runtime_program_entries_cover_initializer_and_prototype() {
    use crate::{GeneratedExit, ModuleResolver, ResolvedModule, VmSettings};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let main_entries = Arc::new(AtomicUsize::new(0));
    let prototype_entries = Arc::new(AtomicUsize::new(0));
    let observed_main = Arc::clone(&main_entries);
    let observed_prototype = Arc::clone(&prototype_entries);
    let program = Program::with_functions(
        Function::new(
            vec![
                Instruction::with_aux(Opcode::LoadFunction, 0, 0, 0, 0),
                Instruction::new(Opcode::Return, 0, 1, 0),
            ],
            1,
        ),
        Vec::new(),
        vec![Function::with_params(
            vec![Instruction::new(Opcode::Return, 0, 1, 0)],
            1,
            1,
        )],
    )
    .with_source_name(Some("runtime_module.luau".into()))
    .with_runtime_generated_bodies(
        Some(Arc::new(move |frame, pc| {
            assert_eq!(pc, 0);
            observed_main.fetch_add(1, Ordering::Relaxed);
            frame.checkpoint(0)?;
            frame.load_function(0, 0)?;
            frame.checkpoint(1)?;
            Ok(GeneratedExit::Return { first: 0, count: 1 })
        })),
        vec![Some(Arc::new(move |frame, pc| {
            assert_eq!(pc, 0);
            observed_prototype.fetch_add(1, Ordering::Relaxed);
            frame.checkpoint(0)?;
            Ok(GeneratedExit::Return { first: 0, count: 1 })
        }))],
    )
    .unwrap();

    let require = Program::new(
        Function::new(
            vec![
                Instruction::with_aux(Opcode::GetGlobal, 0, 0, 0, 0),
                Instruction::new(Opcode::LoadConst, 1, 0, 1),
                Instruction::with_aux(Opcode::Call, 0, 0, 1, 1),
                Instruction::new(Opcode::Return, 0, 1, 0),
            ],
            2,
        ),
        vec![
            Constant::String(b"require".to_vec()),
            Constant::String(b"runtime_module".to_vec()),
        ],
    );
    for (mode, expected_entries) in [
        (AotExecutionMode::Enabled, 1),
        (AotExecutionMode::InterpreterOnly, 0),
    ] {
        main_entries.store(0, Ordering::Relaxed);
        prototype_entries.store(0, Ordering::Relaxed);
        let module = program.clone();
        let mut vm = Vm::with_settings(
            Profile::ReproducibleStandard,
            VmSettings {
                module_resolver: Some(ModuleResolver::new(
                    move |_, _| Ok(ResolvedModule::new("runtime_module.luau", module.clone())),
                    true,
                )),
                ..VmSettings::default()
            },
        );
        vm.start_aot_evidence(mode);
        let function = vm.run(&require).unwrap();
        let cached = vm.run(&require).unwrap();
        assert_eq!(function.as_function(), cached.as_function());
        assert_eq!(
            vm.call_retained_function(function, &[Value::number(9.)])
                .unwrap()[0]
                .as_number(),
            Some(9.)
        );
        let evidence = vm.take_aot_evidence().unwrap();
        assert_eq!(main_entries.load(Ordering::Relaxed), expected_entries);
        assert_eq!(prototype_entries.load(Ordering::Relaxed), expected_entries);
        for prototype in [None, Some(0)] {
            assert_eq!(
                evidence
                    .require_runtime_generated("runtime_module.luau", prototype)
                    .is_ok(),
                mode == AotExecutionMode::Enabled,
            );
        }
    }
}

#[test]
fn evidence_observes_executor_and_provenance_independently() {
    let mut vm = Vm::new(Profile::ReproducibleStandard);
    let program = factory(
        Function::with_params(
            vec![
                Instruction::new(Opcode::Add, 0, 0, 0),
                Instruction::new(Opcode::Return, 0, 1, 0),
            ],
            1,
            1,
        ),
        Vec::new(),
    );
    let value = vm.run(&program).unwrap();
    let root = vm.retain_value(value).unwrap();
    assert!(vm
        .attach_aot_call(&root, AotCallback::Scalar(Arc::new(|x| x + x)))
        .unwrap());
    let external = Program::new(
        Function::new(vec![Instruction::new(Opcode::Halt, 0, 0, 0)], 1),
        Vec::new(),
    )
    .with_source_name(Some("combat.luau".into()));
    for mode in [AotExecutionMode::InterpreterOnly, AotExecutionMode::Enabled] {
        vm.start_aot_evidence(mode);
        vm.run(&external).unwrap();
        let results = vm
            .call_retained_function(value, &[Value::number(6.)])
            .unwrap();
        assert_eq!(results[0].as_number(), Some(12.));
        let report = vm.take_aot_evidence().unwrap();
        assert_eq!(report.bodies().len(), 2);
        for (body, counts) in report.bodies() {
            assert_eq!(body.module, "combat.luau");
            if body.origin == AotCodeOrigin::RuntimeSupplied {
                assert_eq!(body.prototype, None);
                assert_eq!((counts.generated, counts.interpreted), (0, 1));
            } else {
                assert_eq!(body.prototype, Some(0));
                let expected = if mode == AotExecutionMode::Enabled {
                    (1, 0)
                } else {
                    (0, 1)
                };
                assert_eq!((counts.generated, counts.interpreted), expected);
            }
        }
        assert_eq!(
            report.require_packaged_aot().is_ok(),
            mode == AotExecutionMode::Enabled
        );
        let diagnostic = report
            .require_runtime_generated("combat.luau", Some(0))
            .unwrap_err();
        let expected = if mode == AotExecutionMode::Enabled {
            "entered build-generated code"
        } else {
            "fell back to the interpreter"
        };
        assert!(diagnostic.contains(expected), "{diagnostic}");
    }
    vm.start_aot_evidence(AotExecutionMode::Enabled);
    vm.run(&external).unwrap();
    let report = vm.take_aot_evidence().unwrap();
    assert!(report
        .require_packaged_aot()
        .unwrap_err()
        .contains("no generated packaged body"));
    assert_eq!(
        report
            .require_runtime_generated("combat.luau", Some(0))
            .unwrap_err(),
        "combat.luau prototype 0 did not enter runtime-generated code"
    );
}

#[test]
fn evidence_identifies_packaged_continuation_resumed_inside_observation() {
    let mut vm = Vm::new(Profile::ReproducibleStandard);
    let mut body = Function::new(
        vec![
            Instruction::with_aux(Opcode::GetGlobal, 0, 0, 0, 0),
            Instruction::new(Opcode::LoadConst, 1, 0, 1),
            Instruction::new(Opcode::GetIndex, 0, 0, 1),
            Instruction::new(Opcode::LoadConst, 1, 0, 2),
            Instruction::with_aux(Opcode::Call, 0, 0, 1, 1),
            Instruction::new(Opcode::Return, 0, 1, 0),
        ],
        2,
    );
    body.debug_name = Some("combat_update".into());
    let program = factory(
        body,
        vec![
            Constant::String(b"coroutine".to_vec()),
            Constant::String(b"yield".to_vec()),
            Constant::Number(7.),
        ],
    );
    let function = vm.run(&program).unwrap();
    let library = vm.get_global_value("coroutine").unwrap();
    let create = vm.create_retained_string_bytes(b"create").unwrap();
    let resume = vm.create_retained_string_bytes(b"resume").unwrap();
    let create = vm
        .raw_table_get_value(library, create.value(&vm).unwrap())
        .unwrap();
    let resume = vm
        .raw_table_get_value(library, resume.value(&vm).unwrap())
        .unwrap();
    let thread = vm.call_retained_function(create, &[function]).unwrap()[0];
    let yielded = vm.call_retained_function(resume, &[thread]).unwrap();
    assert_eq!(yielded[1].as_number(), Some(7.));

    vm.start_aot_evidence(AotExecutionMode::Enabled);
    let returned = vm
        .call_retained_function(resume, &[thread, Value::number(42.)])
        .unwrap();
    assert_eq!(returned[1].as_number(), Some(42.));
    let report = vm.take_aot_evidence().unwrap();
    assert_eq!(report.bodies().len(), 1);
    let (body, counts) = report.bodies().first_key_value().unwrap();
    assert_eq!((counts.interpreted, counts.generated), (1, 0));
    assert_eq!(body.prototype, Some(0));
    let diagnostic = report.require_packaged_aot().unwrap_err();
    assert!(
        diagnostic.contains("combat.luau prototype 0 (combat_update)"),
        "{diagnostic}"
    );
}

#[test]
fn evidence_keeps_a_failing_initializer_after_rollback_and_reset() {
    let program = Program::new(
        Function::new(vec![Instruction::new(Opcode::LoadConst, 0, 0, 1)], 1),
        Vec::new(),
    )
    .with_packaged_module("broken.luau");
    let mut vm = Vm::new(Profile::ReproducibleStandard);
    vm.start_aot_evidence(AotExecutionMode::Enabled);
    vm.begin_guest_transaction().unwrap();
    assert!(vm.run(&program).is_err());
    vm.rollback_guest_transaction();
    vm.reset_decision().unwrap();
    assert!(vm
        .take_aot_evidence()
        .unwrap()
        .require_packaged_aot()
        .unwrap_err()
        .contains("broken.luau module initializer"));
}

#[test]
fn evidence_classifies_loadstring_source_at_the_runtime_boundary() {
    let settings = crate::VmSettings {
        loadstring_compiler: Some(|_, _, _| {
            // Model a compiler that returns a clone of a cached package input.
            Ok(Program::new(
                Function::new(
                    vec![
                        Instruction::new(Opcode::LoadConst, 0, 0, 0),
                        Instruction::new(Opcode::Return, 0, 1, 0),
                    ],
                    1,
                ),
                vec![Constant::Number(42.)],
            )
            .with_source_name(Some("combat.luau".into()))
            .with_packaged_module("combat.luau"))
        }),
        ..Default::default()
    };
    let mut vm = Vm::with_settings(Profile::ReproducibleStandard, settings);
    let loadstring = vm.get_global_value("loadstring").unwrap();
    let source = vm.create_retained_string_bytes(b"return 42").unwrap();
    vm.start_aot_evidence(AotExecutionMode::Enabled);
    let chunk = vm
        .call_retained_function(loadstring, &[source.value(&vm).unwrap()])
        .unwrap()[0];
    let result = vm.call_retained_function(chunk, &[]).unwrap();
    assert_eq!(result[0].as_number(), Some(42.));
    let report = vm.take_aot_evidence().unwrap();
    assert_eq!(report.bodies().len(), 1);
    assert_eq!(
        report.bodies().first_key_value().unwrap().0.origin,
        AotCodeOrigin::RuntimeSupplied
    );
    assert!(report.require_packaged_aot().is_err());
}
