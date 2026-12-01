//! Standalone FFI consumer for trusted, locally generated development libraries.
//! The host owns the library handle; Rustia owns the VM and activation policy.
use libloading::Library;
use rustia_build::dev::{NativeArtifact, ENTRY_SYMBOL, RECEIPT_SYMBOL};

pub(crate) struct LoadedHelper {
    entry: extern "C" fn(f64) -> f64,
    // Field drop order closes the library before removing its private artifact.
    _library: Library,
    _artifact: NativeArtifact,
}

impl LoadedHelper {
    pub(crate) fn load(artifact: NativeArtifact) -> Result<Self, String> {
        // SAFETY: this standalone game uses its own trusted local toolchain and
        // private scratch directory. Only rustc output from Rustia's bounded
        // arithmetic emitter reaches this call. Loading arbitrary player-supplied
        // libraries would invalidate the host's trust contract.
        let library =
            unsafe { Library::new(artifact.path()) }.map_err(|error| error.to_string())?;
        // SAFETY: Rustia's fixed wrapper exports these versioned C signatures.
        // The artifact owns a unique file and remains alive with its library.
        let receipt = unsafe { library.get::<extern "C" fn(u32) -> u8>(RECEIPT_SYMBOL) }
            .map_err(|error| error.to_string())?;
        if !(0..40).all(|i| receipt(i as u32) == artifact.receipt()[i]) {
            return Err("native library receipt differs from the accepted build".into());
        }
        // SAFETY: the wrapper and receipt above identify the scalar ABI, and
        // each call borrows self, which keeps the function's library loaded.
        let entry = *unsafe { library.get::<extern "C" fn(f64) -> f64>(ENTRY_SYMBOL) }
            .map_err(|error| error.to_string())?;
        Ok(Self {
            entry,
            _library: library,
            _artifact: artifact,
        })
    }

    pub(crate) fn call(&self, value: f64) -> f64 {
        (self.entry)(value)
    }
}
