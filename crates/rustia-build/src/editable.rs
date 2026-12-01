//! Validate the live bindings a V1 mount can replace without rebuilding module state.
use crate::manifest::Declaration;
use rustia_compiler::source_bundle::{
    literal_require_argument, resolve_relative_module, StaticModule,
};
use rustia_parser::{Expr, Stmt, TableField};
use rustia_vm::{Opcode, Program};
use std::collections::BTreeSet;

/// The returned entry callback is the last function literal evaluated by its main
/// program. Its actual upvalue names exclude unused or lexically shadowed aliases.
pub(super) fn active_imports(
    declaration: &Declaration,
    module: &StaticModule,
    statements: &[Stmt],
    program: &Program,
    candidates: &[(String, Vec<u8>)],
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let entry = module.name == declaration.entry;
    if !entry {
        if let Some(edge) = module
            .requires
            .iter()
            .find(|edge| declaration.moddable.contains(&edge.target))
        {
            return Err(format!("{} imports editable module {:?} outside the entry; bind this helper directly in entry {:?} or leave the helper closed to overrides", module.name, edge.target, declaration.entry));
        }
        return Ok(Vec::new());
    }
    let closure = program
        .main
        .code
        .iter()
        .rev()
        .find(|step| step.op == Opcode::LoadFunction)
        .and_then(|step| usize::try_from(step.aux).ok())
        .and_then(|index| program.functions.get(index))
        .ok_or("unable to identify the returned gameplay callback")?;
    let active = candidates
        .iter()
        .filter(|(alias, _)| closure.upvalue_names.contains(alias))
        .cloned()
        .collect::<Vec<_>>();
    if declaration.moddable.is_empty() {
        return Ok(active);
    }

    let mut editable_aliases = BTreeSet::new();
    for import in &module.requires {
        if declaration.moddable.contains(&import.target) {
            if let Some(alias) = &import.alias {
                if closure.upvalue_names.contains(alias)
                    && !active
                        .iter()
                        .any(|(a, s)| a == alias && s == import.request.as_bytes())
                {
                    return Err(format!("editable import {alias:?} for {:?} must be a direct helper import used only for calls by the returned callback",import.target));
                }
                editable_aliases.insert(alias.as_str());
            }
        }
    }

    // The declared edges cover direct requires. Another initialization expression
    // can still stash the returned closure in a second binding, table, or host.
    // Existing values may outlive an edit, so reject those retained copies here.
    let mut aliases = BTreeSet::new();
    for statement in statements.iter().take(statements.len().saturating_sub(1)) {
        if let Stmt::Local { init, bindings, .. } = statement {
            for expr in init.iter() {
                if literal_require_argument(expr).is_none()
                    && !allowed_initializer(expr, &aliases, declaration)
                {
                    return Err(format!("{}:{}: a module initializer may retain an editable helper; bind editable helpers with local require declarations and call them directly",module.name,expr.span().start));
                }
            }
            aliases.extend(
                bindings
                    .iter()
                    .map(|binding| binding.name.as_str())
                    .filter(|name| editable_aliases.contains(name)),
            );
        }
    }
    Ok(active)
}

fn allowed_initializer(expr: &Expr, aliases: &BTreeSet<&str>, decl: &Declaration) -> bool {
    let allowed = |e: &Expr| allowed_initializer(e, aliases, decl);
    match expr {
        Expr::Name(name, _) => name != "require" && !aliases.contains(name.as_str()),
        Expr::Call { callee, args, .. } => {
            if let Some((request, _)) = literal_require_argument(expr) {
                return std::str::from_utf8(request)
                    .ok()
                    .and_then(|r| resolve_relative_module(&decl.entry, r).ok())
                    .is_some_and(|target| !decl.moddable.contains(&target));
            }
            let direct = matches!(&**callee,Expr::Name(n,_) if aliases.contains(n.as_str()));
            (direct || allowed(callee)) && args.iter().all(allowed)
        }
        Expr::Unary { expr, .. }
        | Expr::Paren { expr, .. }
        | Expr::TypeInstantiation { expr, .. } => allowed(expr),
        Expr::Field { object, .. } => allowed(object),
        Expr::Index { object, index, .. } => allowed(object) && allowed(index),
        Expr::Binary { lhs, rhs, .. } => allowed(lhs) && allowed(rhs),
        Expr::IfElse {
            condition,
            then_expr,
            else_expr,
            ..
        } => allowed(condition) && allowed(then_expr) && allowed(else_expr),
        Expr::InterpolatedString { expressions, .. } => expressions.iter().all(allowed),
        Expr::MethodCall { object, args, .. } => allowed(object) && args.iter().all(allowed),
        Expr::Table { fields, .. } => fields.iter().all(|field| match field {
            TableField::Array { value, .. } | TableField::Named { value, .. } => allowed(value),
            TableField::Keyed { key, value, .. } => allowed(key) && allowed(value),
        }),
        // Native callback selection already excludes function declarations in an editable entry's initialization prefix.
        Expr::Function { .. } => false,
        Expr::Nil(_) | Expr::Bool(..) | Expr::Number(..) | Expr::String(..) | Expr::Varargs(_) => {
            true
        }
    }
}
