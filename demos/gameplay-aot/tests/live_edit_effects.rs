use rustia::{Function, LiveAotMount, LiveApply, Result, Rustia, RustiaBuilder};
use std::sync::{Arc, Mutex};

rustia::bundles!(scripts);

const ATTACK: &str = "combat/attack.luau";
const FAILING_ATTACK: &[u8] = b"return function(enemy_id)\n    apply_damage(enemy_id, 20)\n    error(\"attack fixture failed\")\nend\n";
const FIXED_ATTACK: &[u8] =
    b"return function(enemy_id)\n    apply_damage(enemy_id, 20)\n    return\nend\n";

#[derive(Debug, PartialEq)]
struct Enemy {
    hp: i32,
    events: Vec<(i32, i32)>,
}

struct Match {
    vm: Rustia,
    mount: LiveAotMount,
    enemy: Arc<Mutex<Enemy>>,
}

impl Match {
    fn new() -> Result<Self> {
        let bundle = &scripts::LIVE_EFFECTS;
        let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
        let enemy = Arc::new(Mutex::new(Enemy {
            hp: 100,
            events: Vec::new(),
        }));
        let host_enemy = Arc::clone(&enemy);
        vm.add_effect_fn("apply_damage", move |id: i32, amount: i32| {
            let mut enemy = host_enemy.lock().unwrap();
            enemy.events.push((id, amount));
            enemy.hp -= amount;
        })?;
        let mount = bundle.mount_live(&mut vm)?;
        Ok(Self { vm, mount, enemy })
    }

    fn publish(&mut self, source: &[u8], revision: u64) -> Result<Function> {
        self.mount.stage(ATTACK, Some(source))?;
        assert_eq!(
            self.mount.apply(&mut self.vm)?,
            LiveApply::Applied(revision)
        );
        Ok(self.mount.entry().clone())
    }

    fn assert_enemy(&self, hp: i32, events: &[(i32, i32)]) {
        let enemy = self.enemy.lock().unwrap();
        assert_eq!(enemy.hp, hp);
        assert_eq!(enemy.events, events);
    }

    fn fail_once(&mut self, attack: &Function) {
        let error = attack.call::<_, ()>(&mut self.vm, 7).unwrap_err();
        let runtime = error.as_vm_error().expect("guest error");
        assert_eq!(runtime.message().to_string(), "attack fixture failed");
        let site = error.source_location().expect("attack error location");
        assert!(site.source.ends_with(ATTACK), "{}", site.source);
        assert_eq!(site.line, 3);
        self.assert_enemy(80, &[(7, 20)]);
    }

    fn assert_recovery(&mut self) -> Result<()> {
        let fixed = self.publish(FIXED_ATTACK, 2)?;
        self.assert_enemy(80, &[(7, 20)]);
        fixed.call::<_, ()>(&mut self.vm, 7)?;
        self.assert_enemy(60, &[(7, 20), (7, 20)]);
        Ok(())
    }
}

#[test]
fn interpreted_partial_failure() -> Result<()> {
    let mut game = Match::new()?;
    let attack = game.publish(FAILING_ATTACK, 1)?;
    game.assert_enemy(100, &[]);
    #[cfg(feature = "aot-evidence")]
    game.vm
        .start_aot_evidence(rustia::AotExecutionMode::InterpreterOnly);
    game.fail_once(&attack);
    #[cfg(feature = "aot-evidence")]
    {
        let evidence = game
            .vm
            .take_aot_evidence()
            .expect("attack execution evidence");
        let rows: Vec<_> = evidence
            .bodies()
            .filter(|body| {
                body.module
                    .strip_prefix("@rustia/bundle/")
                    .and_then(|module| module.split_once('/'))
                    .is_some_and(|(_, path)| path == ATTACK)
            })
            .collect();
        assert_eq!(rows.len(), 1, "{rows:?}");
        let body = &rows[0];
        assert!(body.module.ends_with(ATTACK) && body.prototype.is_some());
        assert!(!body.packaged);
        // The VM counts continuation entries as well as the initial entry.
        // Global lookup and the damage call can re-enter the interpreted body.
        assert!(body.interpreted > 0);
        assert_eq!(body.generated, 0);
    }
    game.assert_recovery()
}

#[cfg(all(
    feature = "player-jit",
    any(
        all(
            any(target_os = "linux", target_os = "macos"),
            any(target_arch = "aarch64", target_arch = "x86_64")
        ),
        all(target_os = "android", target_arch = "aarch64"),
        all(
            target_os = "windows",
            any(target_arch = "aarch64", target_arch = "x86_64")
        )
    )
))]
#[test]
fn compiled_partial_failure() -> Result<()> {
    let mut game = Match::new()?;
    let attack = game.publish(FAILING_ATTACK, 1)?;
    let mut compiler = AttackCompiler::new();
    let pcs = compiler.promote(&mut game)?;

    game.assert_enemy(100, &[]);
    #[cfg(feature = "aot-evidence")]
    game.vm
        .start_aot_evidence(rustia::AotExecutionMode::Enabled);
    game.fail_once(&attack);
    {
        let pcs = pcs.lock().unwrap();
        assert_eq!(pcs.len(), 2, "initial entry and one resume after damage");
        assert_eq!(pcs[0], 0, "one initial entry into the edited body");
        assert!(pcs[1] > 0, "resume after the effect, without replay");
    }
    #[cfg(feature = "aot-evidence")]
    {
        let evidence = game
            .vm
            .take_aot_evidence()
            .expect("attack execution evidence");
        let rows: Vec<_> = evidence
            .bodies()
            .filter(|body| {
                body.module
                    .strip_prefix("@rustia/bundle/")
                    .and_then(|module| module.split_once('/'))
                    .is_some_and(|(_, path)| path == ATTACK)
            })
            .collect();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(!rows[0].packaged);
        assert_eq!(rows[0].prototype, Some(0));
        assert_eq!(rows[0].runtime_generated, 2);
        evidence.require_runtime_generated(rows[0].module, Some(0))?;
    }
    game.assert_recovery()
}

#[cfg(all(
    feature = "player-jit",
    any(
        all(
            any(target_os = "linux", target_os = "macos"),
            any(target_arch = "aarch64", target_arch = "x86_64")
        ),
        all(target_os = "android", target_arch = "aarch64"),
        all(
            target_os = "windows",
            any(target_arch = "aarch64", target_arch = "x86_64")
        )
    )
))]
struct AttackCompiler {
    worker: rustia_player_jit::PlayerCompiler<rustia::LiveAotEdit>,
    mount: rustia_player_jit::MountId,
}

#[cfg(all(
    feature = "player-jit",
    any(
        all(
            any(target_os = "linux", target_os = "macos"),
            any(target_arch = "aarch64", target_arch = "x86_64")
        ),
        all(target_os = "android", target_arch = "aarch64"),
        all(
            target_os = "windows",
            any(target_arch = "aarch64", target_arch = "x86_64")
        )
    )
))]
impl AttackCompiler {
    fn new() -> Self {
        let mut worker = rustia_player_jit::PlayerCompiler::new(256 * 1024, 256 * 1024).unwrap();
        let mount = worker.register().unwrap();
        Self { worker, mount }
    }

    fn promote(&mut self, game: &mut Match) -> Result<Arc<Mutex<Vec<usize>>>> {
        use rustia::LiveActivation;
        use rustia_player_jit::{Dispatch, NativeCode};
        use std::time::{Duration, Instant};

        let edit = game.mount.accepted_edit(ATTACK).expect("published attack");
        self.worker.queue(self.mount);
        assert_eq!(
            self.worker
                .dispatch(|_| Some((edit.clone(), edit.shared_source())))
                .unwrap(),
            Dispatch::Submitted(self.mount)
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let reply = loop {
            if let Some(reply) = self.worker.try_reply().unwrap() {
                break reply;
            }
            assert!(Instant::now() < deadline, "compiler did not reply");
            std::thread::yield_now();
        };
        assert_eq!(reply.mount, self.mount);
        let NativeCode::Trace(code) = reply.code.unwrap() else {
            panic!("expected the compiled attack body");
        };
        let pcs = Arc::new(Mutex::new(Vec::new()));
        let compiled_pcs = pcs.clone();
        assert_eq!(
            game.mount
                .activate_generated(&mut game.vm, &reply.input, move |frame, pc| {
                    compiled_pcs.lock().unwrap().push(pc);
                    code.execute(frame, pc)
                })?,
            LiveActivation::Activated
        );
        Ok(pcs)
    }
}

#[cfg(all(
    feature = "player-jit",
    any(
        all(
            any(target_os = "linux", target_os = "macos"),
            any(target_arch = "aarch64", target_arch = "x86_64")
        ),
        all(target_os = "android", target_arch = "aarch64"),
        all(
            target_os = "windows",
            any(target_arch = "aarch64", target_arch = "x86_64")
        )
    )
))]
#[test]
fn compiled_suspended_attack_finishes_its_original_revision() -> Result<()> {
    let mut game = Match::new()?;
    let mut compiler = AttackCompiler::new();
    let attack = game.publish(
        br#"return function(enemy_id)
            apply_damage(enemy_id, 20)
            coroutine.yield("winding up")
            apply_damage(enemy_id, 5)
            error("old attack failed")
        end"#,
        1,
    )?;
    let old_pcs = compiler.promote(&mut game)?;
    let old_bytes = compiler.worker.code_bytes();
    assert!(old_bytes > 0);

    let globals = game.vm.globals()?;
    globals.set_live(&mut game.vm, "attack", &attack.as_value())?;
    drop(attack);
    game.vm.exec(
        r#"
        sleeping = coroutine.create(function() return attack(7) end)
        local ok, phase = coroutine.resume(sleeping)
        assert(ok and phase == "winding up")
        attack = nil
        "#,
    )?;
    game.assert_enemy(80, &[(7, 20)]);
    let parked_entries = old_pcs.lock().unwrap().len();
    assert!(parked_entries > 1);

    let replacement = game.publish(
        b"return function(enemy_id) apply_damage(enemy_id, 30) end",
        2,
    )?;
    replacement.call::<_, ()>(&mut game.vm, 7)?;
    game.assert_enemy(50, &[(7, 20), (7, 30)]);

    let new_pcs = compiler.promote(&mut game)?;
    replacement.call::<_, ()>(&mut game.vm, 7)?;
    game.assert_enemy(20, &[(7, 20), (7, 30), (7, 30)]);
    assert_eq!(new_pcs.lock().unwrap().first().copied(), Some(0));
    assert_eq!(old_pcs.lock().unwrap().len(), parked_entries);
    let combined_bytes = compiler.worker.code_bytes();
    assert!(combined_bytes > old_bytes);

    game.vm.exec("collectgarbage('collect')")?;
    assert_eq!(compiler.worker.code_bytes(), combined_bytes);
    game.vm.exec(
        r#"
        local ok, message = coroutine.resume(sleeping)
        sleeping = nil
        assert(not ok and string.find(message, "old attack failed", 1, true))
        "#,
    )?;
    game.assert_enemy(15, &[(7, 20), (7, 30), (7, 30), (7, 5)]);
    let pcs = old_pcs.lock().unwrap();
    assert!(pcs.len() > parked_entries);
    assert!(pcs[parked_entries..].iter().all(|&pc| pc > 0));
    game.vm.exec("collectgarbage('collect')")?;
    assert_eq!(compiler.worker.code_bytes(), combined_bytes - old_bytes);
    Ok(())
}
