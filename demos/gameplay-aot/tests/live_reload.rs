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
