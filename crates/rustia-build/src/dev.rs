//! Background native builds for the desktop development host.
//!
//! Give each editable mount its own compiler and a trusted scratch directory.
//! Submit only edits already accepted by that mount. Poll at safe points while
//! interpreted gameplay continues. The embedding application owns the native
//! loader and must validate the receipt before activating its callable.

use rustia::AotEdit;
use rustia_compiler::{compiled_call::generate_arithmetic_helper, source_bundle::SourceBundle};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tempfile::{NamedTempFile, TempDir};

#[cfg(test)]
#[path = "dev_tests.rs"]
mod tests;

/// Versioned C ABI: one f64 argument and one f64 result.
pub const ENTRY_SYMBOL: &[u8] = b"rustia_gameplay_scalar_v1\0";
/// Versioned C ABI: query one byte of the 40-byte receipt by u32 index.
pub const RECEIPT_SYMBOL: &[u8] = b"rustia_gameplay_receipt_v1\0";

/// The unique library built for an immutable, mount-specific source revision.
/// Keep this owner alive for as long as the library is loaded.
pub struct NativeArtifact {
    edit: AotEdit,
    receipt: [u8; 40],
    library: PathBuf,
    _directory: TempDir,
}

impl NativeArtifact {
    /// The original edit token, also required by the runtime's activation check.
    pub fn edit(&self) -> &AotEdit {
        &self.edit
    }

    /// The private, locally built library to open in the development host.
    pub fn path(&self) -> &Path {
        &self.library
    }

    /// Revision in little-endian order followed by the source bundle digest.
    /// The host compares this with the versioned receipt exported by the library.
    pub fn receipt(&self) -> &[u8; 40] {
        &self.receipt
    }
}

/// A successful or failed native build. Both outcomes identify their original edit.
pub enum BuildReply {
    /// Locally compiled library and the edit whose bytes produced it.
    Built(NativeArtifact),
    /// Compiler or worker error for this edit.
    Failed { edit: AotEdit, message: String },
}

impl BuildReply {
    /// Get the successful artifact's own token or the edit that failed.
    pub fn edit(&self) -> &AotEdit {
        match self {
            Self::Built(artifact) => artifact.edit(),
            Self::Failed { edit, .. } => edit,
        }
    }

    /// Take ownership of the checked build input and library, or its diagnostic.
    pub fn into_result(self) -> Result<NativeArtifact, String> {
        match self {
            Self::Built(artifact) => Ok(artifact),
            Self::Failed { message, .. } => Err(message),
        }
    }
}

struct Running {
    edit: AotEdit,
    job: JoinHandle<Result<NativeArtifact, String>>,
    process: Arc<Mutex<CompilerProcess>>,
}

#[derive(Default)]
struct CompilerProcess {
    cancelled: bool,
    child: Option<Child>,
}

impl CompilerProcess {
    fn cancel(&mut self) {
        self.cancelled = true;
        if let Some(child) = &mut self.child {
            let _ = child.kill();
        }
    }
}

impl Drop for CompilerProcess {
    fn drop(&mut self) {
        // An I/O failure can leave the compiler running before its status was read.
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// At most one compiler runs per mount. Each module keeps its newest pending
/// revision and its place in the queue, so edits to other modules still run.
/// Dropping the controller cancels its pending work, reaps the active compiler,
/// and joins its worker before releasing the host's scratch directory.
pub struct DevCompiler {
    scratch: PathBuf,
    rustc: OsString,
    running: Option<Running>,
    pending: VecDeque<AotEdit>,
    failed_start: Option<BuildReply>,
}

impl DevCompiler {
    /// Build with the developer's Rust compiler. The scratch path and toolchain
    /// must be controlled by the developer, outside directories writable by mods.
    pub fn new(scratch: impl Into<PathBuf>) -> Self {
        Self {
            scratch: scratch.into(),
            rustc: std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()),
            running: None,
            pending: VecDeque::new(),
            failed_start: None,
        }
    }

    /// Select the trusted rustc executable for future submissions.
    pub fn rustc(mut self, executable: impl Into<OsString>) -> Self {
        self.rustc = executable.into();
        self
    }

    /// Enqueue an accepted source snapshot without waiting for compilation.
    pub fn submit(&mut self, edit: AotEdit) -> io::Result<()> {
        if self.running.is_none() && self.failed_start.is_none() {
            return self.start(edit);
        }
        if let Some(queued) = self
            .pending
            .iter_mut()
            .find(|queued| queued.path() == edit.path())
        {
            if edit.revision() > queued.revision() {
                *queued = edit;
            }
        } else {
            self.pending.push_back(edit);
        }
        Ok(())
    }

    fn start(&mut self, edit: AotEdit) -> io::Result<()> {
        let work = edit.clone();
        let scratch = self.scratch.clone();
        let rustc = self.rustc.clone();
        let process = Arc::new(Mutex::new(CompilerProcess::default()));
        let worker = Arc::clone(&process);
        let job = thread::Builder::new()
            .name("rustia-native-build".into())
            .spawn(move || build(work, &scratch, &rustc, &worker))?;
        self.running = Some(Running { edit, job, process });
        Ok(())
    }

    fn start_next(&mut self) {
        if let Some(next) = self.pending.pop_front() {
            if let Err(error) = self.start(next.clone()) {
                self.failed_start = Some(BuildReply::Failed {
                    edit: next,
                    message: error.to_string(),
                });
            }
        }
    }

    /// Poll without waiting. Once the previous job finishes, launch the next
    /// queued module. A returned artifact may already have been superseded.
    pub fn try_ready(&mut self) -> Option<BuildReply> {
        if let Some(failure) = self.failed_start.take() {
            self.start_next();
            return Some(failure);
        }
        if !self.running.as_ref()?.job.is_finished() {
            return None;
        }
        let previous = self.running.take()?;
        let result = previous
            .job
            .join()
            .unwrap_or_else(|_| Err("native compiler worker panicked".into()));
        self.start_next();
        Some(match result {
            Ok(artifact) => BuildReply::Built(artifact),
            Err(message) => BuildReply::Failed {
                edit: previous.edit,
                message,
            },
        })
    }
}

impl Drop for DevCompiler {
    fn drop(&mut self) {
        if let Some(active) = self.running.take() {
            active
                .process
                .lock()
                .expect("compiler process lock")
                .cancel();
            active.job.thread().unpark();
            let _ = active.job.join();
        }
    }
}

fn build(
    edit: AotEdit,
    scratch: &Path,
    rustc: &OsString,
    process: &Mutex<CompilerProcess>,
) -> Result<NativeArtifact, String> {
    let mut rust = generate_arithmetic_helper(edit.source()).map_err(|error| error.to_string())?;
    let frozen = SourceBundle::new([(edit.path(), edit.source().as_bytes())])
        .map_err(|error| error.to_string())?;
    let mut receipt = [0; 40];
    receipt[..8].copy_from_slice(&edit.revision().to_le_bytes());
    receipt[8..].copy_from_slice(frozen.digest().as_bytes());

    // Only fixed wrapper code and compiler-produced bytes enter this translation unit.
    // Its C exports have unique, versioned names in this private one-module library.
    rust.push_str(&format!("\nconst RECEIPT: [u8; 40] = {receipt:?};\n"));
    rust.push_str(
        r#"
#[no_mangle]
pub extern "C" fn rustia_gameplay_receipt_v1(index: u32) -> u8 {
    RECEIPT.get(index as usize).copied().unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn rustia_gameplay_scalar_v1(value: f64) -> f64 { run(value) }
"#,
    );

    let io_error =
        |error: io::Error| format!("native helper revision {}: {error}", edit.revision());
    fs::create_dir_all(scratch).map_err(io_error)?;
    let directory = tempfile::Builder::new()
        .prefix("rustia-native-")
        .tempdir_in(scratch.canonicalize().map_err(io_error)?)
        .map_err(io_error)?;
    let source = directory.path().join("helper.rs");
    let library = directory
        .path()
        .join(format!("helper{}", std::env::consts::DLL_SUFFIX));
    fs::write(&source, rust).map_err(io_error)?;
    let mut command = Command::new(rustc);
    command
        .args([
            "--edition=2021",
            "--crate-type=cdylib",
            "--crate-name=rustia_gameplay_helper",
            "--target",
            env!("RUSTIA_BUILD_TARGET"),
            "-C",
            "opt-level=3",
            "-C",
            "panic=abort",
        ])
        .arg(&source)
        .arg("-o")
        .arg(&library);
    let (status, diagnostic) =
        run_compiler(command, process, directory.path()).map_err(io_error)?;
    if !status.success() {
        return Err(format!(
            "rustc failed for native helper revision {}: {}",
            edit.revision(),
            diagnostic.trim()
        ));
    }
    Ok(NativeArtifact {
        edit,
        receipt,
        library,
        _directory: directory,
    })
}

/// Use an independent file description for diagnostics. A toolchain descendant
/// may still own stderr after rustc exits; completion and cancellation depend
/// only on the compiler process. Poll the file size while the compiler runs.
fn run_compiler(
    mut command: Command,
    process: &Mutex<CompilerProcess>,
    directory: &Path,
) -> io::Result<(ExitStatus, String)> {
    const MAX_DIAGNOSTIC: u64 = 8192;
    const MAX_LOG: u64 = 1024 * 1024;
    let log = NamedTempFile::new_in(directory)?;
    {
        let mut state = process.lock().expect("compiler process lock");
        if state.cancelled {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "build cancelled",
            ));
        }
        state.child = Some(
            command
                .stdout(Stdio::null())
                .stderr(log.reopen()?)
                .spawn()?,
        );
    }
    let status = loop {
        let mut state = process.lock().expect("compiler process lock");
        let child = state.child.as_mut().expect("compiler was started");
        if let Some(status) = child.try_wait()? {
            state.child.take();
            break status;
        }
        if log.as_file().metadata()?.len() > MAX_LOG {
            // CompilerProcess reaps the child even when this method returns an error.
            child.kill()?;
            return Err(io::Error::other(
                "native compiler diagnostic exceeded 1 MiB",
            ));
        }
        drop(state);
        thread::park_timeout(Duration::from_millis(10));
    };
    let mut prefix = Vec::new();
    log.reopen()?
        .take(MAX_DIAGNOSTIC)
        .read_to_end(&mut prefix)?;
    let mut diagnostic = String::from_utf8_lossy(&prefix).into_owned();
    if log.as_file().metadata()?.len() > MAX_DIAGNOSTIC {
        diagnostic.push_str("\n[compiler diagnostic truncated]");
    }
    Ok((status, diagnostic))
}
