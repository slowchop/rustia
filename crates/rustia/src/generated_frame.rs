//! Code-generation interface shared with the matching Cargo build helper.
//! A generated body can operate on its own registers by index. The engine
//! retains ownership of live values, error payloads and suspended calls.

#[doc(hidden)]
#[derive(Debug)]
pub struct GeneratedError(rustia_vm::Error);

mod library;
pub use library::GeneratedBuiltin;

#[doc(hidden)]
pub type GeneratedResult<T> = std::result::Result<T, GeneratedError>;

#[doc(hidden)]
pub enum GeneratedExit {
    Return {
        first: u8,
        count: u8,
    },
    ReturnVarargs {
        first: u8,
        count: u8,
    },
    ReturnCall {
        next_pc: usize,
        first: u8,
        count: u8,
        callee: u8,
        args_start: u8,
        args_len: u8,
        append_varargs: bool,
    },
    CallVarargs {
        next_pc: usize,
        base: u8,
        fixed_args: u8,
        count: u8,
    },
    ExpandedCall {
        next_pc: usize,
    },
    Halt,
    Call {
        next_pc: usize,
        dst: u8,
        count: u8,
        callee: u8,
        args_start: u8,
        args_len: u8,
    },
    Pending {
        next_pc: usize,
    },
}

#[doc(hidden)]
pub enum RuntimeStep {
    Next,
    Branch,
    Exit(GeneratedExit),
}

impl GeneratedExit {
    fn into_engine(self) -> rustia_vm::GeneratedExit {
        use rustia_vm::GeneratedExit as Exit;
        match self {
            Self::Return { first, count } => Exit::Return { first, count },
            Self::ReturnVarargs { first, count } => Exit::ReturnVarargs { first, count },
            Self::ReturnCall {
                next_pc,
                first,
                count,
                callee,
                args_start,
                args_len,
                append_varargs,
            } => Exit::ReturnCall {
                next_pc,
                first,
                count,
                callee,
                args_start,
                args_len,
                append_varargs,
            },
            Self::CallVarargs {
                next_pc,
                base,
                fixed_args,
                count,
            } => Exit::CallVarargs {
                next_pc,
                base,
                fixed_args,
                count,
            },
            Self::ExpandedCall { next_pc } => Exit::ExpandedCall { next_pc },
            Self::Halt => Exit::Halt,
            Self::Call {
                next_pc,
                dst,
                count,
                callee,
                args_start,
                args_len,
            } => Exit::Call {
                next_pc,
                dst,
                count,
                callee,
                args_start,
                args_len,
            },
            Self::Pending { next_pc } => Exit::Pending { next_pc },
        }
    }

    fn from_engine(exit: rustia_vm::GeneratedExit) -> Self {
        use rustia_vm::GeneratedExit as Exit;
        match exit {
            Exit::Return { first, count } => Self::Return { first, count },
            Exit::ReturnVarargs { first, count } => Self::ReturnVarargs { first, count },
            Exit::ReturnCall {
                next_pc,
                first,
                count,
                callee,
                args_start,
                args_len,
                append_varargs,
            } => Self::ReturnCall {
                next_pc,
                first,
                count,
                callee,
                args_start,
                args_len,
                append_varargs,
            },
            Exit::CallVarargs {
                next_pc,
                base,
                fixed_args,
                count,
            } => Self::CallVarargs {
                next_pc,
                base,
                fixed_args,
                count,
            },
            Exit::ExpandedCall { next_pc } => Self::ExpandedCall { next_pc },
            Exit::Halt => Self::Halt,
            Exit::Call {
                next_pc,
                dst,
                count,
                callee,
                args_start,
                args_len,
            } => Self::Call {
                next_pc,
                dst,
                count,
                callee,
                args_start,
                args_len,
            },
            Exit::Pending { next_pc } => Self::Pending { next_pc },
        }
    }
}

#[doc(hidden)]
pub trait AotGeneratedCode {
    fn execute(frame: &mut GeneratedFrame<'_, '_, '_>, pc: usize)
        -> GeneratedResult<GeneratedExit>;
}

#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct GeneratedBody(pub(crate) rustia_vm::GeneratedBody);

impl GeneratedBody {
    pub const fn of<B: AotGeneratedCode>() -> Self {
        Self(call::<B>)
    }
}

fn call<B: AotGeneratedCode>(
    frame: &mut rustia_vm::GeneratedFrame<'_, '_>,
    pc: usize,
) -> rustia_vm::Result<rustia_vm::GeneratedExit> {
    B::execute(&mut GeneratedFrame(frame), pc)
        .map(GeneratedExit::into_engine)
        .map_err(|error| error.0)
}

pub(crate) fn runtime_body(
    body: impl Fn(&mut GeneratedFrame<'_, '_, '_>, usize) -> GeneratedResult<GeneratedExit>
        + Send
        + Sync
        + 'static,
) -> rustia_vm::vm::generated::RuntimeGeneratedBody {
    std::sync::Arc::new(move |frame, pc| {
        body(&mut GeneratedFrame(frame), pc)
            .map(GeneratedExit::into_engine)
            .map_err(|error| error.0)
    })
}

#[doc(hidden)]
pub struct GeneratedFrame<'frame, 'vm, 'host>(&'frame mut rustia_vm::GeneratedFrame<'vm, 'host>);

// These methods forward only register indices, constant indices, PC values,
// and branch decisions. Preserve the original VM error through the adapter.
macro_rules! frame_operations {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $result:ty;)*) => {$(
        #[inline]
        pub fn $name(&mut self, $($arg: $ty),*) -> GeneratedResult<$result> {
            self.0.$name($($arg),*).map_err(GeneratedError)
        }
    )*};
}

/// An opaque instruction with predecoded operands for the runtime compiler.
#[doc(hidden)]
pub struct GeneratedInstruction(rustia_vm::Instruction);

impl GeneratedInstruction {
    /// Decode operands in the runtime compiler's packed instruction format.
    pub fn decode(encoded: u64) -> Option<Self> {
        let [tag, a, b, c, x, y, z, w] = encoded.to_le_bytes();
        let opcode = rustia_vm::Opcode::from_tag(tag)?;
        let aux = i32::from_le_bytes([x, y, z, w]);
        Some(Self(rustia_vm::Instruction::with_aux(opcode, a, b, c, aux)))
    }
}

impl GeneratedFrame<'_, '_, '_> {
    frame_operations! {
        checkpoint(pc: usize) -> ();
        load_const(dst: u8, index: usize) -> ();
        copy(dst: u8, src: u8) -> ();
        clear_local(reg: u8) -> ();
        load_function(dst: u8, index: i32) -> ();
        load_current_function(dst: u8) -> ();
        get_local_cell(dst: u8, reg: u8) -> ();
        set_local_cell(src: u8, reg: u8) -> ();
        get_upvalue(dst: u8, index: i32) -> ();
        set_upvalue(src: u8, index: i32) -> ();
        load_varargs(first: u8, count: u8) -> ();
        name_call(dst: u8, receiver: u8, check: bool, key: i32) -> bool;
        check_method(callee: u8, receiver: u8, key: u8) -> ();
        not(dst: u8, src: u8) -> ();
        coerce_for_number(dst: u8, src: u8, role: u8) -> ();
        truthy(reg: u8) -> bool;
        for_prep(base: u8) -> bool;
        for_loop(base: u8) -> bool;
        get_global(dst: u8, key: i32) -> bool;
        set_global(src: u8, key: i32) -> bool;
        get_import(dst: u8, descriptor: i32) -> bool;
        add(dst: u8, lhs: u8, rhs: u8) -> bool;
        sub(dst: u8, lhs: u8, rhs: u8) -> bool;
        mul(dst: u8, lhs: u8, rhs: u8) -> bool;
        div(dst: u8, lhs: u8, rhs: u8) -> bool;
        floor_div(dst: u8, lhs: u8, rhs: u8) -> bool;
        modulo(dst: u8, lhs: u8, rhs: u8) -> bool;
        pow(dst: u8, lhs: u8, rhs: u8) -> bool;
        equal(dst: u8, lhs: u8, rhs: u8) -> bool;
        not_equal(dst: u8, lhs: u8, rhs: u8) -> bool;
        less(dst: u8, lhs: u8, rhs: u8) -> bool;
        less_equal(dst: u8, lhs: u8, rhs: u8) -> bool;
        greater(dst: u8, lhs: u8, rhs: u8) -> bool;
        greater_equal(dst: u8, lhs: u8, rhs: u8) -> bool;
    }

    /// Execute one instruction emitted for this exact bytecode body.
    pub fn execute_runtime_instruction(
        &mut self,
        pc: usize,
        encoded: u64,
    ) -> GeneratedResult<RuntimeStep> {
        Self::runtime_step(self.0.execute_runtime_instruction(pc, encoded))
    }

    /// Execute a predecoded instruction selected by the portable backend.
    #[doc(hidden)]
    pub fn execute_lowered_instruction(
        &mut self,
        pc: usize,
        instruction: &GeneratedInstruction,
    ) -> GeneratedResult<RuntimeStep> {
        Self::runtime_step(self.0.execute_lowered_instruction(pc, instruction.0))
    }

    /// Execute a validated portable body until the VM must handle a transfer.
    #[doc(hidden)]
    pub fn execute_lowered_body(
        &mut self,
        pc: usize,
        instructions: &[GeneratedInstruction],
    ) -> GeneratedResult<GeneratedExit> {
        self.0
            .execute_lowered_body(pc, |pc| {
                instructions.get(pc).map(|instruction| instruction.0)
            })
            .map(GeneratedExit::from_engine)
            .map_err(GeneratedError)
    }

    fn runtime_step(
        result: rustia_vm::Result<rustia_vm::vm::generated::RuntimeStep>,
    ) -> GeneratedResult<RuntimeStep> {
        use rustia_vm::vm::generated::RuntimeStep as Step;
        result
            .map(|step| match step {
                Step::Next => RuntimeStep::Next,
                Step::Branch => RuntimeStep::Branch,
                Step::Exit(exit) => RuntimeStep::Exit(GeneratedExit::from_engine(exit)),
            })
            .map_err(GeneratedError)
    }

    pub fn invalid_pc(&self, pc: usize) -> GeneratedError {
        GeneratedError(self.0.invalid_pc(pc))
    }
}

impl GeneratedFrame<'_, '_, '_> {
    frame_operations! {
        new_array(dst:u8,first:u8,count:u8,hash:i32) -> ();
        negate(dst:u8,src:u8) -> bool;
        length(dst:u8,src:u8) -> bool;
        concatenate(dst:u8,left:u8,right:u8) -> bool;
        get_index(dst:u8,object:u8,key:u8) -> bool;
        set_index(object:u8,key:u8,value:u8) -> bool;
        get_table_ks(dst:u8,object:u8,key_register:u8,index:i32) -> bool;
        set_table_ks(object:u8,value:u8,key_register:u8,index:i32) -> bool;
        ipairs_prep(base:u8) -> bool;
        ipairs_loop(base:u8) -> bool;
        pairs_prep(base:u8) -> bool;
        pairs_loop(base:u8) -> bool;
        generic_iterator(base:u8,captures:u8,vars:u8,target:usize,backedge:bool) -> Option<bool>;
        generalized_prep(base:u8,captures:u8,vars:u8,target:i32) -> Option<bool>;
        generalized_loop(base:u8,captures:u8,vars:u8,target:usize) -> Option<bool>;
        append_varargs(object:u8,start:usize) -> ();
        append_call(object:u8,callee:u8,count:u8,start:usize,with_varargs:bool) -> bool;
    }
}
