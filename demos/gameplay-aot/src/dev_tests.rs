use crate::{developer::activate, game::Match, native::LoadedHelper, tests::ready};
use rustia::AotEdit;
use rustia_build::dev::DevCompiler;
use std::{
    error::Error,
    fs, io,
    path::Path,
    thread,
    time::{Duration, Instant},
};

fn save(game: &mut Match, mods: &Path, body: &str) -> Result<AotEdit, Box<dyn Error>> {
    fs::write(mods.join("damage.luau"), body)?;
    Ok(game
        .mounted
        .reload(&mut game.vm, "damage.luau")?
        .expect("changed helper accepted"))
}

const DOUBLE: &str = "return function(hit) return hit * 2 end";
const TRIPLE: &str = "return function(hit) return hit * 3 end";

#[test]
fn repeated_source_uses_latest_token_and_skips_superseded_work() -> Result<(), Box<dyn Error>> {
    let temp = tempfile::tempdir()?;
    let mut game = Match::new(500.0, Some(temp.path()))?;
    let mut compiler = DevCompiler::new(temp.path().join("build"));
    let first = save(&mut game, temp.path(), DOUBLE)?;
    compiler.submit(first.clone())?;
    compiler.submit(save(&mut game, temp.path(), TRIPLE)?)?;
    let current = save(&mut game, temp.path(), DOUBLE)?;
    compiler.submit(current.clone())?;

    // No poll has launched the pending job yet. The middle revision was coalesced.
    let old = ready(&mut compiler);
    assert_eq!(old.edit().revision(), first.revision());
    assert!(!activate(&mut game, old)?);
    assert_eq!(game.hit(10.0)?, 20.0);
    assert_eq!(game.mounted.native_calls(&game.vm, "damage.luau")?, 0);

    let fresh = ready(&mut compiler);
    assert_eq!(fresh.edit().revision(), current.revision());
    assert!(activate(&mut game, fresh)?);
    assert_eq!(game.hit(10.0)?, 40.0);
    assert_eq!(game.mounted.native_calls(&game.vm, "damage.luau")?, 1);
    Ok(())
}

#[test]
fn loader_rejects_a_library_identifying_another_edit() -> Result<(), Box<dyn Error>> {
    let temp = tempfile::tempdir()?;
    let mut game = Match::new(500.0, Some(temp.path()))?;
    let mut compiler = DevCompiler::new(temp.path().join("build"));
    compiler.submit(save(&mut game, temp.path(), DOUBLE)?)?;
    let first = ready(&mut compiler).into_result()?;
    compiler.submit(save(&mut game, temp.path(), TRIPLE)?)?;
    let second = ready(&mut compiler).into_result()?;
    assert_ne!(first.receipt(), second.receipt());
    // Both files are freshly generated trusted helpers with the same C ABI.
    // Keep the current token but present an older native binary to its loader.
    fs::copy(first.path(), second.path())?;
    assert!(matches!(LoadedHelper::load(second), Err(message) if message.contains("receipt")));
    assert_eq!(game.hit(10.0)?, 30.0);
    assert_eq!(game.mounted.native_calls(&game.vm, "damage.luau")?, 0);
    Ok(())
}

#[test]
fn successful_artifact_is_bound_to_the_mount_that_accepted_its_source() -> Result<(), Box<dyn Error>>
{
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let mut a = Match::new(500.0, Some(first.path()))?;
    let mut b = Match::new(500.0, Some(second.path()))?;
    let owned = save(&mut a, first.path(), DOUBLE)?;
    let same_source = save(&mut b, second.path(), DOUBLE)?;
    assert_eq!(owned.revision(), same_source.revision());
    assert_eq!(owned.source(), same_source.source());
    let mut compiler = DevCompiler::new(first.path().join("build"));
    compiler.submit(owned)?;
    let built = ready(&mut compiler);
    assert!(
        matches!(&built, rustia_build::dev::BuildReply::Built(artifact) if artifact.path().is_file())
    );
    assert!(!activate(&mut b, built)?);
    assert_eq!(b.hit(10.0)?, 20.0);
    assert_eq!(b.mounted.native_calls(&b.vm, "damage.luau")?, 0);
    Ok(())
}

#[test]
fn missing_compiler_preserves_the_interpreted_edit_and_live_score() -> Result<(), Box<dyn Error>> {
    let temp = tempfile::tempdir()?;
    let mut game = Match::new(500.0, Some(temp.path()))?;
    assert_eq!(game.hit(10.0)?, 10.0);
    assert_eq!(game.mounted.native_calls(&game.vm, "damage.luau")?, 1);
    let edit = save(&mut game, temp.path(), DOUBLE)?;
    let mut compiler =
        DevCompiler::new(temp.path().join("build")).rustc(temp.path().join("absent-rustc"));
    compiler.submit(edit.clone())?;
    assert_eq!(game.hit(10.0)?, 30.0);
    let failed = ready(&mut compiler);
    assert_eq!(failed.edit().revision(), edit.revision());
    assert!(failed.into_result().is_err());
    assert_eq!(game.hit(10.0)?, 50.0);
    assert_eq!(game.mounted.native_calls(&game.vm, "damage.luau")?, 0);
    Ok(())
}

#[cfg(unix)]
fn compiler_script(temp: &Path, body: &str) -> io::Result<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = temp.join("developer-compiler");
    fs::write(&path, format!("#!/bin/sh\n{body}\n"))?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    Ok(path)
}

#[cfg(unix)]
#[test]
fn compiler_teardown_reaps_active_job_and_removes_its_artifacts() -> Result<(), Box<dyn Error>> {
    let temp = tempfile::tempdir()?;
    let mut game = Match::new(500.0, Some(temp.path()))?;
    let tool = compiler_script(
        temp.path(),
        r#"
(
    i=0
    while [ ! -f "$0.release" ] && [ "$i" -lt 100 ]; do
        /bin/sleep 0.1
        i=$((i + 1))
    done
    printf closed > "$0.closed"
) &
printf started > "$0.started"
i=0
while [ "$i" -lt 40 ]; do
    /bin/sleep 0.1
    i=$((i + 1))
done
printf finished > "$0.finished"
"#,
    )?;
    let scratch = temp.path().join("build");
    let mut compiler = DevCompiler::new(&scratch).rustc(tool);
    compiler.submit(save(&mut game, temp.path(), DOUBLE)?)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !temp.path().join("developer-compiler.started").exists() {
        if Instant::now() >= deadline {
            return Err("compiler did not start".into());
        }
        thread::sleep(Duration::from_millis(5));
    }
    drop(compiler);
    // A descendant still owns stderr. Teardown reaps the compiler without
    // waiting on this independently living process to close its file handle.
    assert!(!temp.path().join("developer-compiler.closed").exists());
    fs::write(temp.path().join("developer-compiler.release"), b"release")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !temp.path().join("developer-compiler.closed").exists() {
        assert!(
            Instant::now() < deadline,
            "compiler descendant did not exit"
        );
        thread::sleep(Duration::from_millis(5));
    }
    assert!(fs::read_dir(scratch)?.next().is_none());
    assert!(!temp.path().join("developer-compiler.finished").exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_verbose_compiler_returns_a_bounded_failure() -> Result<(), Box<dyn Error>> {
    let temp = tempfile::tempdir()?;
    let mut game = Match::new(500.0, Some(temp.path()))?;
    let tool = compiler_script(
        temp.path(),
        r#"
i=0
while [ "$i" -lt 1024 ]; do
    printf '1234567890abcdef' >&2
    i=$((i + 1))
done
exit 1
"#,
    )?;
    let mut compiler = DevCompiler::new(temp.path().join("build")).rustc(tool);
    compiler.submit(save(&mut game, temp.path(), DOUBLE)?)?;
    let failure = ready(&mut compiler)
        .into_result()
        .err()
        .expect("compiler failed");
    assert!(failure.ends_with("[compiler diagnostic truncated]"));
    assert!(failure.len() < 8500);
    Ok(())
}
