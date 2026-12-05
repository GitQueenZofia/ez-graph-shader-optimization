// e-graphs and their analyses
use egg::*;

use crate::glsl_helpers::{
    assignment_operands,
    builtin_out_parameters,
    called_function,
    is_state_changing_builtin,
};
use crate::{ language::Math, log_error_and_skip_opt, log_lock };

/// true if evaluating `enode` changes state, so it must run exactly once and in its original order:
/// an assignment, `++`/`--`, a call of a function with side effects, or any of these in a child.
fn has_side_effects(egraph: &EGraph<Math, GlslAnalysis>, enode: &Math) -> bool {
    let own = assignment_operands(enode).is_some() || match enode {
        Math::Inc(_) | Math::Dec(_) | Math::PostInc(_) | Math::PostDec(_) => true,

        Math::FunCall(ids) =>
            called_function(egraph, ids).is_some_and(|name| {
                is_state_changing_builtin(name) ||
                    !builtin_out_parameters(name).is_empty() ||
                    log_lock!("analysis", crate::IMPURE_FUNCTIONS).contains(name)
            }),

        _ => false,
    };

    own || enode.children().iter().any(|child| egraph[*child].data.has_side_effects)
}

const MERGE_TOLERANCE: f32 = 1e-4;

/// Float e-node for `value`.
fn float_node(value: f32) -> Math {
    let number = ordered_float::NotNan::new(value).unwrap_or_else(|_| {
        log_error_and_skip_opt!("e-graph analysis", "constant folding produced NaN");
        ordered_float::NotNan::default()
    });

    Math::FloatConstant(number)
}

/// `exact` as f32, if it is exactly representable in f32
fn exact_f32(exact: f64) -> Option<f32> {
    let rounded = exact as f32;
    ((rounded as f64) == exact).then_some(rounded)
}

/// Float operation computed in f64, its result is used only if it is exact in f32.
fn exact(op: impl Fn(f64, f64) -> f64) -> impl Fn(f32, f32) -> Option<f32> {
    move |a, b| exact_f32(op(a as f64, b as f64))
}

fn is_finite_constant(constant: &Constant) -> bool {
    match constant {
        Constant::Float(f) => f.is_finite(),
        Constant::Vector(v) => v.iter().all(|f| f.is_finite()),
        Constant::Int(_) | Constant::UInt(_) => true,
    }
}

fn floats_agree(a: f32, b: f32) -> bool {
    (a - b).abs() <= MERGE_TOLERANCE * a.abs().max(b.abs()).max(1.0)
}

fn constants_agree(a: &Constant, b: &Constant) -> bool {
    match (a, b) {
        (Constant::Float(x), Constant::Float(y)) => floats_agree(*x, *y),
        (Constant::Vector(x), Constant::Vector(y)) => {
            x.len() == y.len() &&
                x
                    .iter()
                    .zip(y)
                    .all(|(x, y)| floats_agree(*x, *y))
        }
        (a, b) => a == b,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Constant {
    Int(i32),
    UInt(u32),
    Float(f32),
    Vector(Vec<f32>),
}

#[derive(Debug, Default)]
pub struct GlslAnalysis;

/// Data of an e-class: its constant value and its GLSL type, both computed once when the e-class
/// is created or merged.
#[derive(Debug, Clone)]
pub struct GlslData {
    pub constant: Option<Constant>,
    pub ty: Option<glsl::syntax::TypeSpecifierNonArray>,
    /// value known at compile time: constants, global `const` variables and operations on them
    pub constant_expression: bool,
    /// evaluating it changes state, so rewrite rules must not use it
    pub has_side_effects: bool,
}

/// used for binary operators on floats, which are not defined in GLSL
fn no_float(_: f32, _: f32) -> Option<f32> {
    None
}

/// Binary operator on two scalars of the same type, or component-wise on vectors
fn eval_op(
    operands: Option<(Constant, Constant)>,
    f_op: impl Fn(f32, f32) -> Option<f32>,
    i_op: impl Fn(i32, i32) -> Option<i32>,
    u_op: impl Fn(u32, u32) -> Option<u32>
) -> Option<Constant> {
    match operands? {
        (Constant::Float(a), Constant::Float(b)) => f_op(a, b).map(Constant::Float),
        (Constant::Int(a), Constant::Int(b)) => i_op(a, b).map(Constant::Int),
        (Constant::UInt(a), Constant::UInt(b)) => u_op(a, b).map(Constant::UInt),

        (Constant::Vector(a), Constant::Float(b)) =>
            a
                .into_iter()
                .map(|v| f_op(v, b))
                .collect::<Option<_>>()
                .map(Constant::Vector),
        (Constant::Float(a), Constant::Vector(b)) =>
            b
                .into_iter()
                .map(|v| f_op(a, v))
                .collect::<Option<_>>()
                .map(Constant::Vector),
        (Constant::Vector(a), Constant::Vector(b)) if a.len() == b.len() =>
            a
                .into_iter()
                .zip(b)
                .map(|(a, b)| f_op(a, b))
                .collect::<Option<_>>()
                .map(Constant::Vector),

        _ => None,
    }
}

/// Applies `f_op` to a float or to every component of a vector.
fn eval_float_op(x: Constant, f_op: impl Fn(f32) -> f32) -> Option<Constant> {
    match x {
        Constant::Float(a) => Some(Constant::Float(f_op(a))),
        Constant::Vector(v) => Some(Constant::Vector(v.into_iter().map(f_op).collect())),
        _ => None,
    }
}

fn eval_unary_op(
    x: Constant,
    f_op: impl Fn(f32) -> f32,
    i_op: impl Fn(i32) -> Option<i32>,
    u_op: impl Fn(u32) -> Option<u32>
) -> Option<Constant> {
    match x {
        Constant::Int(a) => i_op(a).map(Constant::Int),
        Constant::UInt(a) => u_op(a).map(Constant::UInt),
        x => eval_float_op(x, f_op),
    }
}

fn to_f32(value: f64) -> Option<f32> {
    let rounded = value as f32;
    let underflows = value != 0.0 && (rounded == 0.0 || rounded.is_subnormal());
    (!underflows).then_some(rounded)
}

fn float_result(value: f64) -> Option<Constant> {
    to_f32(value).map(Constant::Float)
}

fn vector_result(values: impl IntoIterator<Item = f64>) -> Option<Constant> {
    values.into_iter().map(to_f32).collect::<Option<_>>().map(Constant::Vector)
}

fn eval_builtin(x: Constant, f_op: fn(f64) -> f64) -> Option<Constant> {
    match x {
        Constant::Float(a) => float_result(f_op(a as f64)),
        Constant::Vector(v) => vector_result(v.into_iter().map(|a| f_op(a as f64))),
        _ => None,
    }
}

fn length(components: impl Iterator<Item = f64>) -> f64 {
    components
        .map(|x| x * x)
        .sum::<f64>()
        .sqrt()
}

/// Value of the constructor `vecN(ids)`
fn eval_vector_constructor(
    ids: &[Id],
    n: usize,
    get_const: impl Fn(&Id) -> Option<Constant>
) -> Option<Constant> {
    // `vec3(1.0)` == `vec3(1.0, 1.0, 1.0)`
    if let [id] = ids && let Constant::Float(v) = get_const(id)? {
        return Some(Constant::Vector(vec![v; n]));
    }

    let mut values = Vec::new();

    for id in ids {
        match get_const(id)? {
            Constant::Float(v) => values.push(v),
            Constant::Vector(v) => values.extend(v),
            _ => {
                return None;
            }
        }
    }

    (values.len() == n).then_some(Constant::Vector(values))
}

/// Folds a call to the builtin `name` with constant arguments
fn fold_builtin_call(
    name: &str,
    args: &[Id],
    get_const: &dyn Fn(&Id) -> Option<Constant>
) -> Option<Constant> {
    let unary = |a: &Id, f_op: fn(f64) -> f64| get_const(a).and_then(|x| eval_builtin(x, f_op));
    let vectors = |a: &Id, b: &Id| {
        match (get_const(a)?, get_const(b)?) {
            (Constant::Vector(a), Constant::Vector(b)) if a.len() == b.len() => Some((a, b)),
            _ => None,
        }
    };
    let floats = |a: &Id, b: &Id| {
        match (get_const(a)?, get_const(b)?) {
            (Constant::Float(a), Constant::Float(b)) => Some((a, b)),
            _ => None,
        }
    };

    match (name, args) {
        ("dot", [a, b]) => {
            let (a, b) = vectors(a, b)?;
            float_result(
                a
                    .into_iter()
                    .zip(b)
                    .map(|(x, y)| (x as f64) * (y as f64))
                    .sum()
            )
        }
        ("cross", [a, b]) => {
            let (a, b) = vectors(a, b).filter(|(a, _)| a.len() == 3)?;
            let component = |i: usize, j: usize| {
                (a[i] as f64) * (b[j] as f64) - (a[j] as f64) * (b[i] as f64)
            };
            vector_result([component(1, 2), component(2, 0), component(0, 1)])
        }
        ("distance", [a, b]) => {
            let (a, b) = vectors(a, b)?;
            float_result(
                length(
                    a
                        .into_iter()
                        .zip(b)
                        .map(|(x, y)| (x as f64) - (y as f64))
                )
            )
        }
        ("length", [a]) =>
            match get_const(a)? {
                Constant::Vector(v) => float_result(length(v.into_iter().map(f64::from))),
                _ => None,
            }
        ("normalize", [a]) =>
            match get_const(a)? {
                Constant::Vector(v) => {
                    let len = length(v.iter().map(|x| *x as f64));
                    if len > 0.0 {
                        vector_result(v.into_iter().map(|x| (x as f64) / len))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        ("pow", [a, b]) => {
            let (x, y) = floats(a, b)?;
            float_result((x as f64).powf(y as f64))
        }
        ("atan", [a, b]) => {
            let (x, y) = floats(a, b)?;
            float_result((x as f64).atan2(y as f64))
        }
        ("abs", [a]) =>
            get_const(a).and_then(|x| eval_unary_op(x, f32::abs, i32::checked_abs, |_| None)),
        ("atan", [a]) => unary(a, f64::atan),
        ("sin", [a]) => unary(a, f64::sin),
        ("cos", [a]) => unary(a, f64::cos),
        ("tan", [a]) => unary(a, f64::tan),
        ("asin", [a]) => unary(a, f64::asin),
        ("acos", [a]) => unary(a, f64::acos),
        ("sinh", [a]) => unary(a, f64::sinh),
        ("cosh", [a]) => unary(a, f64::cosh),
        ("tanh", [a]) => unary(a, f64::tanh),
        ("asinh", [a]) => unary(a, f64::asinh),
        ("acosh", [a]) => unary(a, f64::acosh),
        ("atanh", [a]) => unary(a, f64::atanh),
        ("exp", [a]) => unary(a, f64::exp),
        ("exp2", [a]) => unary(a, f64::exp2),
        ("sqrt", [a]) => unary(a, f64::sqrt),
        ("inversesqrt", [a]) => unary(a, |f| 1.0 / f.sqrt()),
        // exact, so they also work on ints, uints and component-wise on vectors
        ("min", [a, b]) =>
            eval_op(
                get_const(a).zip(get_const(b)),
                |x, y| Some(x.min(y)),
                |x, y| Some(x.min(y)),
                |x, y| Some(x.min(y))
            ),
        ("max", [a, b]) =>
            eval_op(
                get_const(a).zip(get_const(b)),
                |x, y| Some(x.max(y)),
                |x, y| Some(x.max(y)),
                |x, y| Some(x.max(y))
            ),
        // scalars only; for lo > hi the result is undefined in GLSL, so it isn't folded
        ("clamp", [x, lo, hi]) =>
            match (get_const(x)?, get_const(lo)?, get_const(hi)?) {
                (Constant::Float(x), Constant::Float(lo), Constant::Float(hi)) if lo <= hi =>
                    Some(Constant::Float(x.clamp(lo, hi))),
                (Constant::Int(x), Constant::Int(lo), Constant::Int(hi)) if lo <= hi =>
                    Some(Constant::Int(x.clamp(lo, hi))),
                (Constant::UInt(x), Constant::UInt(lo), Constant::UInt(hi)) if lo <= hi =>
                    Some(Constant::UInt(x.clamp(lo, hi))),
                _ => None,
            }
        ("floor", [a]) => unary(a, f64::floor),
        ("ceil", [a]) => unary(a, f64::ceil),
        ("fract", [a]) => unary(a, |f| f - f.floor()),
        // conversions of scalars, e.g. `float(i)` of an unrolled loop counter; only when the
        // result is exact (ints above 2^24 lose bits in a float) or defined (`uint(-1.0)` is not)
        ("float", [a]) =>
            match get_const(a)? {
                Constant::Float(f) => Some(Constant::Float(f)),
                Constant::Int(i) => ((i as f32) as i32 == i).then_some(Constant::Float(i as f32)),
                Constant::UInt(u) => ((u as f32) as u32 == u).then_some(Constant::Float(u as f32)),
                _ => None,
            }
        ("int", [a]) =>
            match get_const(a)? {
                Constant::Float(f) => i32::try_from(f.trunc() as i64).ok().map(Constant::Int),
                Constant::Int(i) => Some(Constant::Int(i)),
                // GLSL keeps the bits
                Constant::UInt(u) => Some(Constant::Int(u as i32)),
                _ => None,
            }
        ("uint", [a]) =>
            match get_const(a)? {
                Constant::Float(f) if f >= 0.0 =>
                    u32::try_from(f.trunc() as i64).ok().map(Constant::UInt),
                // GLSL keeps the bits
                Constant::Int(i) => Some(Constant::UInt(i as u32)),
                Constant::UInt(u) => Some(Constant::UInt(u)),
                _ => None,
            }
        _ => None,
    }
}

/// The e-node of `constant`; for a vector, its components are added to the e-graph.
fn constant_enode(egraph: &mut EGraph<Math, GlslAnalysis>, constant: Constant) -> Math {
    match constant {
        Constant::Float(f) => float_node(f),
        Constant::Int(i) => Math::IntConstant(i),
        Constant::UInt(u) => Math::UIntConstant(u),
        Constant::Vector(values) => {
            let ids: Vec<Id> = values
                .into_iter()
                .map(|v| egraph.add(float_node(v)))
                .collect();

            match ids.len() {
                2 => Math::Vec2(ids),
                3 => Math::Vec3(ids),
                _ => Math::Vec4(ids),
            }
        }
    }
}

impl Analysis<Math> for GlslAnalysis {
    type Data = GlslData;

    fn make(egraph: &mut EGraph<Math, Self>, enode: &Math, _id: Id) -> Self::Data {
        let get_const = |id: &Id| egraph[*id].data.constant.clone();
        let both = |[a, b]: &[Id; 2]| get_const(a).zip(get_const(b));

        let constant = match enode {
            Math::FloatConstant(n) => Some(Constant::Float(n.into_inner())),
            Math::IntConstant(n) => Some(Constant::Int(*n)),
            Math::UIntConstant(n) => Some(Constant::UInt(*n)),

            Math::Vec2(ids) => eval_vector_constructor(ids, 2, get_const),
            Math::Vec3(ids) => eval_vector_constructor(ids, 3, get_const),
            Math::Vec4(ids) => eval_vector_constructor(ids, 4, get_const),

            Math::Add(ab) =>
                eval_op(
                    both(ab),
                    exact(|a, b| a + b),
                    i32::checked_add,
                    u32::checked_add
                ),
            Math::Sub(ab) =>
                eval_op(
                    both(ab),
                    exact(|a, b| a - b),
                    i32::checked_sub,
                    u32::checked_sub
                ),
            Math::Mult(ab) =>
                eval_op(
                    both(ab),
                    exact(|a, b| a * b),
                    i32::checked_mul,
                    u32::checked_mul
                ),
            Math::Div(ab) =>
                eval_op(
                    both(ab),
                    exact(|a, b| a / b),
                    i32::checked_div,
                    u32::checked_div
                ),
            // `%` is not defined for floats in GLSL
            Math::Mod(ab) => eval_op(both(ab), no_float, i32::checked_rem, u32::checked_rem),

            // bitwise operators, only on integers
            Math::LShift(ab) =>
                eval_op(both(ab), no_float, |a, b| a.checked_shl(b as u32), u32::checked_shl),
            Math::RShift(ab) =>
                eval_op(both(ab), no_float, |a, b| a.checked_shr(b as u32), u32::checked_shr),
            Math::BitAnd(ab) =>
                eval_op(
                    both(ab),
                    no_float,
                    |a, b| Some(a & b),
                    |a, b| Some(a & b)
                ),
            Math::BitXor(ab) =>
                eval_op(
                    both(ab),
                    no_float,
                    |a, b| Some(a ^ b),
                    |a, b| Some(a ^ b)
                ),
            Math::BitOr(ab) =>
                eval_op(
                    both(ab),
                    no_float,
                    |a, b| Some(a | b),
                    |a, b| Some(a | b)
                ),

            Math::Plus([a]) => get_const(a),
            Math::Minus([a]) =>
                get_const(a).and_then(|x|
                    eval_unary_op(
                        x,
                        |f| -f,
                        i32::checked_neg,
                        // unsigned negation wraps in GLSL, e.g. `-5u` == `4294967291u`
                        |u| Some(u.wrapping_neg())
                    )
                ),

            // builtin calls such as `sin(0.5)`, the name is an identifier in the first child
            Math::FunCall(ids) => {
                let args = &ids[1..];
                crate::glsl_helpers
                    ::called_function(egraph, ids)
                    .and_then(|name| fold_builtin_call(name, args, &get_const))
            }
            _ => None,
        };

        GlslData {
            constant: constant.filter(is_finite_constant),
            ty: crate::type_inference::infer_enode_type_egraph(egraph, enode),
            constant_expression: crate::glsl_helpers::is_constant_expression(egraph, enode),
            has_side_effects: has_side_effects(egraph, enode),
        }
    }

    fn merge(&mut self, to: &mut Self::Data, from: Self::Data) -> DidMerge {
        let type_merge = merge_option(&mut to.ty, from.ty, |_, _| DidMerge(false, false));

        let constant_expression_merge = merge_max(
            &mut to.constant_expression,
            from.constant_expression
        );

        let side_effects_merge = merge_max(&mut to.has_side_effects, from.has_side_effects);

        let constant_merge = merge_option(&mut to.constant, from.constant, |a, b| {
            if !constants_agree(a, &b) {
                log_error_and_skip_opt!(
                    "e-graph analysis",
                    "bad merge detected: {:?} != {:?}",
                    a,
                    b
                );
            }
            DidMerge(false, false)
        });

        constant_merge | type_merge | constant_expression_merge | side_effects_merge
    }

    fn modify(egraph: &mut EGraph<Math, Self>, id: Id) {
        if let Some(constant) = egraph[id].data.constant.clone() {
            let constant_node = constant_enode(egraph, constant);
            let constant_id = egraph.add(constant_node.clone());
            egraph.union(id, constant_id);
            // keep only the constant in the class (and other leaves):
            // with `x * 0.0` left in the class of `0.0`, associativity
            // would build `(x * x) * 0.0`, `(x * x * x) * 0.0`, ...
            // a vector constant `vecN(...)` is not a leaf, so it is found by comparing
            // canonical children; `matches` (same variant and arity) is checked first,
            // so only `vecN` nodes are canonicalized
            let canonical = |egraph: &EGraph<Math, Self>, node: &Math| {
                node.clone().map_children(|child| egraph.find(child))
            };
            let constant_node = canonical(egraph, &constant_node);
            let nodes = std::mem::take(&mut egraph[id].nodes);
            let kept = nodes
                .into_iter()
                .filter(|node| {
                    node.is_leaf() ||
                        (node.matches(&constant_node) &&
                            canonical(egraph, node) == constant_node)
                })
                .collect();
            egraph[id].nodes = kept;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_results_are_folded() {
        assert_eq!(exact_f32(2.0 * (412.531_f32 as f64)), Some(2.0 * 412.531));
        assert_eq!(exact_f32(0.5 + 0.25), Some(0.75));
    }

    #[test]
    fn inexact_results_are_not_folded() {
        // the 1.0 is lost in f32
        assert_eq!(exact_f32((1e10_f32 as f64) + 1.0), None);
        // 0.1 + 0.2 is not exactly representable
        assert_eq!(exact_f32((0.1_f32 as f64) + (0.2_f32 as f64)), None);
    }

    /// Constant of the e-class of `expr` after adding it to an empty e-graph.
    fn folded(expr: &str) -> Option<Constant> {
        let mut egraph = EGraph::<Math, GlslAnalysis>::default();
        let id = egraph.add_expr(&expr.parse().unwrap());
        egraph.rebuild();
        egraph[id].data.constant.clone()
    }

    #[test]
    fn rounded_sum_is_not_folded_in_the_egraph() {
        // folding 1.0 + 1e10 to 1e10 made the e-graph merge 0.0 with 1.0 in `(1.0 + 1e10) - 1e10`
        assert_eq!(folded("(+ 1.0 10000000000.0)"), None);
        assert_eq!(folded("(+ 1.0 2.0)"), Some(Constant::Float(3.0)));
    }

    #[test]
    fn unfolded_constant_sum_is_still_a_constant_expression() {
        let mut egraph = EGraph::<Math, GlslAnalysis>::default();
        let constant = egraph.add_expr(&"(+ 1.0 10000000000.0)".parse().unwrap());
        let variable = egraph.add_expr(&"(+ 1.0 x)".parse().unwrap());
        egraph.rebuild();

        assert!(egraph[constant].data.constant_expression);
        assert!(!egraph[variable].data.constant_expression);
    }

    #[test]
    fn side_effects_are_flagged_and_reach_the_parents() {
        let _guard = crate::test_support::guard();
        let flagged = |expr: &str| {
            let mut egraph = EGraph::<Math, GlslAnalysis>::default();
            let id = egraph.add_expr(&expr.parse().unwrap());
            egraph.rebuild();
            egraph[id].data.has_side_effects
        };

        assert!(flagged("(postinc x)"));
        assert!(flagged("(* 2.0 (postinc x))"));
        assert!(flagged("(call imageAtomicAdd a b c)"));
        assert!(flagged("(call modf x y)"));
        assert!(!flagged("(* 2.0 x)"));
        assert!(!flagged("(call sin x)"));
    }

    #[test]
    fn division_by_zero_is_not_folded_in_the_egraph() {
        assert_eq!(folded("(/ 1.0 0.0)"), None);
    }

    #[test]
    fn underflowing_builtin_is_not_folded() {
        // exp(-300) is about 5e-131, which rounds to 0.0 in f32; folding it made
        // `exp(-300 * pow(x + 1, 4))` collapse to 0.0 after the exponent was expanded
        assert_eq!(folded("(call exp (- 300.0))"), None);
        assert_eq!(folded("(call exp (- 3.0))"), Some(Constant::Float((-3.0_f32).exp())));
    }

    #[test]
    fn builtin_of_zero_is_folded_to_zero() {
        assert_eq!(folded("(call sin 0.0)"), Some(Constant::Float(0.0)));
    }

    #[test]
    fn exact_zero_result_of_a_builtin_is_folded() {
        assert_eq!(folded("(call dot (vec2 1.0 0.0) (vec2 0.0 1.0))"), Some(Constant::Float(0.0)));
        assert_eq!(folded("(call distance (vec2 1.0) (vec2 1.0))"), Some(Constant::Float(0.0)));
        assert_eq!(
            folded("(call normalize (vec3 2.0 0.0 0.0))"),
            Some(Constant::Vector(vec![1.0, 0.0, 0.0]))
        );
    }

    #[test]
    fn underflowing_component_is_not_folded() {
        assert_eq!(folded("(call exp (vec2 (- 300.0) 0.0))"), None);
    }

    #[test]
    fn contradicting_constants_skip_optimization() {
        let _guard = crate::test_support::guard();
        crate::logger::set_quiet(true);
        crate::sets::set_skip_optimization(false);
        let data = |value: f32| GlslData {
            constant: Some(Constant::Float(value)),
            ty: None,
            constant_expression: false,
            has_side_effects: false,
        };

        let mut to = data(1.0);
        let _ = GlslAnalysis.merge(&mut to, data(2.0));
        let skipped = crate::sets::should_skip_optimization();
        crate::sets::set_skip_optimization(false);

        assert!(skipped);
    }

    #[test]
    fn folded_constant_is_added_to_the_eclass() {
        let mut egraph = EGraph::<Math, GlslAnalysis>::default();
        let sum = egraph.add_expr(&"(* (vec2 1.0 2.0) 2.0)".parse().unwrap());
        let folded = egraph.add_expr(&"(vec2 2.0 4.0)".parse().unwrap());
        egraph.rebuild();

        assert_eq!(egraph.find(sum), egraph.find(folded));
    }

    #[test]
    fn scalar_vector_constructor_fills_all_components() {
        assert_eq!(folded("(vec3 1.0)"), Some(Constant::Vector(vec![1.0, 1.0, 1.0])));
        assert_eq!(folded("(call length (vec4 1.0))"), Some(Constant::Float(2.0)));
        assert_eq!(folded("(vec3 1.0 2.0)"), None);
    }

    #[test]
    fn unsigned_negation_wraps() {
        let mut egraph = EGraph::<Math, GlslAnalysis>::default();
        let five = egraph.add(Math::UIntConstant(5));
        let id = egraph.add(Math::Minus([five]));
        egraph.rebuild();

        assert_eq!(egraph[id].data.constant, Some(Constant::UInt(4294967291)));
    }

    #[test]
    fn undefined_results_are_not_folded() {
        assert_eq!(folded("(call normalize (vec2 0.0 0.0))"), None);
        assert_eq!(folded("(% 5.0 3.0)"), None);
        assert_eq!(folded("(call cross (vec2 1.0 0.0) (vec2 0.0 1.0))"), None);
        assert_eq!(folded("(call sqrt -1.0)"), None);
    }

    #[test]
    fn infinite_constants_are_not_folded() {
        assert!(!is_finite_constant(&Constant::Float(f32::INFINITY)));
        assert!(!is_finite_constant(&Constant::Vector(vec![1.0, f32::NAN])));
        assert!(is_finite_constant(&Constant::Vector(vec![1.0, 2.0, 3.0])));
    }

    /// The folded value of every builtin in `fold_builtin_call` has the type that
    /// `glsl_helpers` infers for the call.
    #[test]
    fn folded_builtins_have_the_inferred_type() {
        use glsl::syntax::TypeSpecifierNonArray as T;

        let calls = [
            "(call dot (vec3 1.0 2.0 3.0) (vec3 4.0 5.0 6.0))",
            "(call cross (vec3 1.0 2.0 3.0) (vec3 4.0 5.0 7.0))",
            "(call distance (vec2 1.0 2.0) (vec2 4.0 6.0))",
            "(call length (vec4 1.0 2.0 3.0 4.0))",
            "(call normalize (vec3 1.0 2.0 2.0))",
            "(call pow 2.0 3.0)",
            "(call atan 1.0 2.0)",
            "(call atan 0.5)",
            "(call abs -1.5)",
            "(call abs (vec2 -1.0 2.0))",
            "(call abs -3)",
            "(call sin 0.5)",
            "(call sin (vec3 0.5 1.0 1.5))",
            "(call cos 0.5)",
            "(call tan 0.5)",
            "(call asin 0.5)",
            "(call acos 0.5)",
            "(call sinh 0.5)",
            "(call cosh 0.5)",
            "(call tanh 0.5)",
            "(call asinh 0.5)",
            "(call acosh 2.0)",
            "(call atanh 0.5)",
            "(call exp 0.5)",
            "(call exp2 (vec2 0.5 1.0))",
            "(call sqrt 4.0)",
            "(call inversesqrt (vec4 1.0 4.0 9.0 16.0))",
        ];

        for call in calls {
            let mut egraph = EGraph::<Math, GlslAnalysis>::default();
            let id = egraph.add_expr(&call.parse().unwrap());
            egraph.rebuild();

            let data = &egraph[id].data;
            let constant = data.constant.as_ref().unwrap_or_else(|| panic!("{call} is not folded"));
            let constant_type = match constant {
                Constant::Float(_) => T::Float,
                Constant::Int(_) => T::Int,
                Constant::UInt(_) => T::UInt,
                Constant::Vector(v) =>
                    match v.len() {
                        2 => T::Vec2,
                        3 => T::Vec3,
                        4 => T::Vec4,
                        n => panic!("{call} is folded to a vector of {n} components"),
                    }
            };

            assert_eq!(data.ty, Some(constant_type), "{call}");
        }
    }

    #[test]
    fn rounding_differences_are_not_contradictions() {
        assert!(constants_agree(&Constant::Float(900.0), &Constant::Float(899.99994)));
        assert!(
            constants_agree(
                &Constant::Vector(vec![0.42016703, 1.0]),
                &Constant::Vector(vec![0.42016706, 1.0])
            )
        );
        assert!(!constants_agree(&Constant::Float(0.0), &Constant::Float(1.0)));
        assert!(
            !constants_agree(&Constant::Vector(vec![0.0, 1.0]), &Constant::Vector(vec![0.0, 2.0]))
        );
    }
}
