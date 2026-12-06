//! Optional acceleration at the ordinary bytecode entry, preserving the script
//! closure, interpreter-owned cells, caller frame, and execution budget.
use super::*;

/// Trusted callback produced from the same frozen Luau as the supplied closure.
#[doc(hidden)]
#[derive(Clone)]
pub enum AotCallback {
    Scalar(Arc<dyn Fn(f64) -> f64 + Send + Sync>),
    LiveScalar(Arc<dyn Fn(f64) -> f64 + Send + Sync>),
    Numeric {
        capture: &'static str,
        call: fn(f64, f64) -> (f64, f64),
    },
}

pub(super) struct AttachedCall {
    prototype: u32,
    callback: AotCallback,
    instructions: u64,
    fuel_cost: u64,
    parameters: usize,
    returns: bool,
    calls: std::cell::Cell<u64>,
}

impl Vm {
    fn aot_location(&self, function: &RetainedValue) -> Result<Option<(u32, u32)>> {
        let Some(handle) = function.value(self)?.as_function() else {
            return Ok(None);
        };
        Ok(match self.heap.function_kind(handle) {
            Some(FunctionKind::Bytecode {
                program: Some(program),
                prototype,
            }) => Some((program, prototype)),
            _ => None,
        })
    }

    /// Check whether a trusted resolver upgrade can still affect the first load.
    #[doc(hidden)]
    pub fn aot_import_has_started(&self, cohort: u32, identity: &str) -> Result<bool> {
        let view = self.module_cohorts.get(&cohort).ok_or_else(|| {
            Error::new(ErrorKind::InvalidProgram {
                reason: "module cache cohort is missing",
            })
        })?;
        Ok(view.cache.contains_key(identity)
            || view.loading.iter().any(|load| load.identity == identity))
    }

    /// Root a completed module result for native activation without running require.
    #[doc(hidden)]
    pub fn retain_aot_import(
        &mut self,
        cohort: u32,
        identity: &str,
    ) -> Result<Option<RetainedValue>> {
        self.ensure_idle_capture_edit()?;
        let value = self
            .module_cohorts
            .get(&cohort)
            .and_then(|view| view.cache.get(identity))
            .copied()
            .flatten();
        value.map(|value| self.retain_value(value)).transpose()
    }

    /// Test the actual cached function returned by this cohort's require.
    #[doc(hidden)]
    pub fn aot_import_matches(
        &self,
        cohort: u32,
        identity: &str,
        function: &RetainedValue,
    ) -> Result<bool> {
        let Some(handle) = function.value(self)?.as_function() else {
            return Ok(false);
        };
        Ok(self
            .module_cohorts
            .get(&cohort)
            .and_then(|c| c.cache.get(identity))
            .copied()
            .flatten()
            .and_then(Value::as_function)
            == Some(handle))
    }

    /// Replace a known module result between calls. Existing unrelated closures
    /// keep their lexical captures. Subsequent require calls in the same cohort
    /// see the accepted version. Guest transactions roll back the cache with
    /// the associated capture writes.
    #[doc(hidden)]
    pub fn replace_aot_import(
        &mut self,
        cohort: u32,
        identity: &str,
        previous: &RetainedValue,
        replacement: &RetainedValue,
    ) -> Result<()> {
        self.ensure_idle_capture_edit()?;
        if !self.aot_import_matches(cohort, identity, previous)? {
            return Err(Error::new(ErrorKind::InvalidProgram {
                reason: "active bundle import differs from the VM module cache",
            }));
        }
        let replacement = replacement.value(self)?;
        let slot = self
            .module_cohorts
            .get_mut(&cohort)
            .and_then(|c| c.cache.get_mut(identity))
            .expect("matched module cache slot");
        *slot = Some(replacement);
        Ok(())
    }

    /// Bind only the bounded straight-line body. Ordinary calls keep all
    /// interpreter admission and fallback behavior, including on a reset VM.
    #[doc(hidden)]
    pub fn attach_aot_call(&mut self, root: &RetainedValue, callback: AotCallback) -> Result<bool> {
        self.ensure_idle_capture_edit()?;
        let Some((program_id, prototype)) = self.aot_location(root)? else {
            return Ok(false);
        };
        let program = self.dynamic_program(program_id)?;
        let capture = match &callback {
            AotCallback::Scalar(_) | AotCallback::LiveScalar(_) => None,
            AotCallback::Numeric { capture, .. } => Some(*capture),
        };
        let Some(instructions) = program.aot_body_len(prototype as usize, capture) else {
            return Ok(false);
        };
        let f = &program.functions[prototype as usize];
        let returns = f.code[instructions - 1].b;
        let fuel_cost = f.code[..instructions]
            .iter()
            .try_fold(0_u64, |cost, &step| {
                self.instruction_fuel_cost(step)
                    .map(|step_cost| cost + step_cost)
            })?;
        let attached = AttachedCall {
            callback,
            prototype,
            instructions: instructions as u64,
            fuel_cost,
            parameters: f.parameter_count,
            returns: returns != 0,
            calls: std::cell::Cell::new(0),
        };
        let mut loaded = self
            .dynamic_programs
            .get_mut(program_id)
            .expect("retained program exists");
        if loaded.runtime_generated_slot(prototype).is_ok() {
            return Ok(false);
        }
        loaded.aot = Some(attached);
        Ok(true)
    }

    /// Install an owned body emitted for this frozen bytecode prototype.
    #[doc(hidden)]
    pub fn attach_runtime_generated(
        &mut self,
        root: &RetainedValue,
        body: generated::RuntimeGeneratedBody,
    ) -> Result<bool> {
        self.ensure_idle_capture_edit()?;
        let Some((program_id, prototype)) = self.aot_location(root)? else {
            return Ok(false);
        };
        self.attach_runtime_program_body(program_id, prototype, body)
    }

    /// Install an owned body for another prototype in the retained function's program.
    #[doc(hidden)]
    pub fn attach_runtime_generated_prototype(
        &mut self,
        root: &RetainedValue,
        prototype: u32,
        body: generated::RuntimeGeneratedBody,
    ) -> Result<bool> {
        self.ensure_idle_capture_edit()?;
        let Some((program_id, _)) = self.aot_location(root)? else {
            return Ok(false);
        };
        self.attach_runtime_program_body(program_id, prototype, body)
    }

    fn attach_runtime_program_body(
        &mut self,
        program_id: u32,
        prototype: u32,
        body: generated::RuntimeGeneratedBody,
    ) -> Result<bool> {
        let program = self.dynamic_program(program_id)?;
        if program.functions.get(prototype as usize).is_none()
            || program.generated_body(Some(prototype)).is_some()
        {
            return Ok(false);
        }
        let loaded = self
            .dynamic_programs
            .get(program_id)
            .expect("retained program exists");
        if loaded
            .aot
            .as_ref()
            .is_some_and(|call| call.prototype == prototype)
        {
            return Ok(false);
        }
        let Err(slot) = loaded.runtime_generated_slot(prototype) else {
            return Ok(false);
        };
        self.ensure_memory_growth(
            std::mem::size_of::<(u32, generated::RuntimeGeneratedBody)>(),
            &[],
        )?;
        let mut loaded = self
            .dynamic_programs
            .get_mut(program_id)
            .expect("retained program exists");
        loaded
            .runtime_generated
            .try_reserve_exact(1)
            .map_err(|_| Error::new(ErrorKind::OutOfMemory).without_source_location())?;
        loaded.runtime_generated.insert(slot, (prototype, body));
        Ok(true)
    }

    /// Successful compiled body calls made by this program/prototype in this VM.
    #[doc(hidden)]
    pub fn aot_call_count(&self, function: &RetainedValue) -> Result<u64> {
        let Some((id, prototype)) = self.aot_location(function)? else {
            return Ok(0);
        };
        Ok(self
            .dynamic_programs
            .get(id)
            .and_then(|p| p.aot.as_ref())
            .filter(|call| call.prototype == prototype)
            .map_or(0, |call| call.calls.get()))
    }

    // The caller has set up the original call frame, checked recursion, and
    // performed the normal argument checks. Leave byte-level quota failures,
    // trace instrumentation and collection boundaries to the normal dispatcher.
    pub(super) fn try_aot_frame(
        &mut self,
        program_id: Option<u32>,
        context: &FunctionCallContext<'_>,
        registers: &[Value],
        fuel: &mut Execution<'_>,
    ) -> Result<Option<ReturnValues>> {
        #[cfg(feature = "aot-evidence")]
        if self
            .aot_evidence
            .as_ref()
            .is_some_and(|e| e.mode == AotExecutionMode::InterpreterOnly)
        {
            return Ok(None);
        }
        let Some(slot) = program_id
            .and_then(|id| self.dynamic_programs.get(id))
            .and_then(|p| p.aot.as_ref())
        else {
            return Ok(None);
        };
        if Some(slot.prototype) != context.prototype
            || (!matches!(slot.callback, AotCallback::LiveScalar(_))
                && (self.settings.memory_limit_bytes.is_some() || fuel.state.fuel.is_some()))
            || self.settings.enable_memory_tracking
            || self.scalar_instrumentation_forced()
            || self.settings.enable_conformance_native_type_checks
            || self.settings.enable_conformance_luau_call_limit
            || self.settings.guest_surface.is_hardened_leaf()
            || self.guest_transaction_active()
            || !matches!(
                self.profile,
                Profile::ReproducibleStandard | Profile::LuauCompat
            )
            || self.weak_collection_due_within(slot.instructions)
        {
            return Ok(None);
        }
        let Some(next_clock) = self.executed_instructions.checked_add(slot.instructions) else {
            return Ok(None);
        };
        let valid_number = |v: Value| {
            v.as_number()
                .filter(|v| !v.is_nan() || v.to_bits() == crate::number::CANON_NAN_BITS)
        };
        let arg = if slot.parameters == 0 {
            0.0
        } else if let Some(arg) = registers.first().copied().and_then(valid_number) {
            arg
        } else {
            return Ok(None);
        };
        let returns = slot.returns;
        #[cfg(feature = "aot-evidence")]
        let scalar_executor = match slot.callback {
            AotCallback::LiveScalar(_) => Executor::RuntimeGenerated,
            _ => Executor::Generated,
        };
        let remaining_fuel = match fuel.state.fuel {
            Some(remaining) => {
                let Some(remaining) = remaining.checked_sub(slot.fuel_cost) else {
                    return Ok(None);
                };
                Some(remaining)
            }
            None => None,
        };
        let value = match slot.callback.clone() {
            AotCallback::Scalar(call) | AotCallback::LiveScalar(call) => {
                if let Some(limit) = self.settings.memory_limit_bytes {
                    // Check the roots of the real frame, just as the first
                    // interpreter checkpoint does. This body cannot allocate
                    // guest objects, grow the frame, or invoke VM code.
                    self.update_current_gc_roots(registers, &[], &[], &[]);
                    if self.current_live_bytes() > limit {
                        return Ok(None);
                    }
                }
                #[cfg(feature = "aot-evidence")]
                self.record_loaded_body(
                    program_id.expect("attached program"),
                    context.prototype,
                    scalar_executor,
                );
                self.catch_host_callback("aot::scalar", || call(arg))?
            }
            AotCallback::Numeric { call, .. } => {
                let Some(&capture) = context.captures.first() else {
                    return Ok(None);
                };
                let Some(current) = self.heap.capture_get(capture).and_then(valid_number) else {
                    return Ok(None);
                };
                #[cfg(feature = "aot-evidence")]
                self.record_loaded_body(
                    program_id.expect("attached program"),
                    context.prototype,
                    Executor::Generated,
                );
                let (next, value) =
                    self.catch_host_callback("aot::numeric", || call(current, arg))?;
                if next.to_bits() != current.to_bits() {
                    let handle = context
                        .current_function
                        .and_then(Value::as_function)
                        .ok_or_else(|| {
                            Error::new(ErrorKind::InvalidProgram {
                                reason: "missing compiled closure",
                            })
                        })?;
                    self.heap
                        .set_function_capture(handle, 0, Value::number(next))
                        .ok_or_else(|| {
                            Error::new(ErrorKind::InvalidProgram {
                                reason: "missing compiled capture",
                            })
                        })?;
                }
                value
            }
        };
        fuel.state.fuel = remaining_fuel;
        self.executed_instructions = next_clock;
        // The current frame roots this program for the whole call. A successful
        // callback receives only numbers and cannot change the live VM.
        let counter = &program_id
            .and_then(|id| self.dynamic_programs.get(id))
            .and_then(|p| p.aot.as_ref())
            .expect("current compiled frame")
            .calls;
        counter.set(counter.get().saturating_add(1));
        Ok(Some(if returns {
            std::iter::once(Value::number(value)).collect()
        } else {
            ReturnValues::new()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalar_at_memory_boundary_uses_the_interpreter_error() {
        let program = Program::with_functions(
            Function::new(
                vec![
                    Instruction::with_aux(Opcode::LoadFunction, 0, 0, 0, 0),
                    Instruction::new(Opcode::Return, 0, 1, 0),
                ],
                1,
            ),
            vec![],
            vec![Function::with_params(
                vec![
                    Instruction::new(Opcode::Add, 0, 0, 0),
                    Instruction::new(Opcode::Return, 0, 1, 0),
                ],
                1,
                1,
            )],
        )
        .with_source_name(Some("limited-damage.luau".into()));
        let run = |attach| {
            let mut vm = Vm::new(Profile::LuauCompat);
            let value = vm.run(&program).unwrap();
            let root = vm.retain_value(value).unwrap();
            if attach {
                assert!(vm
                    .attach_aot_call(
                        &root,
                        AotCallback::LiveScalar(Arc::new(|_| {
                            panic!("collection must be handled by the ordinary frame");
                        })),
                    )
                    .unwrap());
            }
            vm.collect_garbage();
            vm.settings.memory_limit_bytes = Some(vm.current_live_bytes());
            let clock = vm.executed_instructions();
            let mut execution = vm.begin_transactional_execution_with_fuel(Some(100));
            let error = vm
                .call_retained_function_in(
                    value,
                    &[Value::number(7.0)],
                    &mut execution,
                    &mut RejectHostDispatcher,
                )
                .unwrap_err();
            assert!(matches!(error.kind, ErrorKind::OutOfMemory));
            (
                error.to_string(),
                error.pc,
                error.location,
                execution.fuel_used(),
                vm.executed_instructions() - clock,
            )
        };
        assert_eq!(run(true), run(false));
    }
}
