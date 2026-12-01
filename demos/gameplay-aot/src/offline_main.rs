//! A packaged game with two VM-owned matches and one compiled module registry.
use rustia::{Function, Result, Rustia, RustiaBuilder};
use std::sync::{Arc, Mutex};

rustia::bundles!(scripts);

struct Game {
    vm: Rustia,
    advance: Function,
    hits: Arc<Mutex<Vec<i32>>>,
}

impl Game {
    fn new(rules: &str) -> Result<Self> {
        let bundle = &scripts::MATCH_GAME;
        let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
        vm.insert_global("rules_path", format!("./{rules}"))?;
        let hits = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&hits);
        vm.add_effect_fn("apply_damage", move |power: i32| {
            let mut hits = log.lock().unwrap();
            let health = 100 - hits.iter().sum::<i32>();
            let damage = power.min(health);
            hits.push(damage);
            damage
        })?;

        #[cfg(feature = "aot-evidence")]
        vm.start_aot_evidence(rustia::AotExecutionMode::Enabled);
        let exports = bundle.run(&mut vm)?;
        assert_eq!(exports.len(), 1);
        let advance = exports[0]
            .as_function(&vm)?
            .expect("stored advance closure");
        #[cfg(feature = "aot-evidence")]
        {
            let evidence = vm.take_aot_evidence().unwrap();
            evidence.require_packaged_aot()?;
            let mut loaded: Vec<_> = evidence
                .bodies()
                .filter(|b| b.prototype.is_none())
                .map(|b| b.module.rsplit('/').next().unwrap())
                .collect();
            loaded.sort_unstable();
            let mut expected = ["entry.luau", "combat.luau", &format!("{rules}.luau")];
            expected.sort_unstable();
            assert_eq!(loaded, expected);
        }
        Ok(Self { vm, advance, hits })
    }

    fn attack(&mut self, power: i32) -> Result<i32> {
        #[cfg(feature = "aot-evidence")]
        self.vm
            .start_aot_evidence(rustia::AotExecutionMode::Enabled);
        let score = self.advance.call(&mut self.vm, power)?;
        #[cfg(feature = "aot-evidence")]
        {
            let evidence = self.vm.take_aot_evidence().unwrap();
            evidence.require_packaged_aot()?;
            for name in ["advance", "tick", "damage"] {
                assert!(
                    evidence
                        .bodies()
                        .any(|body| body.name == Some(name) && body.generated > 0),
                    "missing compiled {name}"
                );
            }
        }
        assert_eq!(self.hits.lock().unwrap().iter().sum::<i32>(), score);
        Ok(score)
    }
}

fn main() -> Result<()> {
    let mut ranked = Game::new("ranked")?;
    let mut casual = Game::new("casual")?;
    let first_ranked = ranked.attack(3)?;
    let first_casual = casual.attack(3)?;
    let next_ranked = ranked.attack(4)?;
    let next_casual = casual.attack(4)?;
    println!("ranked={first_ranked},{next_ranked} hits={:?} casual={first_casual},{next_casual} hits={:?}",
        ranked.hits.lock().unwrap(), casual.hits.lock().unwrap());
    Ok(())
}
