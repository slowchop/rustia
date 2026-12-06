//! Optional diagnostics for comparing a shipped bundle with its interpreter reference.
use crate::{Error, HostSchema, Result, Rustia};

/// Select how the VM executes guest bodies during an observation interval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AotExecutionMode {
    /// Allow compiled execution and record the path taken by each body.
    Enabled,
    /// Execute the same installed bundle with generated calls disabled.
    InterpreterOnly,
}

/// Engine observations for a single initializer or function body.
#[derive(Debug)]
pub struct AotBodyExecution<'a> {
    /// Name of the module that supplied the body.
    pub module: &'a str,
    /// Prototype index within that module. The initializer has no index.
    pub prototype: Option<u32>,
    /// Source-level function name when available.
    pub name: Option<&'a str>,
    /// Whether the executable supplied this body in a bundle at build time.
    pub packaged: bool,
    /// Entries into generated code.
    pub generated: u64,
    /// Generated entries supplied by a body attached at runtime.
    pub runtime_generated: u64,
    /// Entries into the interpreter for this body, including resumed execution.
    pub interpreted: u64,
}

/// Execution evidence for one observation interval on one VM.
#[derive(Debug)]
pub struct AotExecutionEvidence(rustia_vm::AotEvidence);

impl AotExecutionEvidence {
    /// Visit the bodies that actually executed, including runtime-supplied code.
    pub fn bodies(&self) -> impl Iterator<Item = AotBodyExecution<'_>> {
        self.0
            .bodies()
            .iter()
            .map(|(body, counts)| AotBodyExecution {
                module: &body.module,
                prototype: body.prototype,
                name: body.name.as_deref(),
                packaged: body.origin == rustia_vm::AotCodeOrigin::Packaged,
                generated: counts.generated,
                runtime_generated: counts.runtime_generated,
                interpreted: counts.interpreted,
            })
    }

    /// Require positive compiled execution and reject interpreter dispatch of packaged code.
    pub fn require_packaged_aot(&self) -> Result<()> {
        self.0.require_packaged_aot().map_err(Error::embed)
    }

    /// Require the named body to execute in runtime-generated code with no
    /// interpreter or build-generated entries during the observation.
    pub fn require_runtime_generated(&self, module: &str, prototype: Option<u32>) -> Result<()> {
        self.0
            .require_runtime_generated(module, prototype)
            .map_err(Error::embed)
    }
}

impl<C: HostSchema> Rustia<C> {
    /// Begin a fresh observation interval, replacing any previous interval on this VM.
    pub fn start_aot_evidence(&mut self, mode: AotExecutionMode) {
        let mode = match mode {
            AotExecutionMode::Enabled => rustia_vm::AotExecutionMode::Enabled,
            AotExecutionMode::InterpreterOnly => rustia_vm::AotExecutionMode::InterpreterOnly,
        };
        self.vm_mut().start_aot_evidence(mode);
    }

    /// Finish the active observation and restore ordinary compiled-call selection.
    pub fn take_aot_evidence(&mut self) -> Option<AotExecutionEvidence> {
        self.vm_mut().take_aot_evidence().map(AotExecutionEvidence)
    }
}
