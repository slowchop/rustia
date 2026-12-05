use super::{game::Match, game_scripts};
use rustia::RustiaBuilder;

#[cfg(feature = "aot-evidence")]
#[test]
fn generated_and_interpreted_controls_use_the_same_shipped_function() -> rustia::Result<()> {
    use rustia::AotExecutionMode::{Enabled, InterpreterOnly};
    let bundle = &game_scripts::COUNTER;
    for mode in [Enabled, InterpreterOnly] {
        let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
        // Force the same negative control even after module initializers gain AOT.
        vm.start_aot_evidence(InterpreterOnly);
        let counter = bundle.mount(&mut vm, None)?;
        let startup = vm.take_aot_evidence().unwrap();
        assert!(startup.bodies().any(|b| b.packaged
            && b.module.ends_with("score.luau")
            && b.prototype.is_none()
            && b.interpreted > 0));
        assert!(startup
            .require_packaged_aot()
            .unwrap_err()
            .to_string()
            .contains("score.luau"));

        // Isolate the generated V1 callback from its still-interpreted initializer.
        vm.start_aot_evidence(mode);
        assert_eq!(counter.entry().call::<_, f64>(&mut vm, 12.)?, 12.);
        assert_eq!(counter.entry().call::<_, f64>(&mut vm, 5.)?, 17.);
        let calls = vm.take_aot_evidence().unwrap();
        let mut bodies = calls.bodies();
        let body = bodies.next().unwrap();
        assert!(bodies.next().is_none());
        assert!(body.packaged && body.module.ends_with("score.luau") && body.prototype.is_some());
        match mode {
            Enabled => {
                calls.require_packaged_aot()?;
                assert_eq!((body.generated, body.interpreted), (2, 0));
            }
            InterpreterOnly => {
                assert_eq!(body.generated, 0);
                assert!(body.interpreted > 0);
                assert!(calls
                    .require_packaged_aot()
                    .unwrap_err()
                    .to_string()
                    .contains("score.luau"));
            }
        }
    }
    Ok(())
}

#[cfg(feature = "aot-evidence")]
#[test]
fn linked_damage_does_not_mask_an_interpreted_combat_tick() -> rustia::Result<()> {
    let mut game = Match::new(100., None)?;
    game.vm
        .start_aot_evidence(rustia::AotExecutionMode::Enabled);
    assert_eq!(game.hit(10.)?, 10.);
    let report = game.vm.take_aot_evidence().unwrap();
    assert!(report.bodies().any(|b| b.packaged
        && b.module.ends_with("damage.luau")
        && b.generated == 1
        && b.interpreted == 0));
    assert!(report.bodies().any(|b| b.packaged
        && b.module.ends_with("combat.luau")
        && b.generated == 0
        && b.interpreted > 0));
    assert!(report
        .require_packaged_aot()
        .unwrap_err()
        .to_string()
        .contains("combat.luau"));
    Ok(())
}

#[test]
fn two_vms_share_linked_code_and_keep_separate_captures() {
    let bundle = &game_scripts::COUNTER;
    let mut first = RustiaBuilder::standard()
        .aot_bundle(bundle)
        .build()
        .unwrap();
    let mut second = RustiaBuilder::standard()
        .aot_bundle(bundle)
        .build()
        .unwrap();
    let a = bundle.mount(&mut first, None).unwrap();
    let b = bundle.mount(&mut second, None).unwrap();
    assert_eq!(a.entry().call::<_, f64>(&mut first, 10.).unwrap(), 10.);
    assert_eq!(b.entry().call::<_, f64>(&mut second, 4.).unwrap(), 4.);
    assert_eq!(a.entry().call::<_, f64>(&mut first, 10.).unwrap(), 20.);
    assert_eq!(a.native_calls(&first, bundle.entry()).unwrap(), 2);
    assert_eq!(b.native_calls(&second, bundle.entry()).unwrap(), 1);
}

#[test]
fn stock_combat_bundle_keeps_independent_game_state_in_two_vms() -> rustia::Result<()> {
    let mut stock = Match::new(100., None)?;
    let mut editable = Match::new(100., None)?;

    for expected in [10., 20., 30.] {
        assert_eq!(stock.hit(10.)?, expected);
        assert_eq!(editable.hit(10.)?, expected);
    }
    assert_eq!(editable.hit(10.)?, 40.);

    for (game, hits, health) in [(&stock, 3, 70.), (&editable, 4, 60.)] {
        assert_eq!(game.mounted.native_calls(&game.vm, "damage.luau")?, hits);
        let enemy = game.enemy.lock().unwrap();
        assert_eq!(enemy.health, health);
        assert_eq!(enemy.hits, vec![(7, 10.); hits as usize]);
    }
    Ok(())
}

#[test]
fn stock_combat_consumes_the_real_host_result() {
    let mut game = Match::new(12., None).unwrap();
    assert_eq!(game.hit(10.).unwrap(), 10.);
    // Only two hit points remain. The host awards two even though Luau requested ten.
    assert_eq!(game.hit(10.).unwrap(), 12.);
    assert_eq!(
        game.mounted.native_calls(&game.vm, "damage.luau").unwrap(),
        2
    );
    let enemy = game.enemy.lock().unwrap();
    assert_eq!(enemy.health, 0.);
    assert_eq!(enemy.hits, [(7, 10.), (7, 10.)]);
    drop(enemy);
    game.respawn_if_defeated(12.);
    assert_eq!(game.hit(10.).unwrap(), 22.);
}

#[cfg(feature = "native-dev")]
pub(crate) fn ready(
    compiler: &mut rustia_build::dev::DevCompiler,
) -> rustia_build::dev::BuildReply {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if let Some(reply) = compiler.try_ready() {
            return reply;
        }
        assert!(Instant::now() < deadline, "native worker did not finish");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(feature = "native-dev")]
#[test]
fn edited_helper_returns_to_native_inside_the_same_host_calling_combat_tick() {
    use super::developer::activate;
    use rustia_build::dev::DevCompiler;
    let dir = tempfile::tempdir().unwrap();
    let builds = tempfile::tempdir().unwrap();
    let mut a = Match::new(100., None).unwrap();
    let mut b = Match::new(100., Some(dir.path())).unwrap();
    let hit = b.mounted.entry().clone();
    let damage = "damage.luau";
    for expected in [10., 20., 30.] {
        assert_eq!(a.hit(10.).unwrap(), expected);
        assert_eq!(hit.call::<_, f64>(&mut b.vm, 10.).unwrap(), expected);
    }
    assert_eq!(a.mounted.native_calls(&a.vm, damage).unwrap(), 3);
    assert_eq!(b.mounted.native_calls(&b.vm, damage).unwrap(), 3);
    let file = dir.path().join(damage);
    std::fs::write(&file, "return function(base) return base * 2 end").unwrap();
    let edit = b.mounted.reload(&mut b.vm, damage).unwrap().unwrap();
    let mut compiler = DevCompiler::new(builds.path());
    compiler.submit(edit).unwrap();
    assert_eq!(a.hit(10.).unwrap(), 40.);
    let before = b.mounted.native_calls(&b.vm, damage).unwrap();
    assert_eq!(hit.call::<_, f64>(&mut b.vm, 10.).unwrap(), 50.);
    assert_eq!(b.mounted.native_calls(&b.vm, damage).unwrap(), before);
    println!("stock=40 edited=50 (interpreted), same hit closure");

    assert!(activate(&mut b, ready(&mut compiler)).unwrap());
    let before = b.mounted.native_calls(&b.vm, damage).unwrap();
    assert_eq!(a.hit(10.).unwrap(), 50.);
    assert_eq!(hit.call::<_, f64>(&mut b.vm, 10.).unwrap(), 70.);
    assert_eq!(b.mounted.native_calls(&b.vm, damage).unwrap(), before + 1);
    println!("stock=50 edited=70 (native), same hit closure");

    // Removing the override restores the shipped helper on the original closure.
    std::fs::remove_file(file).unwrap();
    b.mounted.reload(&mut b.vm, damage).unwrap();
    let before = b.mounted.native_calls(&b.vm, damage).unwrap();
    assert_eq!(hit.call::<_, f64>(&mut b.vm, 10.).unwrap(), 80.);
    assert_eq!(b.mounted.native_calls(&b.vm, damage).unwrap(), before + 1);
    let enemy_a = a.enemy.lock().unwrap();
    let enemy_b = b.enemy.lock().unwrap();
    assert_eq!(enemy_a.health, 50.);
    assert_eq!(enemy_b.health, 20.);
    assert_eq!(enemy_a.hits, [(7, 10.); 5]);
    assert_eq!(
        enemy_b.hits,
        [(7, 10.), (7, 10.), (7, 10.), (7, 20.), (7, 20.), (7, 10.)]
    );
}

#[cfg(feature = "native-dev")]
#[test]
fn startup_override_survives_rejected_saves_and_wrong_vm_calls(
) -> Result<(), Box<dyn std::error::Error>> {
    use super::developer::activate;
    use rustia_build::dev::DevCompiler;
    use std::fs;

    let mods = tempfile::tempdir()?;
    let builds = tempfile::tempdir()?;
    let path = "damage.luau";
    let file = mods.path().join(path);
    fs::write(&file, "return function(x) return x * 2 end")?;
    // A file outside the declared override list is present from startup.
    fs::write(mods.path().join("combat.luau"), "return false")?;
    let mut stock = Match::new(100., None)?;
    let mut edited = Match::new(100., Some(mods.path()))?;
    let hit = edited.mounted.entry().clone();
    let active = edited.mounted.accepted_edit(path).unwrap().clone();
    let mut compiler = DevCompiler::new(builds.path());
    compiler.submit(active.clone())?;

    assert_eq!(hit.call::<_, f64>(&mut edited.vm, 10.)?, 20.);
    assert_eq!(edited.mounted.native_calls(&edited.vm, path)?, 0);
    assert_eq!(stock.hit(10.)?, 10.);
    assert_eq!(stock.mounted.native_calls(&stock.vm, path)?, 1);
    assert!(hit.call::<_, f64>(&mut stock.vm, 10.).is_err());
    assert!(edited.mounted.reload(&mut stock.vm, path).is_err());
    assert!(edited
        .mounted
        .activate(&mut stock.vm, &active, |x| x)
        .is_err());
    assert!(edited
        .mounted
        .reload(&mut edited.vm, "combat.luau")
        .is_err());

    fs::write(&file, "return function(x) return x *")?;
    assert!(edited.mounted.reload(&mut edited.vm, path).is_err());
    assert!(edited.mounted.is_current(&active));
    assert_eq!(hit.call::<_, f64>(&mut edited.vm, 10.)?, 40.);
    assert_eq!(edited.mounted.native_calls(&edited.vm, path)?, 0);
    // The worker's frozen input still describes the edit running in this VM.
    assert!(activate(&mut edited, ready(&mut compiler))?);
    assert_eq!(hit.call::<_, f64>(&mut edited.vm, 10.)?, 60.);
    assert_eq!(edited.mounted.native_calls(&edited.vm, path)?, 1);
    assert_eq!(stock.hit(10.)?, 20.);
    assert_eq!(edited.enemy.lock().unwrap().hits, [(7, 20.); 3]);
    Ok(())
}

#[cfg(feature = "native-dev")]
#[test]
fn valid_edit_outside_native_coverage_keeps_running_in_the_same_closure(
) -> Result<(), Box<dyn std::error::Error>> {
    use super::developer::activate;
    use rustia_build::dev::DevCompiler;

    let mods = tempfile::tempdir()?;
    let builds = tempfile::tempdir()?;
    let mut game = Match::new(100., Some(mods.path()))?;
    let hit = game.mounted.entry().clone();
    assert_eq!(hit.call::<_, f64>(&mut game.vm, 10.)?, 10.);
    let path = "damage.luau";
    std::fs::write(
        mods.path().join(path),
        "return function(x) return math.abs(x) + 3 end",
    )?;
    let edit = game.mounted.reload(&mut game.vm, path)?.unwrap();
    let mut compiler = DevCompiler::new(builds.path());
    compiler.submit(edit.clone())?;
    assert_eq!(hit.call::<_, f64>(&mut game.vm, -10.)?, 23.);
    let failure = activate(&mut game, ready(&mut compiler)).unwrap_err();
    assert!(failure
        .to_string()
        .contains("unsupported numeric expression"));
    assert!(game.mounted.is_current(&edit));
    assert_eq!(hit.call::<_, f64>(&mut game.vm, -10.)?, 36.);
    assert_eq!(game.mounted.native_calls(&game.vm, path)?, 0);
    Ok(())
}

#[cfg(feature = "native-dev")]
#[test]
fn override_reader_accepts_the_limit_and_keeps_state_after_rejecting_files(
) -> Result<(), Box<dyn std::error::Error>> {
    use rustia::AotMount;
    use std::fs;

    let mods = tempfile::tempdir()?;
    let path = "damage.luau";
    let file = mods.path().join(path);
    let mut game = Match::new(100., Some(mods.path()))?;
    let hit = game.mounted.entry().clone();
    let mut source = b"return function(x) return x * 2 end".to_vec();
    source.resize(AotMount::MAX_OVERRIDE_BYTES, b' ');
    fs::write(&file, &source)?;
    let accepted = game.mounted.reload(&mut game.vm, path)?.unwrap();
    assert_eq!(accepted.source().len(), AotMount::MAX_OVERRIDE_BYTES);
    assert_eq!(hit.call::<_, f64>(&mut game.vm, 10.)?, 20.);

    fs::remove_file(&file)?;
    fs::create_dir(&file)?;
    let error = game.mounted.reload(&mut game.vm, path).unwrap_err();
    assert!(error.to_string().contains("must be a regular file"));
    assert!(game.mounted.is_current(&accepted));
    assert_eq!(hit.call::<_, f64>(&mut game.vm, 10.)?, 40.);

    fs::remove_dir(&file)?;
    source.push(b' ');
    fs::write(&file, source)?;
    let error = game.mounted.reload(&mut game.vm, path).unwrap_err();
    assert!(error
        .to_string()
        .contains(&format!("exceeds {} bytes", AotMount::MAX_OVERRIDE_BYTES)));
    assert!(game.mounted.is_current(&accepted));
    assert_eq!(hit.call::<_, f64>(&mut game.vm, 10.)?, 60.);
    assert_eq!(game.enemy.lock().unwrap().hits, [(7, 20.); 3]);
    Ok(())
}
