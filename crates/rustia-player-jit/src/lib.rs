//! Bounded runtime compilation for player edits.
#![deny(unsafe_code)]

mod compile_error;
mod lowering;
mod portable;

pub use compile_error::CompileError;
pub use portable::{PortableEdit, PortableEntries};

#[cfg(any(
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        any(
            target_os = "linux",
            target_os = "macos",
            all(target_os = "android", target_arch = "aarch64")
        )
    ),
    all(target_arch = "wasm32", target_os = "unknown")
))]
mod scalar_shape;

#[cfg(any(
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        any(
            target_os = "linux",
            target_os = "macos",
            all(target_os = "android", target_arch = "aarch64")
        )
    ),
    all(target_arch = "wasm32", target_os = "unknown")
))]
pub mod wasm;

#[cfg(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(
        target_os = "linux",
        target_os = "macos",
        all(target_os = "android", target_arch = "aarch64")
    )
))]
#[allow(unsafe_code)]
mod native;

#[cfg(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(
        target_os = "linux",
        target_os = "macos",
        all(target_os = "android", target_arch = "aarch64")
    )
))]
pub use native::NativeScalar;

#[cfg(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(
        target_os = "linux",
        target_os = "macos",
        all(target_os = "android", target_arch = "aarch64")
    )
))]
mod scalar;

#[cfg(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(
        target_os = "linux",
        target_os = "macos",
        all(target_os = "android", target_arch = "aarch64")
    )
))]
pub use scalar::compile;

#[cfg(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(
        target_os = "linux",
        target_os = "macos",
        all(target_os = "android", target_arch = "aarch64")
    )
))]
mod trace;

#[cfg(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(
        target_os = "linux",
        target_os = "macos",
        all(target_os = "android", target_arch = "aarch64")
    )
))]
pub use trace::{NativeCode, NativeTrace};

#[cfg(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(
        target_os = "linux",
        target_os = "macos",
        all(target_os = "android", target_arch = "aarch64")
    )
))]
mod worker;

#[cfg(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(
        target_os = "linux",
        target_os = "macos",
        all(target_os = "android", target_arch = "aarch64")
    )
))]
pub use worker::{CompileReply, Dispatch, MountId, PlayerCompiler};

/// Select the part of the edited module to compile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompileTarget {
    /// The exported function, for promotion after the module loads.
    Export,
    /// The initializer, for promotion before the first require.
    Initializer,
    /// One bytecode prototype within the module.
    Prototype(u32),
}
