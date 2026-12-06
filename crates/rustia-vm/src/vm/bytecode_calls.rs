//! Explicit transfers between bytecode functions used by expanded arguments.
//! A saved caller carries the same complete state as a suspended coroutine.
use super::native_depth::SavedNativeCalls;
use super::*;

enum DriverExit {
    Complete(VmFlow<ReturnValues>),
    Host(DeferredBytecodeCall),
    Coroutine(CoroutineRequest),
}

enum TransferredCall {
    Flow(VmFlow<ReturnValues>),
    Coroutine(CoroutineRequest),
}

struct CoroutineRequest {
    index: usize,
    style: CoroutineCallStyle,
    program: Arc<Program>,
    args: Vec<Value>,
    depth: usize,
}

enum CoroutineTransfer {
    Immediate(VmFlowResult<ReturnValues>),
    Pending(RunningCoroutine, VmFlowResult<ReturnValues>),
}

pub(super) struct CoroutineCaller {
    stack_base: usize,
    saved: SavedNativeCalls,
    running: RunningCoroutine,
    style: CoroutineCallStyle,
}

impl Vm {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_function(
        &mut self,
        program: &Program,
        program_id: Option<u32>,
        function: &Function,
        args: &[Value],
        context: FunctionCallContext<'_>,
        resumed: Option<ResumedFunctionState>,
        fuel: &mut Execution<'_>,
    ) -> VmFlowResult<ReturnValues> {
        let stack_base = self.call_stack.len();
        let first =
            self.run_function_step(program, program_id, function, args, context, resumed, fuel);
        self.drive_deferred_bytecode_flow(first, stack_base, fuel)
    }

    /// Drives internal calls; genuine guest yields remain visible to the caller.
    /// `stack_base` is the call-stack length before the initial dispatch.
    pub(super) fn drive_deferred_bytecode_flow(
        &mut self,
        initial: VmFlowResult<ReturnValues>,
        stack_base: usize,
        fuel: &mut Execution<'_>,
    ) -> VmFlowResult<ReturnValues> {
        if !matches!(initial, Ok(VmFlow::Call(_))) {
            return initial;
        }
        self.add_transfer_frame(&initial, stack_base)?;
        self.drive_pending_frames(initial, stack_base, fuel)
    }

    fn add_transfer_frame(
        &mut self,
        initial: &VmFlowResult<ReturnValues>,
        stack_base: usize,
    ) -> Result<()> {
        if self.active_coroutine_frames.try_reserve(1).is_err() {
            if let Ok(VmFlow::Call(request)) = initial {
                self.release_require_frames(&request.callers);
            }
            self.call_stack.truncate(stack_base);
            self.mark_control_memory_dirty();
            return Err(Error::new(ErrorKind::OutOfMemory).without_source_location());
        }
        self.active_coroutine_frames.push(Vec::new());
        Ok(())
    }

    // Both a new transfer and a resumed coroutine run their VM-owned callers
    // in the same order, with one visible header for each pending bytecode frame.
    pub(super) fn drive_pending_frames(
        &mut self,
        initial: VmFlowResult<ReturnValues>,
        stack_base: usize,
        fuel: &mut Execution<'_>,
    ) -> VmFlowResult<ReturnValues> {
        let mut stack_base = stack_base;
        let mut flow = initial;
        let mut saved = SavedNativeCalls::default();
        let caller_base = self.coroutine_callers.len();
        self.mark_control_memory_dirty();
        loop {
            let pending_slot = self.active_coroutine_frames.len() - 1;
            let result = match self.drive_bytecode_calls(flow, pending_slot, &mut saved, fuel) {
                Ok(DriverExit::Complete(completed)) => Ok(completed),
                Err(error) => Err(error),
                Ok(DriverExit::Host(request)) => {
                    flow = saved.run(self, |vm| vm.dispatch_transferred_host(request, fuel));
                    continue;
                }
                Ok(DriverExit::Coroutine(request)) => {
                    if let Err(error) = saved.run(self, |vm| {
                        vm.ensure_memory_growth(
                            size_of::<Option<CoroutineCaller>>(),
                            &request.args,
                        )?;
                        vm.coroutine_callers.try_reserve_exact(1).map_err(|_| {
                            Error::new(ErrorKind::OutOfMemory).without_source_location()
                        })?;
                        // Claim the slot before startup, which can collect or
                        // re-enter the driver through a host call.
                        vm.coroutine_callers.push(None);
                        vm.mark_control_memory_dirty();
                        Ok(())
                    }) {
                        flow = Err(error);
                        continue;
                    }
                    // A parent's saved native boundaries stay active until the
                    // child returns, just as during ordinary native dispatch.
                    saved.enter(self);
                    let child_base = self.call_stack.len();
                    let style = request.style;
                    match self.prepare_transferred_coroutine(request, child_base, fuel) {
                        CoroutineTransfer::Immediate(result) => {
                            self.coroutine_callers
                                .pop()
                                .expect("claimed coroutine caller");
                            self.mark_control_memory_dirty();
                            flow = saved.leave(self, result);
                        }
                        CoroutineTransfer::Pending(running, initial) => {
                            *self
                                .coroutine_callers
                                .last_mut()
                                .expect("claimed coroutine caller") = Some(CoroutineCaller {
                                stack_base,
                                saved: std::mem::take(&mut saved),
                                running,
                                style,
                            });
                            stack_base = child_base;
                            flow = initial;
                        }
                    }
                    continue;
                }
            };
            self.close_transfer_frame(stack_base, pending_slot);
            if self.coroutine_callers.len() == caller_base {
                return result;
            }
            let caller = self
                .coroutine_callers
                .pop()
                .flatten()
                .expect("nested coroutine caller");
            self.mark_control_memory_dirty();
            stack_base = caller.stack_base;
            saved = caller.saved;
            flow = self.finish_transferred_coroutine(
                caller.running,
                caller.style,
                &saved,
                result,
                fuel,
            );
        }
    }

    fn prepare_transferred_coroutine(
        &mut self,
        request: CoroutineRequest,
        stack_base: usize,
        fuel: &mut Execution<'_>,
    ) -> CoroutineTransfer {
        let index = request.index;
        let args = &request.args[1..];
        let result = if self.coroutines[index].initialized {
            let frames = std::mem::take(&mut self.coroutines[index].frames);
            match self.prepare_coroutine_resume(index, frames, Ok(args.to_vec())) {
                Ok((running, initial)) => return CoroutineTransfer::Pending(running, initial),
                Err(error) => Err(error),
            }
        } else {
            let running = self.enter_running_coroutine(index, stack_base);
            let callee = self.coroutines[index].callee;
            let initial = self.call_value_with_site_resumable(
                &request.program,
                callee,
                args,
                request.depth.saturating_add(1),
                None,
                fuel,
            );
            let result = if matches!(initial, Ok(VmFlow::Call(_))) {
                match self.add_transfer_frame(&initial, stack_base) {
                    Ok(()) => return CoroutineTransfer::Pending(running, initial),
                    Err(error) => Err(error),
                }
            } else {
                initial
            };
            self.leave_running_coroutine(running);
            result
        };
        CoroutineTransfer::Immediate(
            self.finish_coroutine_call(index, request.style, result.map(into_vec_flow), fuel)
                .map(ReturnValues::from_vec)
                .map(VmFlow::Return),
        )
    }

    fn finish_transferred_coroutine(
        &mut self,
        running: RunningCoroutine,
        style: CoroutineCallStyle,
        saved: &SavedNativeCalls,
        result: VmFlowResult<ReturnValues>,
        fuel: &mut Execution<'_>,
    ) -> VmFlowResult<ReturnValues> {
        let index = running.index;
        self.leave_running_coroutine(running);
        let result = self.finish_coroutine_call(index, style, result.map(into_vec_flow), fuel);
        saved
            .leave(self, result)
            .map(ReturnValues::from_vec)
            .map(VmFlow::Return)
    }

    fn close_transfer_frame(&mut self, stack_base: usize, pending_slot: usize) {
        self.call_stack.truncate(stack_base);
        let pending = self
            .active_coroutine_frames
            .pop()
            .expect("active transfer frame");
        self.release_require_frames(&pending);
        debug_assert_eq!(self.active_coroutine_frames.len(), pending_slot);
        self.mark_control_memory_dirty();
        // A collection inside the driver kept coroutine indices stable. Once
        // the last transfer scope closes, release any dead registry entries.
        if self.guest_transactions.is_empty() {
            self.prune_unreachable_coroutines_if_idle();
        }
    }

    fn drive_bytecode_calls(
        &mut self,
        mut flow: VmFlowResult<ReturnValues>,
        pending_slot: usize,
        saved: &mut SavedNativeCalls,
        fuel: &mut Execution<'_>,
    ) -> Result<DriverExit> {
        loop {
            match flow {
                Ok(VmFlow::Call(request)) => {
                    let DeferredBytecodeCall {
                        callee,
                        args,
                        depth,
                        call_site,
                        fallback_program,
                        callers,
                    } = request;
                    if self.active_coroutine_frames[pending_slot]
                        .try_reserve(callers.len())
                        .is_err()
                    {
                        self.release_require_frames(&callers);
                        return Err(Error::new(ErrorKind::OutOfMemory).without_source_location());
                    }
                    for frame in callers.into_iter().rev() {
                        saved.push(&frame);
                        self.active_coroutine_frames[pending_slot].push(frame);
                    }
                    self.mark_control_memory_dirty();
                    if matches!(
                        callee
                            .as_function()
                            .and_then(|handle| self.heap.function_kind(handle)),
                        Some(FunctionKind::Host)
                    ) {
                        return Ok(DriverExit::Host(DeferredBytecodeCall {
                            callee,
                            args,
                            depth,
                            call_site,
                            fallback_program,
                            callers: Vec::new(),
                        }));
                    }
                    let dispatch = saved.run(self, |vm| {
                        vm.enter_deferred_bytecode_call(
                            fallback_program,
                            callee,
                            args,
                            depth,
                            call_site,
                            fuel,
                        )
                    });
                    flow = match dispatch {
                        Ok(TransferredCall::Flow(flow)) => Ok(flow),
                        Ok(TransferredCall::Coroutine(request)) => {
                            return Ok(DriverExit::Coroutine(request));
                        }
                        Err(error) => Err(error),
                    };
                }
                Ok(VmFlow::Return(results)) => {
                    let Some(frame) = self.active_coroutine_frames[pending_slot].pop() else {
                        return Ok(DriverExit::Complete(VmFlow::Return(results)));
                    };
                    saved.pop(&frame);
                    self.mark_control_memory_dirty();
                    flow = saved.run(self, |vm| match frame {
                        CoroutineFrame::Bytecode(frame) => {
                            // Only a bytecode continuation owns a saved call header.
                            vm.call_stack.pop();
                            vm.resume_deferred_bytecode_frame(
                                frame.into_inner(),
                                results.into_vec(),
                                None,
                                fuel,
                            )
                        }
                        CoroutineFrame::Native(frame) => vm.complete_native_frame(frame, results),
                        CoroutineFrame::Require(frame) => vm
                            .finish_required_module(frame, results.into_vec())
                            .map(|results| VmFlow::Return(results.into())),
                        CoroutineFrame::PCall { .. } | CoroutineFrame::XPCall(_) => {
                            let mut protected = Vec::new();
                            protected
                                .try_reserve_exact(results.len() + 1)
                                .map_err(|_| {
                                    Error::new(ErrorKind::OutOfMemory).without_source_location()
                                })?;
                            protected.push(Value::boolean(true));
                            protected.extend(results);
                            Ok(VmFlow::Return(protected.into()))
                        }
                    });
                }
                Ok(VmFlow::Yield(mut suspension)) => {
                    if let Some(boundary) = self.active_coroutine_frames[pending_slot]
                        .iter()
                        .rposition(|frame| matches!(frame, CoroutineFrame::Native(_)))
                    {
                        self.release_require_frames(&suspension.frames);
                        let CoroutineFrame::Native(frame) =
                            &self.active_coroutine_frames[pending_slot][boundary]
                        else {
                            unreachable!("native boundary index")
                        };
                        let callback_stack_base = frame.frame().callback_stack_base;
                        while self.active_coroutine_frames[pending_slot].len() > boundary {
                            let frame = self.active_coroutine_frames[pending_slot]
                                .pop()
                                .expect("native boundary exists");
                            saved.pop(&frame);
                            if let CoroutineFrame::Require(frame) = frame {
                                self.release_module_load(&frame);
                            }
                        }
                        self.call_stack.truncate(callback_stack_base);
                        self.mark_control_memory_dirty();
                        flow = Err(non_yieldable_boundary_error());
                        continue;
                    }
                    let pending = &mut self.active_coroutine_frames[pending_slot];
                    if suspension.frames.try_reserve(pending.len()).is_err() {
                        self.release_require_frames(&suspension.frames);
                        return Err(Error::new(ErrorKind::OutOfMemory).without_source_location());
                    }
                    while let Some(mut frame) = pending.pop() {
                        // A real suspension discards the active call headers.
                        // The receiving coroutine restores headers and rebases each handler;
                        // its saved protection starts with a fresh native call depth.
                        match &mut frame {
                            CoroutineFrame::PCall { native } => *native = false,
                            CoroutineFrame::XPCall(frame) => {
                                frame.traceback_base = 0;
                                frame.native = false;
                            }
                            _ => {}
                        }
                        suspension.frames.push(frame);
                    }
                    return Ok(DriverExit::Complete(VmFlow::Yield(suspension)));
                }
                Err(error) => {
                    if error_is_uncatchable(&error, fuel) {
                        return Err(self.attach_saved_caller_error(pending_slot, error));
                    }
                    let Some(frame) = self.active_coroutine_frames[pending_slot].pop() else {
                        return Err(error);
                    };
                    saved.pop(&frame);
                    self.mark_control_memory_dirty();
                    flow = saved.run(self, |vm| match frame {
                        CoroutineFrame::Bytecode(frame) => {
                            vm.call_stack.pop();
                            vm.resume_deferred_bytecode_frame(
                                frame.into_inner(),
                                Vec::new(),
                                Some(error),
                                fuel,
                            )
                        }
                        CoroutineFrame::Native(_) => Err(error),
                        CoroutineFrame::Require(frame) => {
                            vm.release_module_load(&frame);
                            Err(error)
                        }
                        CoroutineFrame::PCall { .. } => {
                            vm.last_error_traceback = None;
                            vm.mark_control_memory_dirty();
                            let error = vm.error_object(error);
                            Ok(VmFlow::Return(vec![Value::boolean(false), error].into()))
                        }
                        CoroutineFrame::XPCall(frame) => vm
                            .resume_xpcall_error_handler(frame, error, fuel)
                            .map(|results| VmFlow::Return(results.into())),
                    });
                }
            }
        }
    }

    /// Uncatchable errors bypass ordinary continuation resumption, but they
    /// still belong to the bytecode instruction that transferred into the
    /// native or host call. Recover that instruction before discarding the
    /// saved caller; otherwise fuel/OOM diagnostics lose their PC and source.
    fn attach_saved_caller_error(&self, pending_slot: usize, error: Error) -> Error {
        if error
            .diagnostic
            .as_ref()
            .is_some_and(|diagnostic| diagnostic.trace_captured)
            || (error.pc.is_some() && !error_is_out_of_memory(&error))
            || (error.location_suppressed && !error_is_out_of_memory(&error))
        {
            return error;
        }
        let Some(frame) = self.active_coroutine_frames[pending_slot]
            .iter()
            .rev()
            .find_map(|frame| match frame {
                CoroutineFrame::Bytecode(frame) => Some(frame),
                _ => None,
            })
        else {
            return error;
        };
        let Some(loaded) = self.dynamic_programs.get(frame.program_id) else {
            return error;
        };
        let function = match frame.prototype {
            Some(index) => loaded.program.functions.get(index as usize),
            None => Some(&loaded.program.main),
        };
        let Some(function) = function else {
            return error;
        };
        let error_pc = match &frame.continuation {
            BytecodeContinuation::IteratorStep { error_pc, .. } => *error_pc,
            _ => frame.pc.saturating_sub(1),
        };
        let error = if error.location_suppressed {
            error
        } else {
            attach_instruction_source(&loaded.program, function, error_pc, error)
        };
        self.capture_host_diagnostic(
            error,
            Some(frame.program_id),
            &loaded.program,
            function,
            Some(error_pc),
        )
    }

    // Deliberately outside drive_bytecode_calls: saved-frame/resume locals must
    // leave the Rust stack before a synchronous host operation can re-enter.
    fn dispatch_transferred_host(
        &mut self,
        request: DeferredBytecodeCall,
        fuel: &mut Execution<'_>,
    ) -> VmFlowResult<ReturnValues> {
        self.check_recursion_depth(request.depth)?;
        self.mutate_last_call_stack_frame(|frame| {
            extend_heap_backed_roots(&mut frame.stackless_roots, &[request.callee]);
            extend_heap_backed_roots(&mut frame.stackless_roots, &request.args);
        });
        self.admit_transferred_target(request.fallback_program, request.callee, &request.args)?;
        let program = self.dynamic_program(request.fallback_program)?;
        let handle = request
            .callee
            .as_function()
            .ok_or_else(|| invalid_deferred_call("host target is not a function"))?;
        self.dispatch_host_function(
            &program,
            handle,
            &request.args,
            request.depth,
            request.call_site,
            fuel,
        )
    }

    fn admit_transferred_target(
        &mut self,
        program_id: u32,
        callee: Value,
        args: &[Value],
    ) -> Result<()> {
        // Saved caller storage must be admitted before Host or Native effects.
        // A temporary preflight header keeps the fallback program and raw target
        // alive even when a low-level request has no ordinary bytecode caller.
        let mut roots = try_copy_vec(args)?;
        roots
            .try_reserve(1)
            .map_err(|_| Error::new(ErrorKind::OutOfMemory).without_source_location())?;
        roots.push(callee);
        self.call_stack
            .try_reserve(1)
            .map_err(|_| Error::new(ErrorKind::OutOfMemory).without_source_location())?;
        let environment = self.current_environment()?;
        self.call_stack.push(CallStackFrame {
            thread_stack_top: self.current_thread_stack_top(),
            instruction: None,
            program: Some(program_id),
            function: None,
            debug_name: None,
            environment,
            thread_environment: self.current_thread_environment(),
            module_cohort: self.current_module_cohort(),
            call_site: None,
            roots,
            stackless_roots: Vec::new(),
            stackless_debug_frames: Vec::new(),
        });
        self.mark_control_memory_dirty();
        let admitted =
            self.ensure_memory_growth(args.len().saturating_mul(size_of::<Value>()), &[]);
        self.call_stack.pop();
        self.mark_control_memory_dirty();
        admitted
    }

    pub(super) fn retain_dynamic_program_ref_with_roots(
        &mut self,
        program: &Program,
        roots: Vec<Value>,
        frames: Vec<CoroutineFrame>,
    ) -> Result<u32> {
        // Program admission can collect. Keep uninstalled call targets, results,
        // and native completion metadata visible until retention finishes.
        self.call_stack
            .try_reserve(1)
            .map_err(|_| Error::new(ErrorKind::OutOfMemory).without_source_location())?;
        // The second reservation can fail after call-stack capacity grew.
        self.mark_control_memory_dirty();
        self.active_coroutine_frames
            .try_reserve(1)
            .map_err(|_| Error::new(ErrorKind::OutOfMemory).without_source_location())?;
        let environment = self.current_environment()?;
        self.call_stack.push(CallStackFrame {
            thread_stack_top: self.current_thread_stack_top(),
            instruction: None,
            program: None,
            function: None,
            debug_name: None,
            environment,
            thread_environment: self.current_thread_environment(),
            module_cohort: self.current_module_cohort(),
            call_site: None,
            roots,
            stackless_roots: Vec::new(),
            stackless_debug_frames: Vec::new(),
        });
        self.active_coroutine_frames.push(frames);
        self.mark_control_memory_dirty();
        let retained = self.retain_dynamic_program_ref(program);
        self.active_coroutine_frames.pop();
        self.call_stack.pop();
        self.mark_control_memory_dirty();
        if self.guest_transactions.is_empty() {
            self.prune_unreachable_coroutines_if_idle();
        }
        retained
    }

    /// Release the bytecode caller before entering a host or native target.
    /// The driver dispatches an already-transferred target directly, so this
    /// internal transfer cannot repeatedly defer the same invocation.
    pub(super) fn defer_non_bytecode_call(
        &mut self,
        program: &Program,
        callee: Value,
        args: &[Value],
        depth: usize,
        call_site: Option<ErrorLocation>,
    ) -> VmFlowResult<ReturnValues> {
        let args = try_copy_vec(args)?;
        // Reuse the exact current program only when its owned artifact is the
        // supplied source. Raw lower-engine callers can supply another Program.
        let program_id = self
            .call_stack
            .last()
            .and_then(|frame| frame.program)
            .filter(|id| {
                self.dynamic_programs
                    .get(*id)
                    .is_some_and(|loaded| std::ptr::eq(program, loaded.program.as_ref()))
            });
        let fallback_program = match program_id {
            Some(id) => id,
            None => {
                let mut roots = Vec::new();
                roots
                    .try_reserve_exact(args.len() + 1)
                    .map_err(|_| Error::new(ErrorKind::OutOfMemory).without_source_location())?;
                roots.push(callee);
                roots.extend_from_slice(&args);
                self.retain_dynamic_program_ref_with_roots(program, roots, Vec::new())?
            }
        };
        Ok(VmFlow::Call(DeferredBytecodeCall {
            callee,
            args,
            depth,
            call_site,
            fallback_program,
            callers: Vec::new(),
        }))
    }

    fn enter_deferred_bytecode_call(
        &mut self,
        fallback_program: u32,
        mut callee: Value,
        mut args: Vec<Value>,
        mut depth: usize,
        mut call_site: Option<ErrorLocation>,
        fuel: &mut Execution<'_>,
    ) -> Result<TransferredCall> {
        // Resolve one callable receiver without re-entering the native stack.
        // Like Luau 0.709 luaV_tryfuncTM, __call itself must be a function.
        self.check_recursion_depth(depth)?;
        let handle = if let Some(handle) = callee.as_function() {
            handle
        } else {
            let method = if matches!(callee.kind(), ValueKind::Table | ValueKind::Userdata) {
                self.metamethod_for_value(callee, "__call")?
            } else {
                None
            };
            let Some((method, handle)) =
                method.and_then(|value| value.as_function().map(|handle| (value, handle)))
            else {
                let program = self.dynamic_program(fallback_program)?;
                return self
                    .call_value_with_site_resumable(&program, callee, &args, depth, call_site, fuel)
                    .map(TransferredCall::Flow);
            };
            args.try_reserve(1)
                .map_err(|_| Error::new(ErrorKind::OutOfMemory).without_source_location())?;
            args.insert(0, callee);
            callee = method;
            depth = depth.saturating_add(1);
            call_site = None;
            handle
        };
        self.mutate_last_call_stack_frame(|frame| {
            extend_heap_backed_roots(&mut frame.stackless_roots, &[callee]);
            extend_heap_backed_roots(&mut frame.stackless_roots, &args);
        });
        let (kind, data) = self
            .heap
            .function_dispatch_data(handle)
            .ok_or_else(|| invalid_deferred_call("bytecode function handle is missing"))?;
        let (program_id, prototype) = match kind {
            FunctionKind::Bytecode { program, prototype } => {
                (program.unwrap_or(fallback_program), Some(prototype))
            }
            FunctionKind::DynamicMain { program } => (program, None),
            FunctionKind::Host => {
                return Ok(TransferredCall::Flow(VmFlow::Call(DeferredBytecodeCall {
                    callee,
                    args,
                    depth,
                    call_site,
                    fallback_program,
                    callers: Vec::new(),
                })));
            }
            _ => {
                self.check_recursion_depth(depth)?;
                self.admit_transferred_target(fallback_program, callee, &args)?;
                let program = self.dynamic_program(fallback_program)?;
                if let FunctionKind::Native(native) = kind {
                    if let Some((index, style)) = self.deferred_coroutine_call(native, &args) {
                        let extra_fuel = self.native_extra_fuel_cost(handle, native, &args);
                        charge_fuel(&mut fuel.state.fuel, fuel.state.fuel_limit, extra_fuel)?;
                        return Ok(TransferredCall::Coroutine(CoroutineRequest {
                            index,
                            style,
                            program,
                            args,
                            depth,
                        }));
                    }
                }
                return self
                    .dispatch_function_kind_with_site_resumable(
                        &program, callee, handle, kind, data, &args, depth, call_site, fuel,
                    )
                    .map(TransferredCall::Flow);
            }
        };
        let program = self.dynamic_program(program_id)?;
        let function = match prototype {
            Some(index) => program
                .functions
                .get(index as usize)
                .ok_or_else(|| invalid_deferred_call("bytecode function prototype is missing"))?,
            None => &program.main,
        };
        let (captures, environment, module_cohort) =
            data.ok_or_else(|| invalid_deferred_call("bytecode function call data is missing"))?;
        let thread_environment = if self.call_stack.is_empty() && self.running_coroutines.is_empty()
        {
            environment
        } else {
            self.current_thread_environment()
        };
        self.run_function_step(
            &program,
            Some(program_id),
            function,
            &args,
            FunctionCallContext {
                current_function: Some(callee),
                captures: &captures,
                depth: depth + 1,
                environment,
                thread_environment,
                module_cohort,
                call_site,
                prototype,
                #[cfg(feature = "aot")]
                runtime_generated: false,
            },
            None,
            fuel,
        )
        .map(TransferredCall::Flow)
        .map_err(|error| attach_existing_instruction_source(&program, function, error))
    }

    fn deferred_coroutine_call(
        &self,
        native: NativeFunction,
        args: &[Value],
    ) -> Option<(usize, CoroutineCallStyle)> {
        let style = match native {
            NativeFunction::CoroutineResume => CoroutineCallStyle::Resume,
            NativeFunction::CoroutineWrappedCall => CoroutineCallStyle::Wrap,
            _ => return None,
        };
        let index = self.coroutine_for_handle(args.first()?.as_userdata()?)?;
        let state = &self.coroutines[index];
        if (state.initialized && state.frames.is_empty())
            || state.dead
            || (matches!(style, CoroutineCallStyle::Resume)
                && self.running_coroutines.contains(&index))
            || self.conformance_native_call_depth() >= LUAU_NATIVE_CALL_LIMIT
        {
            // Immediate return/error conditions preserve their existing path.
            // A coroutine with executable work enters the iterative driver.
            return None;
        }
        Some((index, style))
    }

    fn resume_deferred_bytecode_frame(
        &mut self,
        frame: SuspendedBytecodeFrame,
        results: Vec<Value>,
        error: Option<Error>,
        fuel: &mut Execution<'_>,
    ) -> VmFlowResult<ReturnValues> {
        let program = self.dynamic_program(frame.program_id)?;
        let function = match frame.prototype {
            Some(index) => program
                .functions
                .get(index as usize)
                .ok_or_else(|| invalid_deferred_call("saved caller prototype is missing"))?,
            None => &program.main,
        };
        self.run_function_step(
            &program,
            Some(frame.program_id),
            function,
            &[],
            FunctionCallContext {
                current_function: frame.current_function,
                captures: &frame.captures,
                depth: frame.depth,
                environment: frame.environment,
                thread_environment: frame.thread_environment,
                module_cohort: frame.module_cohort,
                call_site: frame.call_site,
                prototype: frame.prototype,
                #[cfg(feature = "aot")]
                runtime_generated: frame.runtime_generated,
            },
            Some(ResumedFunctionState {
                thread_stack_top: frame.thread_stack_top,
                pc: frame.pc,
                registers: frame.registers,
                register_cells: frame.register_cells,
                varargs: frame.varargs,
                pending_return_prefixes: frame.pending_return_prefixes,
                continuation: frame.continuation,
                resume_results: results,
                resume_error: error,
                stackless_self_calls: frame.stackless_self_calls,
            }),
            fuel,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn defer_bytecode_frame(
        &mut self,
        program: &Program,
        program_id: Option<u32>,
        context: &FunctionCallContext<'_>,
        pc: usize,
        registers: RegisterValues,
        register_cells: RegisterCells,
        varargs: Vec<Value>,
        pending_return_prefixes: Vec<Value>,
        continuation: BytecodeContinuation,
        stackless_self_calls: Vec<StacklessSelfCallFrame>,
        mut request: DeferredBytecodeCall,
    ) -> VmFlowResult<ReturnValues> {
        self.mutate_last_call_stack_frame(|frame| {
            extend_heap_backed_roots(&mut frame.stackless_roots, &[request.callee]);
            extend_heap_backed_roots(&mut frame.stackless_roots, &request.args);
            extend_bytecode_continuation_heap_roots(&mut frame.stackless_roots, &continuation);
        });
        let program_id = match program_id {
            Some(id) => id,
            None => match self.retain_dynamic_program_ref(program) {
                Ok(id) => id,
                Err(error) => {
                    self.release_require_frames(&request.callers);
                    return Err(error);
                }
            },
        };
        // Internal transfers save exactly the same complete caller state as a
        // genuine guest yield, but the dispatcher consumes them immediately.
        let saved = self.suspend_bytecode_frame(
            Some(program_id),
            context,
            pc,
            registers,
            register_cells,
            varargs,
            pending_return_prefixes,
            continuation,
            stackless_self_calls,
            CoroutineYield {
                yielded: Vec::new(),
                frames: std::mem::take(&mut request.callers),
            },
        )?;
        let VmFlow::Yield(saved) = saved else {
            return Err(invalid_deferred_call(
                "saving a caller did not produce frames",
            ));
        };
        request.callers = saved.frames;
        Ok(VmFlow::Call(request))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn defer_expanded_bytecode_call(
        &mut self,
        program: &Program,
        program_id: Option<u32>,
        context: &FunctionCallContext<'_>,
        pc: usize,
        mut registers: RegisterValues,
        register_cells: RegisterCells,
        varargs: Vec<Value>,
        pending_return_prefixes: Vec<Value>,
        state: ExpandedCallState,
        stackless_self_calls: Vec<StacklessSelfCallFrame>,
        callee: Value,
        args: Vec<Value>,
    ) -> VmFlowResult<ReturnValues> {
        // Retaining a hand-built program can collect. Keep the fresh selected
        // callee, arguments, and intermediate chain results rooted first.
        self.mutate_last_call_stack_frame(|frame| {
            extend_heap_backed_roots(&mut frame.stackless_roots, &[callee]);
            extend_heap_backed_roots(&mut frame.stackless_roots, &args);
            state.heap_roots(&mut frame.stackless_roots);
        });
        let program_id = match program_id {
            Some(id) => id,
            None => self.retain_dynamic_program_ref(program)?,
        };
        self.sync_register_cells(&mut registers, &register_cells)?;
        let depth = state.depth;
        let call_site = state.call_site.clone();
        let caller = SuspendedBytecodeFrameStorage::try_new(SuspendedBytecodeFrame {
            thread_stack_top: self.current_thread_stack_top(),
            program_id,
            prototype: context.prototype,
            #[cfg(feature = "aot")]
            runtime_generated: context.runtime_generated,
            current_function: context.current_function,
            captures: try_copy_vec(context.captures)?,
            depth: context.depth,
            environment: context.environment,
            thread_environment: self.current_thread_environment(),
            module_cohort: context.module_cohort,
            call_site: context.call_site.clone(),
            pc,
            registers,
            register_cells,
            varargs,
            pending_return_prefixes,
            continuation: BytecodeContinuation::ExpandedCalls(state),
            stackless_self_calls,
        })?;
        let mut callers = Vec::new();
        callers
            .try_reserve_exact(1)
            .map_err(|_| Error::new(ErrorKind::OutOfMemory).without_source_location())?;
        callers.push(CoroutineFrame::Bytecode(caller));
        Ok(VmFlow::Call(DeferredBytecodeCall {
            callee,
            args,
            depth,
            call_site,
            fallback_program: program_id,
            callers,
        }))
    }
}

fn invalid_deferred_call(reason: &'static str) -> Error {
    Error::new(ErrorKind::InvalidProgram { reason })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_xpcall_roots_its_uninstalled_target_and_arguments_during_retention() {
        let mut vm = Vm::new(Profile::ReproducibleStandard);
        let mut function = Function::new(vec![Instruction::new(Opcode::Return, 0, 1, 0)], 1);
        function.parameter_count = 1;
        let program = Program::new(function, Vec::new());
        let program_id = vm.retain_dynamic_program_ref(&program).unwrap();
        let handle = vm
            .heap
            .alloc_dynamic_main_function_in_cohort(program_id, vm.globals, 0)
            .unwrap();
        let argument = vm.empty_table();
        let handler = vm.get_global_value("tostring").unwrap();
        let quota = vm.current_live_bytes() + 16 * 1024;
        let garbage = vm.heap.alloc_buffer(vec![0; 32 * 1024]).unwrap();
        vm.settings.memory_limit_bytes = Some(quota);
        let mut state = vm.begin_execution();
        let mut hosts = RejectHostDispatcher;
        let mut execution = Execution {
            state: &mut state,
            hosts: &mut hosts,
        };
        let flow = vm.native_xpcall_resumable(
            &program,
            &[Value::function(handle), handler, argument],
            0,
            None,
            &mut execution,
        );
        assert!(
            !vm.heap.has_buffer(garbage),
            "retention must collect the unrooted garbage"
        );
        let flow = vm
            .drive_deferred_bytecode_flow(flow.map(into_return_values_flow), 0, &mut execution)
            .unwrap();
        let VmFlow::Return(results) = flow else {
            panic!("protected bytecode target should complete");
        };
        assert_eq!(results[0].as_bool(), Some(true));
        assert_eq!(results[1].as_table(), argument.as_table());
        assert!(vm.heap.has_table(argument.as_table().unwrap()));
        assert!(vm.heap.function_kind(handle).is_some());
        assert!(vm.call_stack.is_empty());
        assert!(vm.active_coroutine_frames.is_empty());
    }

    #[test]
    fn failed_rooted_retention_restores_its_temporary_control_scopes() {
        let mut vm = Vm::new(Profile::ReproducibleStandard);
        let value = vm.empty_table();
        let program = Program::new(
            Function::new(vec![Instruction::new(Opcode::Return, 0, 0, 0)], 1),
            Vec::new(),
        );
        vm.settings.memory_limit_bytes = Some(0);
        assert!(matches!(
            vm.retain_dynamic_program_ref_with_roots(
                &program,
                vec![value],
                vec![CoroutineFrame::PCall { native: false }]
            )
            .unwrap_err()
            .kind,
            ErrorKind::OutOfMemory,
        ));
        assert!(vm.heap.has_table(value.as_table().unwrap()));
        assert!(vm.call_stack.is_empty());
        assert!(vm.active_coroutine_frames.is_empty());
    }
}
