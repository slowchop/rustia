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
                behavior = "cycle"
                local ok, message = pcall(lookup, "./state")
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
        }
        Ok(())
    }
}
