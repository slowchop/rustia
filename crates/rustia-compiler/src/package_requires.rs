//! Discover direct relative imports throughout an ordinary Cargo chunk.
//! Once a lexical scope binds `require`, its descendants cannot reference the
//! global by that name. Indirect calls and host namespace requests stay dynamic.
use super::{literal_require, ModuleGraphError, UnresolvedRequire};
use rustia_parser::{AssignmentTarget, Expr, FunctionParam, Stmt, TableField};

pub(super) fn scan(module: &str, body: &[Stmt]) -> Result<Vec<UnresolvedRequire>> {
    let mut scan = Scan {
        module,
        imports: Vec::new(),
    };
    scan.block(body, true)?;
    Ok(scan.imports)
}

struct Scan<'a> {
    module: &'a str,
    imports: Vec<UnresolvedRequire>,
}

type Result<T> = std::result::Result<T, ModuleGraphError>;

impl Scan<'_> {
    // The repeat-until condition shares the locals of its body.
    fn block(&mut self, body: &[Stmt], top: bool) -> Result<bool> {
        for stmt in body {
            match stmt {
                Stmt::Local { bindings, init, .. } => {
                    for (i, expr) in init.iter().enumerate() {
                        let alias = if top {
                            bindings.get(i).map(|b| b.name.as_str())
                        } else {
                            None
                        };
                        self.expr(expr, alias)?;
                    }
                    if bindings.iter().any(|binding| binding.name == "require") {
                        return Ok(true);
                    }
                }
                Stmt::LocalFunction {
                    name, params, body, ..
                } => {
                    if name == "require" {
                        return Ok(true);
                    }
                    self.function(params, body)?;
                }
                Stmt::Function {
                    target,
                    params,
                    body,
                    ..
                } => {
                    self.target(target)?;
                    self.function(params, body)?;
                }
                Stmt::Assignment {
                    targets, values, ..
                } => {
                    for target in targets {
                        self.target(target)?;
                    }
                    self.exprs(values)?;
                }
                Stmt::If {
                    condition,
                    then_body,
                    else_body,
                    ..
                } => {
                    self.expr(condition, None)?;
                    self.block(then_body, false)?;
                    self.block(else_body, false)?;
                }
                Stmt::While {
                    condition, body, ..
                } => {
                    self.expr(condition, None)?;
                    self.block(body, false)?;
                }
                Stmt::ForNumeric {
                    variable,
                    start,
                    limit,
                    step,
                    body,
                    ..
                } => {
                    self.expr(start, None)?;
                    self.expr(limit, None)?;
                    if let Some(step) = step {
                        self.expr(step, None)?;
                    }
                    if variable != "require" {
                        self.block(body, false)?;
                    }
                }
                Stmt::ForGeneric {
                    variables,
                    iter,
                    body,
                    ..
                } => {
                    self.exprs(iter)?;
                    if !variables.iter().any(|b| b.name == "require") {
                        self.block(body, false)?;
                    }
                }
                Stmt::Repeat {
                    body, condition, ..
                } => {
                    if !self.block(body, false)? {
                        self.expr(condition, None)?;
                    }
                }
                Stmt::Do { body, .. } => {
                    self.block(body, false)?;
                }
                Stmt::Return {
                    value,
                    extra_values,
                    ..
                } => {
                    if let Some(value) = value {
                        self.expr(value, None)?;
                    }
                    self.exprs(extra_values)?;
                }
                Stmt::Expr { expr, .. } => self.expr(expr, None)?,
                Stmt::TypeAlias { .. }
                | Stmt::TypeFunction { .. }
                | Stmt::Break { .. }
                | Stmt::Continue { .. } => {}
            }
        }
        Ok(false)
    }

    fn function(&mut self, params: &[FunctionParam], body: &[Stmt]) -> Result<()> {
        if !params.iter().any(|p| p.name == "require") {
            self.block(body, false)?;
        }
        Ok(())
    }

    fn target(&mut self, target: &AssignmentTarget) -> Result<()> {
        match target {
            AssignmentTarget::Local { .. } => Ok(()),
            AssignmentTarget::Field { object, .. } => self.expr(object, None),
            AssignmentTarget::Index { object, index, .. } => {
                self.expr(object, None)?;
                self.expr(index, None)
            }
        }
    }

    fn exprs(&mut self, exprs: &[Expr]) -> Result<()> {
        for expr in exprs {
            self.expr(expr, None)?;
        }
        Ok(())
    }

    fn expr(&mut self, expr: &Expr, alias: Option<&str>) -> Result<()> {
        match expr {
            Expr::Call { callee, args, .. } => {
                if let Some((request, span)) = literal_require(self.module, expr, true)? {
                    if request.starts_with("./") || request.starts_with("../") {
                        self.imports.push(UnresolvedRequire {
                            alias: alias.map(str::to_owned),
                            request,
                            span,
                        });
                    }
                }
                self.expr(callee, None)?;
                self.exprs(args)?;
            }
            Expr::MethodCall { object, args, .. } => {
                self.expr(object, None)?;
                self.exprs(args)?;
            }
            Expr::Function { params, body, .. } => self.function(params, body)?,
            Expr::Table { fields, .. } => {
                for field in fields {
                    match field {
                        TableField::Array { value, .. } | TableField::Named { value, .. } => {
                            self.expr(value, None)?
                        }
                        TableField::Keyed { key, value, .. } => {
                            self.expr(key, None)?;
                            self.expr(value, None)?;
                        }
                    }
                }
            }
            Expr::Binary { lhs, rhs, .. }
            | Expr::Index {
                object: lhs,
                index: rhs,
                ..
            } => {
                self.expr(lhs, None)?;
                self.expr(rhs, None)?;
            }
            Expr::IfElse {
                condition,
                then_expr,
                else_expr,
                ..
            } => {
                self.expr(condition, None)?;
                self.expr(then_expr, None)?;
                self.expr(else_expr, None)?;
            }
            Expr::Paren { expr, .. }
            | Expr::TypeInstantiation { expr, .. }
            | Expr::Unary { expr, .. }
            | Expr::Field { object: expr, .. } => self.expr(expr, None)?,
            Expr::InterpolatedString { expressions, .. } => self.exprs(expressions)?,
            Expr::Name(..)
            | Expr::String(..)
            | Expr::Nil(..)
            | Expr::Number(..)
            | Expr::Bool(..)
            | Expr::Varargs(..) => {}
        }
        Ok(())
    }
}
