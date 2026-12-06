#![cfg(any(
    target_os = "linux",
    target_os = "macos",
    all(target_os = "android", target_arch = "aarch64")
))]

use rustia::{LiveApply, Result, Rustia, RustiaBuilder};
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

rustia::bundles!(scripts);

struct ModFolder(PathBuf);

impl Drop for ModFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn packaged_helper_edit_preserves_a_suspended_swing_and_other_vm() -> Result<()> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let folder = ModFolder(
        std::env::temp_dir().join(format!("rustia-live-staged-{}-{stamp}", std::process::id())),
    );
    fs::create_dir(&folder.0).unwrap();

    let bundle = &scripts::LIVE_EDIT;
    let make_vm = || {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&hits);
        let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
        vm.add_effect_fn("apply_damage", move |id: i32, amount: f64| {
            log.lock().unwrap().push((id, amount));
        })?;
        Ok::<(Rustia, _), rustia::Error>((vm, hits))
    };
    let (mut edited, hits) = make_vm()?;
    let (mut stock, stock_hits) = make_vm()?;
    let mut mount = bundle.mount_live(&mut edited)?;
    let stock_mount = bundle.mount_live(&mut stock)?;
    mount.add_mod_directory(&folder.0, &["damage.luau"])?;

    let globals = edited.globals()?;
    globals.set_live(&mut edited, "old_swing", &mount.entry().as_value())?;
    edited.exec(
        r#"
        swing = coroutine.create(function() return old_swing(-10) end)
        local ok, phase = coroutine.resume(swing)
        assert(ok and phase == "winding up")
        old_swing = nil
    "#,
    )?;

    fs::write(
        folder.0.join("damage.luau"),
        b"return function(base) return base * 2 end",
    )
    .unwrap();
    mount.stage_mod_files()?;
    assert_eq!(mount.apply(&mut edited)?, LiveApply::Applied(1));

    assert_eq!(mount.entry().call::<_, f64>(&mut edited, 10.)?, 20.);
    assert_eq!(
        edited
            .eval::<f64>("local ok, hit = coroutine.resume(swing); assert(ok, hit); return hit")?,
        10.
    );
    assert_eq!(stock_mount.entry().call::<_, f64>(&mut stock, 10.)?, 10.);
    assert_eq!(*hits.lock().unwrap(), [(7, 20.), (7, 10.)]);
    assert_eq!(*stock_hits.lock().unwrap(), [(7, 10.)]);
    Ok(())
}

#[test]
fn compiled_reply_targets_only_its_published_revision() -> Result<()> {
    use rustia::LiveActivation;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let bundle = &scripts::LIVE_EDIT;
    let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
    vm.add_effect_fn("apply_damage", |_: i32, _: f64| ())?;
    let mut edited = bundle.mount_live(&mut vm)?;
    let mut stock = bundle.mount_live(&mut vm)?;
    let twice = b"return function(base) return base * 2 end";
    let triple = b"return function(base) return base * 3 end";
    edited.stage("damage.luau", Some(twice))?;
    assert_eq!(edited.apply(&mut vm)?, LiveApply::Applied(1));
    let first = edited.accepted_edit("damage.luau").unwrap();
    assert_eq!(first.path(), "damage.luau");
    assert_eq!(first.source(), twice);
    assert_eq!(
        stock.activate_scalar(&mut vm, &first, |_| panic!(
            "cross-mount callback installed"
        ))?,
        LiveActivation::Stale
    );

    edited.stage("damage.luau", Some(triple))?;
    assert_eq!(edited.apply(&mut vm)?, LiveApply::Applied(2));
    edited.stage("damage.luau", Some(twice))?;
    assert_eq!(edited.apply(&mut vm)?, LiveApply::Applied(3));
    let current = edited.accepted_edit("damage.luau").unwrap();
    assert_eq!(
        edited.activate_scalar(&mut vm, &first, |_| panic!("stale callback installed"))?,
        LiveActivation::Stale
    );

    let first_hit = edited.entry().call::<_, f64>(&mut vm, 10.)?;
    assert_eq!(first_hit, 20.);
    let calls = Arc::new(AtomicUsize::new(0));
    let entered = Arc::clone(&calls);
    edited.stage("damage.luau", Some(b"return function("))?;
    assert!(edited.apply(&mut vm).is_err());
    assert_eq!(
        edited.activate_scalar(&mut vm, &current, move |base| {
            entered.fetch_add(1, Ordering::Relaxed);
            base * 2.
        })?,
        LiveActivation::Activated
    );
    assert_eq!(edited.entry().call::<_, f64>(&mut vm, 10.)?, 20.);
    assert_eq!(stock.entry().call::<_, f64>(&mut vm, 10.)?, 10.);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(
        edited.activate_scalar(&mut vm, &current, |_| panic!(
            "duplicate callback installed"
        ))?,
        LiveActivation::Ineligible
    );
    Ok(())
}

#[cfg(all(
    feature = "player-jit",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[test]
fn edited_helper_runs_native_after_background_compilation() -> Result<()> {
    use rustia::LiveActivation;
    use rustia_player_jit::{Dispatch, NativeCode, PlayerCompiler};
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::{Duration, Instant},
    };

    let bundle = &scripts::LIVE_EDIT;
    let mut vm = RustiaBuilder::standard()
        .fuel(10_000_000)
        .memory_limit_bytes(64 * 1024 * 1024)
        .aot_bundle(bundle)
        .build()?;
    let score = Arc::new(Mutex::new(0.));
    let host_score = Arc::clone(&score);
    vm.add_effect_fn("apply_damage", move |_: i32, amount: f64| {
        *host_score.lock().unwrap() += amount;
    })?;
    let mut mount = bundle.mount_live(&mut vm)?;
    mount.stage(
        "damage.luau",
        Some(b"return function(base) return base * 2 end"),
    )?;
    assert_eq!(mount.apply(&mut vm)?, LiveApply::Applied(1));
    let edit = mount.accepted_edit("damage.luau").unwrap();

    let mut compiler = PlayerCompiler::new(8 * 1024 * 1024, 8 * 1024 * 1024).unwrap();
    let id = compiler.register().unwrap();
    compiler.queue(id);
    assert_eq!(
        compiler
            .dispatch(|_| Some((edit.clone(), edit.shared_source())))
            .unwrap(),
        Dispatch::Submitted(id)
    );
    assert_eq!(mount.entry().call::<_, f64>(&mut vm, 10.)?, 20.);
    assert_eq!(*score.lock().unwrap(), 20.);
    let deadline = Instant::now() + Duration::from_secs(5);
    let reply = loop {
        if let Some(reply) = compiler.try_reply().unwrap() {
            break reply;
        }
        assert!(Instant::now() < deadline, "compiler did not reply");
        std::thread::yield_now();
    };
    assert_eq!(reply.mount, id);
    let edit = reply.input;
    let NativeCode::Scalar(code) = reply.code.unwrap() else {
        panic!("expected a scalar body");
    };

    let native_calls = Arc::new(AtomicUsize::new(0));
    let entered = Arc::clone(&native_calls);
    assert_eq!(
        mount.activate_scalar(&mut vm, &edit, move |argument| {
            entered.fetch_add(1, Ordering::Relaxed);
            code.call(argument)
        })?,
        LiveActivation::Activated
    );
    #[cfg(feature = "aot-evidence")]
    vm.start_aot_evidence(rustia::AotExecutionMode::Enabled);
    assert_eq!(mount.entry().call::<_, f64>(&mut vm, 10.)?, 20.);
    assert_eq!(*score.lock().unwrap(), 40.);
    assert_eq!(native_calls.load(Ordering::Relaxed), 1);
    #[cfg(feature = "aot-evidence")]
    {
        let evidence = vm.take_aot_evidence().expect("edited helper evidence");
        let mut rows = evidence.bodies().filter(|body| {
            body.module
                .strip_prefix("@rustia/bundle/")
                .and_then(|module| module.split_once('/'))
                .is_some_and(|(_, path)| path == edit.path())
        });
        let body = rows.next().expect("edited helper body executed");
        assert!(rows.next().is_none(), "expected one edited helper body");
        assert!(!body.packaged);
        assert_eq!(body.prototype, Some(0));
        assert_eq!(body.runtime_generated, 1);
        evidence.require_runtime_generated(body.module, body.prototype)?;

        vm.start_aot_evidence(rustia::AotExecutionMode::InterpreterOnly);
        assert_eq!(mount.entry().call::<_, f64>(&mut vm, 10.)?, 20.);
        assert_eq!(*score.lock().unwrap(), 60.);
        assert_eq!(native_calls.load(Ordering::Relaxed), 1);
        let fallback = vm
            .take_aot_evidence()
            .expect("interpreter control evidence");
        let diagnostic = fallback
            .require_runtime_generated(body.module, body.prototype)
            .unwrap_err()
            .to_string();
        assert!(
            diagnostic.contains("damage.luau prototype 0 fell back to the interpreter"),
            "{diagnostic}"
        );
    }
    Ok(())
}

#[cfg(all(
    feature = "player-jit",
    feature = "aot-evidence",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[test]
fn edited_numeric_loops_match_interpreter_and_stop_at_the_same_fuel_boundary() -> Result<()> {
    const SOURCE: &[u8] = br#"local bonus = 2
    return function(base)
        local total = bonus
        for i = 1, base do
            for j = 1, 3 do
                if i > j and j ~= 2 then
                    total = total + i * j
                end
            end
        end
        return total
    end"#;

    assert_loop_parity(SOURCE, &[(0., 2.), (1., 2.), (4., 23.)], false)
}

#[cfg(all(
    feature = "player-jit",
    feature = "aot-evidence",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[test]
fn edited_generic_loops_match_interpreter_across_iterator_calls() -> Result<()> {
    const SOURCE: &[u8] = br#"return function(base)
        local total = 0
        for _ in ipairs(items) do
            total = total + 1
        end
        for _, v in pairs(items) do
            total = total + v
        end
        for _, v in items do
            total = total + v
        end
        for _, v in advance, base, 0 do
            total = total + v
        end
        return total
    end"#;

    assert_loop_parity(SOURCE, &[(0., 15.), (1., 16.), (4., 25.)], true)
}

#[cfg(all(
    feature = "player-jit",
    feature = "aot-evidence",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
fn assert_loop_parity(source: &[u8], cases: &[(f64, f64)], iterator_calls: bool) -> Result<()> {
    use rustia::{AotExecutionMode, Function, InvocationLimits, LiveActivation, VmErrorKind};
    use rustia_player_jit::{Dispatch, NativeCode, PlayerCompiler};
    use std::time::{Duration, Instant};

    let bundle = &scripts::LIVE_EDIT;
    let make_vm = || -> Result<_> {
        let mut vm = RustiaBuilder::standard()
            .fuel(1_000)
            .aot_bundle(bundle)
            .build()?;
        vm.add_effect_fn("apply_damage", |_: i32, _: f64| {})?;
        vm.exec("items = {1, 2, 3}; function advance(limit, previous) if previous < limit then return previous + 1, previous + 1 end end")?;
        let mut mount = bundle.mount_live(&mut vm)?;
        mount.stage("damage.luau", Some(source))?;
        assert_eq!(mount.apply(&mut vm)?, LiveApply::Applied(1));
        Ok((vm, mount))
    };

    let (mut native_vm, mut mount) = make_vm()?;
    let (mut interp_vm, interpreted) = make_vm()?;
    let edit = mount.accepted_edit("damage.luau").expect("published edit");
    let mut compiler = PlayerCompiler::new(256 * 1024, 256 * 1024).unwrap();
    let id = compiler.register().unwrap();
    compiler.queue(id);
    assert_eq!(
        compiler
            .dispatch(|_| Some((edit.clone(), edit.shared_source())))
            .unwrap(),
        Dispatch::Submitted(id)
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let reply = loop {
        if let Some(reply) = compiler.try_reply().unwrap() {
            break reply;
        }
        assert!(Instant::now() < deadline, "compiler did not reply");
        std::thread::yield_now();
    };
    let NativeCode::Trace(code) = reply.code.unwrap() else {
        panic!("expected a compiled loop body");
    };
    assert_eq!(
        mount.activate_generated(&mut native_vm, &reply.input, move |frame, pc| {
            code.execute(frame, pc)
        })?,
        LiveActivation::Activated
    );

    let call = |vm: &mut Rustia, entry: &Function, input: f64, fuel| -> Result<(f64, u64)> {
        let result = vm.invoke(&mut (), InvocationLimits::new(fuel), |invocation| {
            entry.call_in::<_, _, f64>(invocation, input)
        })?;
        Ok((*result.value(), result.fuel_used()))
    };
    native_vm.start_aot_evidence(AotExecutionMode::Enabled);
    let mut last_fuel = 0;
    for &(input, expected) in cases {
        let interpreted_result = call(&mut interp_vm, interpreted.entry(), input, 1_000)?;
        let native_result = call(&mut native_vm, mount.entry(), input, 1_000)?;
        assert_eq!(interpreted_result.0, expected);
        assert_eq!(native_result, interpreted_result);
        last_fuel = interpreted_result.1;
    }
    let error_site = |error: rustia::Error| {
        assert!(matches!(
            error.as_vm_error().map(|error| error.kind()),
            Some(VmErrorKind::FuelExhausted { .. })
        ));
        let site = error
            .source_location()
            .expect("fuel exhaustion has a source location");
        let pc = error
            .as_vm_error()
            .and_then(|error| error.bytecode_pc())
            .expect("fuel exhaustion has a bytecode PC");
        (site.source.to_string(), site.line, error.source_span(), pc)
    };
    let interp_site = error_site(
        interpreted
            .entry()
            .call::<_, f64>(&mut interp_vm, 10_000.)
            .unwrap_err(),
    );
    let native_site = error_site(
        mount
            .entry()
            .call::<_, f64>(&mut native_vm, 10_000.)
            .unwrap_err(),
    );
    assert_eq!(native_site, interp_site);
    if !iterator_calls {
        assert!(native_site.0.ends_with("damage.luau"));
    }
    let evidence = native_vm.take_aot_evidence().expect("loop evidence");
    let mut rows = evidence.bodies().filter(|body| {
        body.module
            .strip_prefix("@rustia/bundle/")
            .and_then(|module| module.split_once('/'))
            .is_some_and(|(_, path)| path == edit.path())
    });
    let body = rows.next().expect("edited loop body executed");
    assert!(rows.next().is_none(), "expected one edited loop body");
    assert!(!body.packaged);
    assert_eq!(body.prototype, Some(0));
    evidence.require_runtime_generated(body.module, body.prototype)?;
    let entry_count = u64::try_from(cases.len() + 1).unwrap();
    if iterator_calls {
        assert!(body.runtime_generated > entry_count);
    } else {
        assert_eq!(body.runtime_generated, entry_count);
    }
    let &(input, expected) = cases.last().expect("at least one loop case");
    assert!(last_fuel > 0);
    for fuel in 0..last_fuel {
        let interpreter_error = call(&mut interp_vm, interpreted.entry(), input, fuel).unwrap_err();
        let native_error = call(&mut native_vm, mount.entry(), input, fuel).unwrap_err();
        assert!(
            matches!(
                native_error.as_vm_error().map(|error| error.kind()),
                Some(VmErrorKind::FuelExhausted { .. })
            ),
            "{native_error}"
        );
        assert_eq!(
            native_error.to_string(),
            interpreter_error.to_string(),
            "fuel {fuel}"
        );
        assert_eq!(
            native_error.source_span(),
            interpreter_error.source_span(),
            "fuel {fuel}"
        );
        assert_eq!(
            native_error
                .as_vm_error()
                .and_then(|error| error.bytecode_pc()),
            interpreter_error
                .as_vm_error()
                .and_then(|error| error.bytecode_pc()),
            "fuel {fuel}"
        );
    }
    assert_eq!(
        call(&mut native_vm, mount.entry(), input, last_fuel)?,
        (expected, last_fuel)
    );
    Ok(())
}

#[cfg(all(
    feature = "player-jit",
    feature = "aot-evidence",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[test]
fn native_initializer_runs_only_for_the_first_require_of_its_revision() -> Result<()> {
    use rustia::{AotExecutionMode, LiveActivation};
    use rustia_player_jit::{CompileTarget, Dispatch, NativeCode, PlayerCompiler};
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::{Duration, Instant},
    };

    let bundle = &scripts::LIVE_LAZY;
    let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
    let mut mount = bundle.mount_live(&mut vm)?;
    let mut compiler = PlayerCompiler::new(256 * 1024, 256 * 1024).unwrap();
    let id = compiler.register().unwrap();
    let source = b"local bonus = 2; return function(base) return base + bonus end";
    mount.stage("damage.luau", Some(source))?;
    assert_eq!(mount.apply(&mut vm)?, LiveApply::Applied(1));
    let edit = mount.accepted_edit("damage.luau").unwrap();
    compiler.queue(id);
    assert_eq!(
        compiler
            .dispatch_target(|_| {
                Some((
                    edit.clone(),
                    edit.shared_source(),
                    CompileTarget::Initializer,
                ))
            })
            .unwrap(),
        Dispatch::Submitted(id)
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let reply = loop {
        if let Some(reply) = compiler.try_reply().unwrap() {
            break reply;
        }
        assert!(Instant::now() < deadline, "compiler did not reply");
        std::thread::yield_now();
    };
    assert_eq!(reply.mount, id);
    let NativeCode::Initializer(code) = reply.code.unwrap() else {
        panic!("expected a compiled initializer");
    };
    let baseline = mount.retained_override_bytes();
    mount.set_retention_limit(baseline);
    assert_eq!(
        mount.activate_generated_initializer(&mut vm, &edit, |_, _| panic!(
            "exceeded the retention cap"
        ))?,
        LiveActivation::Ineligible
    );
    assert_eq!(mount.retained_override_bytes(), baseline);
    mount.set_retention_limit(baseline + 1024);
    let entries = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&entries);
    assert_eq!(
        mount.activate_generated_initializer(&mut vm, &reply.input, move |frame, pc| {
            seen.fetch_add(1, Ordering::Relaxed);
            code.execute(frame, pc)
        })?,
        LiveActivation::Activated
    );
    let charged = mount.retained_override_bytes();
    assert!(charged > baseline);
    assert!(charged <= baseline + 1024);
    mount.set_retention_limit(8 * 1024 * 1024);
    assert_eq!(
        mount.activate_generated_initializer(&mut vm, &edit, |_, _| panic!(
            "replaced initializer"
        ))?,
        LiveActivation::Ineligible
    );
    vm.start_aot_evidence(AotExecutionMode::Enabled);
    assert_eq!(mount.entry().call::<_, f64>(&mut vm, 10.)?, 12.);
    assert_eq!(mount.entry().call::<_, f64>(&mut vm, 20.)?, 22.);
    assert_eq!(entries.load(Ordering::Relaxed), 1);
    let evidence = vm.take_aot_evidence().expect("initializer evidence");
    let mut rows = evidence.bodies().filter(|body| {
        body.prototype.is_none()
            && body
                .module
                .strip_prefix("@rustia/bundle/")
                .and_then(|module| module.split_once('/'))
                .is_some_and(|(_, path)| path == edit.path())
    });
    let body = rows.next().expect("edited initializer executed");
    assert!(rows.next().is_none());
    assert!(!body.packaged);
    assert_eq!(body.runtime_generated, 1);
    evidence.require_runtime_generated(body.module, None)?;

    mount.stage(
        "damage.luau",
        Some(b"local bonus = 3; return function(base) return base + bonus end"),
    )?;
    assert_eq!(mount.apply(&mut vm)?, LiveApply::Applied(2));
    assert_eq!(
        mount
            .activate_generated_initializer(&mut vm, &edit, |_, _| panic!("accepted stale edit"))?,
        LiveActivation::Stale
    );
    assert_eq!(mount.entry().call::<_, f64>(&mut vm, 10.)?, 13.);
    let edit = mount.accepted_edit("damage.luau").unwrap();
    assert_eq!(
        mount.activate_generated_initializer(&mut vm, &edit, |_, _| panic!(
            "replayed an initializer"
        ))?,
        LiveActivation::Ineligible
    );
    assert_eq!(mount.entry().call::<_, f64>(&mut vm, 20.)?, 23.);
    assert_eq!(entries.load(Ordering::Relaxed), 1);
    Ok(())
}

#[cfg(all(
    feature = "player-jit",
    feature = "aot-evidence",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[test]
fn one_edit_promotes_two_prototypes_in_the_same_loaded_module() -> Result<()> {
    use rustia::{AotExecutionMode, LiveActivation};

    let bundle = &scripts::LIVE_EDIT;
    let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
    vm.add_effect_fn("apply_damage", |_: i32, _: f64| {})?;
    let mut mount = bundle.mount_live(&mut vm)?;
    mount.stage(
        "damage.luau",
        Some(
            br#"return function(base)
            local function twice(x)
                coroutine.yield(x)
                return x * 2
            end
            return twice(base) + 1
        end"#,
        ),
    )?;
    assert_eq!(mount.apply(&mut vm)?, LiveApply::Applied(1));
    let globals = vm.globals()?;
    globals.set_live(&mut vm, "current_hit", &mount.entry().as_value())?;
    vm.exec(
        "parked = coroutine.create(function() return current_hit(6) end)
         local ok, value = coroutine.resume(parked)
         assert(ok and value == 6)",
    )?;

    let edit = mount.accepted_edit("damage.luau").unwrap();
    promote_prototypes(&mut vm, &mut mount, &edit, &[1, 0])?;
    for index in [0, 1, 2] {
        assert_eq!(
            mount.activate_generated_prototype(&mut vm, &edit, index, |_, _| panic!(
                "duplicate or invalid prototype installed"
            ))?,
            LiveActivation::Ineligible
        );
    }

    let resumed = "local ok, value = coroutine.resume(parked); assert(ok, value); return value";
    vm.start_aot_evidence(AotExecutionMode::Enabled);
    assert_eq!(vm.eval::<f64>(resumed)?, 13.);
    let old = vm
        .take_aot_evidence()
        .expect("suspended prototype evidence");
    let mut old_indices = Vec::new();
    for body in old.bodies().filter(|body| {
        body.module
            .strip_prefix("@rustia/bundle/")
            .and_then(|module| module.split_once('/'))
            .is_some_and(|(_, path)| path == edit.path())
    }) {
        assert_eq!(body.generated, 0);
        assert!(body.interpreted > 0);
        old_indices.push(body.prototype.expect("resumed prototype"));
    }
    assert_eq!(old_indices, [0, 1]);

    vm.start_aot_evidence(AotExecutionMode::Enabled);
    vm.exec(
        "parked = coroutine.create(function() return current_hit(6) end)
         local ok, value = coroutine.resume(parked)
         assert(ok and value == 6)",
    )?;
    assert_eq!(vm.eval::<f64>(resumed)?, 13.);
    let report = vm.take_aot_evidence().expect("nested prototype evidence");
    let mut observed = Vec::new();
    for body in report.bodies().filter(|body| {
        body.module
            .strip_prefix("@rustia/bundle/")
            .and_then(|module| module.split_once('/'))
            .is_some_and(|(_, path)| path == edit.path())
    }) {
        assert!(!body.packaged);
        report.require_runtime_generated(body.module, body.prototype)?;
        observed.push(body.prototype.expect("called prototype"));
    }
    assert_eq!(observed, [0, 1]);
    Ok(())
}

#[cfg(all(
    feature = "player-jit",
    feature = "aot-evidence",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
fn promote_prototypes(
    vm: &mut Rustia,
    mount: &mut rustia::LiveAotMount,
    edit: &rustia::LiveAotEdit,
    indices: &[u32],
) -> Result<()> {
    use rustia::LiveActivation;
    use rustia_player_jit::{CompileTarget, Dispatch, NativeCode, PlayerCompiler};
    use std::time::{Duration, Instant};

    let mut compiler = PlayerCompiler::new(256 * 1024, 256 * 1024).unwrap();
    let id = compiler.register().unwrap();
    for &index in indices {
        compiler.queue(id);
        assert_eq!(
            compiler
                .dispatch_target(|_| {
                    Some((
                        edit.clone(),
                        edit.shared_source(),
                        CompileTarget::Prototype(index),
                    ))
                })
                .unwrap(),
            Dispatch::Submitted(id)
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let reply = loop {
            if let Some(reply) = compiler.try_reply().unwrap() {
                break reply;
            }
            assert!(Instant::now() < deadline, "compiler did not reply");
            std::thread::yield_now();
        };
        assert_eq!(reply.mount, id);
        let NativeCode::Prototype {
            index: compiled_index,
            body,
        } = reply.code.unwrap()
        else {
            panic!("expected the requested compiled prototype");
        };
        assert_eq!(compiled_index, index);
        assert_eq!(
            mount.activate_generated_prototype(
                vm,
                &reply.input,
                compiled_index,
                move |frame, pc| { body.execute(frame, pc) }
            )?,
            LiveActivation::Activated
        );
    }
    Ok(())
}

#[cfg(all(
    feature = "player-jit",
    feature = "aot-evidence",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[test]
fn edited_calls_keep_varargs_and_multiple_returns() -> Result<()> {
    use rustia::AotExecutionMode;

    let bundle = &scripts::LIVE_LAZY;
    let mut vm = RustiaBuilder::standard()
        .recursion_limit(30)
        .aot_bundle(bundle)
        .build()?;
    vm.exec("receiver = { echo = function(self, ...) assert(self == receiver); return ... end }")?;
    let mut mount = bundle.mount_live(&mut vm)?;
    mount.stage(
        "damage.luau",
        Some(
            br#"return function(base)
            local function forward(n, ...)
                if n == 0 then return ... end
                return forward(n - 1, ...)
            end
            local first, missing, last = receiver:echo(forward(base, base, nil, 7))
            return first, missing, last
        end"#,
        ),
    )?;
    assert_eq!(mount.apply(&mut vm)?, LiveApply::Applied(1));

    let entry = mount.entry().clone();
    assert_eq!(
        entry.call::<_, (i32, Option<i32>, i32)>(&mut vm, 4)?,
        (4, None, 7)
    );
    let interpreted_error = entry.call::<_, ()>(&mut vm, 100).unwrap_err();
    let edit = mount.accepted_edit("damage.luau").unwrap();
    promote_prototypes(&mut vm, &mut mount, &edit, &[0, 1])?;

    vm.start_aot_evidence(AotExecutionMode::Enabled);
    assert_eq!(
        entry.call::<_, (i32, Option<i32>, i32)>(&mut vm, 4)?,
        (4, None, 7)
    );
    let native_error = entry.call::<_, ()>(&mut vm, 100).unwrap_err();
    assert!(matches!(
        native_error.as_vm_error().map(|error| error.kind()),
        Some(rustia::VmErrorKind::RecursionLimit { limit: 30 })
    ));
    assert_eq!(native_error.to_string(), interpreted_error.to_string());
    assert_eq!(
        native_error
            .as_vm_error()
            .and_then(|error| error.bytecode_pc()),
        interpreted_error
            .as_vm_error()
            .and_then(|error| error.bytecode_pc())
    );
    assert_eq!(native_error.source_span(), interpreted_error.source_span());
    let report = vm.take_aot_evidence().expect("edited call evidence");
    let mut indices = Vec::new();
    for body in report.bodies().filter(|body| {
        body.module
            .strip_prefix("@rustia/bundle/")
            .and_then(|module| module.split_once('/'))
            .is_some_and(|(_, path)| path == edit.path())
    }) {
        report.require_runtime_generated(body.module, body.prototype)?;
        indices.push(body.prototype.expect("called prototype"));
    }
    assert_eq!(indices, [0, 1]);
    Ok(())
}

#[cfg(all(
    feature = "player-jit",
    feature = "aot-evidence",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[test]
fn edited_closures_mutate_call_local_cells_without_rebuilding_module_state() -> Result<()> {
    use rustia::AotExecutionMode;

    let bundle = &scripts::LIVE_LAZY;
    let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
    let mut mount = bundle.mount_live(&mut vm)?;
    mount.stage(
        "damage.luau",
        Some(
            br#"local bonus = 2
        return function(base)
            local score = base
            local function add(amount)
                score = score + amount + bonus
                return score
            end
            return add(1), add(3), score
        end"#,
        ),
    )?;
    assert_eq!(mount.apply(&mut vm)?, LiveApply::Applied(1));
    let entry = mount.entry().clone();
    assert_eq!(entry.call::<_, (i32, i32, i32)>(&mut vm, 10)?, (13, 18, 18));
    let edit = mount.accepted_edit("damage.luau").unwrap();
    promote_prototypes(&mut vm, &mut mount, &edit, &[0, 1])?;
    vm.start_aot_evidence(AotExecutionMode::Enabled);
    assert_eq!(entry.call::<_, (i32, i32, i32)>(&mut vm, 10)?, (13, 18, 18));
    assert_eq!(entry.call::<_, (i32, i32, i32)>(&mut vm, 20)?, (23, 28, 28));
    let report = vm.take_aot_evidence().expect("edited closure evidence");
    let mut observed = Vec::new();
    for body in report.bodies().filter(|body| {
        body.module
            .strip_prefix("@rustia/bundle/")
            .and_then(|module| module.split_once('/'))
            .is_some_and(|(_, path)| path == edit.path())
    }) {
        report.require_runtime_generated(body.module, body.prototype)?;
        observed.push(body.prototype.expect("called prototype"));
    }
    assert_eq!(observed, [0, 1]);

    mount.stage(
        "damage.luau",
        Some(b"local score = 0; return function(base) score += base; return score end"),
    )?;
    assert_eq!(
        mount.apply(&mut vm)?,
        LiveApply::FreshInstanceRequired {
            module: "damage.luau"
        }
    );
    assert_eq!(
        mount.entry().call::<_, (i32, i32, i32)>(&mut vm, 30)?,
        (33, 38, 38)
    );
    Ok(())
}

#[cfg(all(
    feature = "player-jit",
    feature = "aot-evidence",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[test]
fn native_tables_keep_identity_and_retain_metamethod_effects_after_yield() -> Result<()> {
    use rustia::AotExecutionMode;

    let bundle = &scripts::LIVE_LAZY;
    let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
    vm.exec(
        r#"
        backing = { reads = 0, writes = 0 }
        proxy = setmetatable({}, {
            __newindex = function(_, key, value)
                backing.writes += 1
                backing[key] = value
            end,
            __index = function(_, key)
                backing.reads += 1
                return backing[key]
            end,
        })
        function trailing_values() return 4, 7 end
        "#,
    )?;
    let mut mount = bundle.mount_live(&mut vm)?;
    mount.stage(
        "damage.luau",
        Some(
            br#"return function(base)
            local values = {base, trailing_values()}
            proxy.score = values[1] + #values
            local result = proxy.score
            coroutine.yield(result)
            return result, values[2], values[3], "score=" .. result
        end"#,
        ),
    )?;
    assert_eq!(mount.apply(&mut vm)?, LiveApply::Applied(1));
    let globals = vm.globals()?;
    globals.set_live(&mut vm, "current_hit", &mount.entry().as_value())?;
    let start = |vm: &mut Rustia, input, expected| -> Result<()> {
        vm.exec(format!(
            "action = coroutine.create(function() return current_hit({input}) end)
             local ok, score = coroutine.resume(action)
             assert(ok, score)
             assert(score == {expected})"
        ))
    };
    let finish = |vm: &mut Rustia, expected| {
        vm.exec(format!(
            "local ok, score, a, b, message = coroutine.resume(action)
             assert(ok and score == {expected} and a == 4 and b == 7 and message == 'score={expected}')"
        ))
    };

    start(&mut vm, 10, 13)?;
    finish(&mut vm, 13)?;

    let edit = mount.accepted_edit("damage.luau").unwrap();
    promote_prototypes(&mut vm, &mut mount, &edit, &[0])?;
    vm.start_aot_evidence(AotExecutionMode::Enabled);
    start(&mut vm, 20, 23)?;
    finish(&mut vm, 23)?;
    vm.exec("assert(backing.score == 23 and backing.reads == 2 and backing.writes == 2)")?;
    let report = vm.take_aot_evidence().expect("edited table evidence");
    let mut rows = report.bodies().filter(|body| {
        body.module
            .strip_prefix("@rustia/bundle/")
            .and_then(|module| module.split_once('/'))
            .is_some_and(|(_, path)| path == edit.path())
    });
    let body = rows.next().expect("edited table body ran");
    assert!(rows.next().is_none());
    assert_eq!(body.prototype, Some(0));
    assert!(body.runtime_generated >= 2);
    report.require_runtime_generated(body.module, body.prototype)?;
    Ok(())
}

#[cfg(all(
    feature = "player-jit",
    feature = "aot-evidence",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[test]
fn native_libraries_preserve_buffer_bytes_userdata_and_host_effects() -> Result<()> {
    use rustia::AotExecutionMode;

    let bundle = &scripts::LIVE_LAZY;
    let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
    let effects = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&effects);
    vm.add_effect_fn(
        "report_library",
        move |score: i32, reads: i32, writes: i32| {
            recorded.lock().unwrap().push((score, reads, writes));
        },
    )?;
    let mut mount = bundle.mount_live(&mut vm)?;
    let source = format!(
        "return function()
             local function exercise()
                 {}
             end
             local value, slots, data, slot, marker, order, compares, score, reads, writes = exercise()
             report_library(score, reads, writes)
             return value, slots, data, slot, marker, order, compares, score
         end",
        include_str!("../counter/library.luau")
    );
    mount.stage("damage.luau", Some(source.as_bytes()))?;
    assert_eq!(mount.apply(&mut vm)?, LiveApply::Applied(1));
    let globals = vm.globals()?;
    globals.set_live(&mut vm, "current_library", &mount.entry().as_value())?;
    let check = r#"
        local value, slots, data, slot, marker, order, compares, score = current_library()
        assert(value == 10 and slots == "a:zb" and data == "b\0ab\0a" and slot == "z")
        assert(marker == 98 and order == "1,2,3,4" and compares > 0 and score == 9)
        return compares
    "#;
    let comparisons = vm.eval::<i32>(check)?;
    assert_eq!(*effects.lock().unwrap(), [(9, 1, 1)]);

    let edit = mount.accepted_edit("damage.luau").unwrap();
    promote_prototypes(&mut vm, &mut mount, &edit, &[0, 1, 2, 3, 4])?;
    vm.start_aot_evidence(AotExecutionMode::Enabled);
    assert_eq!(vm.eval::<i32>(check)?, comparisons);
    assert_eq!(*effects.lock().unwrap(), [(9, 1, 1), (9, 1, 1)]);
    let report = vm.take_aot_evidence().expect("edited library evidence");
    let mut observed = Vec::new();
    for body in report.bodies().filter(|body| {
        body.module
            .strip_prefix("@rustia/bundle/")
            .and_then(|module| module.split_once('/'))
            .is_some_and(|(_, path)| path == edit.path())
    }) {
        report.require_runtime_generated(body.module, body.prototype)?;
        observed.push(body.prototype.expect("called prototype"));
    }
    assert_eq!(observed, [0, 1, 2, 3, 4]);
    Ok(())
}
