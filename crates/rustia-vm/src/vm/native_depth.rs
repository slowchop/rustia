//! Luau counts native-to-guest call boundaries separately from guest activations.
use super::*;

/// Contributions from saved caller frames in one iterative call driver.
#[derive(Default)]
pub(super) struct SavedNativeCalls {
    native: usize,
    non_yieldable: usize,
}

impl SavedNativeCalls {
    fn contribution(frame: &CoroutineFrame) -> (usize, usize) {
        match frame {
            CoroutineFrame::Native(_) => (1, 1),
            CoroutineFrame::Bytecode(frame)
                if matches!(
                    frame.continuation,
                    BytecodeContinuation::IteratorStep { .. }
                ) =>
            {
                (1, 1)
            }
            CoroutineFrame::PCall { native } => (usize::from(*native), 0),
            CoroutineFrame::XPCall(frame) => (usize::from(frame.native), 0),
            _ => (0, 0),
        }
    }

    pub(super) fn push(&mut self, frame: &CoroutineFrame) {
        let (native, non_yieldable) = Self::contribution(frame);
        self.native += native;
        self.non_yieldable += non_yieldable;
    }

    pub(super) fn pop(&mut self, frame: &CoroutineFrame) {
        let (native, non_yieldable) = Self::contribution(frame);
        self.native -= native;
        self.non_yieldable -= non_yieldable;
    }

    pub(super) fn enter(&self, vm: &mut Vm) {
        vm.active_native_calls += self.native;
        vm.non_yieldable_depth += self.non_yieldable;
    }

    pub(super) fn leave<T>(&self, vm: &mut Vm, result: Result<T>) -> Result<T> {
        let result =
            result.map_err(|error| error.at_native_depth(vm.conformance_native_call_depth()));
        vm.active_native_calls -= self.native;
        vm.non_yieldable_depth -= self.non_yieldable;
        result
    }

    pub(super) fn run<T>(&self, vm: &mut Vm, call: impl FnOnce(&mut Vm) -> Result<T>) -> Result<T> {
        self.enter(vm);
        let result = call(vm);
        self.leave(vm, result)
    }
}

impl Vm {
    fn next_native_call_depth(&self) -> Result<usize> {
        let depth = self.conformance_native_call_depth().saturating_add(1);
        // luaD_checkCstack permits an error handler another eighth of the
        // normal limit after the initial overflow. The second error is bare.
        let hard_limit = LUAU_NATIVE_CALL_LIMIT + (LUAU_NATIVE_CALL_LIMIT >> 3);
        let error = if depth == LUAU_NATIVE_CALL_LIMIT {
            Error::new(ErrorKind::RuntimeError {
                message: "C stack overflow".into(),
            })
        } else if depth >= hard_limit {
            Error::new(ErrorKind::RuntimeError {
                message: "error in error handling".into(),
            })
            .without_source_location()
        } else {
            return Ok(depth);
        };
        Err(error.at_native_depth(depth))
    }

    pub(super) fn check_native_callback_entry(&self) -> Result<()> {
        self.next_native_call_depth().map(|_| ())
    }

    pub(super) fn with_native_call<T>(
        &mut self,
        call: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let depth = self.next_native_call_depth()?;
        self.active_native_calls += 1;
        let result = call(self);
        self.active_native_calls -= 1;
        result.map_err(|error| error.at_native_depth(depth))
    }

    pub(super) fn with_non_yieldable_native_call<T>(
        &mut self,
        call: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.non_yieldable_depth += 1;
        let result = self.with_native_call(call);
        self.non_yieldable_depth -= 1;
        result
    }

    pub(super) fn begin_protected_call(
        &mut self,
        program: &Program,
        callee: Value,
        args: &[Value],
        depth: usize,
        site: Option<ErrorLocation>,
        fuel: &mut Execution<'_>,
    ) -> Result<(bool, VmFlow<ReturnValues>)> {
        self.with_native_call(|vm| {
            let (target, flow) = if callee.as_function().is_some() {
                (
                    callee,
                    vm.call_value_with_site_resumable(program, callee, args, depth, site, fuel)?,
                )
            } else {
                vm.call_metamethod_resumable(program, callee, args, depth, fuel)?
            };
            // Stackless pcall restarts a yieldable guest target outside luaD_callint.
            // A callable object's resolved __call function follows the same rule.
            let native = vm.non_yieldable_depth != 0
                || !matches!(
                    target.as_function().and_then(|f| vm.heap.function_kind(f)),
                    Some(FunctionKind::Bytecode { .. } | FunctionKind::DynamicMain { .. })
                );
            Ok((native, flow))
        })
    }

    pub(super) fn handle_xpcall_error(
        &mut self,
        program: &Program,
        handler: Value,
        depth: usize,
        traceback_base: usize,
        error: Error,
        fuel: &mut Execution<'_>,
    ) -> Result<Vec<Value>> {
        let native_depth = error.native_call_depth;
        let oom = error_is_out_of_memory(&error);
        let traceback = self.take_error_traceback(&error);
        let traceback = self.trim_traceback_to_base(traceback, traceback_base);
        let error_value = self.error_object(error);
        // luaD_pcall invokes the handler before restoring the native stack.
        // Our iterative driver has already unwound it; retain its logical depth
        // for just this handler, including nested protection and coroutine resume.
        let saved = self.active_native_calls;
        self.active_native_calls +=
            native_depth.saturating_sub(self.conformance_native_call_depth());
        self.non_yieldable_depth += 1;
        let outcome = self.with_native_call(|vm| {
            vm.call_value_with_traceback_snapshot(
                program,
                handler,
                &[error_value],
                depth,
                traceback,
                fuel,
            )
        });
        self.non_yieldable_depth -= 1;
        self.active_native_calls = saved;
        match outcome {
            Ok(values) => Ok(vec![Value::boolean(false), first_result_or_nil(values)]),
            Err(error) if error_is_uncatchable(&error, fuel) => Err(error),
            Err(error) => Ok(self.xpcall_handler_error_result(oom, error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xpcall_restores_the_fault_depth_only_for_an_active_native_target() {
        let mut vm = Vm::new(Profile::ReproducibleStandard);
        let handler = vm
            .register_host_function(HostFunctionOp::new(
                "inspect_handler",
                1,
                OpCapability::Pure,
                Arc::new(|vm, _| {
                    assert_ne!(vm.non_yieldable_depth, 0);
                    Ok(vec![Value::number(
                        vm.conformance_native_call_depth() as f64
                    )])
                }),
            ))
            .unwrap();
        let program = Program::new(
            Function::new(vec![Instruction::new(Opcode::Halt, 0, 0, 0)], 1),
            vec![],
        );
        // Model the last two native activations without depending on a host thread's stack.
        vm.active_native_calls = LUAU_NATIVE_CALL_LIMIT - 3;
        let fault = vm
            .with_native_call(|vm| vm.with_native_call(|_| Ok(())))
            .unwrap_err();
        assert_eq!(fault.native_call_depth, LUAU_NATIVE_CALL_LIMIT);
        assert_eq!(fault.to_string(), "C stack overflow");
        vm.active_native_calls = 0;
        let program_id = vm.retain_dynamic_program(program).unwrap();
        let mut state = vm.begin_execution();
        let mut dispatch = RejectHostDispatcher;
        let mut fuel = Execution {
            state: &mut state,
            hosts: &mut dispatch,
        };
        for (native, expected_depth) in [(true, 201.), (false, 2.)] {
            let results = vm
                .resume_xpcall_error_handler(
                    SuspendedXPCallFrame {
                        native,
                        program_id,
                        handler,
                        depth: 1,
                        traceback_base: 0,
                    },
                    fault.clone(),
                    &mut fuel,
                )
                .unwrap();
            assert_eq!(results[0].as_bool(), Some(false));
            assert_eq!(results[1].as_number(), Some(expected_depth));
            assert_eq!(vm.conformance_native_call_depth(), 1);
            assert_eq!(vm.non_yieldable_depth, 0);
        }
    }

    #[test]
    fn protected_callable_uses_its_resolved_guest_entry() {
        let mut vm = Vm::new(Profile::ReproducibleStandard);
        let program = Program::with_functions(
            Function::new(vec![Instruction::new(Opcode::Halt, 0, 0, 0)], 1),
            vec![],
            vec![Function::with_params(
                vec![Instruction::new(Opcode::Return, 0, 1, 0)],
                1,
                1,
            )],
        );
        let id = vm.retain_dynamic_program(program.clone()).unwrap();
        let call = vm
            .heap
            .alloc_function(Some(id), 0, Vec::new(), vm.globals)
            .unwrap();
        let object = vm.heap.alloc_array_table(&[]);
        let meta = vm.heap.alloc_array_table(&[]);
        let key = Value::string_atom(vm.heap.intern_string("__call"));
        vm.heap.table_set(meta, key, Value::function(call)).unwrap();
        vm.heap.table_set_metatable(object, Some(meta)).unwrap();
        let mut state = vm.begin_execution();
        let mut host = RejectHostDispatcher;
        let mut fuel = Execution {
            state: &mut state,
            hosts: &mut host,
        };
        for non_yieldable in [false, true] {
            vm.non_yieldable_depth = usize::from(non_yieldable);
            let (retains_native_slot, _) = vm
                .begin_protected_call(&program, Value::table(object), &[], 1, None, &mut fuel)
                .unwrap();
            assert_eq!(retains_native_slot, non_yieldable);
        }
    }

    #[test]
    fn protected_handler_exhausts_the_reserve_as_a_bare_error() {
        let mut vm = Vm::new(Profile::ReproducibleStandard);
        vm.active_native_calls = 222; // caller 223, last available slot 224
        let result = vm.with_native_call(|vm| vm.with_native_call(|_| Ok(())));
        let fault = result.unwrap_err();
        assert_eq!(fault.native_call_depth, 225);
        assert_eq!(fault.to_string(), "error in error handling");
        assert!(fault.location_suppressed);
        assert_eq!(vm.conformance_native_call_depth(), 223);
    }
}
