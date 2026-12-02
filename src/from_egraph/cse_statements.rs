//! Declarations and assignments of the CSE temps in the converted AST

// e-graph expressions
use egg::{ Id, Language };
// the GLSL AST
use glsl::syntax::*;

use crate::cse::{ collect_statement_cse, CseTemp };

use super::AstConverter;

fn make_cse_assignment(ctx: &AstConverter, cse_id: Id) -> Statement {
    let name = ctx.cse_vars[&(cse_id, ctx.current_function.borrow().clone())].name.clone();

    let mut expr_ctx = ctx.child(cse_id);
    expr_ctx.generating_cse = Some(cse_id);

    let expr = expr_ctx.get::<Expr>();

    Statement::Simple(
        Box::new(
            SimpleStatement::Expression(
                Some(
                    Expr::Assignment(
                        Box::new(Expr::Variable(Identifier(name))),
                        AssignmentOp::Equal,
                        Box::new(expr)
                    )
                )
            )
        )
    )
}

/// Add `cse_id` assignment into `out`
/// add not-yet-initialized CSE temp vars nested inside its expression.
pub(super) fn emit_cse_assignment_with_dependencies(
    ctx: &AstConverter,
    cse_id: Id,
    current_function: &str,
    out: &mut Vec<Statement>
) {
    let key = (cse_id, current_function.to_string());

    if ctx.initialized.borrow().contains(&key) {
        return;
    }

    for child in ctx.expr[cse_id].children() {
        for nested_id in collect_statement_cse(ctx.expr, *child, ctx.cse_vars, current_function) {
            emit_cse_assignment_with_dependencies(ctx, nested_id, current_function, out);
        }
    }

    out.push(make_cse_assignment(ctx, cse_id));
    ctx.initialized.borrow_mut().insert(key);
}

/// Identifier for a temporary variable name
fn identifier_from_temp_name(name: String) -> Identifier {
    Identifier::new(name.clone()).unwrap_or_else(|error| {
        unexpected!("temporary variable name {name:?} is not a valid identifier: {error:?}")
    })
}

fn make_grouped_cse_declaration(var_type: TypeSpecifierNonArray, names: Vec<String>) -> Statement {
    let mut names_iter = names.into_iter();
    let Some(head_name) = names_iter.next() else {
        unexpected!("CSE declaration needs at least one variable name")
    };

    let tail = names_iter
        .map(|name| SingleDeclarationNoType {
            ident: identifier_from_temp_name(name).into(),
            initializer: None,
        })
        .collect();

    Statement::Simple(
        Box::new(
            SimpleStatement::Declaration(
                Declaration::InitDeclaratorList(InitDeclaratorList {
                    head: SingleDeclaration {
                        ty: var_type.into(),
                        name: Some(identifier_from_temp_name(head_name).into()),
                        array_specifier: None,
                        initializer: None,
                    },
                    tail,
                })
            )
        )
    )
}

/// Declarations of the temps of `function`, one per type.
pub(super) fn cse_declarations(ctx: &AstConverter, function: &str) -> Vec<Statement> {
    let mut temps: Vec<&CseTemp> = ctx.cse_vars
        .iter()
        .filter(|((_, scope), _)| scope == function)
        .map(|(_, temp)| temp)
        .collect();
    temps.sort_by_key(|temp| temp.order);

    let mut groups: Vec<(TypeSpecifierNonArray, Vec<String>)> = Vec::new();
    for temp in temps {
        match groups.iter_mut().find(|(group_type, _)| *group_type == temp.ty) {
            Some((_, names)) => names.push(temp.name.clone()),
            None => groups.push((temp.ty.clone(), vec![temp.name.clone()])),
        }
    }

    groups
        .into_iter()
        .map(|(var_type, names)| make_grouped_cse_declaration(var_type, names))
        .collect()
}
