//! The developer opts in to a local compiler independently for each match.
use crate::{game::Match, native::LoadedHelper};
use rustia::AotEdit;
use rustia_build::dev::{BuildReply, DevCompiler};
use std::error::Error;
use tempfile::TempDir;

pub(crate) struct Worker {
    compiler: DevCompiler,
    _scratch: TempDir,
}

impl Worker {
    pub(crate) fn new(game: &Match) -> Result<Self, Box<dyn Error>> {
        let scratch = tempfile::tempdir()?;
        let mut compiler = DevCompiler::new(scratch.path());
        if let Some(edit) = game.mounted.accepted_edit("damage.luau") {
            compiler.submit(edit.clone())?;
        }
        Ok(Self {
            compiler,
            _scratch: scratch,
        })
    }

    pub(crate) fn submit(&mut self, edit: AotEdit) -> std::io::Result<()> {
        self.compiler.submit(edit)
    }

    pub(crate) fn poll(&mut self, game: &mut Match) {
        if let Some(reply) = self.compiler.try_ready() {
            let path = reply.edit().path();
            let revision = reply.edit().revision();
            match activate(game, reply) {
                Ok(true) => println!("{path}: native revision {revision} active"),
                Ok(false) => {}
                Err(error) => eprintln!("{path}: native revision {revision} failed: {error}"),
            }
        }
    }
}

pub(crate) fn activate(game: &mut Match, reply: BuildReply) -> Result<bool, Box<dyn Error>> {
    if !game.mounted.is_current(reply.edit()) {
        return Ok(false);
    }
    let artifact = reply.into_result()?;
    let edit = artifact.edit().clone();
    let helper = LoadedHelper::load(artifact)?;
    Ok(game
        .mounted
        .activate(&mut game.vm, &edit, move |base| helper.call(base))?)
}
