#![cfg(any(target_os = "linux", target_os = "macos"))]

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
