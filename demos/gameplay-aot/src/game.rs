use crate::game_scripts::GAMEPLAY;
use rustia::{AotMount, Rustia, RustiaBuilder};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

/// State owned by the Rust host, separate for each match.
#[derive(Debug)]
pub struct Enemy {
    pub health: f64,
    pub hits: Vec<(i32, f64)>,
}

pub struct Match {
    pub vm: Rustia,
    pub mounted: AotMount,
    pub enemy: Arc<Mutex<Enemy>>,
}

impl Match {
    pub fn new(health: f64, overrides: Option<&Path>) -> rustia::Result<Self> {
        let mut vm = RustiaBuilder::standard().aot_bundle(&GAMEPLAY).build()?;
        let enemy = Arc::new(Mutex::new(Enemy {
            health,
            hits: Vec::new(),
        }));
        let target = Arc::clone(&enemy);
        vm.add_effect_fn(
            "apply_damage",
            move |id: i32, requested: f64| -> rustia::Result<f64> {
                if id != 7 || !requested.is_finite() || requested < 0.0 {
                    return Err(rustia::Error::embed("invalid target or damage"));
                }
                let mut target = target.lock().expect("exclusive combat state");
                let inflicted = requested.min(target.health);
                target.health -= inflicted;
                target.hits.push((id, requested));
                Ok(inflicted)
            },
        )?;
        let mounted = GAMEPLAY.mount(&mut vm, overrides)?;
        Ok(Self { vm, mounted, enemy })
    }

    pub fn hit(&mut self, base: f64) -> rustia::Result<f64> {
        self.mounted.entry().call(&mut self.vm, base)
    }
}
