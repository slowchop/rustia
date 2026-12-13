//! Bounded runtime compilation for player edits.
#![deny(unsafe_code)]

mod compile_error;
mod lowering;
mod portable;

#[cfg(all(
    test,
    any(
        all(
            any(target_arch = "aarch64", target_arch = "x86_64"),
            any(target_os = "linux", target_os = "macos", target_os = "windows")
        ),
        all(target_arch = "aarch64", any(target_os = "android", target_os = "ios"))
    )
))]
mod corpus_tests;

pub use compile_error::CompileError;
pub use portable::{PortableEdit, PortableEntries};

#[cfg(any(
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        any(target_os = "linux", target_os = "macos")
    ),
    all(target_arch = "aarch64", target_os = "android"),
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        target_os = "windows"
    ),
    all(target_arch = "wasm32", target_os = "unknown")
))]
mod scalar_shape;

#[cfg(any(
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        any(target_os = "linux", target_os = "macos")
    ),
    all(target_arch = "aarch64", target_os = "android"),
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        target_os = "windows"
    ),
    all(target_arch = "wasm32", target_os = "unknown")
))]
pub mod wasm;

#[cfg(any(
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        any(target_os = "linux", target_os = "macos")
    ),
    all(target_arch = "aarch64", target_os = "android"),
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        target_os = "windows"
    )
))]
#[allow(unsafe_code)]
mod native;

#[cfg(any(
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        any(target_os = "linux", target_os = "macos")
    ),
    all(target_arch = "aarch64", target_os = "android"),
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        target_os = "windows"
    )
))]
pub use native::NativeScalar;

#[cfg(any(
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        any(target_os = "linux", target_os = "macos")
    ),
    all(target_arch = "aarch64", target_os = "android"),
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        target_os = "windows"
    )
))]
mod scalar;

#[cfg(any(
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        any(target_os = "linux", target_os = "macos")
    ),
    all(target_arch = "aarch64", target_os = "android"),
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        target_os = "windows"
    )
))]
pub use scalar::compile;

#[cfg(any(
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        any(target_os = "linux", target_os = "macos")
    ),
    all(target_arch = "aarch64", target_os = "android"),
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        target_os = "windows"
    )
))]
mod trace;

#[cfg(any(
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        any(target_os = "linux", target_os = "macos")
    ),
    all(target_arch = "aarch64", target_os = "android"),
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        target_os = "windows"
    )
))]
pub use trace::{NativeCode, NativeTrace};

#[cfg(any(
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        any(target_os = "linux", target_os = "macos")
    ),
    all(target_arch = "aarch64", target_os = "android"),
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        target_os = "windows"
    )
))]
mod worker;

#[cfg(any(
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        any(target_os = "linux", target_os = "macos")
    ),
    all(target_arch = "aarch64", target_os = "android"),
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        target_os = "windows"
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
