//! Static selection of specialized standard-library calls in generated chunks.
//! Each entry receives operands from the compiled body and uses the VM's ordinary
//! builtin, allocation and fuel policies. It cannot change the guest instruction pointer.
use super::*;

#[derive(Clone, Copy)]
pub struct GeneratedBuiltin {
    opcode: Opcode,
    invoke: fn(&mut GeneratedFrame<'_, '_>, Instruction) -> Result<()>,
}

impl GeneratedBuiltin {
    /// Resolve a generated builtin from a pinned bytecode tag.
    #[doc(hidden)]
    pub const fn from_opcode_tag(tag: u8) -> Option<Self> {
        macro_rules! table {
            ($($name:ident),+ $(,)?) => {{
                let mut entries = [None; 256];
                $(entries[GeneratedBuiltin::$name.opcode as usize] = Some(GeneratedBuiltin::$name);)+
                entries
            }};
        }
        const BY_OPCODE: [Option<GeneratedBuiltin>; 256] = table!(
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
        BY_OPCODE[tag as usize]
    }
}

impl GeneratedFrame<'_, '_> {
    #[inline]
    pub fn library_call(
        &mut self,
        builtin: GeneratedBuiltin,
        a: u8,
        b: u8,
        c: u8,
        aux: i32,
    ) -> Result<()> {
        (builtin.invoke)(self, Instruction::with_aux(builtin.opcode, a, b, c, aux))
    }
}

// The linked entry determines the builtin. Instructions supply its register
// windows and auxiliary argument descriptor, as in the interpreter.
macro_rules! value_builtin {
    ($name:ident, $opcode:ident, $kernel:ident $(, $kind:path)?) => {
        pub const $name: Self = Self {
            opcode: Opcode::$opcode,
            invoke: |frame, ins| {
                let value = frame.vm.$kernel(frame.registers, ins $(, $kind)?)?;
                set_register(frame.registers, ins.a, value)
            },
        };
    };
}
macro_rules! string_builtin {
    ($name:ident, $opcode:ident) => {
        pub const $name: Self = Self {
            opcode: Opcode::$opcode,
            invoke: |frame, ins| {
                frame
                    .vm
                    .execute_string_opcode(frame.registers, ins, frame.pc, frame.fuel)
            },
        };
    };
}
impl GeneratedBuiltin {
    value_builtin!(MATH_FLOOR, MathFloor, math_unary, MathUnary::Floor);
    value_builtin!(MATH_CEIL, MathCeil, math_unary, MathUnary::Ceil);
    value_builtin!(MATH_ROUND, MathRound, math_unary, MathUnary::Round);
    value_builtin!(MATH_SIGN, MathSign, math_unary, MathUnary::Sign);
    value_builtin!(MATH_SQRT, MathSqrt, math_unary, MathUnary::Sqrt);
    value_builtin!(MATH_DEG, MathDeg, math_unary, MathUnary::Deg);
    value_builtin!(MATH_RAD, MathRad, math_unary, MathUnary::Rad);
    value_builtin!(MATH_SIN, MathSin, math_unary, MathUnary::Sin);
    value_builtin!(MATH_COS, MathCos, math_unary, MathUnary::Cos);
    value_builtin!(MATH_TAN, MathTan, math_unary, MathUnary::Tan);
    value_builtin!(MATH_ASIN, MathAsin, math_unary, MathUnary::Asin);
    value_builtin!(MATH_ACOS, MathAcos, math_unary, MathUnary::Acos);
    value_builtin!(MATH_ATAN, MathAtan, math_unary, MathUnary::Atan);
    value_builtin!(MATH_SINH, MathSinh, math_unary, MathUnary::Sinh);
    value_builtin!(MATH_COSH, MathCosh, math_unary, MathUnary::Cosh);
    value_builtin!(MATH_TANH, MathTanh, math_unary, MathUnary::Tanh);
    value_builtin!(MATH_EXP, MathExp, math_unary, MathUnary::Exp);
    value_builtin!(MATH_LOG10, MathLog10, math_unary, MathUnary::Log10);
    value_builtin!(MATH_FMOD, MathFmod, math_binary, MathBinary::Fmod);
    value_builtin!(MATH_POW, MathPow, math_binary, MathBinary::Pow);
    value_builtin!(MATH_ATAN2, MathAtan2, math_binary, MathBinary::Atan2);
    value_builtin!(MATH_MIN, MathMin, math_minmax, MathMinMax::Min);
    value_builtin!(MATH_MAX, MathMax, math_minmax, MathMinMax::Max);
    value_builtin!(MATH_IS_NAN, MathIsNan, math_predicate, MathPredicate::Nan);
    value_builtin!(MATH_IS_INF, MathIsInf, math_predicate, MathPredicate::Inf);
    value_builtin!(
        MATH_IS_FINITE,
        MathIsFinite,
        math_predicate,
        MathPredicate::Finite
    );
    value_builtin!(MATH_CLAMP, MathClamp, math_clamp);
    value_builtin!(MATH_MAP, MathMap, math_map);
    value_builtin!(MATH_LERP, MathLerp, math_lerp);
    value_builtin!(MATH_LOG, MathLog, math_log);
    value_builtin!(MATH_LDEXP, MathLdexp, math_ldexp);
    string_builtin!(STRING_SUB, StringSub);
    string_builtin!(STRING_LEN, StringLen);
    string_builtin!(STRING_BYTE, StringByte);
    string_builtin!(STRING_UPPER, StringUpper);
    string_builtin!(STRING_LOWER, StringLower);
    string_builtin!(STRING_REVERSE, StringReverse);
    string_builtin!(STRING_REP, StringRep);
    string_builtin!(STRING_FIND, StringFind);
    string_builtin!(STRING_SPLIT, StringSplit);
    value_builtin!(CALL_EXTENSION, CallExtension, call_extension);
    value_builtin!(TABLE_CREATE, TableCreate, table_create);
    value_builtin!(TABLE_REMOVE, TableRemove, table_remove);

    pub const ASSERT: Self = Self {
        opcode: Opcode::Assert,
        invoke: |frame, ins| {
            let value = get_register(frame.registers, ins.b)?;
            if !value.truthy() {
                let message = frame.vm.assert_message(frame.registers, ins)?;
                return Err(Error::new(ErrorKind::AssertionFailed { message }));
            }
            set_register(frame.registers, ins.a, value)
        },
    };

    pub const TO_NUMBER: Self = Self {
        opcode: Opcode::ToNumber,
        invoke: |frame, ins| {
            let value = get_register(frame.registers, ins.b)?;
            let number = frame
                .vm
                .coerce_to_number(value)?
                .map_or_else(Value::nil, Value::number);
            set_register(frame.registers, ins.a, number)
        },
    };

    pub const ABS: Self = Self {
        opcode: Opcode::Abs,
        invoke: |frame, ins| {
            let value = frame.vm.coerce_register_to_number(frame.registers, ins.b)?;
            set_register(
                frame.registers,
                ins.a,
                Value::number(binary(NumericOp::Abs, value, 0.0)),
            )
        },
    };

    pub const RAW_GET: Self = Self {
        opcode: Opcode::RawGet,
        invoke: |frame, ins| {
            let table = get_table(frame.registers, ins.b)?;
            let key = get_register(frame.registers, ins.c)?;
            let value = frame.vm.raw_table_get(table, key)?;
            set_register(frame.registers, ins.a, value)
        },
    };

    pub const RAW_SET: Self = Self {
        opcode: Opcode::RawSet,
        invoke: |frame, ins| {
            let table = get_table(frame.registers, ins.a)?;
            let key = get_register(frame.registers, ins.b)?;
            let value = get_register(frame.registers, ins.c)?;
            frame.vm.set_table_index(table, key, value)
        },
    };

    pub const RAW_LEN: Self = Self {
        opcode: Opcode::RawLen,
        invoke: |frame, ins| {
            let value = get_register(frame.registers, ins.b)?;
            let len = frame.vm.raw_len_value(value)?;
            set_register(frame.registers, ins.a, Value::number(len as f64))
        },
    };

    pub const TABLE_CONCAT: Self = Self {
        opcode: Opcode::TableConcat,
        invoke: |frame, ins| {
            let table = get_table(frame.registers, ins.b)?;
            let separator = frame.vm.coerce_to_string(frame.registers, ins.c)?;
            let (start, end) = table_concat_range(frame.registers, ins)?;
            let value = frame.vm.table_concat(table, &separator, start, end)?;
            set_register(frame.registers, ins.a, value)
        },
    };

    pub const CONCAT_ARGS: Self = Self {
        opcode: Opcode::ConcatArgs,
        invoke: |frame, ins| {
            let value = frame.vm.concat_args(
                frame.program,
                frame.registers,
                ins.b,
                ins.c,
                frame.context.depth,
                frame.fuel,
            )?;
            set_register(frame.registers, ins.a, value)
        },
    };

    pub const TO_STRING: Self = Self {
        opcode: Opcode::ToString,
        invoke: |frame, ins| {
            let value = get_register(frame.registers, ins.b)?;
            let text = frame.vm.value_to_tostring_with_metamethod(
                frame.program,
                value,
                frame.context.depth,
                frame.fuel,
            )?;
            let string = frame.vm.heap.intern_string_value_bytes(&text);
            set_register(frame.registers, ins.a, string)
        },
    };

    pub const NEXT_KEY: Self = Self {
        opcode: Opcode::NextKey,
        invoke: |frame, ins| {
            let table = get_table(frame.registers, ins.b)?;
            let after = get_register(frame.registers, ins.c)?;
            let key = match frame.vm.table_next_after(table, after).ok_or_else(|| {
                Error::new(ErrorKind::InvalidProgram {
                    reason: "next table handle is missing",
                })
            })? {
                TableNext::Entry(key, _) => key,
                TableNext::End => Value::nil(),
                TableNext::InvalidKey => return Err(Error::new(ErrorKind::InvalidKeyToNext)),
            };
            set_register(frame.registers, ins.a, key)
        },
    };

    pub const TYPE_OF: Self = Self {
        opcode: Opcode::TypeOf,
        invoke: |frame, ins| {
            let value = get_register(frame.registers, ins.b)?;
            let string = frame
                .vm
                .heap
                .intern_string_value_bytes(frame.vm.luau_type_name(value).as_bytes());
            set_register(frame.registers, ins.a, string)
        },
    };

    pub const TABLE_GET_N: Self = Self {
        opcode: Opcode::TableGetN,
        invoke: |frame, ins| {
            let table = get_table(frame.registers, ins.b)?;
            let len = frame.vm.heap.array_len(table).ok_or_else(|| {
                Error::new(ErrorKind::InvalidProgram {
                    reason: "table handle is missing",
                })
            })?;
            set_register(frame.registers, ins.a, Value::number(len as f64))
        },
    };

    pub const TABLE_MAX_N: Self = Self {
        opcode: Opcode::TableMaxN,
        invoke: |frame, ins| {
            let table = get_table(frame.registers, ins.b)?;
            let max = frame.vm.heap.max_numeric_key(table).ok_or_else(|| {
                Error::new(ErrorKind::InvalidProgram {
                    reason: "table handle is missing",
                })
            })?;
            set_register(frame.registers, ins.a, Value::number(max))
        },
    };

    pub const TABLE_FIND: Self = Self {
        opcode: Opcode::TableFind,
        invoke: |frame, ins| {
            let value = frame.vm.table_find(
                frame.program,
                frame.registers,
                ins,
                frame.context.depth,
                frame.fuel,
            )?;
            set_register(frame.registers, ins.a, value)
        },
    };

    pub const TABLE_INSERT: Self = Self {
        opcode: Opcode::TableInsert,
        invoke: |frame, ins| {
            let extra = frame.vm.table_insert_extra_fuel(frame.registers, ins)?;
            charge_fuel(
                &mut frame.fuel.state.fuel,
                frame.fuel.state.fuel_limit,
                extra,
            )?;
            let value = frame.vm.table_insert(frame.registers, ins)?;
            set_register(frame.registers, ins.a, value)
        },
    };
}
