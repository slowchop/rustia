//! Scalar edit admission shared by native code generation and browser Wasm.
use rustia_parser::{parse_source_bytes, BinaryOp, Expr, Stmt};

fn returned(statements: &[Stmt]) -> Option<&Expr> {
    match statements {
        [Stmt::Return {
            value: Some(value),
            extra_values,
            ..
        }] if extra_values.is_empty() => Some(value),
        _ => None,
    }
}

pub(crate) fn multiplier(source: &[u8]) -> Option<f64> {
    let chunk = parse_source_bytes(source).ok()?;
    let Expr::Function {
        params,
        body,
        attributes,
        is_vararg: false,
        ..
    } = returned(&chunk.statements)?
    else {
        return None;
    };
    let [arg] = params.as_ref() else {
        return None;
    };
    let Expr::Binary {
        op: BinaryOp::Mul,
        lhs,
        rhs,
        ..
    } = returned(body)?
    else {
        return None;
    };
    match (&**lhs, &**rhs) {
        (Expr::Name(name, _), Expr::Number(n, _)) if name == &arg.name && attributes.is_empty() => {
            Some(*n)
        }
        _ => None,
    }
}
