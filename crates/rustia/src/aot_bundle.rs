//! Immutable stock code and metadata emitted by the matching Cargo build helper.
use std::sync::OnceLock;

/// One build-time bundle, shared by all VMs that mount it.
pub struct AotBundle {
    pub(crate) entry: &'static str,
    pub(crate) source_digest: [u8; 32],
    pub(crate) graph_digest: [u8; 32],
    pub(crate) modules: &'static [AotModule],
    pub(crate) registry: [u8; 32],
    pub(crate) declared: &'static [&'static str],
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
            registry: source_digest,
            declared: &[],
        }
    }

    /// Generated resolver identity and sorted module keys eligible for computed requests.
    #[doc(hidden)]
    pub const fn with_registry(
        mut self,
        identity: [u8; 32],
        declared: &'static [&'static str],
    ) -> Self {
        self.registry = identity;
        self.declared = declared;
        self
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
    reload_initializer_imports: Option<&'static [&'static str]>,
    pub(crate) native: AotNative,
    pub(crate) imports: &'static [AotImport],
    image: &'static [u8],
    bodies: Option<&'static [Option<crate::GeneratedBody>]>,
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
            reload_initializer_imports: None,
            imports,
            native,
            image,
            bodies: None,
            program: OnceLock::new(),
        }
    }

    /// Record initializer shape admission from the exact packaged source.
    #[doc(hidden)]
    pub const fn with_reload_initializer_shape(mut self, imports: &'static [&'static str]) -> Self {
        self.reload_initializer_imports = Some(imports);
        self
    }

    /// Canonical initializer targets for the supported reload syntax.
    #[doc(hidden)]
    pub const fn reload_initializer_imports(&self) -> Option<&'static [&'static str]> {
        self.reload_initializer_imports
    }

    /// Install one generated entry per body in the frozen image, initializer first.
    #[doc(hidden)]
    pub const fn with_generated_bodies(
        mut self,
        bodies: &'static [Option<crate::GeneratedBody>],
    ) -> Self {
        self.bodies = Some(bodies);
        self
    }

    pub(crate) fn program(&self) -> Result<rustia_vm::Program, String> {
        self.program
            .get_or_init(|| {
                let program = rustia_vm::bundled_program::decode(self.image, self.path)?;
                let Some(bodies) = self.bodies else {
                    return Ok(program);
                };
                let (main, functions) = bodies
                    .split_first()
                    .ok_or_else(|| format!("missing initializer descriptor for {:?}", self.path))?;
                let functions = functions
                    .iter()
                    .map(|entry| entry.map(|body| body.0))
                    .collect::<Vec<_>>();
                program
                    .with_generated_bodies(main.map(|body| body.0), &functions)
                    .map_err(|error| error.to_string())
            })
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
