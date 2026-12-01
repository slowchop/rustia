//! Typed operations for generated table accesses, constructors and iterator steps.
use super::*;

impl GeneratedFrame<'_, '_> {
    pub fn new_array(&mut self, dst: u8, first: u8, count: u8, hash: i32) -> Result<()> {
        self.vm.construct_table(
            self.registers,
            Instruction::with_aux(Opcode::NewArray, dst, first, count, hash),
        )
    }
    pub fn negate(&mut self, dst: u8, src: u8) -> Result<bool> {
        let value = get_register(self.registers, src)?;
        let step = self.vm.numeric_unop_value_step(
            self.program,
            value,
            NumericOp::Neg,
            self.context.depth,
            self.fuel,
        )?;
        self.first_or_transfer(dst, step)
    }
    pub fn length(&mut self, dst: u8, src: u8) -> Result<bool> {
        let value = get_register(self.registers, src)?;
        let step = self
            .vm
            .len_value_step(self.program, value, self.context.depth, self.fuel)?;
        self.first_or_transfer(dst, step)
    }
    pub fn concatenate(&mut self, dst: u8, left: u8, right: u8) -> Result<bool> {
        let lhs = get_register(self.registers, left)?;
        let rhs = get_register(self.registers, right)?;
        let step =
            self.vm
                .concat_operands_step(self.program, lhs, rhs, self.context.depth, self.fuel)?;
        self.first_or_transfer(dst, step)
    }
    pub fn get_index(&mut self, dst: u8, object: u8, key: u8) -> Result<bool> {
        let object = get_register(self.registers, object)?;
        let key = get_register(self.registers, key)?;
        self.read_index(dst, object, key)
    }
    pub fn get_table_ks(
        &mut self,
        dst: u8,
        object: u8,
        key_register: u8,
        index: i32,
    ) -> Result<bool> {
        let ins = Instruction::with_aux(Opcode::GetTableKs, dst, object, key_register, index);
        let object = get_register(self.registers, object)?;
        let key =
            self.vm
                .load_table_key(self.program, self.program_id, ins, object, self.registers)?;
        self.read_index(dst, object, key)
    }
    fn read_index(&mut self, dst: u8, object: Value, key: Value) -> Result<bool> {
        let step = self.vm.get_index_value_with_inline_cache_step(
            self.program,
            self.program_id,
            self.context.prototype,
            self.pc,
            object,
            key,
            self.context.depth,
            self.fuel,
        )?;
        self.first_or_transfer(dst, step)
    }
    pub fn set_index(&mut self, object: u8, key: u8, value: u8) -> Result<bool> {
        let object = get_register(self.registers, object)?;
        let key = get_register(self.registers, key)?;
        let value = get_register(self.registers, value)?;
        self.write_index(object, key, value)
    }
    pub fn set_table_ks(
        &mut self,
        object: u8,
        value: u8,
        key_register: u8,
        index: i32,
    ) -> Result<bool> {
        let object = get_register(self.registers, object)?;
        let preloaded = if key_register == 0 {
            None
        } else {
            Some(get_register(self.registers, key_register)?)
        };
        let value = get_register(self.registers, value)?;
        let key =
            self.vm
                .store_table_key(self.program, self.program_id, index, object, preloaded)?;
        self.write_index(object, key, value)
    }
    fn write_index(&mut self, object: Value, key: Value, value: Value) -> Result<bool> {
        let step = self.vm.set_index_value_with_inline_cache_step(
            self.program,
            self.program_id,
            self.context.prototype,
            self.pc,
            object,
            key,
            value,
            self.context.depth,
            self.fuel,
        )?;
        if let ImplicitStep::Call(call) = step {
            self.pending = Some((VmFlow::Call(call), BytecodeContinuation::Discard));
            return Ok(false);
        }
        Ok(true)
    }

    pub fn ipairs_prep(&mut self, base: u8) -> Result<bool> {
        self.vm.ipairs_prepare(
            self.registers,
            self.cells,
            Instruction::new(Opcode::IpairsPrep, base, 0, 0),
            self.pc,
        )
    }
    pub fn ipairs_loop(&mut self, base: u8) -> Result<bool> {
        self.vm.ipairs_loop(
            self.registers,
            self.cells,
            Instruction::new(Opcode::IpairsLoop, base, 0, 0),
            self.pc,
        )
    }
    pub fn pairs_prep(&mut self, base: u8) -> Result<bool> {
        self.vm.pairs_prepare(
            self.registers,
            self.cells,
            Instruction::new(Opcode::PairsPrep, base, 0, 0),
            self.pc,
        )
    }
    pub fn pairs_loop(&mut self, base: u8) -> Result<bool> {
        self.vm.pairs_loop(
            self.registers,
            self.cells,
            Instruction::new(Opcode::PairsLoop, base, 0, 0),
            self.pc,
        )
    }
    pub fn generic_iterator(
        &mut self,
        base: u8,
        captures: u8,
        vars: u8,
        target: usize,
        backedge: bool,
    ) -> Result<Option<bool>> {
        let ins = Instruction::new(
            if backedge {
                Opcode::GenericCallLoop
            } else {
                Opcode::GenericCallPrep
            },
            base,
            captures,
            vars,
        );
        let step = self.vm.generic_call_iterator_step(
            self.program,
            self.registers,
            self.cells,
            ins,
            self.context.depth,
            self.fuel,
        )?;
        self.iterator_transfer(
            step,
            CallIteratorRegisters::generic(base, vars)?,
            target,
            backedge,
        )
    }
    pub fn generalized_prep(
        &mut self,
        base: u8,
        captures: u8,
        vars: u8,
        target: i32,
    ) -> Result<Option<bool>> {
        let ins = Instruction::with_aux(Opcode::GeneralizedIterPrep, base, captures, vars, target);
        let step = self.vm.generalized_iterator_prepare(
            self.program,
            self.registers,
            self.cells,
            ins,
            self.context.depth,
            self.fuel,
        )?;
        match step {
            ImplicitStep::Ready(step) => self.iterator_transfer(
                step,
                GeneralizedIteratorRegisters::new(base, vars)?.call,
                checked_jump(target)?,
                false,
            ),
            ImplicitStep::Call(request) => {
                self.pending = Some((
                    VmFlow::Call(request),
                    BytecodeContinuation::IteratorPrepare { instruction: ins },
                ));
                Ok(None)
            }
        }
    }
    pub fn generalized_loop(
        &mut self,
        base: u8,
        captures: u8,
        vars: u8,
        target: usize,
    ) -> Result<Option<bool>> {
        let ins = Instruction::new(Opcode::GeneralizedIterLoop, base, captures, vars);
        let step = self.vm.generalized_iterator_loop(
            self.program,
            self.registers,
            self.cells,
            ins,
            self.context.depth,
            self.fuel,
        )?;
        self.iterator_transfer(
            step,
            GeneralizedIteratorRegisters::new(base, vars)?.call,
            target,
            true,
        )
    }
    fn iterator_transfer(
        &mut self,
        step: CallIteratorStep,
        window: CallIteratorRegisters,
        jump_target: usize,
        jump_if_advanced: bool,
    ) -> Result<Option<bool>> {
        let flow = match step {
            CallIteratorStep::Complete(advanced) => return Ok(Some(advanced)),
            CallIteratorStep::Call(call) => VmFlow::Call(call),
            CallIteratorStep::Yield(yielded) => VmFlow::Yield(yielded),
        };
        self.pending = Some((
            flow,
            BytecodeContinuation::IteratorStep {
                window,
                jump_target,
                jump_if_advanced,
                error_pc: self.pc,
            },
        ));
        Ok(None)
    }

    pub fn append_varargs(&mut self, object: u8, start: usize) -> Result<()> {
        let table = get_table(self.registers, object)?;
        self.vm
            .append_call_results_to_table(table, start, self.varargs)
    }
    pub fn append_call(
        &mut self,
        object: u8,
        callee: u8,
        count: u8,
        start: usize,
        with_varargs: bool,
    ) -> Result<bool> {
        let table = get_table(self.registers, object)?;
        let value = get_register(self.registers, callee)?;
        let first = usize::from(callee) + 1;
        let end = first + usize::from(count);
        let fixed = self.registers.get(first..end).ok_or_else(|| {
            Error::new(ErrorKind::RegisterOutOfBounds {
                register: end,
                max: self.registers.len(),
            })
        })?;
        let mut expanded;
        let args = if with_varargs {
            expanded = try_copy_vec(fixed)?;
            expanded
                .try_reserve(self.varargs.len())
                .map_err(|_| Error::new(ErrorKind::OutOfMemory))?;
            expanded.extend_from_slice(self.varargs);
            &expanded
        } else {
            fixed
        };
        let site = instruction_source_location(self.program, self.function, self.pc);
        let flow = self.vm.call_value_with_site_resumable(
            self.program,
            value,
            args,
            self.context.depth,
            site,
            self.fuel,
        )?;
        match flow {
            VmFlow::Return(values) => {
                self.vm
                    .append_call_results_to_table(table, start, &values)?;
                Ok(true)
            }
            flow => {
                self.pending = Some((
                    flow,
                    BytecodeContinuation::AppendToTable {
                        table,
                        start_index: start,
                    },
                ));
                Ok(false)
            }
        }
    }
}
