//! Directory-handle-based reads for live reload on Unix.
use super::{AotMount, Error, Result};
use rustix::fs::{open, Mode, OFlags};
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
        let root = File::from(root);
        let probe_flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        confined_open(&root, ".", probe_flags).map_err(|error| {
            Error::external(std::io::Error::from(error))
                .with_context(format!("checking confined lookup for mod root {path:?}"))
        })?;
        Ok(Self {
            label: path.to_owned(),
            root,
            grants,
        })
    }

    pub(super) fn permits(&self, path: &str) -> bool {
        self.grants.contains(path)
    }

    pub(super) fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        self.read_file(path).map_err(|error| {
            error.with_context(format!("reading override {path:?} from {:?}", self.label))
        })
    }

    fn read_file(&self, path: &str) -> Result<Option<Vec<u8>>> {
        let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let opened = confined_open(&self.root, path, flags);
        let file = match opened {
            Ok(file) => File::from(file),
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(Error::external(std::io::Error::from(error))),
        };
        let metadata = file.metadata().map_err(Error::external)?;
        if !metadata.is_file() {
            return Err(Error::embed("override must be a regular file"));
        }
        let limit = AotMount::MAX_OVERRIDE_BYTES;
        if metadata.len() > limit as u64 {
            return Err(Error::embed("override exceeds the per-module byte limit"));
        }
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(Error::external)?;
        if bytes.len() > limit {
            return Err(Error::embed("override exceeds the per-module byte limit"));
        }
        Ok(Some(bytes))
    }
}

#[cfg(target_os = "linux")]
fn confined_open(
    root: &File,
    path: &str,
    flags: OFlags,
) -> rustix::io::Result<rustix::fd::OwnedFd> {
    rustix::fs::openat2(
        root,
        path,
        flags,
        Mode::empty(),
        rustix::fs::ResolveFlags::BENEATH | rustix::fs::ResolveFlags::NO_SYMLINKS,
    )
}

#[cfg(target_os = "macos")]
fn confined_open(
    root: &File,
    path: &str,
    flags: OFlags,
) -> rustix::io::Result<rustix::fd::OwnedFd> {
    // Darwin's sys/fcntl.h defines O_RESOLVE_BENEATH. The pinned libc
    // release exposes O_NOFOLLOW_ANY only.
    const O_RESOLVE_BENEATH: u32 = 0x0000_1000;
    rustix::fs::openat(
        root,
        path,
        flags | OFlags::from_bits_retain((libc::O_NOFOLLOW_ANY as u32 | O_RESOLVE_BENEATH) as _),
        Mode::empty(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::symlink,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn a_redirected_parent_does_not_resolve_a_regular_file() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!("rustia-mod-root-{stamp}"));
        let root = scratch.join("root");
        let adjacent = scratch.join("adjacent");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir(&adjacent).unwrap();
        fs::write(adjacent.join("damage.luau"), b"return 20").unwrap();
        symlink(&adjacent, root.join("nested")).unwrap();
        let directory = ModDirectory::open(&root, BTreeSet::from(["nested/damage.luau"])).unwrap();
        let rejected = directory.read("nested/damage.luau");
        let outside = confined_open(&directory.root, "../adjacent/damage.luau", OFlags::RDONLY);
        fs::remove_dir_all(scratch).unwrap();
        assert!(rejected.is_err());
        assert!(outside.is_err());
    }
}
