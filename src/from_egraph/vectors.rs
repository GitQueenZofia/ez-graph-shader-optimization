//! Shortening vector constructors, e.g. `vec4(v.xy, v.z, 1.0)` -> `vec4(v, 1.0)`

// e-graph expressions
use egg::{ Id, RecExpr };
// the GLSL AST
use glsl::syntax::Expr;

use crate::glsl_helpers::get_vector_constructor_type;
use crate::Math;

use super::AstConverter;

impl AstConverter<'_> {
    // make vector constructor as short as possible
    pub fn vector_constructor(&self, name: &str, arg_ids: &[Id]) -> Expr {
        let Some((constructed_type, size)) = get_vector_constructor_type(name) else {
            return self.builtin_many(name, arg_ids);
        };

        let mut args = Vec::new();
        let mut i = 0;
        while i < arg_ids.len() {
            match whole_vector_in_swizzles(self.expr, &arg_ids[i..]) {
                Some((vector, swizzle_count)) => {
                    args.push(vector);
                    i += swizzle_count;
                }
                None => {
                    args.push(arg_ids[i]);
                    i += 1;
                }
            }
        }

        // the same constant for every component
        let is_constant = |id: Id| {
            matches!(
                self.expr[id],
                Math::FloatConstant(_) |
                    Math::IntConstant(_) |
                    Math::UIntConstant(_) |
                    Math::BoolConstant(_)
            )
        };
        if args.len() == size && is_constant(args[0]) && args.iter().all(|arg| *arg == args[0]) {
            args.truncate(1);
        }

        // a vector of the constructed type needs no constructor
        if let [arg] = args.as_slice() {
            let arg_type = crate::type_inference::infer_glsl_type_recexpr(self.expr, *arg);
            if arg_type.as_ref() == Some(&constructed_type) {
                return self.child(*arg).get::<Expr>();
            }
        }

        self.builtin_many(name, &args)
    }
}

/// `Some((v, n))` if the first `n` of `ids` are swizzles of the same vector `v` that together
/// are all of its components in order
fn whole_vector_in_swizzles(expr: &RecExpr<Math>, ids: &[Id]) -> Option<(Id, usize)> {
    let (vector, _) = swizzle(expr, *ids.first()?)?;
    let size = crate::type_inference
        ::infer_glsl_type_recexpr(expr, vector)
        .as_ref()
        .and_then(crate::glsl_helpers::get_component_count)
        .filter(|size| *size > 1)?;

    let mut components = String::new();
    for (n, id) in ids.iter().enumerate() {
        match swizzle(expr, *id) {
            Some((swizzled, fields)) if swizzled == vector => components.push_str(fields),
            _ => {
                return None;
            }
        }
        if components.len() >= size {
            let in_order = crate::glsl_helpers::SWIZZLE_SETS
                .iter()
                .any(|set| components == set[..size]);
            return in_order.then_some((vector, n + 1));
        }
    }
    None
}

/// `Some((v, "xy"))` if the node `id` is the swizzle `v.xy`.
fn swizzle(expr: &RecExpr<Math>, id: Id) -> Option<(Id, &str)> {
    let Math::Field([vector, field]) = &expr[id] else {
        return None;
    };
    match &expr[*field] {
        Math::Identifier(name) if crate::glsl_helpers::is_swizzle(name) => {
            Some((*vector, name.as_str()))
        }
        _ => None,
    }
}
