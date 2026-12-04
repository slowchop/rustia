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

#[test]
fn retained_swing_resolves_its_own_module_view_after_resume() -> Result<()> {
    let mut vm = Rustia::from_settings(
        crate::Profile::ReproducibleStandard,
        VmSettings {
            module_resolver: Some(ModuleResolver::new(
                |_, _| panic!("the default resolver cannot serve an isolated view"),
                true,
            )),
            ..Default::default()
        },
    );
    vm.exec("require = function() error('shadowed require ran') end")?;
    let swing = rustia_compiler::compile(
        &parse_source(
            r#"
            local combat = require("combat")
            return function(pause)
                return coroutine.wrap(function()
                    if pause then coroutine.yield(0) end
                    assert(require("damage") == combat)
                    return combat()
                end)
            end
            "#,
        )
        .unwrap(),
    )
    .unwrap();
    let combat =
        rustia_compiler::compile(&parse_source(r#"return require("damage")"#).unwrap()).unwrap();

    let install = |lua: &mut Rustia, damage: &str| -> Result<Function> {
        let damage = rustia_compiler::compile(&parse_source(damage).unwrap()).unwrap();
        let combat = combat.clone();
        let resolver = ModuleResolver::new(
            move |requested, _| match requested {
                "combat" => Ok(ResolvedModule::new("combat", combat.clone())),
                "damage" => Ok(ResolvedModule::new("damage", damage.clone())),
                _ => Err(module_error(format!("unknown module {requested}"))),
            },
            true,
        );
        let vm = lua.vm_mut();
        transaction(vm, |vm| {
            let cohort = vm
                .create_module_cohort_with_resolver(resolver)
                .map_err(Error::from_engine)?;
            let env = vm
                .create_reload_module_environment()
                .map_err(Error::from_engine)?;
            let raw = vm
                .run_installation_with_environment(&swing, env, cohort)
                .map_err(Error::from_engine)?;
            let retained = vm.retain_value(raw).map_err(Error::from_engine)?;
            Ok(Function::new(retained, vm.decision_epoch()))
        })
    };

    let old = install(&mut vm, "return function() return 10 end")?;
    let pause = vm.load("return true").eval_live()?;
    let sleeper = Function::from_value(old.call_values(&mut vm, &[pause])?.remove(0));
    assert_eq!(sleeper.call::<_, i32>(&mut vm, ())?, 0);
    let fresh = install(&mut vm, "return function() return 20 end")?;
    drop(old);
    vm.exec("collectgarbage('collect')")?;
    assert_eq!(
        Function::from_value(fresh.call_values(&mut vm, &[])?.remove(0))
            .call::<_, i32>(&mut vm, ())?,
        20
    );
    assert_eq!(sleeper.call::<_, i32>(&mut vm, ())?, 10);
    Ok(())
}

const LIVE_COMBAT: &str = r#"
local damage = require("./damage")
return function(pause)
    return coroutine.wrap(function()
        if pause then coroutine.yield(0) end
        assert(require("./damage") == damage)
        local amount = damage()
        hit(amount)
        return amount
    end)
end
"#;

fn live_fixture(effectful: bool) -> &'static AotBundle {
    static PURE: OnceLock<AotBundle> = OnceLock::new();
    static EFFECTFUL: OnceLock<AotBundle> = OnceLock::new();
    (if effectful { &EFFECTFUL } else { &PURE }).get_or_init(|| {
        let mut damage = module(
            "damage.luau",
            "return function() return 10 end",
            AotNative::Bytecode,
            &[],
        )
        .with_reload_initializer_shape(&[]);
        damage.moddable = true;
        let combat_source = if effectful {
            format!("register_listener()\n{LIVE_COMBAT}")
        } else {
            LIVE_COMBAT.to_owned()
        };
        let mut combat = module(
            "combat.luau",
            &combat_source,
            AotNative::Bytecode,
            &[AotImport {
                request: "./damage",
                target: "damage.luau",
                alias: None,
            }],
        );
        if !effectful {
            combat = combat.with_reload_initializer_shape(&["damage.luau"]);
        }
        AotBundle::from_generated("combat.luau", [0; 32], [0; 32], vec![combat, damage].leak())
    })
}

fn live_attack(vm: &mut Rustia, entry: &Function, pause: bool) -> Result<Function> {
    let arguments = if pause {
        vec![vm.load("return true").eval_live()?]
    } else {
        vec![]
    };
    Ok(Function::from_value(
        entry.call_values(vm, &arguments)?.remove(0),
    ))
}

#[test]
fn live_mount_applies_helper_only_edit_without_replaying_listener() -> Result<()> {
    use crate::RustiaBuilder;
    use std::sync::Mutex;

    for old_first in [false, true] {
        let bundle = live_fixture(false);
        let make = || {
            let events = Arc::new(Mutex::new((0, Vec::new())));
            let registrations = Arc::clone(&events);
            let listener = Arc::clone(&events);
            let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
            vm.add_effect_fn("register_listener", move || {
                registrations.lock().unwrap().0 += 1
            })?;
            vm.add_effect_fn("hit", move |amount: i32| {
                let mut listener = listener.lock().unwrap();
                for _ in 0..listener.0 {
                    listener.1.push(amount);
                }
            })?;
            vm.exec("register_listener()")?;
            Ok::<_, Error>((vm, events))
        };
        let (mut edited, edited_events) = make()?;
        let (mut stock, stock_events) = make()?;
        let stock_mount = bundle.mount_live(&mut stock)?;
        let mut mount = bundle.mount_live(&mut edited)?;
        let original = mount.entry().clone();
        let sleeper = live_attack(&mut edited, mount.entry(), true)?;
        assert_eq!(sleeper.call::<_, i32>(&mut edited, ())?, 0);

        mount.stage("damage.luau", Some(b"return function("))?;
        assert!(mount.apply(&mut edited).is_err());
        mount.stage("damage.luau", Some(b"return function() return 20 end"))?;
        assert!(mount.apply(&mut stock).is_err());
        assert_eq!(mount.apply(&mut edited)?, crate::LiveApply::Applied(1));

        let fresh = live_attack(&mut edited, mount.entry(), false)?;
        let order = if old_first {
            [(&sleeper, 10), (&fresh, 20)]
        } else {
            [(&fresh, 20), (&sleeper, 10)]
        };
        for (attack, amount) in order {
            assert_eq!(attack.call::<_, i32>(&mut edited, ())?, amount);
        }
        let stock_attack = live_attack(&mut stock, stock_mount.entry(), false)?;
        assert_eq!(stock_attack.call::<_, i32>(&mut stock, ())?, 10);
        let effects = edited_events.lock().unwrap();
        assert_eq!(effects.0, 1);
        assert_eq!(effects.1.as_slice(), &order.map(|(_, amount)| amount));
        assert_eq!(effects.1.iter().sum::<i32>(), 30);
        let stock = stock_events.lock().unwrap();
        assert_eq!(stock.0, 1);
        assert_eq!(stock.1, [10]);
        drop(stock);
        drop(effects);
        mount.stage("damage.luau", None)?;
        assert_eq!(mount.apply(&mut edited)?, crate::LiveApply::Applied(2));
        assert_eq!(mount.apply(&mut edited)?, crate::LiveApply::Unchanged);
        let restored = live_attack(&mut edited, mount.entry(), false)?;
        assert_eq!(restored.call::<_, i32>(&mut edited, ())?, 10);
        let globals = edited.globals()?;
        globals.set_live(&mut edited, "original", &original.as_value())?;
        globals.set_live(&mut edited, "restored", &mount.entry().as_value())?;
        assert!(edited.eval::<bool>("return original ~= restored")?);
    }
    Ok(())
}

#[test]
fn live_mount_leaves_effectful_importer_on_stock_revision() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let bundle = live_fixture(true);
    let mut vm = crate::RustiaBuilder::standard()
        .aot_bundle(bundle)
        .build()?;
    let registrations = Arc::new(AtomicUsize::new(0));
    let registered = Arc::clone(&registrations);
    vm.add_effect_fn("register_listener", move || {
        registered.fetch_add(1, Ordering::Relaxed);
    })?;
    vm.add_effect_fn("hit", |_: i32| ())?;
    let mut mount = bundle.mount_live(&mut vm)?;
    assert_eq!(registrations.load(Ordering::Relaxed), 1);
    mount.stage("damage.luau", Some(b"return function() return 20 end"))?;
    assert_eq!(
        mount.apply(&mut vm)?,
        crate::LiveApply::FreshInstanceRequired {
            module: "combat.luau"
        }
    );
    let attack = live_attack(&mut vm, mount.entry(), false)?;
    assert_eq!(attack.call::<_, i32>(&mut vm, ())?, 10);
    assert_eq!(registrations.load(Ordering::Relaxed), 1);
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn live_mount_rescans_granted_roots_in_priority_order() -> Result<()> {
    use std::os::unix::fs::symlink;

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = Scratch(
        std::env::temp_dir().join(format!("rustia-live-roots-{}-{stamp}", std::process::id())),
    );
    let player = scratch.0.join("player");
    let community = scratch.0.join("community");
    fs::create_dir_all(&player).unwrap();
    fs::create_dir(&community).unwrap();
    let player_damage = player.join("damage.luau");
    let community_damage = community.join("damage.luau");
    let write = |path: &Path, amount: i32| {
        fs::write(path, format!("return function() return {amount} end")).unwrap();
    };
    write(&player_damage, 20);
    write(&community_damage, 15);

    let bundle = live_fixture(false);
    let make = || {
        let mut vm = crate::RustiaBuilder::standard()
            .aot_bundle(bundle)
            .build()?;
        vm.add_effect_fn("hit", |_: i32| ())?;
        let mount = bundle.mount_live(&mut vm)?;
        Ok::<_, Error>((vm, mount))
    };
    let hit = |vm: &mut Rustia, mount: &crate::LiveAotMount| -> Result<i32> {
        live_attack(vm, mount.entry(), false)?.call(vm, ())
    };
    let (mut a_vm, mut a) = make()?;
    let (mut b_vm, mut b) = make()?;
    a.add_mod_directory(&player, &["damage.luau"])?;
    a.add_mod_directory(&community, &["damage.luau"])?;
    b.add_mod_directory(&player, &[])?;
    b.add_mod_directory(&community, &["damage.luau"])?;
    for (vm, mount, amount) in [(&mut a_vm, &mut a, 20), (&mut b_vm, &mut b, 15)] {
        mount.stage_mod_files()?;
        assert_eq!(mount.apply(vm)?, crate::LiveApply::Applied(1));
        assert_eq!(hit(vm, mount)?, amount);
    }

    write(&community_damage, 16);
    a.set_retention_limit(a.retained_override_bytes());
    a.stage_mod_files()?;
    assert_eq!(a.apply(&mut a_vm)?, crate::LiveApply::Unchanged);
    b.stage_mod_files()?;
    assert_eq!(b.apply(&mut b_vm)?, crate::LiveApply::Applied(2));
    assert_eq!(hit(&mut b_vm, &b)?, 16);

    fs::remove_file(&player_damage).unwrap();
    a.set_retention_limit(8 * 1024 * 1024);
    a.stage_mod_files()?;
    assert_eq!(a.apply(&mut a_vm)?, crate::LiveApply::Applied(2));
    assert_eq!(hit(&mut a_vm, &a)?, 16);

    symlink(&community_damage, &player_damage).unwrap();
    assert!(a.stage_mod_files().is_err());
    assert!(a.apply(&mut a_vm).is_err());
    assert_eq!(hit(&mut a_vm, &a)?, 16);
    fs::remove_file(&player_damage).unwrap();
    fs::write(&player_damage, "return function(").unwrap();
    a.stage_mod_files()?;
    assert!(a.apply(&mut a_vm).is_err());
    assert_eq!(hit(&mut a_vm, &a)?, 16);

    fs::write(&player_damage, vec![b' '; AotMount::MAX_OVERRIDE_BYTES + 1]).unwrap();
    assert!(a.stage_mod_files().is_err());
    assert!(a.apply(&mut a_vm).is_err());
    fs::remove_file(&player_damage).unwrap();
    a.stage_mod_files()?;
    assert_eq!(a.apply(&mut a_vm)?, crate::LiveApply::Unchanged);
    assert_eq!(hit(&mut a_vm, &a)?, 16);
    Ok(())
}

#[test]
fn live_mount_defers_with_an_old_revision_and_retries_after_collection() -> Result<()> {
    let bundle = live_fixture(false);
    let mut vm = crate::RustiaBuilder::standard()
        .aot_bundle(bundle)
        .build()?;
    vm.add_effect_fn("hit", |_: i32| ())?;
    let mut mount = bundle.mount_live(&mut vm)?;
    const FIRST: &[u8] = b"return function() return 20 end";
    const SECOND: &[u8] = b"return function() return 30 end";
    const THIRD: &[u8] = b"return function() return 40 end";

    mount.stage("damage.luau", Some(FIRST))?;
    assert_eq!(mount.apply(&mut vm)?, crate::LiveApply::Applied(1));
    let first = live_attack(&mut vm, mount.entry(), true)?;
    assert_eq!(first.call::<_, i32>(&mut vm, ())?, 0);

    mount.stage("damage.luau", Some(SECOND))?;
    assert_eq!(mount.apply(&mut vm)?, crate::LiveApply::Applied(2));
    vm.vm_mut().collect_garbage();
    let retained = mount.retained_override_bytes();
    mount.set_retention_limit(retained + THIRD.len());
    mount.stage("damage.luau", Some(THIRD))?;

    assert_eq!(mount.apply(&mut vm)?, crate::LiveApply::RetentionDeferred);
    let current = live_attack(&mut vm, mount.entry(), false)?;
    assert_eq!(current.call::<_, i32>(&mut vm, ())?, 30);
    assert_eq!(first.call::<_, i32>(&mut vm, ())?, 20);
    drop(first);
    drop(current);
    vm.vm_mut().collect_garbage();

    assert!(mount.retained_override_bytes() < retained);
    assert_eq!(mount.apply(&mut vm)?, crate::LiveApply::Applied(3));
    let fresh = live_attack(&mut vm, mount.entry(), false)?;
    assert_eq!(fresh.call::<_, i32>(&mut vm, ())?, 40);
    Ok(())
}

#[test]
fn live_mount_links_late_initializer_imports_before_publication() -> Result<()> {
    let entry = module(
        "combat.luau",
        "return function(name) local helper = require(name or './damage'); return helper() end",
        AotNative::Bytecode,
        &[AotImport {
            request: "./damage",
            target: "damage.luau",
            alias: None,
        }],
    )
    .with_reload_initializer_shape(&[]);
    let mut damage = module(
        "damage.luau",
        "return function() return 10 end",
        AotNative::Bytecode,
        &[],
    )
    .with_reload_initializer_shape(&[]);
    damage.moddable = true;
    let private = module(
        "private.luau",
        "return function() return 99 end",
        AotNative::Bytecode,
        &[],
    )
    .with_reload_initializer_shape(&[]);
    let bundled = vec![entry, damage, private].leak();
    let bundle = Box::leak(Box::new(
        AotBundle::from_generated("combat.luau", [47; 32], [0; 32], bundled)
            .with_registry([47; 32], &["damage.luau"]),
    ));
    let mut vm = crate::RustiaBuilder::standard()
        .aot_bundle(bundle)
        .build()?;
    let mut mount = bundle.mount_live(&mut vm)?;
    for (source, diagnostic) in [
        (
            "local fail = require('./missing'); return function() end",
            "cannot import",
        ),
        (
            "local fail = require('./damage'); return function() end",
            "dependency cycle",
        ),
    ] {
        mount.stage("damage.luau", Some(source.as_bytes()))?;
        assert!(mount
            .apply(&mut vm)
            .unwrap_err()
            .to_string()
            .contains(diagnostic));
        assert_eq!(mount.entry().call::<_, i32>(&mut vm, ())?, 10);
    }
    mount.stage("damage.luau", Some(b"return function() return 20 end"))?;
    assert_eq!(mount.apply(&mut vm)?, crate::LiveApply::Applied(1));
    assert_eq!(mount.entry().call::<_, i32>(&mut vm, ())?, 20);
    vm.exec("require = nil")?;
    mount.stage("damage.luau", Some(b"return function() return 30 end"))?;
    assert!(mount
        .apply(&mut vm)
        .unwrap_err()
        .to_string()
        .contains("original global require"));
    let inaccessible = mount
        .entry()
        .call::<_, i32>(&mut vm, "./private")
        .unwrap_err();
    assert!(inaccessible.to_string().contains("unknown bundle import"));
    Ok(())
}
