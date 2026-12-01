//! Immutable stock code and metadata emitted by the matching Cargo build helper.
use std::sync::OnceLock;

/// One build-time bundle, shared by all VMs that mount it.
pub struct AotBundle {
    pub(crate) entry: &'static str,
    pub(crate) source_digest: [u8; 32],
    pub(crate) graph_digest: [u8; 32],
    pub(crate) modules: &'static [AotModule],
}

impl AotBundle {
    /// Constructor used by rustia-build's generated code.
    #[doc(hidden)]
    pub const fn from_generated(
        entry: &'static str,
        source_digest: [u8; 32],
        graph_digest: [u8; 32],
        modules: &'static [AotModule],
    ) -> Self {
        Self {
            entry,
            source_digest,
            graph_digest,
            modules,
        }
    }

    /// Entry module key relative to the declared bundle root.
    pub fn entry(&self) -> &'static str {
        self.entry
    }

    /// Identity of the exact build inputs, including their canonical module keys.
    pub fn source_digest(&self) -> [u8; 32] {
        self.source_digest
    }

    /// Identity of the static dependency graph.
    pub fn graph_digest(&self) -> [u8; 32] {
        self.graph_digest
    }

    pub(crate) fn module(&self, path: &str) -> Option<&'static AotModule> {
        self.modules.iter().find(|module| module.path == path)
    }
}

#[doc(hidden)]
#[derive(Clone, Copy)]
pub enum AotNative {
    Bytecode,
    Scalar(fn(f64) -> f64),
    Numeric {
        capture: &'static str,
        call: fn(f64, f64) -> (f64, f64),
    },
}

#[doc(hidden)]
pub struct AotImport {
    pub request: &'static str,
    pub target: &'static str,
    /// Present only when the returned callback is eligible to call the imported
    /// function directly. The VM also checks the observed binding at mount.
    pub alias: Option<&'static str>,
}

#[doc(hidden)]
pub struct AotModule {
    pub(crate) path: &'static str,
    pub(crate) source_digest: [u8; 32],
    pub(crate) moddable: bool,
    pub(crate) native: AotNative,
    pub(crate) imports: &'static [AotImport],
    image: &'static [u8],
    program: OnceLock<Result<rustia_vm::Program, String>>,
}

impl AotModule {
    #[doc(hidden)]
    pub const fn from_generated(
        path: &'static str,
        source_digest: [u8; 32],
        moddable: bool,
        imports: &'static [AotImport],
        native: AotNative,
        image: &'static [u8],
    ) -> Self {
        Self {
            path,
            source_digest,
            moddable,
            imports,
            native,
            image,
            program: OnceLock::new(),
        }
    }

    pub(crate) fn program(&self) -> Result<rustia_vm::Program, String> {
        self.program
            .get_or_init(|| rustia_vm::bundled_program::decode(self.image, self.path))
            .clone()
    }
}

/// Include the typed stock bundles emitted by `rustia_build::from_manifest()`.
#[macro_export]
macro_rules! bundles {
    ($module:ident) => {
        // Each executable may use a subset of the bundles declared by its package.
        #[allow(dead_code)]
        mod $module {
            use $crate as __rustia;
            include!(concat!(env!("OUT_DIR"), "/rustia_bundles.rs"));
        }
    };
}
