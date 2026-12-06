//! Host-side acceptance evidence. A body count is an executor entry, including
//! re-entry after a suspended call. It is independent of guest clocks and fuel.
use crate::Program;
use std::collections::BTreeMap;

#[cfg(test)]
#[path = "aot_evidence_tests.rs"]
mod tests;

/// Select whether registered native bodies may execute during this observation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AotExecutionMode {
    Enabled,
    InterpreterOnly,
}

/// Origin assigned before execution. Changing a chunk's debug name cannot
/// promote a runtime-supplied chunk into the packaged fixture.
#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub enum AotCodeOrigin {
    Packaged,
    RuntimeSupplied,
}

/// Stable module key and prototype index within that program. A module's
/// initializer has no prototype index. Names are supplementary debug metadata.
#[derive(Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub struct AotBody {
    pub origin: AotCodeOrigin,
    pub module: String,
    pub prototype: Option<u32>,
    pub name: Option<String>,
}

/// Observations of actual executor entries into one body.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AotBodyCounts {
    pub generated: u64,
    /// Subset of generated entries served by a body attached at runtime.
    pub runtime_generated: u64,
    pub interpreted: u64,
}

/// Per-body host observations during one explicitly selected interval.
/// Program collection, failed transactions and VM resets preserve evidence.
#[derive(Debug)]
pub struct AotEvidence {
    pub(crate) mode: AotExecutionMode,
    bodies: BTreeMap<AotBody, AotBodyCounts>,
}

#[derive(Clone, Copy)]
pub(crate) enum Executor {
    Interpreter,
    Generated,
    RuntimeGenerated,
}

impl AotEvidence {
    pub(crate) fn new(mode: AotExecutionMode) -> Self {
        Self {
            mode,
            bodies: BTreeMap::new(),
        }
    }

    pub fn bodies(&self) -> &BTreeMap<AotBody, AotBodyCounts> {
        &self.bodies
    }

    /// Require positive generated execution and zero interpreter entries for
    /// packaged code. Runtime-provided bodies remain visible in the report.
    pub fn require_packaged_aot(&self) -> Result<(), String> {
        let mut observed = false;
        for (body, counts) in &self.bodies {
            if body.origin != AotCodeOrigin::Packaged {
                continue;
            }
            if counts.interpreted > 0 {
                let function = match body.prototype {
                    Some(i) => format!(
                        "prototype {i} ({})",
                        body.name.as_deref().unwrap_or("anonymous")
                    ),
                    None => "module initializer".into(),
                };
                return Err(format!(
                    "packaged {} {function} entered the interpreter {} time(s)",
                    body.module, counts.interpreted
                ));
            }
            observed |= counts.generated > 0;
        }
        if observed {
            Ok(())
        } else {
            Err("no generated packaged body executed".into())
        }
    }

    /// Require runtime-generated execution of one exact module and body.
    pub fn require_runtime_generated(
        &self,
        module: &str,
        prototype: Option<u32>,
    ) -> Result<(), String> {
        let site = || match prototype {
            Some(index) => format!("{module} prototype {index}"),
            None => format!("{module} initializer"),
        };
        let mut observed = false;
        for (body, counts) in &self.bodies {
            if body.module != module || body.prototype != prototype {
                continue;
            }
            if counts.interpreted != 0 {
                return Err(format!("{} fell back to the interpreter", site()));
            }
            if counts.generated != counts.runtime_generated {
                return Err(format!("{} entered build-generated code", site()));
            }
            observed |= counts.runtime_generated != 0;
        }
        if observed {
            Ok(())
        } else {
            Err(format!("{} did not enter runtime-generated code", site()))
        }
    }

    pub(crate) fn record(&mut self, program: &Program, prototype: Option<u32>, executor: Executor) {
        let (origin, module) = match &program.packaged_module {
            Some(key) => (AotCodeOrigin::Packaged, key.as_ref()),
            None => (
                AotCodeOrigin::RuntimeSupplied,
                program.source_name.as_deref().unwrap_or("<unnamed>"),
            ),
        };
        let function = match prototype {
            Some(index) => &program.functions[index as usize],
            None => &program.main,
        };
        let counts = self
            .bodies
            .entry(AotBody {
                origin,
                module: module.to_owned(),
                prototype,
                name: function.debug_name.clone(),
            })
            .or_default();
        let count = match executor {
            Executor::Interpreter => &mut counts.interpreted,
            Executor::Generated => &mut counts.generated,
            Executor::RuntimeGenerated => {
                counts.runtime_generated = counts.runtime_generated.saturating_add(1);
                &mut counts.generated
            }
        };
        *count = count.saturating_add(1);
    }
}
