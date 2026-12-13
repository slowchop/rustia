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
    let size = match PortableEdit::compile(edit.clone(), 1) {
        Err(CompileError::PortableLimit { bytes, limit: 1 }) => bytes,
        _ => panic!("expected the portable instruction payload to exceed one byte"),
    };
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
    assert_eq!(old_entries.retained_instruction_bytes(), 0);
    let entry = mount.entry().clone();
    assert_eq!(entry.call::<_, i32>(&mut vm, 8)?, 20);

    let edit = mount.accepted_edit("damage.luau").unwrap();
    let prepared = PortableEdit::compile(edit, 4096).unwrap();
    let (outcome, entries) = prepared.activate(&mut vm, &mut mount)?;
    assert_eq!(outcome, LiveActivation::Activated);
    assert_eq!(entries.count(), 0);
    assert_eq!(entries.retained_instruction_bytes(), size);
    assert_eq!(entry.call::<_, i32>(&mut vm, 8)?, 20);
    assert_eq!(entries.count(), 1);
    assert_eq!(old_entries.count(), 0);
    assert_eq!(*hits.lock().unwrap(), [(7, 20), (7, 20)]);
    drop(entry);
    drop(mount);
    drop(vm);
    assert_eq!(entries.retained_instruction_bytes(), 0);
    assert_eq!(entries.count(), 1);
    Ok(())
}

#[test]
fn portable_initializer_and_nested_body_share_the_loaded_revision() -> Result<()> {
    use rustia_player_jit::CompileTarget;

    let bundle = &scripts::LIVE_LAZY;
    let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
    let mut mount = bundle.mount_live(&mut vm)?;
    let source = br#"local bonus = 3
        return function(base)
            local function add(n)
                return n + bonus
            end
            return add(base)
        end"#;
    mount.stage("damage.luau", Some(source))?;
    assert_eq!(mount.apply(&mut vm)?, LiveApply::Applied(1));
    let edit = mount.accepted_edit("damage.luau").unwrap();
    let initializer =
        PortableEdit::compile_target(edit.clone(), CompileTarget::Initializer, 4096).unwrap();
    let (outcome, loaded) = initializer.activate(&mut vm, &mut mount)?;
    assert_eq!(outcome, LiveActivation::Activated);
    assert_eq!(loaded.count(), 0);
    assert_eq!(mount.entry().call::<_, i32>(&mut vm, 10)?, 13);
    assert_eq!(loaded.count(), 1);

    let late_initializer =
        PortableEdit::compile_target(edit.clone(), CompileTarget::Initializer, 4096).unwrap();
    let (outcome, late) = late_initializer.activate(&mut vm, &mut mount)?;
    assert_eq!(outcome, LiveActivation::Ineligible);
    let mut prototypes = Vec::new();
    for index in 0..2 {
        let compiled =
            PortableEdit::compile_target(edit.clone(), CompileTarget::Prototype(index), 4096)
                .unwrap();
        let (outcome, entries) = compiled.activate(&mut vm, &mut mount)?;
        assert_eq!(outcome, LiveActivation::Activated);
        assert_eq!(entries.count(), 0);
        prototypes.push(entries);
    }
    assert!(matches!(
        PortableEdit::compile_target(edit, CompileTarget::Prototype(2), 4096),
        Err(CompileError::Unsupported)
    ));
    assert_eq!(mount.entry().call::<_, i32>(&mut vm, 20)?, 23);
    assert_eq!(loaded.count(), 1);
    assert_eq!(late.count(), 0);
    assert_eq!(late.retained_instruction_bytes(), 0);
    assert!(prototypes.iter().all(|entries| entries.count() > 0));
    Ok(())
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn packaged_portable_edit_preserves_two_matches_and_a_suspended_call(
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let bundle = &scripts::LIVE_EDIT;
    let new_vm = || {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let out = Arc::clone(&hits);
        let mut vm = RustiaBuilder::standard()
            .fuel(10_000_000)
            .memory_limit_bytes(64 * 1024 * 1024)
            .aot_bundle(bundle)
            .build()?;
        vm.add_effect_fn("apply_damage", move |enemy: i32, value: i32| {
            out.lock().unwrap().push((enemy, value));
        })?;
        Ok::<_, rustia::Error>((vm, hits))
    };
    let (mut edited, hits) = new_vm()?;
    let (mut stock, stock_hits) = new_vm()?;
    let mut mount = bundle.mount_live(&mut edited)?;
    let stock_mount = bundle.mount_live(&mut stock)?;

    let first = imported_edit(
        br#"return function(base)
            if base == 0 then
                coroutine.yield("portable winding up")
                return 6
            end
            return base + 4
        end"#,
    )?;
    mount.stage("damage.luau", Some(&first))?;
    assert_eq!(mount.apply(&mut edited)?, LiveApply::Applied(1));
    assert_eq!(mount.entry().call::<_, i32>(&mut edited, 10)?, 14);
    let prepared = PortableEdit::compile(mount.accepted_edit("damage.luau").unwrap(), 4096)?;
    let (outcome, entered) = prepared.activate(&mut edited, &mut mount)?;
    assert_eq!(outcome, LiveActivation::Activated);
    assert_eq!(entered.count(), 0);
    assert_eq!(mount.entry().call::<_, i32>(&mut edited, 10)?, 14);
    assert_eq!(entered.count(), 1);

    edited
        .globals()?
        .set_live(&mut edited, "swing", &mount.entry().as_value())?;
    edited.exec(
        r#"
        parked = coroutine.create(function() return swing(0) end)
        local ok, phase = coroutine.resume(parked)
        assert(ok and phase == "portable winding up")
        swing = nil
        "#,
    )?;
    let before_resume = entered.count();
    let suspended_bytes = entered.retained_instruction_bytes();
    assert!(before_resume > 1);
    assert!(suspended_bytes > 0);

    let second = imported_edit(b"return function(base) return base * 3 end")?;
    mount.stage("damage.luau", Some(&second))?;
    assert_eq!(mount.apply(&mut edited)?, LiveApply::Applied(2));
    assert_eq!(mount.entry().call::<_, i32>(&mut edited, 10)?, 30);
    let replacement = PortableEdit::compile(mount.accepted_edit("damage.luau").unwrap(), 4096)?;
    let (outcome, replacement_entries) = replacement.activate(&mut edited, &mut mount)?;
    assert_eq!(outcome, LiveActivation::Activated);
    let replacement_bytes = replacement_entries.retained_instruction_bytes();
    assert!(replacement_bytes > 0);
    assert_eq!(entered.count(), before_resume);
    assert_eq!(entered.retained_instruction_bytes(), suspended_bytes);
    assert_eq!(
        edited.eval::<i32>(
            "local ok, value = coroutine.resume(parked); parked = nil; assert(ok, value); return value",
        )?,
        6
    );
    assert!(entered.count() > before_resume);
    edited.exec("collectgarbage('collect')")?;
    assert_eq!(entered.retained_instruction_bytes(), 0);
    assert_eq!(
        replacement_entries.retained_instruction_bytes(),
        replacement_bytes
    );
    assert_eq!(stock_mount.entry().call::<_, i32>(&mut stock, 10)?, 10);
    assert_eq!(*hits.lock().unwrap(), [(7, 14), (7, 14), (7, 30), (7, 6)]);
    assert_eq!(*stock_hits.lock().unwrap(), [(7, 10)]);
    Ok(())
}

#[cfg(not(target_family = "wasm"))]
fn imported_edit(source: &[u8]) -> std::io::Result<Vec<u8>> {
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        time::{SystemTime, UNIX_EPOCH},
    };

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "rustia-mod-import-{}-{stamp}.luau",
        std::process::id()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    let written = file.write_all(source);
    drop(file);
    let read = written.and_then(|()| fs::read(&path));
    let removed = fs::remove_file(&path);
    let bytes = read?;
    removed?;
    Ok(bytes)
}
