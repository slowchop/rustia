#![cfg(feature = "aot-evidence")]

use rustia::{
    AotExecutionMode, Effects, Function, HostContext, HostModule, HostSchema, Input,
    InvocationLimits, Profile, Result, Rustia, RustiaBuilder, ServiceClock, ServiceEntropy,
    VmErrorKind,
};
use std::sync::{Arc, Mutex};

rustia::bundles!(scripts);

const MODES: [AotExecutionMode; 2] = [AotExecutionMode::InterpreterOnly, AotExecutionMode::Enabled];

fn receipt<S: HostSchema>(vm: &mut Rustia<S>, mode: AotExecutionMode, names: &[Option<&str>]) {
    let report = vm.take_aot_evidence().unwrap();
    let packaged: Vec<_> = report.bodies().filter(|b| b.packaged).collect();
    for &name in names {
        assert!(
            packaged.iter().any(|b| b.name == name),
            "missing {name:?} in {mode:?}"
        );
    }
    match mode {
        AotExecutionMode::Enabled => report.require_packaged_aot().unwrap(),
        AotExecutionMode::InterpreterOnly => {
            assert!(!packaged.is_empty());
            assert!(packaged
                .iter()
                .all(|b| b.interpreted > 0 && b.generated == 0));
        }
    }
}

fn install(vm: &mut Rustia) -> Result<()> {
    let exports = scripts::POLICY.run(vm)?;
    vm.globals()?.set_live(vm, "policy", &exports[0])
}

fn compute(vm: &mut Rustia) -> Result<Function> {
    Ok(vm
        .load("return policy.compute")
        .eval_live()?
        .as_function(vm)?
        .unwrap())
}

#[test]
fn allocation_failure_keeps_completed_effects_and_rolls_back_failed_installation() -> Result<()> {
    let mut locations = Vec::new();
    for mode in MODES {
        let mut vm = RustiaBuilder::standard()
            .memory_limit_bytes(256 * 1024)
            .build()?;
        vm.exec("shared = {value = 7}; setup_size = 1000000")?;
        let log = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&log);
        vm.add_effect_fn("observe", move |value: i32| {
            observed.lock().unwrap().push(value);
            Ok(())
        })?;
        vm.start_aot_evidence(mode);
        let error = scripts::POLICY.run(&mut vm).unwrap_err();
        assert!(
            matches!(
                error.as_vm_error().map(|e| e.kind()),
                Some(VmErrorKind::OutOfMemory)
            ),
            "{error}"
        );
        locations.push(error.source_location().unwrap().line);
        receipt(&mut vm, mode, &[None]);
        vm.exec("assert(shared.value == 7 and shared.allocation == nil); setup_size = nil")?;
        install(&mut vm)?;
        let worker = compute(&mut vm)?;
        vm.start_aot_evidence(mode);
        let error = worker.call::<_, i32>(&mut vm, 1_000_000).unwrap_err();
        assert!(
            matches!(
                error.as_vm_error().map(|e| e.kind()),
                Some(VmErrorKind::OutOfMemory)
            ),
            "{error}"
        );
        locations.push(error.source_location().unwrap().line);
        assert_eq!(worker.call::<_, (i32, i32)>(&mut vm, 11)?, (11, 2));
        receipt(&mut vm, mode, &[Some("compute")]);
        assert_eq!(*log.lock().unwrap(), [8, 1, 2]);
    }
    assert_eq!(locations, [5, 12, 5, 12]);
    Ok(())
}

#[test]
fn automatic_weak_collection_preserves_metamethod_and_suspended_registers() -> Result<()> {
    for profile in [
        Profile::LuauCompat,
        Profile::ReproducibleStandard,
        Profile::DeterministicSim,
    ] {
        let mut results = Vec::new();
        for mode in MODES {
            let mut vm = RustiaBuilder::standard()
                .profile(profile)
                .without_stdout()
                .build()?;
            vm.add_pure_fn("observe", |_: i32| Ok(()))?;
            install(&mut vm)?;
            vm.start_aot_evidence(mode);
            let result: Vec<i32> = vm
                .load(
                    r#"
                local weak = setmetatable({}, {__mode = 'v'})
                local work = coroutine.create(policy.survive)
                local ok, value = coroutine.resume(work, weak)
                assert(ok and value == 42, tostring(value))
                policy.populate(weak)
                local during = policy.sweep(weak, "gone")
                assert(policy.held_value(weak) == 41)
                local done, last = coroutine.resume(work)
                assert(done and last == 43, tostring(last))
                local after = policy.sweep(weak, "held")
                assert(weak.held == nil and coroutine.status(work) == 'dead')
                return { during, after }
            "#,
                )
                .eval()?;
            assert!(
                result.len() == 2 && result.iter().all(|&n| n > 1),
                "{result:?}"
            );
            receipt(
                &mut vm,
                mode,
                &[Some("survive"), Some("sweep"), Some("populate")],
            );
            results.push(result);
        }
        assert_eq!(
            results[0], results[1],
            "{profile:?} changed the collection point"
        );
    }
    Ok(())
}

#[test]
fn service_selection_and_raw_numeric_results_match_each_luau_environment() -> Result<()> {
    for preset in ["luau", "standard", "sim", "live"] {
        let mut observations = Vec::new();
        for mode in MODES {
            let builder = match preset {
                "luau" => RustiaBuilder::standard().profile(Profile::LuauCompat),
                "standard" => RustiaBuilder::standard(),
                "sim" => RustiaBuilder::deterministic(),
                _ => RustiaBuilder::live()
                    .monotonic_clock(ServiceClock::from_nondeterministic_fn(|| 9.5))
                    .wall_clock(ServiceClock::from_nondeterministic_fn(|| 12345.))
                    .entropy(ServiceEntropy::fixed(27)),
            };
            let mut vm = builder.build()?;
            install(&mut vm)?;
            vm.start_aot_evidence(mode);
            let inspect = vm.load(r#"return function()
                local osType, clock, time, gc, loader, random = policy.environment()
                local _, again = policy.environment()
                if osType == "table" then assert(again >= clock) end
                local lo, hi, resultlo, resulthi = policy.bits(0x1234, 0x7ff80000)
                assert(lo == 0x1234 and hi == 0x7ff80000 and resultlo == 0 and resulthi == 0x7ff80000)
                lo, hi, resultlo, resulthi = policy.bits(0, 0x80000000)
                assert(lo == 0 and hi == 0x80000000 and resultlo == 0 and resulthi == 0)
                return osType, clock, again, time, gc, loader, random
            end"#).eval_live()?.as_function(&vm)?.unwrap();
            type ServiceReading = (
                String,
                Option<f64>,
                Option<f64>,
                Option<f64>,
                String,
                String,
                f64,
            );
            let observation: ServiceReading = inspect.call(&mut vm, ())?;
            receipt(&mut vm, mode, &[Some("environment"), Some("bits")]);
            observations.push(observation);
        }
        assert_eq!(observations[0], observations[1], "{preset}");
        let (os, clock, again, time, gc, loader, _) = &observations[0];
        match preset {
            "live" => {
                assert_eq!(
                    (clock, again, time),
                    (&Some(9.5), &Some(9.5), &Some(12345.0))
                );
                assert_eq!((gc.as_str(), loader.as_str()), ("function", "function"));
            }
            "sim" => {
                assert_eq!((clock, again, time), (&None, &None, &None));
                assert_eq!(
                    (os.as_str(), gc.as_str(), loader.as_str()),
                    ("nil", "nil", "nil")
                );
            }
            _ => {
                assert_eq!(os, "table");
                assert!(clock.unwrap() > 0.0 && again.unwrap() > clock.unwrap());
            }
        }
    }
    let mut puc = RustiaBuilder::puc51_compat().build()?;
    puc.start_aot_evidence(AotExecutionMode::Enabled);
    assert!(scripts::POLICY
        .run(&mut puc)
        .unwrap_err()
        .to_string()
        .contains("constructor ordering"));
    assert_eq!(puc.take_aot_evidence().unwrap().bodies().count(), 0);
    assert!(RustiaBuilder::deterministic()
        .monotonic_clock(ServiceClock::from_nondeterministic_fn(|| 0.))
        .build()
        .is_err());
    Ok(())
}

struct Schema;
impl HostSchema for Schema {
    type Input = i32;
    type Slots = ();
    type External = ();
    type Effect = i32;
    type SlotWrite = ();
    type Record = i32;
}
struct Decision {
    size: i32,
    external: (),
}
impl HostContext<Schema> for Decision {
    fn input(&self) -> &i32 {
        &self.size
    }
    fn slots(&self) -> &() {
        &()
    }
    fn external_mut(&mut self) -> &mut () {
        &mut self.external
    }
    fn record_effect(&self, _: u32, n: i32) -> i32 {
        n
    }
    fn record_slot_write(&self, _: u32, _: ()) -> i32 {
        unreachable!()
    }
    fn record_bytes(&self, _: &i32) -> u64 {
        4
    }
}

fn limits(fuel: u64) -> InvocationLimits {
    InvocationLimits::new(fuel)
        .with_max_records(2)
        .with_max_record_bytes(8)
}

#[test]
fn stateless_hardened_decision_sweeps_every_fuel_boundary_and_resets_after_failure() -> Result<()> {
    let entry = scripts::DECISION.stateless_entry()?;
    let nested = scripts::POLICY
        .stateless_entry()
        .err()
        .expect("a nested prototype must be rejected");
    assert!(
        matches!(nested.as_vm_error().map(|e| e.kind()), Some(VmErrorKind::InvalidProgram { reason }) if reason.contains("nested functions"))
    );
    let forbidden = scripts::GLOBAL_WRITE
        .stateless_entry()
        .err()
        .expect("hardened validation must reject global mutation");
    assert!(matches!(
        forbidden.as_vm_error().map(|e| e.kind()),
        Some(VmErrorKind::HardenedLeafViolation {
            feature: "global mutation"
        })
    ));
    assert_eq!(forbidden.source_location().unwrap().line, 1);
    let mut observations = Vec::new();
    for mode in MODES {
        let mut vm = RustiaBuilder::deterministic_leaf()
            .memory_limit_bytes(256 * 1024)
            .build_for_host::<Schema>()?;
        vm.install_host_module(
            HostModule::<Schema>::new("decision")
                .input("input", 2, |input: Input<'_, Schema>| *input.get())
                .effect("emit", 3, |mut effects: Effects<'_, Schema>, n: i32| {
                    effects.emit(n)
                }),
        )?;
        let mut context = Decision {
            size: 5,
            external: (),
        };
        let mut records = vec![-11];
        vm.start_aot_evidence(mode);
        let returned =
            vm.invoke_entry_into::<i32>(&mut context, limits(1000), &mut records, &entry)?;
        assert_eq!(*returned.value(), 5);
        assert_eq!(records, [-11, 5, 6]);
        let needed = returned.fuel_used();
        receipt(&mut vm, mode, &[None]);
        let mut failures = Vec::new();
        for fuel in 0..needed {
            let prior = vm.decision_epoch();
            vm.start_aot_evidence(mode);
            let err = vm
                .invoke_entry_into::<i32>(&mut context, limits(fuel), &mut records, &entry)
                .unwrap_err();
            assert!(
                matches!(err.as_vm_error().map(|e| e.kind()), Some(VmErrorKind::FuelExhausted{limit}) if *limit == fuel),
                "{err}"
            );
            failures.push(
                err.source_location()
                    .map(|site| (site.source.to_owned(), site.line)),
            );
            assert_eq!(records, [-11, 5, 6]);
            assert_eq!(vm.decision_epoch(), prior + 1);
            receipt(&mut vm, mode, &[None]);
        }
        for (policy, resource, allowed) in [
            (limits(needed).with_max_records(1), "effect-record count", 1),
            (
                limits(needed).with_max_record_bytes(7),
                "effect-record bytes",
                7,
            ),
        ] {
            let epoch = vm.decision_epoch();
            vm.start_aot_evidence(mode);
            let error = vm
                .invoke_entry_into::<i32>(&mut context, policy, &mut records, &entry)
                .unwrap_err();
            assert!(
                matches!(error.as_vm_error().map(|e| e.kind()), Some(VmErrorKind::HostResourceExhausted { resource: actual, limit }) if *actual == resource && *limit == allowed),
                "{error}"
            );
            assert!(error.source_location().is_none());
            assert_eq!(records, [-11, 5, 6]);
            assert_eq!(vm.decision_epoch(), epoch + 1);
            receipt(&mut vm, mode, &[None]);
        }
        vm.start_aot_evidence(mode);
        context.size = 1_000_000;
        let error = vm
            .invoke_entry_into::<i32>(&mut context, limits(10_000_000), &mut records, &entry)
            .unwrap_err();
        assert!(
            matches!(
                error.as_vm_error().map(|e| e.kind()),
                Some(VmErrorKind::OutOfMemory)
            ),
            "{error}"
        );
        assert_eq!(records, [-11, 5, 6]);
        // Hardened leaves keep allocation diagnostics redacted.
        assert!(error.source_location().is_none());
        receipt(&mut vm, mode, &[None]);
        vm.start_aot_evidence(mode);
        context.size = 5;
        let final_call =
            vm.invoke_entry_into::<i32>(&mut context, limits(needed), &mut records, &entry)?;
        assert_eq!(final_call.fuel_used(), needed);
        assert_eq!(records, [-11, 5, 6, 5, 6]);
        receipt(&mut vm, mode, &[None]);
        observations.push((needed, failures));
    }
    assert_eq!(observations[0], observations[1]);
    Ok(())
}

#[test]
fn host_panic_vm_ownership_and_epoch_are_checked_before_dispatch() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for mode in MODES {
        let mut owner = RustiaBuilder::standard().build()?;
        let mut other = RustiaBuilder::standard().build()?;
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&calls);
        owner.add_effect_fn("observe", move |_: i32| -> Result<()> {
            if seen.fetch_add(1, Ordering::SeqCst) == 0 {
                panic!("test callback stopped")
            }
            Ok(())
        })?;
        install(&mut owner)?;
        let saved = compute(&mut owner)?;
        other.start_aot_evidence(mode);
        let error = saved.call::<_, i32>(&mut other, 4).unwrap_err();
        assert!(
            matches!(
                error.as_vm_error().map(|e| e.kind()),
                Some(VmErrorKind::RetainedValueFromDifferentVm)
            ),
            "{error}"
        );
        assert_eq!(other.take_aot_evidence().unwrap().bodies().count(), 0);
        owner.start_aot_evidence(mode);
        let panic_error = saved.call::<_, i32>(&mut owner, 4).unwrap_err();
        assert!(
            matches!(
                panic_error.as_vm_error().map(|e| e.kind()),
                Some(VmErrorKind::HostPanicked { .. })
            ),
            "{panic_error}"
        );
        receipt(&mut owner, mode, &[Some("compute")]);
        owner.start_aot_evidence(mode);
        let poisoned = saved.call::<_, i32>(&mut owner, 4).unwrap_err();
        assert!(
            matches!(
                poisoned.as_vm_error().map(|e| e.kind()),
                Some(VmErrorKind::VmPoisoned)
            ),
            "{poisoned}"
        );
        assert_eq!(owner.take_aot_evidence().unwrap().bodies().count(), 0);
        owner.reset_decision()?;
        owner.start_aot_evidence(mode);
        let stale = saved.call::<_, i32>(&mut owner, 4).unwrap_err();
        assert!(
            matches!(
                stale.as_vm_error().map(|e| e.kind()),
                Some(VmErrorKind::StaleRetainedValue { .. })
            ),
            "{stale}"
        );
        assert_eq!(owner.take_aot_evidence().unwrap().bodies().count(), 0);
        install(&mut owner)?;
        let fresh = compute(&mut owner)?;
        owner.start_aot_evidence(mode);
        assert_eq!(fresh.call::<_, (i32, i32)>(&mut owner, 4)?, (4, 1));
        receipt(&mut owner, mode, &[Some("compute")]);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
    Ok(())
}

#[test]
fn exhaustion_after_a_real_resume_preserves_completed_effects_and_recovers() -> Result<()> {
    for fuel in [97, 134] {
        let mut locations = Vec::new();
        for mode in MODES {
            let mut vm = RustiaBuilder::standard().fuel(fuel).build()?;
            let log = Arc::new(Mutex::new(Vec::new()));
            let observed = Arc::clone(&log);
            vm.add_effect_fn("observe", move |value: i32| {
                observed.lock().unwrap().push(value);
                Ok(())
            })?;
            install(&mut vm)?;
            vm.start_aot_evidence(mode);
            vm.exec("worker = coroutine.create(policy.resumed_work); local ok, n = coroutine.resume(worker); assert(ok and n == 6)")?;
            receipt(&mut vm, mode, &[Some("resumed_work")]);
            assert_eq!(*log.lock().unwrap(), [11]);
            vm.start_aot_evidence(mode);
            let error = vm.exec("coroutine.resume(worker)").unwrap_err();
            assert!(
                matches!(error.as_vm_error().map(|e| e.kind()), Some(VmErrorKind::FuelExhausted { limit }) if *limit == fuel),
                "{error}"
            );
            let location = error.source_location().unwrap();
            assert!(location.source.ends_with("policy.luau"), "{error}");
            assert!(matches!(location.line, 69 | 70), "{error}");
            locations.push(location.line);
            receipt(&mut vm, mode, &[Some("resumed_work")]);
            vm.exec("local ok = coroutine.resume(worker); assert(not ok and coroutine.status(worker) == 'dead')")?;
            assert_eq!(compute(&mut vm)?.call::<_, (i32, i32)>(&mut vm, 3)?, (3, 1));
            assert_eq!(*log.lock().unwrap(), [11, 12, 1]);
        }
        assert_eq!(locations[0], locations[1]);
    }
    Ok(())
}
