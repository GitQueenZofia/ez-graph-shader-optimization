//! `vec2`/`vec3`/`vec4` constructors with float arguments

// e-graph expressions
use egg::{ Id, RecExpr };
// the GLSL AST
use glsl::syntax::Expr;
// floats that can be compared and hashed
use ordered_float::NotNan;

use crate::{ check_args, invalid_value, Math };

use super::AddToRec;

// if the node is an integer constant, convert it to a float constant (for vec constructors)
fn force_float(id: Id, repo: &mut RecExpr<Math>) -> Id {
    let value = match repo[id] {
        Math::IntConstant(i) => i as f32,
        Math::UIntConstant(u) => u as f32,
        _ => {
            return id;
        }
    };
    let value = NotNan::new(value).unwrap_or_else(|_|
        invalid_value!("int-to-float conversion result", value)
    );
    repo.add(Math::FloatConstant(value))
}

/// builds a `vec2`/`vec3`/`vec4` constructor, `first` is the already added first argument
pub(super) fn add_vec_constructor(
    name: &str,
    max_args: usize,
    constructor: fn(Vec<Id>) -> Math,
    first: Id,
    args: &[Expr],
    repo: &mut RecExpr<Math>
) -> Id {
    check_args!(repo, name, args, 1, max_args);
    let mut args_f = vec![force_float(first, repo)];

    for arg in args.iter().skip(1) {
        let id = arg.add_to_recexpr(repo);
        args_f.push(force_float(id, repo));
    }
    repo.add(constructor(args_f))
}
