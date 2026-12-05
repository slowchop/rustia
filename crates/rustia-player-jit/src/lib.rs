//! Bounded native lowering for desktop player edits.
#![deny(unsafe_code)]

#[cfg(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(target_os = "linux", target_os = "macos")
))]
#[allow(unsafe_code)]
mod scalar;

#[cfg(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(target_os = "linux", target_os = "macos")
))]
pub use scalar::{compile, CompileError, NativeScalar};

#[cfg(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(target_os = "linux", target_os = "macos")
))]
mod worker;

#[cfg(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(target_os = "linux", target_os = "macos")
))]
pub use worker::{CompileReply, Dispatch, MountId, PlayerCompiler};
