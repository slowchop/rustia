//! Directory-handle-based reads for live reload on Unix.
use super::{AotMount, Error, Result};
use rustix::fs::{open, openat, Mode, OFlags};
use rustix::io::Errno;
use std::{
    collections::BTreeSet,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

pub(super) struct ModDirectory {
    label: PathBuf,
    root: File,
    grants: BTreeSet<&'static str>,
}

const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

impl ModDirectory {
    pub(super) fn open(path: &Path, grants: BTreeSet<&'static str>) -> Result<Self> {
        let root = open(path, DIRECTORY, Mode::empty()).map_err(|error| {
            Error::external(std::io::Error::from(error))
                .with_context(format!("opening mod root {path:?}"))
        })?;
        Ok(Self {
            label: path.to_owned(),
            root: root.into(),
            grants,
        })
    }

    pub(super) fn permits(&self, path: &str) -> bool {
        self.grants.contains(path)
    }

    pub(super) fn read(&self, path: &str, remaining: usize) -> Result<Option<Vec<u8>>> {
        self.read_file(path, remaining).map_err(|error| {
            error.with_context(format!("reading override {path:?} from {:?}", self.label))
        })
    }

    fn read_file(&self, path: &str, remaining: usize) -> Result<Option<Vec<u8>>> {
        let mut parent = None;
        let mut components = path.split('/').peekable();
        while let Some(component) = components.next() {
            let flags = if components.peek().is_some() {
                DIRECTORY
            } else {
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC
            };
            let file = match openat(
                parent.as_ref().unwrap_or(&self.root),
                component,
                flags,
                Mode::empty(),
            ) {
                Ok(file) => File::from(file),
                Err(Errno::NOENT) => return Ok(None),
                Err(error) => return Err(Error::external(std::io::Error::from(error))),
            };
            parent = Some(file);
        }
        let file = parent.expect("canonical module keys have a file component");
        let metadata = file.metadata().map_err(Error::external)?;
        if !metadata.is_file() {
            return Err(Error::embed("override must be a regular file"));
        }
        let limit = AotMount::MAX_OVERRIDE_BYTES.min(remaining);
        if metadata.len() > limit as u64 {
            return Err(Error::embed(
                "override exceeds the per-module or live retention byte limit",
            ));
        }
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(Error::external)?;
        if bytes.len() > limit {
            return Err(Error::embed(
                "override exceeds the per-module or live retention byte limit",
            ));
        }
        Ok(Some(bytes))
    }
}
