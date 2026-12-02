//! Converting an extracted e-graph expression back to a GLSL AST

// shared mutable state
use std::cell::RefCell;
// sets
use std::collections::HashSet;

// e-graph expressions
use egg::{ Id, RecExpr };
// the GLSL AST
use glsl::syntax::*;

use crate::cse::CseTemps;
use crate::Math;

/// Logs an unexpected e-graph node, records it in the report and unwinds to `main`
macro_rules! unexpected {
    ($($arg:tt)*) => {
        {
        let message = format!($($arg)*);
        crate::log_error!("converting from e-graph", "{message}");
        crate::report::record_error(message);
        std::panic::resume_unwind(Box::new(()))
        }
    };
}

mod cse_statements;
mod nodes;
mod vectors;

/// Converts an extracted expression back to a GLSL AST.
pub(crate) fn convert(expr: &RecExpr<Math>, cse_vars: &CseTemps) -> TranslationUnit {
    let initialized = RefCell::new(HashSet::new());
    let current_function = RefCell::new(String::new());

    let ctx = AstConverter {
        expr,
        id: expr.root(),
        cse_vars,
        initialized: &initialized,
        current_function: &current_function,
        generating_cse: None,
    };
    ctx.get::<TranslationUnit>()
}

pub struct AstConverter<'a> {
    pub expr: &'a RecExpr<Math>,
    pub id: Id,
    pub cse_vars: &'a CseTemps,
    pub initialized: &'a RefCell<HashSet<(Id, String)>>,
    pub current_function: &'a RefCell<String>,
    pub generating_cse: Option<Id>,
}

impl<'a> AstConverter<'a> {
    pub fn node(&self) -> &Math {
        &self.expr[self.id]
    }

    pub fn child(&self, child_id: Id) -> AstConverter<'a> {
        AstConverter { id: child_id, generating_cse: None, ..*self }
    }

    pub fn get<T: FromEgraph>(&self) -> T {
        T::from_egraph(self)
    }

    fn optional<T: FromEgraph>(&self, id: Id, absent: &Math) -> Option<T> {
        let child = self.child(id);
        (child.node() != absent).then(|| child.get::<T>())
    }

    fn children<T: FromEgraph>(&self, ids: &[Id]) -> Vec<T> {
        ids.iter()
            .map(|&id| self.child(id).get::<T>())
            .collect()
    }
    fn identifier(&self, id: Id) -> Identifier {
        match self.child(id).node() {
            Math::Identifier(s) => Identifier(s.clone()),
            other => unexpected!("Expected Identifier node, found: {:?}", other),
        }
    }

    pub fn builtin_many(&self, name: &str, arg_ids: &[Id]) -> Expr {
        Expr::FunCall(
            FunIdentifier::Identifier(Identifier(name.to_string())),
            self.children::<Expr>(arg_ids)
        )
    }
}

pub trait FromEgraph {
    fn from_egraph(ctx: &AstConverter) -> Self;
}

#[cfg(test)]
mod empty_statement_tests {
    use crate::test_support::optimize_src;

    #[test]
    fn empty_statement_is_kept() {
        // must not end the program with "Node NoExpr is not an expression!"
        let optimized = optimize_src("float f(float x) { ; return x; }");

        assert!(optimized.contains(";\n"), "{optimized}");
        assert!(optimized.contains("return x;"), "{optimized}");
    }
}

#[cfg(test)]
mod vector_constructor_tests {
    use crate::test_support::optimize_src;

    fn assert_contains(src: &str, expected: &str) {
        let optimized = optimize_src(src);
        assert!(optimized.contains(expected), "expected {expected:?} in:
{optimized}");
    }

    #[test]
    fn swizzles_of_a_whole_vector_become_the_vector() {
        // a local variable
        assert_contains(
            "vec4 f(vec2 p) { vec2 v = p * 2.0; return vec4(v.x, v.y, 0.0, 1.0); }",
            "vec4(v, 0.0, 1.0)"
        );
        // swizzles of several components
        assert_contains(
            "vec4 f(vec3 p) { vec3 v = p * 2.0; return vec4(v.xy, v.z, 1.0); }",
            "vec4(v, 1.0)"
        );
        // other vector types
        assert_contains(
            "ivec3 f(vec3 p) { vec3 v = p * 2.0; return ivec3(v.x, v.y, v.z); }",
            "ivec3(v)"
        );
    }

    #[test]
    fn constructor_of_the_same_type_is_removed() {
        let optimized = optimize_src(
            "vec3 f(vec3 p) { vec3 v = p * 2.0; return vec3(v.x, v.y, v.z) * 2.0; }"
        );
        assert!(!optimized.contains("vec3("), "{optimized}");
    }

    #[test]
    fn repeated_constant_is_written_once() {
        assert_contains("vec3 f() { return vec3(0.5, 0.5, 0.5); }", "vec3(0.5)");
    }

    #[test]
    fn constructors_that_cant_be_shortened_are_kept() {
        // `vec3(v, v)` is `(v.x, v.y, v.x)`, `vec3(v)` would be too short
        assert_contains("uniform vec2 v;
vec3 f() { return vec3(v, v); }", "vec3(v, v)");
        // not all components
        assert_contains(
            "vec2 f(vec3 p) { vec3 v = p * 2.0; return vec2(v.x, v.y); }",
            "vec2(v.x, v.y)"
        );
        // a struct with fields named like components is not a vector
        assert_contains(
            "struct S { float x; float y; };
vec2 f(S s) { return vec2(s.x, s.y); }",
            "vec2(s.x, s.y)"
        );
    }
}
