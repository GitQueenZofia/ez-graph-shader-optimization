//! Converting a GLSL AST into an e-graph expression

// e-graph expressions
use egg::{ Id, RecExpr };
// the GLSL AST
use glsl::syntax;

use crate::Math;

mod nodes;
mod variables;
mod vectors;

pub trait AddToRec {
    fn add_to_recexpr(&self, enode_repo: &mut RecExpr<Math>) -> Id;
}

/// adds `value` to the `expr`, or the `placeholder` node when it is absent
fn add_or<T: AddToRec>(value: Option<&T>, placeholder: Math, expr: &mut RecExpr<Math>) -> Id {
    match value {
        Some(value) => value.add_to_recexpr(expr),
        None => expr.add(placeholder),
    }
}

/// builds a `Math::ArrayedIdentifier` node for an already declared variable
fn add_arrayed_identifier_node(
    mangled: String,
    array_spec: Option<&syntax::ArraySpecifier>,
    expr: &mut RecExpr<Math>
) -> Id {
    let ident_id = expr.add(Math::Identifier(mangled));
    let array_spec_id = add_or(array_spec, Math::NoArraySpecifier, expr);
    expr.add(Math::ArrayedIdentifier([ident_id, array_spec_id]))
}

#[cfg(test)]
mod tests {
    use crate::test_support::optimize_src;

    #[test]
    fn annotation_of_sibling_block_is_not_applied() {
        let optimized = optimize_src(
            "float f(float x) {
                { vec3_unit a; x = 1.0; }
                { vec3 a = vec3(x); x = length(a); }
                return x;
            }"
        );

        assert!(optimized.contains("length(a)"), "length of a non-unit was removed: {optimized}");
    }

    #[test]
    fn conflicting_redeclarations_make_the_type_unknown() {
        // the later float must not make `sub_self_float` fire on the vec3
        let sibling = optimize_src(
            "vec3 f(float x) {
                vec3 r;
                { vec3 a = vec3(x); a = a - a; r = a; }
                { float a = x; x = a; }
                return r;
            }"
        );
        assert!(!sibling.contains("a = 0.0"), "vec3 got a float: {sibling}");

        // after the block `a` is the vec3 global again
        let global = optimize_src(
            "uniform vec3 a;
            vec3 f(float x) {
                { float a = x; x = a; }
                return a - a;
            }"
        );
        assert!(!global.contains("return 0.0"), "vec3 global got a float: {global}");
    }

    #[test]
    fn global_read_after_hiding_block_is_the_global() {
        // `w()` changes the global `g`, so the two `sin(g)` must not be shared
        let shared = optimize_src(
            "float g = 0.0;
            void w() { g += 1.0; }
            float f(float x) {
                float r;
                { float g = x; r = g; }
                float a = sin(g) * x;
                w();
                float b = sin(g) * x;
                return a + b + r;
            }"
        );
        assert_eq!(shared.matches("sin(g)").count(), 2, "stale value was reused: {shared}");

        // `i` of the loop is the global read by `g()`, so the loop must stay
        let unrolled = optimize_src(
            "int i;
            int g() { return i; }
            int f() {
                int s = 0;
                { int i = 0; s = i; }
                for (i = 0; i < 3; i++) { s += g(); }
                return s;
            }"
        );
        assert!(unrolled.contains("for ("), "global loop variable was unrolled: {unrolled}");
    }

    #[test]
    fn block_scopes_end_where_they_should() {
        // a local keeps its own type next to a differently typed global of the same name
        let parameter = optimize_src("uniform vec3 a; float f(float a) { return a - a; }");
        assert!(parameter.contains("return 0.0"), "local lost its type: {parameter}");

        // the `for` and `switch` scopes end with the statement
        for src in [
            "uniform vec3 a; vec3 f() { for (float a = 0.0; a < 1.0; a += 1.0) { } return a - a; }",
            "uniform vec3 a; vec3 f(int k) { switch (k) { case 0: float a = 1.0; } return a - a; }",
        ] {
            let optimized = optimize_src(src);
            assert!(!optimized.contains("return 0.0"), "vec3 global got a float: {optimized}");
        }
    }

    #[test]
    fn parenthesized_comma_argument_and_declared_type_survive_optimization() {
        let src =
            "mat2x3 buildMatrix() { return mat2x3(1.0, 0.0, 0.0, 0.0, 1.0, 0.0); }\n\
             float f(float a, float b) { return max((a, b), b); }";

        let optimized = optimize_src(src);

        assert!(
            optimized.contains("mat2x3 buildMatrix"),
            "declared return type lost its 'x' separator: {optimized}"
        );
        assert!(
            optimized.contains("max((a, b), b)"),
            "comma-operator argument was flattened or lost its parens: {optimized}"
        );
    }

    #[test]
    fn same_named_parameter_keeps_its_own_type_across_functions() {
        let src =
            "int f(int x) { return x - x; }\n\
             float g(float x) { return x - x; }";

        let optimized = optimize_src(src);

        assert!(
            optimized.contains("return 0;"),
            "int parameter `x` was not simplified to the int zero: {optimized}"
        );
        assert!(
            optimized.contains("return 0.0;") || optimized.contains("return 0.0000"),
            "float parameter `x` was not simplified to the float zero: {optimized}"
        );
    }

    #[test]
    fn multi_variable_declaration_tail_names_survive_optimization() {
        let src = "float f() { float a = 1.0, b = 2.0, c = 3.0; return a + b + c; }";

        let optimized = optimize_src(src);

        assert!(
            optimized.contains('b') && optimized.contains('c'),
            "tail-declared variables `b`/`c` lost their names during optimization: {optimized}"
        );
        assert!(
            !optimized.contains('$') && !optimized.contains('#'),
            "an internal mangled name leaked into the output: {optimized}"
        );
    }
}
