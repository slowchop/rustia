//! Fixed library calls used by Cargo-generated code and the runtime compiler.
use super::{GeneratedError, GeneratedFrame, GeneratedResult};

#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct GeneratedBuiltin(rustia_vm::vm::generated::GeneratedBuiltin);

macro_rules! builtins {
    ($($name:ident),+ $(,)?) => {
        $(
            pub const $name: Self = Self(rustia_vm::vm::generated::GeneratedBuiltin::$name);
        )+
        const BY_OPCODE: [Option<Self>; 256] = {
            let mut entries = [None; 256];
            $(
                entries[Self::$name.0.opcode_tag() as usize] = Some(Self::$name);
            )+
            entries
        };
    };
}

impl GeneratedBuiltin {
    /// Resolve a specialized builtin from an opcode emitted by Rustia's compiler.
    pub const fn from_opcode_tag(tag: u8) -> Option<Self> {
        Self::BY_OPCODE[tag as usize]
    }

    builtins!(
        MATH_FLOOR,
        MATH_CEIL,
        MATH_ROUND,
        MATH_SIGN,
        MATH_SQRT,
        MATH_DEG,
        MATH_RAD,
        MATH_SIN,
        MATH_COS,
        MATH_TAN,
        MATH_ASIN,
        MATH_ACOS,
        MATH_ATAN,
        MATH_SINH,
        MATH_COSH,
        MATH_TANH,
        MATH_EXP,
        MATH_LOG10,
        MATH_FMOD,
        MATH_POW,
        MATH_ATAN2,
        MATH_MIN,
        MATH_MAX,
        MATH_IS_NAN,
        MATH_IS_INF,
        MATH_IS_FINITE,
        MATH_CLAMP,
        MATH_MAP,
        MATH_LERP,
        MATH_LOG,
        MATH_LDEXP,
        STRING_SUB,
        STRING_LEN,
        STRING_BYTE,
        STRING_UPPER,
        STRING_LOWER,
        STRING_REVERSE,
        STRING_REP,
        STRING_FIND,
        STRING_SPLIT,
        CALL_EXTENSION,
        ASSERT,
        TO_NUMBER,
        ABS,
        RAW_GET,
        RAW_SET,
        RAW_LEN,
        TABLE_CONCAT,
        CONCAT_ARGS,
        TO_STRING,
        NEXT_KEY,
        TYPE_OF,
        TABLE_GET_N,
        TABLE_MAX_N,
        TABLE_FIND,
        TABLE_CREATE,
        TABLE_INSERT,
        TABLE_REMOVE,
    );
}

impl GeneratedFrame<'_, '_, '_> {
    #[inline]
    pub fn library_call(
        &mut self,
        builtin: GeneratedBuiltin,
        a: u8,
        b: u8,
        c: u8,
        aux: i32,
    ) -> GeneratedResult<()> {
        self.0
            .library_call(builtin.0, a, b, c, aux)
            .map_err(GeneratedError)
    }
}
