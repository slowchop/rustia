//! Execute a lowered instruction with the engine's generated frame semantics.
use super::*;

/// Successor selection for a runtime-generated instruction.
#[doc(hidden)]
pub enum RuntimeStep {
    Next,
    Branch,
    Exit(GeneratedExit),
}

impl GeneratedFrame<'_, '_> {
    /// Drive one instruction emitted for this exact bytecode body.
    pub fn execute_runtime_instruction(&mut self, pc: usize, encoded: u64) -> Result<RuntimeStep> {
        let [tag, a, b, c, x, y, z, w] = encoded.to_le_bytes();
        let aux = i32::from_le_bytes([x, y, z, w]);
        self.checkpoint(pc)?;
        let opcode = Opcode::from_tag(tag).ok_or_else(|| self.invalid_pc(pc))?;
        self.execute_checked_instruction(pc, Instruction::with_aux(opcode, a, b, c, aux))
    }

    /// Drive a predecoded instruction lowered from this exact bytecode body.
    #[doc(hidden)]
    pub fn execute_lowered_instruction(
        &mut self,
        pc: usize,
        instruction: Instruction,
    ) -> Result<RuntimeStep> {
        self.checkpoint(pc)?;
        self.execute_checked_instruction(pc, instruction)
    }

    /// Run a validated predecoded body from an original bytecode counter.
    /// The branch target lives in the instruction's existing auxiliary word.
    #[doc(hidden)]
    pub fn execute_lowered_body(
        &mut self,
        mut pc: usize,
        instruction_at: impl Fn(usize) -> Option<Instruction>,
    ) -> Result<GeneratedExit> {
        loop {
            let instruction = instruction_at(pc).ok_or_else(|| self.invalid_pc(pc))?;
            match self.execute_lowered_instruction(pc, instruction)? {
                RuntimeStep::Next => pc += 1,
                RuntimeStep::Branch => {
                    pc = usize::try_from(instruction.aux).map_err(|_| self.invalid_pc(pc))?;
                }
                RuntimeStep::Exit(exit) => return Ok(exit),
            }
        }
    }

    fn execute_checked_instruction(
        &mut self,
        pc: usize,
        instruction: Instruction,
    ) -> Result<RuntimeStep> {
        use Opcode::*;
        let Instruction { op, a, b, c, aux } = instruction;
        let opcode = &op;
        let tag = op as u8;
        let next_pc = pc + 1;
        let done = match opcode {
            LoadConst => {
                self.load_const(a, usize::from(c))?;
                true
            }
            LoadConstWide => {
                self.load_const(a, aux as usize)?;
                true
            }
            LoadFunction => {
                self.load_function(a, aux)?;
                true
            }
            LoadCurrentFunction => {
                self.load_current_function(a)?;
                true
            }
            LoadVarargs => {
                self.load_varargs(a, b)?;
                true
            }
            CheckMethod => {
                self.check_method(a, b, c)?;
                true
            }
            NameCall => self.name_call(a, b, c == 1, aux)?,
            GetLocalCell => {
                self.get_local_cell(a, b)?;
                true
            }
            SetLocalCell => {
                self.set_local_cell(a, b)?;
                true
            }
            Halt => return Ok(RuntimeStep::Exit(GeneratedExit::Halt)),
            SetUpvalue => {
                self.set_upvalue(a, aux)?;
                true
            }
            GetUpvalue => {
                self.get_upvalue(a, aux)?;
                true
            }
            Move => {
                self.copy(a, b)?;
                true
            }
            ClearLocalCell => {
                self.clear_local(a)?;
                true
            }
            Not => {
                self.not(a, b)?;
                true
            }
            CoerceForNumber => {
                self.coerce_for_number(a, b, c)?;
                true
            }
            NewArray => {
                self.new_array(a, b, c, aux)?;
                true
            }
            Neg => self.negate(a, b)?,
            Len => self.length(a, b)?,
            Concat => self.concatenate(a, b, c)?,
            GetIndex => self.get_index(a, b, c)?,
            SetIndex => self.set_index(a, b, c)?,
            GetTableKs => self.get_table_ks(a, b, c, aux)?,
            SetTableKs => self.set_table_ks(a, b, c, aux)?,
            AppendVarargs => {
                self.append_varargs(a, aux as usize)?;
                true
            }
            AppendCall | AppendCallVarargs => {
                self.append_call(a, b, c, aux as usize, *opcode == AppendCallVarargs)?
            }
            GetGlobal => self.get_global(a, aux)?,
            SetGlobal => self.set_global(a, aux)?,
            GetImport => self.get_import(a, aux)?,
            Add => self.add(a, b, c)?,
            Sub => self.sub(a, b, c)?,
            Mul => self.mul(a, b, c)?,
            Div => self.div(a, b, c)?,
            FloorDiv => self.floor_div(a, b, c)?,
            Mod => self.modulo(a, b, c)?,
            Pow => self.pow(a, b, c)?,
            Equal => self.equal(a, b, c)?,
            NotEqual => self.not_equal(a, b, c)?,
            Less => self.less(a, b, c)?,
            LessEqual => self.less_equal(a, b, c)?,
            Greater => self.greater(a, b, c)?,
            GreaterEqual => self.greater_equal(a, b, c)?,
            Jump => return Ok(RuntimeStep::Branch),
            JumpIf | JumpIfNot => {
                return Ok(if self.truthy(a)? == (*opcode == JumpIf) {
                    RuntimeStep::Branch
                } else {
                    RuntimeStep::Next
                });
            }
            ForPrep | IpairsPrep | PairsPrep | ForLoop | IpairsLoop | PairsLoop
            | GenericCallPrep | GenericCallLoop | GeneralizedIterPrep | GeneralizedIterLoop => {
                let advanced = match opcode {
                    ForPrep => Some(self.for_prep(a)?),
                    ForLoop => Some(self.for_loop(a)?),
                    IpairsPrep => Some(self.ipairs_prep(a)?),
                    IpairsLoop => Some(self.ipairs_loop(a)?),
                    PairsPrep => Some(self.pairs_prep(a)?),
                    PairsLoop => Some(self.pairs_loop(a)?),
                    GenericCallPrep | GenericCallLoop => {
                        self.generic_iterator(a, b, c, aux as usize, *opcode == GenericCallLoop)?
                    }
                    GeneralizedIterPrep => self.generalized_prep(a, b, c, aux)?,
                    GeneralizedIterLoop => self.generalized_loop(a, b, c, aux as usize)?,
                    _ => unreachable!("only iterator instructions reach this arm"),
                };
                let backedge = matches!(
                    opcode,
                    ForLoop | IpairsLoop | PairsLoop | GenericCallLoop | GeneralizedIterLoop
                );
                return Ok(match advanced {
                    Some(advance) if advance == backedge => RuntimeStep::Branch,
                    Some(_) => RuntimeStep::Next,
                    None => RuntimeStep::Exit(GeneratedExit::Pending { next_pc }),
                });
            }
            ReturnVarargs => {
                return Ok(RuntimeStep::Exit(GeneratedExit::ReturnVarargs {
                    first: a,
                    count: b,
                }))
            }
            ReturnCall | ReturnCallVarargs => {
                let window = u16::try_from(aux).map_err(|_| self.invalid_pc(pc))?;
                let [args_start, args_len] = window.to_be_bytes();
                return Ok(RuntimeStep::Exit(GeneratedExit::ReturnCall {
                    next_pc,
                    first: a,
                    count: b,
                    callee: c,
                    args_start,
                    args_len,
                    append_varargs: *opcode == ReturnCallVarargs,
                }));
            }
            CallVarargs => {
                return Ok(RuntimeStep::Exit(GeneratedExit::CallVarargs {
                    next_pc,
                    base: a,
                    fixed_args: b,
                    count: c,
                }));
            }
            CallExpand
            | CallExpand2
            | CallExpand3
            | CallExpandVarargs
            | ReturnCallExpand
            | ReturnCallExpand2
            | ReturnCallExpandVarargs
            | ReturnCallExpand2Varargs
            | AppendCallExpand => {
                return Ok(RuntimeStep::Exit(GeneratedExit::ExpandedCall { next_pc }));
            }
            Return => {
                return Ok(RuntimeStep::Exit(GeneratedExit::Return {
                    first: a,
                    count: b,
                }))
            }
            Call | FastCall => {
                return Ok(RuntimeStep::Exit(GeneratedExit::Call {
                    next_pc,
                    dst: a,
                    count: 1,
                    callee: b,
                    args_start: c,
                    args_len: aux as u8,
                }));
            }
            CallMulti => {
                return Ok(RuntimeStep::Exit(GeneratedExit::Call {
                    next_pc,
                    dst: a,
                    count: c,
                    callee: a,
                    args_start: match a.checked_add(1) {
                        Some(start) => start,
                        None if b == 0 => 0,
                        None => return Err(self.invalid_pc(pc)),
                    },
                    args_len: b,
                }));
            }
            _ => {
                let builtin =
                    GeneratedBuiltin::from_opcode_tag(tag).ok_or_else(|| self.invalid_pc(pc))?;
                self.library_call(builtin, a, b, c, aux)?;
                true
            }
        };
        if done {
            Ok(RuntimeStep::Next)
        } else {
            Ok(RuntimeStep::Exit(GeneratedExit::Pending { next_pc }))
        }
    }
}
