//! Differential execution of the same program in a stock bundle and in the
//! interpreter, including quota boundaries that must side-exit before native.
use super::*;
use crate::aot_bundle::AotImport;
use rustia_vm::{Profile, VmSettings};
use std::{num::NonZeroU64, sync::OnceLock};

const ENTRY: &str = "local add = require('./add'); local total = 0; return function(x) total += add(x); return total end";
const HELPER: &str = "return function(x) return x * 2 end";
static IMPORTS: [AotImport; 1] = [AotImport {
    request: "./add",
    target: "add.luau",
    alias: Some("add"),
}];

fn module(
    path: &'static str,
    source: &str,
    native: AotNative,
    imports: &'static [AotImport],
) -> AotModule {
    let program = rustia_compiler::compile(&parse_source(source).unwrap()).unwrap();
    let bytes = rustia_vm::bundled_program::encode(&program).unwrap();
    AotModule::from_generated(
        path,
        *ContentDigest::of_bytes(source.as_bytes()).as_bytes(),
        false,
        imports,
        native,
        bytes.leak(),
    )
}

fn bundle(native: bool) -> &'static AotBundle {
    static LINKED: OnceLock<AotBundle> = OnceLock::new();
    static BYTECODE: OnceLock<AotBundle> = OnceLock::new();
    (if native { &LINKED } else { &BYTECODE }).get_or_init(|| {
        let code = if native {
            AotNative::Scalar(|x| x * 2.)
        } else {
            AotNative::Bytecode
        };
        let modules = vec![
            module("entry.luau", ENTRY, AotNative::Bytecode, &IMPORTS),
            module("add.luau", HELPER, code, &[]),
        ]
        .leak();
        AotBundle::from_generated("entry.luau", [0; 32], [0; 32], modules)
    })
}

#[cfg(feature = "aot-evidence")]
#[test]
fn evidence_separates_packages_with_the_same_module_path_in_one_vm() {
    let mut vm = crate::RustiaBuilder::standard().build().unwrap();
    vm.start_aot_evidence(crate::AotExecutionMode::InterpreterOnly);
    for source in [
        "return function() return 1 end",
        "return function() return 2 end",
    ] {
        let modules = vec![module("score.luau", source, AotNative::Bytecode, &[])].leak();
        let digest = *ContentDigest::of_bytes(source.as_bytes()).as_bytes();
        let bundle = Box::leak(Box::new(AotBundle::from_generated(
            "score.luau",
            digest,
            digest,
            modules,
        )));
        bundle.mount(&mut vm, None).unwrap();
    }
    let evidence = vm.take_aot_evidence().unwrap();
    let modules: std::collections::BTreeSet<_> = evidence
        .bodies()
        .filter(|b| b.packaged && b.prototype.is_none() && b.module.ends_with("score.luau"))
        .map(|b| b.module)
        .collect();
    assert_eq!(modules.len(), 2);
}
fn mount(b: &'static AotBundle, mut settings: VmSettings) -> (Rustia, AotMount) {
    settings.module_resolver = Some(b.resolver(None));
    let mut vm = Rustia::from_settings(crate::Profile::ReproducibleStandard, settings);
    let game = b.mount(&mut vm, None).unwrap();
    (vm, game)
}

#[test]
fn imported_arithmetic_preserves_clock_state_and_collection_boundaries() {
    let settings = VmSettings {
        deterministic_gc_interval: NonZeroU64::new(17).unwrap(),
        ..Default::default()
    };
    let (mut vm, game) = mount(bundle(true), settings.clone());
    let (mut oracle, reference) = mount(bundle(false), settings);
    let mut observed = vec![];
    for step in [1.0, -3.5, 0.25, 9.0].into_iter().cycle().take(31) {
        let before = game.native_calls(&vm, "add.luau").unwrap();
        let got: f64 = game.entry().call(&mut vm, step).unwrap();
        let expected: f64 = reference.entry().call(&mut oracle, step).unwrap();
        assert_eq!(got.to_bits(), expected.to_bits());
        assert_eq!(
            vm.vm().executed_instructions(),
            oracle.vm().executed_instructions()
        );
        observed.push(game.native_calls(&vm, "add.luau").unwrap() != before);
    }
    assert!(observed.iter().any(|called| *called));
    assert!(observed.windows(2).any(|p| p == [false, true]));
}

#[test]
fn quotas_and_non_numeric_operands_continue_through_bytecode() {
    for settings in [
        VmSettings {
            initial_fuel: Some(200),
            ..Default::default()
        },
        VmSettings {
            memory_limit_bytes: Some(4 * 1024 * 1024),
            ..Default::default()
        },
        VmSettings {
            enable_opcode_census: true,
            ..Default::default()
        },
    ] {
        let (mut vm, game) = mount(bundle(true), settings.clone());
        let (mut oracle, reference) = mount(bundle(false), settings);
        assert_eq!(game.entry().call::<_, f64>(&mut vm, 10.).unwrap(), 20.);
        assert_eq!(
            reference.entry().call::<_, f64>(&mut oracle, 10.).unwrap(),
            20.
        );
        assert_eq!(
            vm.vm().executed_instructions(),
            oracle.vm().executed_instructions()
        );
        assert_eq!(game.native_calls(&vm, "add.luau").unwrap(), 0);
    }
    let (mut vm, game) = mount(bundle(true), VmSettings::default());
    // Arithmetic coercion and error handling are owned by the ordinary VM.
    assert_eq!(game.entry().call::<_, f64>(&mut vm, "2").unwrap(), 4.);
    assert!(game.entry().call::<_, f64>(&mut vm, true).is_err());
    assert_eq!(game.native_calls(&vm, "add.luau").unwrap(), 0);
    assert_eq!(game.entry().call::<_, f64>(&mut vm, 3.).unwrap(), 10.);
    assert_eq!(game.native_calls(&vm, "add.luau").unwrap(), 1);
}

#[test]
fn supported_profiles_preserve_deterministic_fallback() {
    let b = bundle(true);
    let settings = VmSettings {
        module_resolver: Some(b.resolver(None)),
        ..Default::default()
    };
    let mut lua = Rustia::from_settings(
        crate::Profile::from_core(Profile::DeterministicSim),
        settings,
    );
    let game = b.mount(&mut lua, None).unwrap();
    assert_eq!(game.entry().call::<_, f64>(&mut lua, 4.).unwrap(), 8.);
    assert_eq!(game.native_calls(&lua, "add.luau").unwrap(), 0);
}

#[test]
fn stateful_stock_import_keeps_its_original_interpreted_binding() {
    let helper = "local clicks=0; return function(x) clicks += 1; return clicks+x end";
    let modules = vec![
        module("entry.luau", ENTRY, AotNative::Bytecode, &IMPORTS),
        module("add.luau", helper, AotNative::Bytecode, &[]),
    ]
    .leak();
    let b = Box::leak(Box::new(AotBundle::from_generated(
        "entry.luau",
        [1; 32],
        [0; 32],
        modules,
    )));
    let (mut lua, game) = mount(b, VmSettings::default());
    assert_eq!(game.entry().call::<_, f64>(&mut lua, 10.).unwrap(), 11.);
    assert_eq!(game.entry().call::<_, f64>(&mut lua, 10.).unwrap(), 23.);
    assert_eq!(game.native_calls(&lua, "add.luau").unwrap(), 0);
}

#[test]
fn override_and_restore_update_captured_and_required_function_together() {
    let entry="local add=require('./add'); return function(x) local also=require('./add'); return add(x)+also(x) end";
    let mut helper = module("add.luau", HELPER, AotNative::Scalar(|x| x * 2.), &[]);
    helper.moddable = true;
    let modules = vec![
        module("entry.luau", entry, AotNative::Bytecode, &IMPORTS),
        helper,
    ]
    .leak();
    let b = Box::leak(Box::new(AotBundle::from_generated(
        "entry.luau",
        [2; 32],
        [0; 32],
        modules,
    )));
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rustia-require-{}-{stamp}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("add.luau");
    fs::write(&path, "return function(x) return x*3 end").unwrap();
    let mut lua = crate::RustiaBuilder::standard()
        .aot_bundle(b)
        .build()
        .unwrap();
    let mut game = b.mount(&mut lua, Some(&dir)).unwrap();
    let edit = game.accepted_edit("add.luau").unwrap().clone();
    assert_eq!(game.entry().call::<_, f64>(&mut lua, 5.).unwrap(), 30.);
    assert!(game.activate(&mut lua, &edit, |x| x * 3.).unwrap());
    assert_eq!(game.entry().call::<_, f64>(&mut lua, 5.).unwrap(), 30.);
    assert_eq!(game.native_calls(&lua, "add.luau").unwrap(), 2);
    fs::remove_file(path).unwrap();
    assert!(game.reload(&mut lua, "add.luau").unwrap().is_none());
    assert_eq!(game.entry().call::<_, f64>(&mut lua, 5.).unwrap(), 20.);
    assert_eq!(game.native_calls(&lua, "add.luau").unwrap(), 2);
    fs::remove_dir(dir).unwrap();
}

#[test]
fn stacked_registries_route_computed_requests_only_for_their_own_referrers() {
    let modules: &'static [_] = vec![
        module(
            "entry.luau",
            "local v = require(choice); return v",
            AotNative::Bytecode,
            &[],
        ),
        module("value.luau", "return 17", AotNative::Bytecode, &[]),
    ]
    .leak();
    // Two registrations share the exact code images and source identity.
    let restricted = Box::leak(Box::new(
        AotBundle::from_generated("entry.luau", [3; 32], [4; 32], modules)
            .with_registry([5; 32], &[]),
    ));
    let visible = Box::leak(Box::new(
        AotBundle::from_generated("entry.luau", [3; 32], [4; 32], modules)
            .with_registry([6; 32], &["value.luau"]),
    ));
    let fallback = crate::ServiceModuleResolver::from_fn(|request, _| {
        assert_eq!(request, "./value");
        Ok(crate::ModuleSource::new("external", "return 23"))
    });
    for (first, second) in [(&*visible, &*restricted), (&*restricted, &*visible)] {
        let mut vm = crate::RustiaBuilder::standard()
            .module_resolver(fallback.clone())
            .aot_bundle(first)
            .aot_bundle(second)
            .build()
            .unwrap();
        vm.insert_global("choice", "./value").unwrap();
        assert_eq!(
            visible.run(&mut vm).unwrap()[0].as_number(&vm).unwrap(),
            Some(17.)
        );
        assert_eq!(
            restricted.run(&mut vm).unwrap()[0].as_number(&vm).unwrap(),
            Some(23.)
        );
        assert_eq!(
            vm.load("return require('./value')").eval::<i64>().unwrap(),
            23
        );
    }
}
