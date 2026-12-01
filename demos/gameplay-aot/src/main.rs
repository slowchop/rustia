mod game;
#[cfg(feature = "native-dev")]
mod native;

use game::Match;
use std::{error::Error, path::PathBuf, thread, time::Duration};
rustia::bundles!(game_scripts);

const ENEMY_HEALTH: f64 = 500.0;

fn main() -> Result<(), Box<dyn Error>> {
    let mut stock = Match::new(ENEMY_HEALTH, None)?;
    let Some(dir) = std::env::args_os().nth(1).map(PathBuf::from) else {
        let score = stock.hit(10.0)?;
        let enemy = stock.enemy.lock().expect("exclusive combat state");
        println!(
            "stock score={score} enemy_hp={} helper_calls={}",
            enemy.health,
            stock.mounted.native_calls(&stock.vm, "damage.luau")?
        );
        return Ok(());
    };
    let mut edited = Match::new(ENEMY_HEALTH, Some(&dir))?;
    #[cfg(feature = "native-dev")]
    let mut developer = match developer::Worker::new(&edited) {
        Ok(worker) => Some(worker),
        Err(error) => {
            eprintln!("native compiler unavailable, continuing interpreted edits: {error}");
            None
        }
    };
    loop {
        let edit = edited.mounted.reload(&mut edited.vm, "damage.luau");
        match edit {
            Ok(Some(edit)) => {
                println!("accepted revision {}", edit.revision());
                #[cfg(feature = "native-dev")]
                if let Some(worker) = &mut developer {
                    if let Err(error) = worker.submit(edit) {
                        eprintln!("unable to start native build, continuing interpreted: {error}");
                    }
                }
            }
            Ok(None) => {}
            Err(err) => eprintln!("reload: {err}"),
        }
        #[cfg(feature = "native-dev")]
        if let Some(worker) = &mut developer {
            worker.poll(&mut edited);
        }
        for game in [&stock, &edited] {
            game.respawn_if_defeated(ENEMY_HEALTH);
        }
        println!(
            "scores: stock={} edited={}",
            stock.hit(10.0)?,
            edited.hit(10.0)?
        );
        thread::sleep(Duration::from_millis(500));
    }
}

#[cfg(all(test, feature = "native-dev"))]
mod dev_tests;
#[cfg(feature = "native-dev")]
mod developer;
#[cfg(test)]
mod tests;
