//! End-to-end generated table and iteration operations using the public bundle API.
use super::*;
use rustia::AotExecutionMode::{Enabled, InterpreterOnly};

#[test]
fn compiled_table_operations_and_iterators_match_the_reference() -> Result<()> {
    let bundle = &game_scripts::DATA;
    let mut observed_order = Vec::new();
    for mode in [Enabled, InterpreterOnly] {
        let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
        vm.insert_global("index_key", "other")?;
        vm.start_aot_evidence(mode);
        let v = bundle.run(&mut vm)?;
        assert_eq!(v.len(), 19);
        // Arrays and maps contribute 13+29+7; iterators contribute 30+9.
        assert_eq!(v[0].as_number(&vm)?, Some(88.0));
        assert_eq!(v[1].as_number(&vm)?, Some(8.0));
        assert_eq!(v[2].as_number(&vm)?, Some(12.0));
        assert_eq!(v[3].as_number(&vm)?, Some(-3.0));
        assert_eq!(v[4].as_number(&vm)?, Some(40.0));
        assert_eq!(
            v[5].string_bytes(&mut vm)?.as_deref(),
            Some(&b"metamethod\0!"[..])
        );
        assert_eq!(v[6].as_number(&vm)?, Some(3.0));
        assert_eq!(v[7].as_number(&vm)?, Some(3.0));
        observed_order.push(v[12].string_bytes(&mut vm)?.unwrap());
        assert!(v[13].raw_equal(&mut vm, &v[14])?);
        assert!(!v[13].raw_equal(&mut vm, &v[15])?);
        assert_eq!(v[16].as_number(&vm)?, Some(29.0));
        assert_eq!(v[17].as_number(&vm)?, Some(7.0));
        assert_eq!(v[18].as_number(&vm)?, Some(11.0));
        let evidence = vm.take_aot_evidence().unwrap();
        let packaged: Vec<_> = evidence.bodies().filter(|body| body.packaged).collect();
        assert_eq!(
            packaged.len(),
            12,
            "all eleven packaged callbacks must execute"
        );
        for (v, count) in v[8..].iter().zip([2., 2., 1., 8.]) {
            assert_eq!(v.as_number(&vm)?, Some(count));
        }
        if mode == Enabled {
            evidence.require_packaged_aot()?;
        } else {
            assert!(packaged
                .iter()
                .all(|body| body.generated == 0 && body.interpreted > 0));
        }
    }
    assert_eq!(observed_order[0], observed_order[1]);
    Ok(())
}

#[test]
fn compiled_iterators_and_constructor_resume_once_at_the_original_call_site() -> Result<()> {
    let bundle = &game_scripts::DATA;
    for mode in [Enabled, InterpreterOnly] {
        let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
        vm.insert_global("run_yields", true)?;
        vm.start_aot_evidence(mode);
        let functions = bundle.run(&mut vm)?;
        vm.globals()?.set_live(&mut vm, "collect", &functions[0])?;
        vm.exec(
            r#"
            local preparations = 0
            local steps = 0
            local function step(_, k)
                steps += 1
                if k == 0 then
                    return 1, coroutine.yield("step")
                end
            end
            local sequence = setmetatable({}, {__iter = function()
                preparations += 1
                return step, 1, 0
            end})
            local co = coroutine.create(function()
                return collect(step, sequence, function() return coroutine.yield("append") end)
            end)
            local ok, value = coroutine.resume(co)
            assert(ok and value == "step")
            ok, value = coroutine.resume(co, 8)
            assert(ok and value == "step")
            ok, value = coroutine.resume(co, 13)
            assert(ok and value == "append")
            ok, value = coroutine.resume(co, 17, 23)
            assert(ok and value == 63)
            assert(coroutine.status(co) == "dead" and preparations == 1 and steps == 4)

            -- A native yielding iterator returns directly to the suspended frame.
            local native_sequence = setmetatable({}, {__iter = function()
                return coroutine.yield, 3, 9
            end})
            co = coroutine.create(function()
                return collect(coroutine.yield, native_sequence, coroutine.yield)
            end)
            local a, b
            ok, a, b = coroutine.resume(co)
            assert(ok and a == 1 and b == 0)
            ok, a, b = coroutine.resume(co, 1, 8)
            assert(ok and a == 1 and b == 1)
            ok, a, b = coroutine.resume(co, nil)
            assert(ok and a == 3 and b == 9)
            ok, a, b = coroutine.resume(co, 1, 13)
            assert(ok and a == 3 and b == 1)
            ok, a = coroutine.resume(co, nil)
            assert(ok and a == nil and coroutine.status(co) == "suspended")
            ok, a = coroutine.resume(co, 17, 23)
            assert(ok and a == 63 and coroutine.status(co) == "dead")
        "#,
        )?;
        let evidence = vm.take_aot_evidence().unwrap();
        let callback = evidence
            .bodies()
            .find(|body| body.packaged && body.prototype.is_some())
            .unwrap();
        if mode == Enabled {
            evidence.require_packaged_aot()?;
            assert!(
                callback.generated > 1,
                "resumes must reenter generated code"
            );
        } else {
            assert_eq!(callback.generated, 0);
            assert!(callback.interpreted > 1);
        }
    }
    Ok(())
}

#[test]
fn compiled_readonly_store_reports_the_same_guest_location_without_mutating() -> Result<()> {
    let bundle = &game_scripts::DATA;
    let mut reports = Vec::new();
    for mode in [Enabled, InterpreterOnly] {
        let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
        vm.exec("frozen_data = table.freeze({not_writable = 19})")?;
        vm.start_aot_evidence(mode);
        let error = bundle.run(&mut vm).unwrap_err();
        let site = error.source_location().expect("store source location");
        assert!(site.source.ends_with("data.luau"));
        let text = include_str!("../counter/data.luau");
        assert!(text
            .lines()
            .nth(site.line as usize - 1)
            .unwrap()
            .contains("frozen_data.not_writable = 9"));
        reports.push(error.to_string());
        let evidence = vm.take_aot_evidence().unwrap();
        if mode == Enabled {
            evidence.require_packaged_aot()?;
        }
        assert_eq!(vm.eval::<i32>("return frozen_data.not_writable")?, 19);
    }
    assert_eq!(reports[0], reports[1]);
    Ok(())
}

#[test]
fn compiled_table_effects_keep_the_same_fuel_boundary_and_instruction_clock() -> Result<()> {
    let bundle = &game_scripts::DATA;
    let mut outcomes = Vec::new();
    for mode in [Enabled, InterpreterOnly] {
        let mut samples = Vec::new();
        for fuel in (1..=120).chain([1_000]) {
            let mut vm = RustiaBuilder::standard()
                .fuel(fuel)
                .aot_bundle(bundle)
                .build()?;
            vm.insert_global("sample_budget", true)?;
            vm.insert_global("index_key", "b")?;
            vm.start_aot_evidence(mode);
            let sample = match bundle.run(&mut vm) {
                Ok(values) => {
                    assert_eq!(values[0].as_number(&vm)?, Some(9.));
                    Ok(values[1]
                        .as_number(&vm)?
                        .expect("logical os.clock")
                        .to_bits())
                }
                Err(error) => {
                    let site = error
                        .source_location()
                        .expect("budget error at original instruction");
                    Err((site.line, error.to_string()))
                }
            };
            samples.push(sample);
        }
        assert!(samples.first().unwrap().is_err() && samples.last().unwrap().is_ok());
        outcomes.push(samples);
    }
    assert_eq!(outcomes[0], outcomes[1]);
    Ok(())
}
