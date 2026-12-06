//! One owner for finalized desktop machine code and its private ABI.
use cranelift_codegen::ir::{types, AbiParam, InstBuilder};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Switch};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, Linkage, Module};
use std::{
    fmt,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

/// Compilation outcome for the desktop backend.
#[derive(Debug)]
pub enum CompileError {
    /// Execute this source through the interpreter.
    Unsupported,
    /// The lowered body exceeded the per-body instruction limit.
    BodyInstructionLimit { instructions: usize, limit: usize },
    /// No lowering is available for this instruction and operand form.
    UnsupportedInstruction {
        pc: usize,
        opcode: rustia_vm::Opcode,
    },
    /// Native code generation or executable memory setup failed.
    Backend(String),
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("source is outside the desktop compiler subset"),
            Self::BodyInstructionLimit {
                instructions,
                limit,
            } => {
                write!(
                    f,
                    "body has {instructions} bytecode instructions, limit is {limit}"
                )
            }
            Self::UnsupportedInstruction { pc, opcode } => {
                write!(f, "unsupported bytecode instruction {opcode:?} at PC {pc}")
            }
            Self::Backend(error) => f.write_str(error),
        }
    }
}

impl std::error::Error for CompileError {}

fn backend(error: impl fmt::Display) -> CompileError {
    CompileError::Backend(error.to_string())
}

pub(crate) struct CodeBudget {
    used: AtomicUsize,
    limit: usize,
}

impl CodeBudget {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            used: AtomicUsize::new(0),
            limit,
        }
    }

    pub(crate) fn used(&self) -> usize {
        self.used.load(Ordering::Acquire)
    }
}

struct CodeCharge {
    budget: Arc<CodeBudget>,
    bytes: usize,
}

impl CodeCharge {
    fn reserve(budget: Arc<CodeBudget>, bytes: usize) -> Result<Self, CompileError> {
        let page = region::page::size();
        let bytes = bytes
            .checked_add(page - 1)
            .map(|size| size / page * page)
            .ok_or_else(|| backend("JIT allocation size overflow"))?;
        budget
            .used
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes).filter(|&next| next <= budget.limit)
            })
            .map_err(|_| backend("player JIT code budget exhausted"))?;
        Ok(Self { budget, bytes })
    }
}

impl Drop for CodeCharge {
    fn drop(&mut self) {
        self.budget.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

// The mutex supplies Sync for the Cranelift owner. The finalized module is
// never accessed or mutated by calling threads.
struct CodeOwner {
    module: std::sync::Mutex<Option<JITModule>>,
    charge: Option<CodeCharge>,
    #[cfg(test)]
    releases: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>,
}

impl Drop for CodeOwner {
    fn drop(&mut self) {
        if let Some(module) = self.module.get_mut().unwrap().take() {
            // SAFETY: no callable exposes its entry independently of the owner.
            // On construction failure no entry was published.
            unsafe { module.free_memory() };
            #[cfg(test)]
            if let Some(releases) = &self.releases {
                releases.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }
}

/// Owns a single finalized executable scalar body and its allocation.
pub struct NativeScalar {
    entry: extern "C" fn(f64) -> f64,
    _memory: CodeOwner,
}

impl NativeScalar {
    /// Run the compiled body using the VM's scalar NaN representation.
    pub fn call(&self, x: f64) -> f64 {
        let value = (self.entry)(x);
        if value.is_nan() {
            f64::from_bits(0x7ff8000000000000)
        } else {
            value
        }
    }
}

pub(crate) fn compile_scalar(
    n: f64,
    budget: Arc<CodeBudget>,
) -> Result<NativeScalar, CompileError> {
    let (memory, address) = finalize(budget, |ctx, module| {
        ctx.func.signature.params.push(AbiParam::new(types::F64));
        ctx.func.signature.returns.push(AbiParam::new(types::F64));
        let mut fctx = FunctionBuilderContext::new();
        let mut b = FunctionBuilder::new(&mut ctx.func, &mut fctx);
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let x = b.block_params(entry)[0];
        let k = b.ins().f64const(n);
        let product = b.ins().fmul(x, k);
        b.ins().return_(&[product]);
        b.seal_all_blocks();
        b.finalize(module.target_config());
    })?;
    // SAFETY: `finalize` emitted the host C ABI with exactly (f64) -> f64.
    // The entry stays private and the allocation lives with it.
    let entry = unsafe { std::mem::transmute::<*const u8, extern "C" fn(f64) -> f64>(address) };
    Ok(NativeScalar {
        entry,
        _memory: memory,
    })
}

fn finalize(
    budget: Arc<CodeBudget>,
    emit: impl FnOnce(&mut cranelift_codegen::Context, &JITModule),
) -> Result<(CodeOwner, *const u8), CompileError> {
    let builder = JITBuilder::new(default_libcall_names()).map_err(backend)?;
    let mut owner = CodeOwner {
        module: std::sync::Mutex::new(Some(JITModule::new(builder))),
        charge: None,
        #[cfg(test)]
        releases: None,
    };
    let module = owner.module.get_mut().unwrap().as_mut().unwrap();
    let mut ctx = module.make_context();
    emit(&mut ctx, module);
    let id = module
        .declare_function("body", Linkage::Local, &ctx.func.signature)
        .map_err(backend)?;
    // Compile to ordinary bytes first. These closed bodies have no external
    // relocations and define_function_bytes allocates one executable blob in
    // the pinned system provider, rounded up to the platform page size.
    let code = ctx
        .compile(module.isa(), &mut Default::default())
        .map_err(|error| backend(format!("{error:?}")))?;
    let alignment = u64::from(code.buffer.alignment)
        .max(module.isa().function_alignment().minimum as u64)
        .max(module.isa().symbol_alignment());
    if code.code_buffer().is_empty()
        || !code.buffer.relocs().is_empty()
        || alignment > region::page::size() as u64
    {
        return Err(CompileError::Unsupported);
    }
    owner.charge = Some(CodeCharge::reserve(budget, code.code_buffer().len())?);
    module
        .define_function_bytes(id, alignment, code.code_buffer(), &[])
        .map_err(backend)?;
    module.finalize_definitions().map_err(backend)?;
    let address = module.get_finalized_function(id);
    Ok((owner, address))
}

#[repr(u64)]
pub(crate) enum StepControl {
    Stop,
    Next,
    Branch,
}

pub(crate) struct ContinuationInstruction {
    pub encoded: u64,
    pub branch_target: Option<usize>,
}

struct ContinuationState<'a> {
    step: &'a mut dyn FnMut(u64, u64) -> StepControl,
    panic: Option<Box<dyn std::any::Any + Send>>,
}

type NativeStep = for<'a> extern "C" fn(&mut ContinuationState<'a>, u64, u64) -> u64;
type ContinuationEntry = for<'a> extern "C" fn(u64, &mut ContinuationState<'a>, NativeStep);

extern "C" fn run_step(state: &mut ContinuationState<'_>, pc: u64, instruction: u64) -> u64 {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        (state.step)(pc, instruction)
    })) {
        Ok(control) => control as u64,
        Err(payload) => {
            state.panic = Some(payload);
            StepControl::Stop as u64
        }
    }
}

pub(crate) struct NativeContinuation {
    entry: ContinuationEntry,
    _memory: CodeOwner,
}

impl NativeContinuation {
    pub(crate) fn call(&self, pc: usize, mut step: impl FnMut(u64, u64) -> StepControl) {
        let mut state = ContinuationState {
            step: &mut step,
            panic: None,
        };
        (self.entry)(pc as u64, &mut state, run_step);
        if let Some(payload) = state.panic {
            std::panic::resume_unwind(payload);
        }
    }
}

pub(crate) fn compile_continuation(
    instructions: &[ContinuationInstruction],
    budget: Arc<CodeBudget>,
) -> Result<NativeContinuation, CompileError> {
    if instructions.iter().any(|instruction| {
        instruction
            .branch_target
            .is_some_and(|pc| pc >= instructions.len())
    }) {
        return Err(CompileError::Unsupported);
    }
    let (memory, address) = finalize(budget, |ctx, module| {
        let pointer = module.target_config().pointer_type();
        ctx.func.signature.params.extend([
            AbiParam::new(types::I64),
            AbiParam::new(pointer),
            AbiParam::new(pointer),
        ]);
        let mut step = module.make_signature();
        step.params.extend([
            AbiParam::new(pointer),
            AbiParam::new(types::I64),
            AbiParam::new(types::I64),
        ]);
        step.returns.push(AbiParam::new(types::I64));
        let mut fctx = FunctionBuilderContext::new();
        let mut b = FunctionBuilder::new(&mut ctx.func, &mut fctx);
        let signature = b.import_signature(step);
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let pc = b.block_params(entry)[0];
        let state = b.block_params(entry)[1];
        let callback = b.block_params(entry)[2];
        let stop = b.create_block();
        let blocks: Vec<_> = instructions.iter().map(|_| b.create_block()).collect();
        let mut dispatch = Switch::new();
        for (index, &block) in blocks.iter().enumerate() {
            dispatch.set_entry(index as u128, block);
        }
        dispatch.emit(&mut b, pc, stop);
        for (index, (&block, instruction)) in blocks.iter().zip(instructions).enumerate() {
            b.switch_to_block(block);
            let pc = b.ins().iconst(types::I64, index as i64);
            let encoded = b.ins().iconst(types::I64, instruction.encoded as i64);
            let call = b
                .ins()
                .call_indirect(signature, callback, &[state, pc, encoded]);
            let control = b.inst_results(call)[0];
            let mut edges = Switch::new();
            if let Some(&next) = blocks.get(index + 1) {
                edges.set_entry(StepControl::Next as u128, next);
            }
            if let Some(target) = instruction.branch_target {
                let target = blocks[target];
                edges.set_entry(StepControl::Branch as u128, target);
            }
            edges.emit(&mut b, control, stop);
        }
        b.switch_to_block(stop);
        b.ins().return_(&[]);
        b.seal_all_blocks();
        b.finalize(module.target_config());
    })?;
    // SAFETY: the declaration matches ContinuationEntry in argument order,
    // widths and native calling convention. Generated code only forwards the
    // opaque state to the supplied NativeStep and never retains or dereferences
    // either pointer. run_step catches panics before returning across the ABI.
    let entry = unsafe { std::mem::transmute::<*const u8, ContinuationEntry>(address) };
    Ok(NativeContinuation {
        entry,
        _memory: memory,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Barrier,
    };

    #[test]
    fn continuation_stops_at_the_requested_boundary_and_does_not_unwind_through_code(
    ) -> Result<(), CompileError> {
        let instructions = [
            ContinuationInstruction {
                encoded: 111,
                branch_target: None,
            },
            ContinuationInstruction {
                encoded: 222,
                branch_target: None,
            },
            ContinuationInstruction {
                encoded: 333,
                branch_target: Some(0),
            },
        ];
        let code = compile_continuation(&instructions, Arc::new(CodeBudget::new(64 * 1024)))?;
        let mut steps = Vec::new();
        code.call(0, |pc, instruction| {
            steps.push((pc, instruction));
            if pc == 0 {
                StepControl::Next
            } else {
                StepControl::Stop
            }
        });
        assert_eq!(steps, [(0, 111), (1, 222)]);
        code.call(2, |pc, instruction| {
            steps.push((pc, instruction));
            if pc == 2 {
                StepControl::Branch
            } else {
                StepControl::Stop
            }
        });
        assert_eq!(steps, [(0, 111), (1, 222), (2, 333), (0, 111)]);
        code.call(3, |_, _| panic!("invalid PC entered the callback"));

        let panic = std::panic::catch_unwind(|| code.call(0, |_, _| panic!("step failed")))
            .expect_err("Rust must receive the original panic after native return");
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"step failed"));
        Ok(())
    }

    #[test]
    fn code_stays_live_until_dispatched_call_returns() -> Result<(), CompileError> {
        let releases = Arc::new(AtomicUsize::new(0));
        let mut scalar = compile(b"return function(x) return x * 2 end")?;
        scalar._memory.releases = Some(Arc::clone(&releases));
        let installed = Arc::new(scalar);

        let entered = Barrier::new(2);
        let resume = Barrier::new(2);
        let (output, before_call, after_call) = std::thread::scope(|scope| {
            let acquired = Arc::clone(&installed);
            let worker = scope.spawn(|| {
                let acquired = acquired;
                entered.wait();
                resume.wait();
                let output = acquired.call(10.);
                let after_call = releases.load(Ordering::SeqCst);
                (output, after_call)
            });
            entered.wait();
            drop(installed);
            let before_call = releases.load(Ordering::SeqCst);
            resume.wait();
            let (output, after_call) = worker.join().unwrap();
            (output, before_call, after_call)
        });
        assert_eq!(output, 20.);
        assert_eq!(before_call, 0);
        assert_eq!(after_call, 0);
        assert_eq!(releases.load(Ordering::SeqCst), 1);
        Ok(())
    }

    #[test]
    fn code_budget_is_reusable_after_last_owner_drops() -> Result<(), CompileError> {
        let budget = Arc::new(CodeBudget::new(region::page::size()));
        let body = compile_scalar(2., Arc::clone(&budget))?;
        assert!(matches!(
            compile_scalar(3., Arc::clone(&budget)),
            Err(CompileError::Backend(_))
        ));
        assert_eq!(body.call(10.), 20.);
        drop(body);
        assert_eq!(budget.used.load(Ordering::Acquire), 0);
        let next = compile_scalar(3., budget)?;
        assert_eq!(next.call(10.), 30.);
        Ok(())
    }

    #[test]
    fn unpublished_result_releases_code_once() -> Result<(), CompileError> {
        let releases = Arc::new(AtomicUsize::new(0));
        let mut scalar = compile(b"return function(x) return x * 2 end")?;
        scalar._memory.releases = Some(Arc::clone(&releases));
        assert_eq!(releases.load(Ordering::SeqCst), 0);
        drop(scalar);
        assert_eq!(releases.load(Ordering::SeqCst), 1);
        Ok(())
    }
}
