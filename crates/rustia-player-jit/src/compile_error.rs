use std::fmt;

/// Compilation outcome for a player compiler.
#[derive(Debug)]
pub enum CompileError {
    /// Execute this source through the interpreter.
    Unsupported,
    /// No lowering is available for this instruction and operand form.
    UnsupportedInstruction {
        pc: usize,
        opcode: rustia_vm::Opcode,
    },
    /// The compiled portable body exceeds its configured byte ceiling.
    PortableLimit { bytes: usize, limit: usize },
    /// Native code generation or executable memory setup failed.
    Backend(String),
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("source is outside the player compiler subset"),
            Self::UnsupportedInstruction { pc, opcode } => {
                write!(f, "unsupported bytecode instruction {opcode:?} at PC {pc}")
            }
            Self::PortableLimit { bytes, limit } => {
                write!(f, "portable body needs {bytes} bytes, limit is {limit}")
            }
            Self::Backend(error) => f.write_str(error),
        }
    }
}

impl std::error::Error for CompileError {}
