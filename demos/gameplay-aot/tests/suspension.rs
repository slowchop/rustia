#![cfg(feature = "aot-evidence")]

use rustia::{AotExecutionMode, Result, Rustia, RustiaBuilder};
use std::sync::{Arc, Mutex};

rustia::bundles!(scripts);

const MODES: [AotExecutionMode; 2] = [AotExecutionMode::Enabled, AotExecutionMode::InterpreterOnly];

fn install(builder: RustiaBuilder, seed: i32) -> Result<(Rustia, Arc<Mutex<Vec<i32>>>)> {
    let mut vm = builder.build()?;
    let changes = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&changes);
    vm.add_effect_fn("changed", move |value: i32| {
        observed.lock().unwrap().push(value);
        Ok(())
    })?;
    let globals = vm.globals()?;
    let exports = scripts::SUSPENSION.run(&mut vm)?;
    for (name, value) in [
        "stages",
        "dynamic",
        "fail",
        "trace",
        "protect",
        "wrap_failure",
        "wrapped_chain",
    ]
    .into_iter()
    .zip(exports)
    {
        globals.set_live(&mut vm, name, &value)?;
    }
    let closures = scripts::CLOSURES.run(&mut vm)?;
    globals.set_live(&mut vm, "with_prefix", &closures[2])?;
    vm.insert_global("seed", seed)?;
    Ok((vm, changes))
}

// Each resume has its own evidence window. Prior entry into advance cannot
// satisfy a check after suspension.
fn resume(vm: &mut Rustia, mode: AotExecutionMode, check: &str) -> Result<()> {
    vm.start_aot_evidence(mode);
    vm.load(check).source_name("resume.luau").exec()?;
    let report = vm.take_aot_evidence().unwrap();
    let advance = report
        .bodies()
        .find(|r| r.packaged && r.name == Some("advance"))
        .unwrap();
    match mode {
        AotExecutionMode::Enabled => {
            assert!(advance.generated > 0);
            report.require_packaged_aot()?;
        }
        AotExecutionMode::InterpreterOnly => {
            assert!(advance.generated == 0 && advance.interpreted > 0)
        }
    }
    Ok(())
}

#[test]
fn independent_vms_resume_retained_generated_closures_without_replaying_effects() -> Result<()> {
    for mode in MODES {
        let (mut a, log_a) = install(RustiaBuilder::standard(), 10)?;
        let (mut b, log_b) = install(RustiaBuilder::standard(), 100)?;
        for vm in [&mut a, &mut b] {
            vm.exec(
                r#"
                local advance = stages(seed)
                local record = changed
                local function drive() return with_prefix(advance, 2) end
                getfenv(advance).changed = function(value)
                    assert(debug.info(2, "f") == advance)
                    assert(debug.info(3, "f") == with_prefix)
                    assert(debug.info(4, "f") == drive)
                    assert(debug.info(5, "f") == nil)
                    record(value)
                end
                worker = coroutine.create(drive)
            "#,
            )?;
        }
        let first = "local a=table.pack(coroutine.resume(worker)); assert(a.n==3 and a[1] and a[2]==seed+2 and a[3]==nil)";
        let second = "local a=table.pack(coroutine.resume(worker, 3, 'tag')); assert(a.n==3 and a[1] and a[2]==seed+5 and a[3]=='tag')";
        let third = "local a=table.pack(coroutine.resume(worker, 7)); assert(a.n==4 and a[1] and a[2]=='prefix' and a[3]==seed+12 and a[4]==nil)";
        resume(&mut a, mode, first)?;
        resume(&mut b, mode, first)?;
        resume(&mut a, mode, second)?;
        resume(&mut a, mode, third)?;
        a.exec("assert(coroutine.status(worker)=='dead'); local ok, err=coroutine.resume(worker); assert(not ok and string.find(err,'dead')); assert(coroutine.close(worker))")?;
        b.exec("assert(coroutine.status(worker)=='suspended'); assert(coroutine.close(worker)); local ok, err=coroutine.resume(worker); assert(not ok and string.find(err,'dead'))")?;
        assert_eq!(*log_a.lock().unwrap(), [12, 15, 22]);
        assert_eq!(*log_b.lock().unwrap(), [102]);
    }
    Ok(())
}

#[test]
fn dynamic_guest_routes_back_to_packaged_code_and_propagates_the_original_error() -> Result<()> {
    let mut traces = Vec::new();
    for mode in MODES {
        let (mut vm, log) = install(RustiaBuilder::live(), 0)?;
        vm.start_aot_evidence(mode);
        let stack: String = vm
            .load(
                r#"
local source = "local target, val=...\nlocal result=target(val)\nreturn result"
local stack = dynamic(source, trace)
local token = {}
local calls = 0
local function handler(value)
    assert(value == token)
    calls += 1
    return value
end
local ok, value = protect(dynamic, handler, source, fail, token)
assert(not ok and value == token and calls == 1)
local caught, original = pcall(dynamic, source, fail, token)
assert(not caught and original == token)
return stack
"#,
            )
            .source_name("driver.luau")
            .eval()?;
        let frames: Vec<_> = stack.lines().collect();
        assert_eq!(frames.len(), 5, "{stack}");
        assert_eq!(frames[0], "cross");
        assert!(
            frames[1].ends_with("suspension.luau:28 function trace"),
            "{stack}"
        );
        assert_eq!(frames[2], "runtime-edit.luau:2");
        assert!(
            frames[3].ends_with("suspension.luau:19 function dynamic"),
            "{stack}"
        );
        assert_eq!(frames[4], "driver.luau:3");

        assert_eq!(*log.lock().unwrap(), [-5, -5]);
        let evidence = vm.take_aot_evidence().unwrap();
        assert!(evidence.bodies().any(|r| !r.packaged
            && r.module == "runtime-edit.luau"
            && r.generated == 0
            && r.interpreted > 0));
        for name in ["dynamic", "trace", "fail", "protect"] {
            assert!(
                evidence.bodies().any(|r| r.packaged
                    && r.name == Some(name)
                    && match mode {
                        AotExecutionMode::Enabled => r.generated > 0 && r.interpreted == 0,
                        AotExecutionMode::InterpreterOnly => r.generated == 0 && r.interpreted > 0,
                    }),
                "{name} in {mode:?}"
            );
        }
        traces.push(stack);
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn wrapped_error_after_a_yield_keeps_its_guest_source_location() -> Result<()> {
    for mode in MODES {
        let (mut vm, log) = install(RustiaBuilder::standard(), 0)?;
        vm.start_aot_evidence(mode);
        vm.exec("wrapped=coroutine.wrap(wrap_failure); assert(wrapped('broken')=='waiting')")?;
        let err = vm
            .load("wrapped()")
            .source_name("last-resume.luau")
            .exec()
            .unwrap_err();
        let location = err.source_location().unwrap();
        assert!(location.source.ends_with("suspension.luau"), "{err}");
        assert_eq!(location.line, 24);
        assert!(err.to_string().contains("broken"), "{err}");
        vm.exec(
            r#"
            local token = {}
            local wrap = coroutine.wrap(wrap_failure)
            assert(wrap(token) == "waiting")
            local ok, payload = pcall(wrap)
            assert(not ok and payload == token)
            local thread = coroutine.create(wrap_failure)
            assert(coroutine.resume(thread, token))
            local done, err = coroutine.resume(thread)
            assert(not done and err == token)
            local closed, original = coroutine.close(thread)
            assert(not closed and original == token)
            assert(coroutine.close(thread))
        "#,
        )?;
        assert_eq!(*log.lock().unwrap(), [-5, -5, -5]);
        if mode == AotExecutionMode::Enabled {
            vm.take_aot_evidence().unwrap().require_packaged_aot()?;
        }
    }
    Ok(())
}

#[test]
fn protected_handlers_and_native_callbacks_keep_their_yield_boundaries() -> Result<()> {
    for mode in MODES {
        let (mut vm, log) = install(RustiaBuilder::standard(), 0)?;
        vm.start_aot_evidence(mode);
        vm.load(
            r#"
            local token = {}
            local handlers = 0
            for _, action in {"fail", "yield"} do
                local co = coroutine.create(function()
                    return protect(wrap_failure, function(value)
                        handlers += 1
                        assert(value == token)
                        if action == "fail" then error("handler failed") end
                        return coroutine.yield("blocked")
                    end, token)
                end)
                local started, waiting = coroutine.resume(co)
                assert(started and waiting == "waiting")
                local done, caught, message = coroutine.resume(co)
                assert(done and not caught and message == "error in error handling")
                assert(coroutine.status(co) == "dead")
            end
            assert(handlers == 2)
            local co = coroutine.create(function()
                local ok, message = pcall(tostring, setmetatable({}, {__tostring = function()
                    local advance = stages(20)
                    advance(1)
                    return "unreachable"
                end}))
                assert(not ok and string.find(message, "yield"))
                return coroutine.isyieldable()
            end)
            local done, yieldable = coroutine.resume(co)
            assert(done and yieldable and coroutine.status(co) == "dead")
        "#,
        )
        .source_name("protected.luau")
        .exec()?;
        assert_eq!(*log.lock().unwrap(), [-5, -5, 21]);
        if mode == AotExecutionMode::Enabled {
            vm.take_aot_evidence().unwrap().require_packaged_aot()?;
        }
    }
    Ok(())
}

#[test]
fn wrapped_recursion_keeps_the_host_limit_and_recovers_on_the_next_call() -> Result<()> {
    for mode in MODES {
        let (mut vm, _) = install(RustiaBuilder::standard().recursion_limit(24), 0)?;
        vm.start_aot_evidence(mode);
        let error = vm.exec("wrapped_chain(201)").unwrap_err();
        let rustia::ErrorKind::Vm(vm_error) = error.kind() else {
            panic!("{error}")
        };
        assert!(matches!(
            vm_error.kind(),
            rustia::VmErrorKind::RecursionLimit { limit: 24 }
        ));
        vm.exec("local count, ok = wrapped_chain(3); assert(count == 3 and ok)")?;
        let evidence = vm.take_aot_evidence().unwrap();
        let worker = evidence
            .bodies()
            .find(|r| r.packaged && r.name == Some("worker"))
            .unwrap();
        match mode {
            AotExecutionMode::Enabled => assert!(worker.generated > 0 && worker.interpreted == 0),
            AotExecutionMode::InterpreterOnly => {
                assert!(worker.generated == 0 && worker.interpreted > 0)
            }
        }
    }
    Ok(())
}
