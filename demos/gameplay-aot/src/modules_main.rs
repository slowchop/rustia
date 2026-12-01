//! Two VMs select different packaged modules from the same immutable registry.
use rustia::{Result, Rustia, RustiaBuilder};
rustia::bundles!(scripts);

fn run_zone(vm: &mut Rustia, zone: &str) -> Result<(f64, f64)> {
    let bundle = &scripts::ZONES;
    vm.insert_global("first_path", format!("../zones/{zone}"))?;
    vm.insert_global("alias_path", format!("../zones/./{zone}.luau"))?;
    vm.insert_global("record_path", "./nested/../record.luau")?;
    #[cfg(feature = "aot-evidence")]
    vm.start_aot_evidence(rustia::AotExecutionMode::Enabled);
    let values = bundle.run(vm)?;
    assert_eq!(values.len(), 3);
    assert!(values[2].is_nil(vm)?);
    #[cfg(feature = "aot-evidence")]
    {
        let evidence = vm.take_aot_evidence().unwrap();
        evidence.require_packaged_aot()?;
        let visited: Vec<_> = evidence
            .bodies()
            .filter(|row| row.packaged && row.prototype.is_none())
            .collect();
        assert_eq!(visited.len(), if zone == "north" { 5 } else { 4 });
        assert!(visited
            .iter()
            .any(|row| row.module.ends_with(&format!("/zones/{zone}.luau"))));
        assert_eq!(
            visited
                .iter()
                .any(|row| row.module.ends_with("/zones/north_bonus.luau")),
            zone == "north"
        );
    }
    Ok((
        values[0].as_number(vm)?.unwrap(),
        values[1].as_number(vm)?.unwrap(),
    ))
}

fn main() -> Result<()> {
    let mut first = RustiaBuilder::standard()
        .aot_bundle(&scripts::ZONES)
        .build()?;
    let mut second = RustiaBuilder::standard()
        .aot_bundle(&scripts::ZONES)
        .build()?;
    let north = run_zone(&mut first, "north")?;
    let south = run_zone(&mut second, "south")?;
    assert_eq!(north, (12., 11.));
    assert_eq!(south, (14., 101.));
    println!(
        "north=({}, {}) south=({}, {})",
        north.0, north.1, south.0, south.1
    );
    Ok(())
}

#[cfg(all(test, feature = "aot-evidence"))]
mod tests {
    use super::*;
    use rustia::{AotExecutionMode, ModuleSource, ServiceModuleResolver};

    #[test]
    fn missing_and_host_supplied_names_keep_their_origin_and_location() -> Result<()> {
        let resolver = ServiceModuleResolver::from_fn(|key, referrer| {
            assert!(referrer.is_some_and(|name| name.ends_with("/import.luau")));
            if key == "host" {
                Ok(ModuleSource::new("host-only", "return 17"))
            } else {
                Err(rustia::Error::embed(format!("unknown host module {key}")))
            }
        });
        let bundle = &scripts::IMPORTS;
        let mut vm = RustiaBuilder::standard()
            .module_resolver(resolver)
            .aot_bundle(bundle)
            .build()?;
        vm.start_aot_evidence(AotExecutionMode::Enabled);
        let router = bundle.run(&mut vm)?[0].as_function(&vm)?.unwrap();
        let error = router.call::<_, i64>(&mut vm, "./missing").unwrap_err();
        assert!(error.to_string().contains("unknown host module ./missing"));
        let location = error.source_location().unwrap();
        assert!(location.source.ends_with("/import.luau"));
        assert_eq!(location.line, 2);
        assert_eq!(router.call::<_, i64>(&mut vm, "host")?, 17);
        let evidence = vm.take_aot_evidence().unwrap();
        evidence.require_packaged_aot()?;
        assert!(evidence
            .bodies()
            .any(|row| !row.packaged && row.interpreted > 0 && row.module == "host-only"));
        Ok(())
    }

    #[test]
    fn declared_module_preserves_yield_ownership_retry_table_exports_and_cohorts() -> Result<()> {
        let bundle = &scripts::IMPORTS;
        for mode in [AotExecutionMode::Enabled, AotExecutionMode::InterpreterOnly] {
            let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
            vm.start_aot_evidence(mode);
            let old = bundle.run(&mut vm)?;
            vm.globals()?.set_live(&mut vm, "lookup", &old[0])?;
            vm.insert_global("retry_path", "./state.luau")?;
            assert!(vm
                .load(
                    r#"
                behavior = "fail"
                local ok, message = pcall(lookup, "./state")
                assert(not ok and string.find(message, "initialization refused", 1, true))
                behavior = "cycle"
                ok, message = pcall(lookup, "./state")
                assert(not ok and string.find(message, "in the process of being required", 1, true))
                behavior = "wait"
                local owner = coroutine.create(function() return lookup("./state") end)
                local yielded, stage = coroutine.resume(owner)
                assert(yielded and stage == "loading")
                local available, reason = pcall(lookup, "./state.luau")
                assert(not available and string.find(reason, "another coroutine", 1, true))
                local done, value = coroutine.resume(owner)
                assert(done and value.read() == 42)
                old_value = value
                return lookup("././state.luau") == value
            "#
                )
                .eval::<bool>()?);
            let evidence = vm.take_aot_evidence().unwrap();
            check_mode(&evidence, mode)?;
            vm.start_aot_evidence(mode);
            let fresh = bundle.run(&mut vm)?;
            vm.globals()?.set_live(&mut vm, "new_lookup", &fresh[0])?;
            assert!(vm
                .load(
                    r#"
                behavior = "ready"
                return new_lookup("./state") ~= old_value and lookup("./state") == old_value
            "#
                )
                .eval::<bool>()?);
            check_mode(&vm.take_aot_evidence().unwrap(), mode)?;
        }
        Ok(())
    }

    fn check_mode(evidence: &rustia::AotExecutionEvidence, mode: AotExecutionMode) -> Result<()> {
        match mode {
            AotExecutionMode::Enabled => evidence.require_packaged_aot()?,
            AotExecutionMode::InterpreterOnly => {
                let mut rows = evidence.bodies().filter(|row| row.packaged).peekable();
                assert!(rows.peek().is_some());
                assert!(rows.all(|row| row.generated == 0 && row.interpreted > 0));
            }
        }
        Ok(())
    }

    #[test]
    fn cancelling_an_owner_releases_its_claim_and_resumes_the_new_packaged_owner() -> Result<()> {
        let bundle = &scripts::IMPORTS;
        for mode in [AotExecutionMode::Enabled, AotExecutionMode::InterpreterOnly] {
            let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
            vm.start_aot_evidence(mode);
            let lookup = bundle.run(&mut vm)?;
            vm.globals()?.set_live(&mut vm, "lookup", &lookup[0])?;
            vm.exec(
                r#"
                behavior = "wait"
                local first = coroutine.create(function() return lookup("./state") end)
                local ok, stage = coroutine.resume(first)
                assert(ok and stage == "loading")
                assert(coroutine.close(first))
                second = coroutine.create(function() return lookup("./state") end)
                ok, stage = coroutine.resume(second)
                assert(ok and stage == "loading")
            "#,
            )?;
            check_mode(&vm.take_aot_evidence().unwrap(), mode)?;
            // Observe only the resume; earlier generated entries cannot satisfy this check.
            vm.start_aot_evidence(mode);
            vm.exec(
                r#"
                local ok, state = coroutine.resume(second)
                assert(ok and state.read() == 42 and coroutine.status(second) == "dead")
                resumed_state = state
            "#,
            )?;
            let evidence = vm.take_aot_evidence().unwrap();
            check_mode(&evidence, mode)?;
            assert!(evidence
                .bodies()
                .any(|r| r.packaged && r.module.ends_with("/state.luau") && r.prototype.is_none()));
            assert!(evidence
                .bodies()
                .any(|r| r.packaged && r.module.ends_with("/state.luau") && r.prototype.is_some()));
            assert!(evidence.bodies().any(|r| r.packaged
                && r.module.ends_with("/import.luau")
                && r.prototype.is_some()));
            vm.exec("assert(lookup('./state') == resumed_state)")?;
        }
        Ok(())
    }

    #[test]
    fn packaged_import_calls_host_source_and_reenters_packaged_code() -> Result<()> {
        for mode in [AotExecutionMode::Enabled, AotExecutionMode::InterpreterOnly] {
            let resolver = ServiceModuleResolver::from_fn(|key, referrer| {
                assert_eq!(key, "bridge");
                assert!(referrer.is_some_and(|name| name.ends_with("/import.luau")));
                Ok(ModuleSource::new(
                    "runtime-bridge",
                    "return function(path) local state = lookup(path); return state.read() + 7 end",
                ))
            });
            let bundle = &scripts::IMPORTS;
            let mut vm = RustiaBuilder::standard()
                .module_resolver(resolver)
                .aot_bundle(bundle)
                .build()?;
            let values = bundle.run(&mut vm)?;
            vm.globals()?.set_live(&mut vm, "lookup", &values[0])?;
            let lookup = values[0].as_function(&vm)?.unwrap();
            vm.start_aot_evidence(mode);
            let score: i64 = lookup.call(&mut vm, ("bridge", "./state"))?;
            assert_eq!(score, 50);
            let evidence = vm.take_aot_evidence().unwrap();
            check_mode(&evidence, mode)?;
            let imported = evidence
                .bodies()
                .find(|r| r.packaged && r.module.ends_with("/import.luau") && r.prototype.is_some())
                .unwrap();
            assert!(imported.generated + imported.interpreted >= 2);
            assert!(evidence.bodies().any(|r| !r.packaged
                && r.module == "runtime-bridge"
                && r.prototype.is_none()
                && r.interpreted > 0));
            assert!(evidence.bodies().any(|r| !r.packaged
                && r.module == "runtime-bridge"
                && r.prototype.is_some()
                && r.interpreted > 0));
            assert!(evidence
                .bodies()
                .any(|r| r.packaged && r.module.ends_with("/state.luau") && r.prototype.is_some()));
        }
        Ok(())
    }
}
