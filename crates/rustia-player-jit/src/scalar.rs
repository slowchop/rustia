//! Admission and lowering for a scalar arithmetic leaf.
use crate::native::{compile_scalar, CodeBudget};
use crate::{CompileError, NativeScalar};
use rustia_parser::{parse_source_bytes, BinaryOp, Expr, Stmt};
use std::sync::Arc;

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

pub(crate) fn multiplier(source: &[u8]) -> Result<f64, CompileError> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use rustia_vm::{vm::AotCallback, Profile, Value, Vm, VmSettings};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn reject_host(
        _: &mut Vm,
        _: &(dyn std::any::Any + Send + Sync),
        _: &[Value],
    ) -> rustia_vm::Result<Vec<Value>> {
        panic!("the arithmetic leaf called a host function");
    }

    #[test]
    fn compiled_scalar_matches_interpreted_limits_and_clock() {
        let source = b"return function(base) return base * 2 end";
        let chunk = parse_source_bytes(source).unwrap();
        let program = rustia_compiler::compile(&chunk).unwrap();
        let run = |compiled: bool, fuel: u64, gc_interval: u64| {
            let mut vm = Vm::with_settings(
                Profile::LuauCompat,
                VmSettings {
                    initial_fuel: Some(10_000_000),
                    memory_limit_bytes: Some(64 * 1024 * 1024),
                    deterministic_gc_interval: gc_interval.try_into().unwrap(),
                    ..VmSettings::default()
                },
            );
            let value = vm.run(&program).unwrap();
            let root = vm.retain_value(value).unwrap();
            let entries = Arc::new(AtomicUsize::new(0));
            if compiled {
                let code = compile(source).unwrap();
                let entries = Arc::clone(&entries);
                assert!(vm
                    .attach_aot_call(
                        &root,
                        AotCallback::LiveScalar(Arc::new(move |arg| {
                            entries.fetch_add(1, Ordering::Relaxed);
                            code.call(arg)
                        })),
                    )
                    .unwrap());
            }
            let clock = vm.executed_instructions();
            let mut execution = vm.begin_transactional_execution_with_fuel(Some(fuel));
            let outcome = vm.call_retained_function_in(
                value,
                &[Value::number(7.0)],
                &mut execution,
                &mut reject_host,
            );
            let outcome = outcome
                .map(|values| values[0].as_number().unwrap())
                .map_err(|error| (error.to_string(), error.pc, error.location));
            (
                outcome,
                execution.fuel_used(),
                vm.executed_instructions() - clock,
                entries.load(Ordering::Relaxed),
            )
        };

        let (value, needed, clock, _) = run(false, 100, 10_000);
        assert_eq!(value, Ok(14.0));
        assert_eq!(run(true, needed, 10_000), (value, needed, clock, 1));
        for budget in 0..needed {
            let expected = run(false, budget, 10_000);
            assert!(expected.0.is_err());
            assert_eq!(run(true, budget, 10_000), expected);
        }
        let expected = run(false, 100, 1);
        assert_eq!(run(true, 100, 1), expected);
    }
}
