#![cfg(feature = "aot-evidence")]

use rustia::{AotExecutionMode, Result, Rustia, RustiaBuilder, Table};

rustia::bundles!(scripts);

fn caller(vm: &mut Rustia, seed: i32) -> Result<Table> {
    let env = vm
        .load("return setmetatable({}, {__index=getfenv()})")
        .eval_live()?
        .as_table(vm)?
        .unwrap();
    let closures = scripts::CLOSURES.run(vm)?;
    let names = [
        "factory",
        "choose",
        "with_prefix",
        "adjusted",
        "nested",
        "invoke_method",
        "receive",
        "descend",
        "separate_cells",
        "bind_varargs",
        "tail",
        "tail_without_results",
        "protected_round",
    ];
    assert_eq!(closures.len(), names.len());
    for (name, value) in names.iter().zip(&closures) {
        env.set_live(vm, *name, value)?;
    }
    env.set(vm, "seed", seed)?;
    vm.insert_global("initial_score", 10)?;
    let round = scripts::ROUND.run(vm)?;
    env.set_live(vm, "award", &round[1])?;
    Ok(env)
}

const EXERCISE: &str = r##"
local private = setmetatable({bonus=100}, {__index=getfenv(factory)})
setfenv(factory, private)
local change, read = factory(seed)
keep_change, keep_read = change, read
assert(getfenv(change) == private and getfenv(read) == private)
local other, other_read = factory(seed)
assert(change ~= other and read ~= other_read and change == keep_change)
local seen = table.pack(choose(true, change, award, 2, nil, 17, nil))
assert(seen.n == 4 and seen[1] == seed+102 and seen[2] == nil and seen[3] == 17 and seen[4] == nil)
assert(read() == seed+2 and other_read() == seed)
local alternate = table.pack(choose(false, change, award, 3))
assert(alternate.n == 2 and alternate[1] == 5 and alternate[2] == nil)
local prefixed = table.pack(with_prefix(change, 1, nil))
assert(prefixed.n == 3 and prefixed[1] == "prefix" and prefixed[2] == seed+103 and prefixed[3] == nil)
local short = table.pack(adjusted(read))
assert(short.n == 3 and short[1] == seed+3 and short[2] == nil and short[3] == nil)
local long = table.pack(adjusted(change, 1, nil, 8, 9, nil))
assert(long.n == 3 and long[1] == seed+104 and long[2] == nil and long[3] == 8)
local function identity(...) return ... end
local expanded = table.pack(nested(identity, change, 1, nil, 9, nil))
assert(expanded.n == 4 and expanded[1] == seed+105 and expanded[3] == 9 and expanded[4] == nil)
local receiver = { award = receive }
local method = table.pack(invoke_method(receiver, nil, 5, nil))
assert(method.n == 4 and method[1] == receiver and method[2] == nil and method[3] == 5 and method[4] == nil)
local swapped = table.pack(bind_varargs(1))
assert(swapped.n == 2 and swapped[1] == nil and swapped[2] == 1)
local lookups = 0
local proxy = setmetatable({}, {__index=function(object, key)
    assert(key == "award")
    lookups += 1
    return receive
end})
assert(invoke_method(proxy, 13) == proxy and lookups == 1)
local calls = 0
local function suspend(...)
    calls += 1
    return coroutine.yield(...)
end
local thread = coroutine.create(function()
    return with_prefix(nested, identity, suspend, 7, nil)
end)
local yielded = table.pack(coroutine.resume(thread))
assert(yielded.n == 3 and yielded[1] and yielded[2] == 7 and yielded[3] == nil)
local done = table.pack(coroutine.resume(thread, 21, nil, 23, nil))
assert(done.n == 6 and done[1] and done[2] == "prefix" and done[3] == 21
    and done[4] == nil and done[5] == 23 and done[6] == nil and calls == 1)
local first, second = separate_cells()
assert(first ~= second and first() == 1 and second() == 2)
local bounded, count = protected_round()
local protected = table.pack(bounded())
assert(count() == 3 and protected.n == 4 and protected[1] == true and protected[2] == true
    and protected[3] == 7 and protected[4] == nil)
return descend(7) == 42
"##;

#[test]
fn packaged_closures_share_cells_with_untyped_callers_and_keep_vm_ownership() -> Result<()> {
    for mode in [AotExecutionMode::Enabled, AotExecutionMode::InterpreterOnly] {
        let mut a = RustiaBuilder::standard()
            .aot_bundle(&scripts::CLOSURES)
            .build()?;
        let mut b = RustiaBuilder::standard()
            .aot_bundle(&scripts::CLOSURES)
            .build()?;
        for (vm, seed) in [(&mut a, 3), (&mut b, 80)] {
            vm.start_aot_evidence(mode);
            let env = caller(vm, seed)?;
            assert!(vm
                .load(EXERCISE)
                .source_name("runtime-caller.luau")
                .environment(&env)
                .eval::<bool>()?);
            let globals = vm.globals()?;
            for name in ["keep_read", "keep_change"] {
                let value = env.get(vm, name)?;
                globals.set_live(vm, name, &value)?;
            }
            let evidence = vm.take_aot_evidence().unwrap();
            assert!(evidence.bodies().any(|r| !r.packaged
                && r.module.contains("runtime-caller.luau")
                && r.interpreted > 0));
            for name in [
                "bounded",
                "change",
                "read",
                "choose",
                "nested",
                "invoke_method",
                "receive",
                "descend",
                "getter",
                "bind_varargs",
                "with_prefix",
                "adjusted",
                "award",
            ] {
                assert!(
                    evidence.bodies().any(|r| r.packaged
                        && r.name == Some(name)
                        && if mode == AotExecutionMode::Enabled {
                            r.generated > 0 && r.interpreted == 0
                        } else {
                            r.generated == 0 && r.interpreted > 0
                        }),
                    "callee {name} in {mode:?}"
                );
            }
            if mode == AotExecutionMode::Enabled {
                evidence.require_packaged_aot()?;
            }
        }
        assert_eq!(a.eval::<f64>("return keep_change(10)")?, 118.);
        assert_eq!(b.eval::<f64>("return keep_read()")?, 85.);
        assert_eq!(a.eval::<f64>("return keep_read()")?, 18.);
    }
    Ok(())
}

#[test]
fn compiled_recursion_obeys_the_configured_guest_depth_limit() -> Result<()> {
    let mut modes = Vec::new();
    for mode in [AotExecutionMode::Enabled, AotExecutionMode::InterpreterOnly] {
        let mut vm = RustiaBuilder::standard().recursion_limit(8).build()?;
        vm.start_aot_evidence(mode);
        let functions = scripts::CLOSURES.run(&mut vm)?;
        let descend = functions[7].as_function(&vm)?.unwrap();
        let mut observed = Vec::new();
        for depth in 0..12 {
            let result: Result<f64> = descend.call(&mut vm, depth);
            match result {
                Ok(v) => {
                    assert_eq!(v, 42.);
                    observed.push(true);
                }
                Err(e) => {
                    assert!(e.to_string().contains("recursion limit"), "{e}");
                    observed.push(false);
                }
            }
        }
        assert!(observed.contains(&true) && observed.contains(&false));
        if mode == AotExecutionMode::Enabled {
            vm.take_aot_evidence().unwrap().require_packaged_aot()?;
        }
        modes.push(observed);
    }
    assert_eq!(modes[0], modes[1]);
    Ok(())
}

#[test]
fn self_tail_calls_keep_all_guest_frames_and_charge_the_leaf_callback() -> Result<()> {
    for mode in [AotExecutionMode::Enabled, AotExecutionMode::InterpreterOnly] {
        let mut vm = RustiaBuilder::standard().recursion_limit(16).build()?;
        let functions = scripts::CLOSURES.run(&mut vm)?;
        let globals = vm.globals()?;
        globals.set_live(&mut vm, "tail", &functions[10])?;
        globals.set_live(&mut vm, "tail_without_results", &functions[11])?;
        vm.start_aot_evidence(mode);
        assert_eq!(
            vm.eval::<i32>("return tail(14, function() return 1 end)")?,
            1
        );
        let error = vm
            .eval::<i32>("return tail(15, function() return 1 end)")
            .unwrap_err();
        assert!(error.to_string().contains("recursion limit"), "{error}");
        vm.exec("tail_without_results(14, function() return 1 end)")?;
        let zero_result_error = vm
            .exec("tail_without_results(15, function() return 1 end)")
            .unwrap_err();
        assert!(
            zero_result_error.to_string().contains("recursion limit"),
            "{zero_result_error}"
        );
        vm.exec(
            r#"
            local function inspect()
                for level = 2, 5 do assert(debug.info(level, "f") == tail) end
                return debug.info(6, "f")
            end
            local function yielding()
                for level = 2, 5 do assert(debug.info(level, "f") == tail) end
                coroutine.yield("ready")
                return "done"
            end
            assert(tail(3, inspect) == debug.info(1, "f"))
            local co = coroutine.create(tail)
            local started, ready = coroutine.resume(co, 3, yielding)
            assert(started and ready == "ready")
            local finished, result = coroutine.resume(co)
            assert(finished and result == "done", tostring(result))
        "#,
        )?;
        if mode == AotExecutionMode::Enabled {
            vm.take_aot_evidence().unwrap().require_packaged_aot()?;
        }
    }
    Ok(())
}
