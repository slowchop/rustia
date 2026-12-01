//! Build-only coverage of the exact bytecode images and generated callbacks in Cargo bundles.
use rustia_compiler::{aot_inventory::bodies, source_bundle::ContentDigest};
use rustia_vm::{Opcode, Program};
use serde::Serialize;
use std::{fs::File, io::BufWriter, io::Write, path::Path};

#[cfg(test)]
#[path = "inventory_tests.rs"]
mod tests;

/// Same selection used for the generated Rust descriptor and the inventory.
pub(super) enum Linked {
    Bytecode,
    Scalar,
    Numeric(String),
}

impl Linked {
    pub(super) fn descriptor(&self, module: &str) -> String {
        match self {
            Self::Bytecode => "__rustia::AotNative::Bytecode".into(),
            Self::Scalar => format!("__rustia::AotNative::Scalar({module}::run)"),
            Self::Numeric(capture) => format!("__rustia::AotNative::Numeric {{ capture: {capture:?}, call: {module}::compiled_call }}"),
        }
    }
}

#[derive(Serialize)]
pub(super) struct Bundle {
    pub name: String,
    pub mode: crate::manifest::Mode,
    pub entry: String,
    pub source_sha256: String,
    pub graph_sha256: String,
    pub registry_sha256: String,
    pub declared_modules: Vec<String>,
    pub modules: Vec<Module>,
}

#[derive(Serialize)]
pub(super) struct Module {
    pub path: String,
    bytecode_sha256: String,
    linked: &'static str,
    mount_binding: &'static str,
    bodies: Vec<Body>,
}

#[derive(Serialize)]
struct Body {
    /// None denotes the chunk. Indexes retain their actual bytecode identity.
    prototype: Option<usize>,
    /// A candidate for native execution when installed and admitted by the VM.
    /// Every PC at or above this bound remains bytecode.
    generated_prefix_len: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unsupported: Vec<UnsupportedPc>,
    /// Array index is the original PC, including branches and unreachable tails.
    opcodes: Vec<Opcode>,
}

#[derive(Serialize)]
struct UnsupportedPc {
    pc: usize,
    opcode: Opcode,
    reason: &'static str,
}

impl Module {
    pub(super) fn new(path: &str, program: &Program, image: &[u8], linked: &Linked) -> Self {
        let (kind, native_len) = match linked {
            Linked::Bytecode => ("none", None),
            Linked::Scalar => ("scalar", program.aot_body_len(0, None)),
            Linked::Numeric(capture) => ("numeric", program.aot_body_len(0, Some(capture))),
        };
        let bodies = bodies(program)
            .map(|(prototype, body)| Body {
                prototype,
                // The V1 mount compares the returned closure against exactly
                // one stock prototype (Vm::retained_numeric_call_matches).
                generated_prefix_len: if program.functions.len() == 1 && prototype == Some(0) {
                    native_len.unwrap_or(0)
                } else {
                    0
                },
                unsupported: Vec::new(),
                opcodes: body.code.iter().map(|step| step.op).collect(),
            })
            .collect();
        Self {
            path: path.into(),
            bytecode_sha256: ContentDigest::of_bytes(image).to_string(),
            linked: kind,
            mount_binding: "none",
            bodies,
        }
    }

    // Indexed slots exactly mirror the static descriptor installed by the facade.
    pub(super) fn generated_body(
        &mut self,
        slot: usize,
        gaps: &[rustia_compiler::generated_chunk::Gap],
    ) {
        self.mount_binding = "program";
        let body = &mut self.bodies[slot];
        if gaps.is_empty() {
            self.linked = "generated-bodies";
            body.generated_prefix_len = body.opcodes.len();
        } else {
            body.unsupported = gaps
                .iter()
                .map(|g| UnsupportedPc {
                    pc: g.pc,
                    opcode: g.opcode,
                    reason: g.reason,
                })
                .collect();
        }
    }

    // Reachable module order is dependency-first, so only the finished entry
    // tells us which generated helper functions can actually be attached.
    pub(super) fn set_binding(&mut self, entry: bool, direct: bool) {
        self.mount_binding = if entry {
            "entry"
        } else if direct {
            "direct-import-candidate"
        } else {
            for body in &mut self.bodies {
                body.generated_prefix_len = 0;
            }
            "none"
        };
    }
}

pub(super) fn write(output: &Path, bundles: &[Bundle]) -> std::io::Result<()> {
    #[derive(Serialize)]
    struct Report<'a> {
        version: u8,
        opcode_catalog: &'a [Opcode],
        bundles: &'a [Bundle],
    }
    let file = File::create(output.join("rustia-aot-inventory.json"))?;
    let mut file = BufWriter::new(file);
    serde_json::to_writer(
        &mut file,
        &Report {
            version: 1,
            opcode_catalog: &Opcode::ALL,
            bundles,
        },
    )?;
    file.write_all(b"\n")?;
    file.flush()
}
