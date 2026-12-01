//! Shared scalar and generated table-constructor and fused field-key operations.
use super::*;

impl Vm {
    pub(super) fn construct_table(
        &mut self,
        registers: &mut [Value],
        instruction: Instruction,
    ) -> Result<()> {
        let first = usize::from(instruction.b);
        let end = first + usize::from(instruction.c);
        let values = registers.get(first..end).ok_or_else(|| {
            Error::new(ErrorKind::RegisterOutOfBounds {
                register: end,
                max: registers.len(),
            })
        })?;
        let table = if self.profile.is_puc51_compat() {
            let hash = usize::try_from(instruction.aux).map_err(|_| {
                Error::new(ErrorKind::InvalidProgram {
                    reason: "negative table constructor hash hint",
                })
            })?;
            self.ensure_memory_growth(VmCell::puc_table_live_bytes(values.len(), hash), values)?;
            self.heap
                .try_alloc_puc_table_from_parts(values.to_vec(), hash)
                .ok_or_else(|| Error::new(ErrorKind::OutOfMemory))?
        } else {
            self.heap.alloc_array_table(values)
        };
        set_register(registers, instruction.a, Value::table(table))
    }

    fn field_key(&mut self, program: &Program, id: Option<u32>, index: i32) -> Result<Value> {
        self.instruction_string_key_value(
            program,
            id,
            index,
            "negative table-key constant index",
            "table-key constant must be a string",
        )
    }

    pub(super) fn load_table_key(
        &mut self,
        program: &Program,
        id: Option<u32>,
        ins: Instruction,
        object: Value,
        registers: &mut [Value],
    ) -> Result<Value> {
        let key = self.field_key(program, id, ins.aux)?;
        let key = self.canonicalize_existing_string_key(id, ins.aux, key);
        self.advance_fused_instruction_steps_with_root(1, object)?;
        if ins.c != 0 {
            set_register(registers, ins.c, key)?;
        }
        Ok(key)
    }

    pub(super) fn store_table_key(
        &mut self,
        program: &Program,
        id: Option<u32>,
        index: i32,
        object: Value,
        preloaded: Option<Value>,
    ) -> Result<Value> {
        let expected = self.field_key(program, id, index)?;
        if let Some(key) = preloaded {
            if !self.raw_equal_values(key, expected)? {
                return Err(Error::new(ErrorKind::InvalidProgram {
                    reason: "preloaded table-key register does not match the constant",
                }));
            }
        } else {
            self.advance_fused_instruction_steps_with_root(1, object)?;
        }
        Ok(self.canonicalize_existing_string_key(id, index, expected))
    }
}
