use rustia::{
    AotExecutionMode, Function, LiveActivation, LiveAotEdit, LiveAotMount, LiveApply, Rustia,
    RustiaBuilder,
};
use rustia_player_jit::{CompileReply, Dispatch, MountId, NativeCode, PlayerCompiler};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

rustia::bundles!(scripts);

const DAMAGE: &str = "damage.luau";

struct State {
    score: i32,
    registrations: usize,
    hits: Vec<(i32, i32)>,
}

struct Game {
    mount: LiveAotMount,
    vm: Rustia,
    state: Arc<Mutex<State>>,
}

impl Game {
    fn new() -> Result<Self> {
        let bundle = &scripts::LIVE_EDIT;
        let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
        let state = Arc::new(Mutex::new(State {
            score: 30,
            registrations: 0,
            hits: Vec::new(),
        }));
        let listener = Arc::clone(&state);
        vm.add_effect_fn("apply_damage", move |enemy: i32, damage: i32| {
            let mut state = listener.lock().unwrap();
            state.score += damage;
            state.hits.push((enemy, damage));
        })?;
        state.lock().unwrap().registrations += 1;
        let mount = bundle.mount_live(&mut vm)?;
        Ok(Self { mount, vm, state })
    }

    fn begin_swing(&mut self) -> Result<()> {
        let globals = self.vm.globals()?;
        globals.set_live(&mut self.vm, "start_swing", &self.mount.entry().as_value())?;
        self.vm.exec(
            "local entry = start_swing\n\
             start_swing = nil\n\
             sleeping = coroutine.create(function() return entry(-10) end)\n\
             local ok, phase = coroutine.resume(sleeping)\n\
             assert(ok and phase == 'winding up')",
        )?;
        Ok(())
    }

    fn finish_swing(&mut self) -> Result<()> {
        let hit = self.vm.eval::<i32>(
            "local ok, amount = coroutine.resume(sleeping)\n\
             sleeping = nil\n\
             assert(ok, amount)\n\
             return amount",
        )?;
        assert_eq!(hit, 10);
        Ok(())
    }

    fn hit(&mut self, expected: i32, expected_native: bool, expected_packaged: bool) -> Result<()> {
        self.vm.start_aot_evidence(AotExecutionMode::Enabled);
        assert_eq!(
            self.mount.entry().call::<_, i32>(&mut self.vm, 10)?,
            expected
        );
        let evidence = self.vm.take_aot_evidence().unwrap();
        let helper = evidence
            .bodies()
            .find(|row| row.module.ends_with(DAMAGE) && row.prototype.is_some())
            .expect("the damage helper must execute");
        assert_eq!(helper.packaged, expected_packaged);
        if expected_native {
            assert_eq!((helper.generated, helper.interpreted), (1, 0));
        } else {
            assert_eq!(helper.generated, 0);
            assert!(helper.interpreted > 0);
        }
        Ok(())
    }

    fn apply(&mut self, revision: u64, source: Option<&[u8]>) -> Result<()> {
        #[cfg(target_os = "windows")]
        self.mount.stage(DAMAGE, source)?;
        #[cfg(not(target_os = "windows"))]
        {
            let _ = source;
            self.mount.stage_mod_files()?;
        }
        assert_eq!(
            self.mount.apply(&mut self.vm)?,
            LiveApply::Applied(revision)
        );
        Ok(())
    }

    fn assert_state(&self, score: i32, hits: &[(i32, i32)]) {
        let state = self.state.lock().unwrap();
        assert_eq!(state.score, score);
        assert_eq!(state.hits, hits);
        assert_eq!(state.registrations, 1);
    }
}

fn schedule(game: &Game, compiler: &mut PlayerCompiler<LiveAotEdit>, id: MountId) -> Result<()> {
    compiler.queue(id);
    assert_eq!(
        compiler.dispatch(|mount| {
            assert_eq!(mount, id);
            let edit = game.mount.accepted_edit(DAMAGE)?;
            let source = edit.shared_source();
            Some((edit, source))
        })?,
        Dispatch::Submitted(id)
    );
    Ok(())
}

fn wait_reply(
    compiler: &mut PlayerCompiler<LiveAotEdit>,
    id: MountId,
) -> Result<CompileReply<LiveAotEdit>> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(reply) = compiler.try_reply()? {
            assert_eq!(reply.mount, id);
            return Ok(reply);
        }
        if Instant::now() >= deadline {
            return Err("desktop compiler did not reply".into());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn activate(game: &mut Game, reply: CompileReply<LiveAotEdit>) -> Result<LiveActivation> {
    let NativeCode::Scalar(code) = reply.code? else {
        return Err("expected the scalar damage helper".into());
    };
    Ok(game
        .mount
        .activate_scalar(&mut game.vm, &reply.input, move |input| code.call(input))?)
}

fn write_edit(path: &Path, multiplier: i32) -> Result<String> {
    use std::io::Write;

    let source = format!("return function(base) return base * {multiplier} end\n");
    let candidate = path.with_extension("new");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&candidate)?;
    file.write_all(source.as_bytes())?;
    drop(file);
    fs::rename(candidate, path)?;
    Ok(source)
}

fn check_retirement(
    game: &mut Game,
    compiler: &PlayerCompiler<LiveAotEdit>,
    damage: &Path,
) -> Result<()> {
    let old: Function = game.mount.entry().clone();
    fs::remove_file(damage)?;
    game.apply(3, None)?;
    game.vm.exec("collectgarbage('collect')")?;
    assert!(compiler.code_bytes() > 0, "retained entry owns native code");
    drop(old);
    game.vm.exec("collectgarbage('collect')")?;
    assert_eq!(
        compiler.code_bytes(),
        0,
        "retired code released after last reference"
    );
    Ok(())
}

pub(crate) fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let directory = PathBuf::from(args.next().ok_or("pass a fresh mod directory")?);
    if let Some(probe) = args.next() {
        let address: std::net::SocketAddr =
            probe.to_str().ok_or("invalid probe address")?.parse()?;
        #[cfg(not(target_os = "windows"))]
        assert!(address.ip().is_loopback());
        let reachable =
            std::net::TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok();
        if args.next().as_deref() == Some(std::ffi::OsStr::new("--probe-reachable")) {
            assert!(reachable, "network control could not reach its listener");
            println!("network probe reachable");
            return Ok(());
        }
        assert!(!reachable, "network probe reached its listener");
        println!("network probe blocked");
    }
    fs::create_dir(&directory)?;
    let damage = directory.join(DAMAGE);
    let mut edited = Game::new()?;
    let mut stock = Game::new()?;
    let mut compiler = PlayerCompiler::new(256 * 1024, 256 * 1024)?;
    let id = compiler.register()?;
    #[cfg(not(target_os = "windows"))]
    edited.mount.add_mod_directory(&directory, &[DAMAGE])?;
    edited.begin_swing()?;

    // Windows receives the exact bytes from the trusted edit producer.
    // Desktop hosts with confined directory lookup rescan their mount.
    let first = write_edit(&damage, 3)?;
    edited.apply(1, Some(first.as_bytes()))?;
    schedule(&edited, &mut compiler, id)?;
    let second = write_edit(&damage, 2)?;
    edited.apply(2, Some(second.as_bytes()))?;

    edited.hit(20, false, false)?;
    edited.assert_state(50, &[(7, 20)]);
    edited.finish_swing()?;
    edited.assert_state(60, &[(7, 20), (7, 10)]);
    stock.hit(10, true, true)?;
    stock.assert_state(40, &[(7, 10)]);

    let stale = wait_reply(&mut compiler, id)?;
    if let Err(error) = &stale.code {
        return Err(error.to_string().into());
    }
    assert!(compiler.code_bytes() > 0);
    assert_eq!(activate(&mut edited, stale)?, LiveActivation::Stale);
    assert_eq!(compiler.code_bytes(), 0);

    schedule(&edited, &mut compiler, id)?;
    let current = wait_reply(&mut compiler, id)?;
    assert_eq!(activate(&mut edited, current)?, LiveActivation::Activated);
    edited.hit(20, true, false)?;
    edited.assert_state(80, &[(7, 20), (7, 10), (7, 20)]);
    stock.hit(10, true, true)?;
    stock.assert_state(50, &[(7, 10), (7, 10)]);

    check_retirement(&mut edited, &compiler, &damage)?;
    println!("{} {}: interpreted=20 sleeping=10 compiled=20 edited_score=80 stock_score=50 listeners=1,1 stale=rejected retired_bytes=0", std::env::consts::OS, std::env::consts::ARCH);
    Ok(())
}
