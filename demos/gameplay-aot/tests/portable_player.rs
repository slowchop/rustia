#![cfg(feature = "player-jit")]

use rustia::{LiveActivation, LiveApply, Result, RustiaBuilder};
use rustia_player_jit::{CompileError, PortableEdit};
use std::sync::{Arc, Mutex};

rustia::bundles!(scripts);

#[test]
fn portable_loop_reuses_live_state_and_rejects_a_superseded_plan() -> Result<()> {
    let bundle = &scripts::LIVE_EDIT;
    let mut vm = RustiaBuilder::standard()
        .fuel(10_000_000)
        .memory_limit_bytes(64 * 1024 * 1024)
        .aot_bundle(bundle)
        .build()?;
    let hits = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&hits);
    vm.add_effect_fn("apply_damage", move |enemy: i32, value: i32| {
        captured.lock().unwrap().push((enemy, value));
    })?;
    let mut mount = bundle.mount_live(&mut vm)?;
    let source = br#"return function(base)
        local damage = 0
        for i = 1, base do
            if i % 2 == 0 then damage += i end
        end
        return damage
    end"#;

    mount.stage("damage.luau", Some(source))?;
    assert_eq!(mount.apply(&mut vm)?, LiveApply::Applied(1));
    let edit = mount.accepted_edit("damage.luau").unwrap();
    assert!(matches!(
        PortableEdit::compile(edit.clone(), 1),
        Err(CompileError::PortableLimit { .. })
    ));
    let stale = PortableEdit::compile(edit, 4096).unwrap();
    mount.stage(
        "damage.luau",
        Some(b"return function(base) return base end"),
    )?;
    assert_eq!(mount.apply(&mut vm)?, LiveApply::Applied(2));
    mount.stage("damage.luau", Some(source))?;
    assert_eq!(mount.apply(&mut vm)?, LiveApply::Applied(3));

    let (outcome, old_entries) = stale.activate(&mut vm, &mut mount)?;
    assert_eq!(outcome, LiveActivation::Stale);
    assert_eq!(old_entries.count(), 0);
    let entry = mount.entry().clone();
    assert_eq!(entry.call::<_, i32>(&mut vm, 8)?, 20);

    let edit = mount.accepted_edit("damage.luau").unwrap();
    let prepared = PortableEdit::compile(edit, 4096).unwrap();
    let (outcome, entries) = prepared.activate(&mut vm, &mut mount)?;
    assert_eq!(outcome, LiveActivation::Activated);
    assert_eq!(entries.count(), 0);
    assert_eq!(entry.call::<_, i32>(&mut vm, 8)?, 20);
    assert_eq!(entries.count(), 1);
    assert_eq!(old_entries.count(), 0);
    assert_eq!(*hits.lock().unwrap(), [(7, 20), (7, 20)]);
    Ok(())
}
