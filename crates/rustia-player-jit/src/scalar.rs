use cranelift_codegen::ir::{types, AbiParam, InstBuilder};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, Linkage, Module};
use rustia_parser::{parse_source_bytes, BinaryOp, Expr, Stmt};
use std::{
    fmt,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

/// Compilation outcome for the desktop scalar backend.
#[derive(Debug)]
pub enum CompileError {
    /// Execute this source through the interpreter.
    Unsupported,
    /// Native code generation or executable memory setup failed.
    Backend(String),
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("source is outside the scalar compiler subset"),
            Self::Backend(error) => f.write_str(error),
        }
    }
}

impl std::error::Error for CompileError {}

fn backend(error: impl fmt::Display) -> CompileError {
    CompileError::Backend(error.to_string())
}

fn returned(statements: &[Stmt]) -> Result<&Expr, CompileError> {
    match statements {
        [Stmt::Return {
            value: Some(value),
            extra_values,
            ..
        }] if extra_values.is_empty() => Ok(value),
        _ => Err(CompileError::Unsupported),
    }
}

fn multiplier(source: &[u8]) -> Result<f64, CompileError> {
    let chunk = parse_source_bytes(source).map_err(|_| CompileError::Unsupported)?;
    let Expr::Function {
        params,
        body,
        attributes,
        is_vararg: false,
        ..
    } = returned(&chunk.statements)?
    else {
        return Err(CompileError::Unsupported);
    };
    let [arg] = params.as_ref() else {
        return Err(CompileError::Unsupported);
    };
    let Expr::Binary {
        op: BinaryOp::Mul,
        lhs,
        rhs,
        ..
    } = returned(body)?
    else {
        return Err(CompileError::Unsupported);
    };
    match (&**lhs, &**rhs) {
        (Expr::Name(name, _), Expr::Number(n, _)) if name == &arg.name && attributes.is_empty() => {
            Ok(*n)
        }
        _ => Err(CompileError::Unsupported),
    }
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

/// Compile the supported scalar form from the exact published source bytes.
pub fn compile(source: &[u8]) -> Result<NativeScalar, CompileError> {
    compile_with_budget(source, Arc::new(CodeBudget::new(8 * 1024 * 1024)))
}

pub(crate) fn compile_with_budget(
    source: &[u8],
    budget: Arc<CodeBudget>,
) -> Result<NativeScalar, CompileError> {
    compile_scalar(multiplier(source)?, budget)
}

fn compile_scalar(n: f64, budget: Arc<CodeBudget>) -> Result<NativeScalar, CompileError> {
    let builder = JITBuilder::new(default_libcall_names()).map_err(backend)?;
    let mut owner = CodeOwner {
        module: std::sync::Mutex::new(Some(JITModule::new(builder))),
        charge: None,
        #[cfg(test)]
        releases: None,
    };
    let module = owner.module.get_mut().unwrap().as_mut().unwrap();
    let mut ctx = module.make_context();
    ctx.func.signature.params.push(AbiParam::new(types::F64));
    ctx.func.signature.returns.push(AbiParam::new(types::F64));
    let id = module
        .declare_function("damage", Linkage::Local, &ctx.func.signature)
        .map_err(backend)?;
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
    // Compile to ordinary bytes first. The closed scalar body has no external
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
    // SAFETY: the module was finalized for the current host and uses its
    // default native calling convention. We emit exactly (f64) -> f64 and
    // keep the entry private in the same value that owns the allocation.
    let entry = unsafe {
        std::mem::transmute::<*const u8, extern "C" fn(f64) -> f64>(
            module.get_finalized_function(id),
        )
    };
    Ok(NativeScalar {
        entry,
        _memory: owner,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Barrier,
    };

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
