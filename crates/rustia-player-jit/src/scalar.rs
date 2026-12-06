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
