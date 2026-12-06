// shared ownership
use std::sync::Arc;

// e-graphs and rewrite rules
use egg::{ Applier, EGraph, Id, PatternAst, Subst, Symbol, Var, rewrite };
// the GLSL AST
use glsl::syntax;

use crate::glsl_helpers::{ called_function, get_component_type };
use crate::loop_unroll::{ InitPattern, LoopUnroller };
use crate::{ Constant, GlslAnalysis, language::Math, log_lock, log_error_and_skip_opt };


const DEFAULT_THRESHOLD: f32 = 0.1;

//   sin x ≈ x,            |x| <= 0.1:   1.7e-4
//   asin x ≈ x,           |x| <= 0.1:   1.7e-4
//   acos x ≈ π/2 - x,     |x| <= 0.1:   1.7e-4
//   cos x ≈ 1 - x²/2,     |x| <= 0.25:  1.6e-4
//   tan x ≈ x + x³/3,     |x| <= 0.25:  1.3e-4
//   atan x ≈ x - x³/3,    |x| <= 0.2:   6.3e-5
//   sqrt x ≈ 0.5 + 0.5x,  |x-1| <= 0.05: 3.2e-4
//   exp x ≈ 1 + x,        |x| <= 0.025:  3.2e-4
//   1/x ≈ 2 - x,          |x-1| <= 0.02: 4.1e-4
const COS_TAN_THRESHOLD: f32 = 0.25;
const SQRT_THRESHOLD: f32 = 0.05;
const EXP_THRESHOLD: f32 = 0.025;
const RECIPROCAL_THRESHOLD: f32 = 0.02;

fn parse_var(name: &str) -> Option<Var> {
    match name.parse::<Var>() {
        Ok(var) => Some(var),
        Err(error) => {
            log_error_and_skip_opt!("rules", "invalid pattern variable {name:?}: {error:?}");
            None
        }
    }
}

fn build_rule<A>(name: &str, search: &str, applier: A) -> Option<egg::Rewrite<Math, GlslAnalysis>>
    where A: Applier<Math, GlslAnalysis> + Send + Sync + 'static
{
    let pattern = match search.parse::<egg::Pattern<Math>>() {
        Ok(pattern) => pattern,
        Err(error) => {
            log_error_and_skip_opt!("rules", "invalid search pattern for rule '{name}': {error:?}");
            return None;
        }
    };

    match egg::Rewrite::new(name, pattern, applier) {
        Ok(rule) => Some(rule),
        Err(error) => {
            log_error_and_skip_opt!("rules", "failed to build rule '{name}': {error}");
            None
        }
    }
}

struct SkipSideEffects {
    vars: Vec<Var>,
    inner: Arc<dyn Applier<Math, GlslAnalysis> + Sync + Send>,
}

impl Applier<Math, GlslAnalysis> for SkipSideEffects {
    fn apply_one(
        &self,
        egraph: &mut EGraph<Math, GlslAnalysis>,
        eclass: Id,
        subst: &Subst,
        searcher_ast: Option<&PatternAst<Math>>,
        rule_name: Symbol
    ) -> Vec<Id> {
        if self.vars.iter().any(|var| egraph[subst[*var]].data.has_side_effects) {
            return vec![];
        }
        self.inner.apply_one(egraph, eclass, subst, searcher_ast, rule_name)
    }

    fn vars(&self) -> Vec<Var> {
        self.inner.vars()
    }
}

fn loop_unroller(init_pattern: Option<InitPattern>) -> Option<LoopUnroller> {
    Some(LoopUnroller {
        init_pattern: init_pattern?,
        var: parse_var("?var")?,
        start: parse_var("?start")?,
        cond: parse_var("?cond")?,
        inc: parse_var("?inc")?,
        body: parse_var("?body")?,
        unrolled: std::sync::Mutex::new(std::collections::HashSet::new()),
    })
}

/// checks the condition on the e-class of one pattern variable
fn on_var(
    v: &'static str,
    check: impl Fn(&EGraph<Math, GlslAnalysis>, Id) -> bool
) -> impl Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool {
    let var = parse_var(v);

    move |egraph, _id, subst| {
        let Some(var) = var else {
            return false;
        };
        check(egraph, subst[var])
    }
}

/// true if the e-class holds a variable whose name satisfies `accept`
fn class_has_variable(
    egraph: &EGraph<Math, GlslAnalysis>,
    id: Id,
    accept: impl Fn(&str) -> bool
) -> bool {
    egraph[id].nodes.iter().any(|node| matches!(node, Math::Identifier(name) if accept(name)))
}

fn is_orthogonal(v: &'static str) -> impl Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool {
    on_var(v, |egraph, id| {
        class_has_variable(egraph, id, |name| {
            log_lock!("rules", crate::ORTHOGONAL_MATRICES).contains(name)
        })
    })
}

/// true if every value of the e-class is a unit vector:
fn class_is_unit_expression(egraph: &EGraph<Math, GlslAnalysis>, id: Id, depth: usize) -> bool {
    let id = egraph.find(id);
    egraph[id].nodes.iter().any(|node| {
        match node {
            Math::Identifier(name) => log_lock!("rules", crate::UNIT_VECTORS).contains(name),
            Math::Minus([v]) => depth > 0 && class_is_unit_expression(egraph, *v, depth - 1),
            Math::FunCall(ids) => {
                if depth == 0 {
                    return false;
                }
                let args = &ids[1..];
                match (called_function(egraph, ids), args) {
                    (Some("reflect"), [i, n]) =>
                        class_is_unit_expression(egraph, *i, depth - 1) &&
                            class_is_unit_expression(egraph, *n, depth - 1),
                    _ => false,
                }
            }
            _ => false,
        }
    })
}

fn are_unit_expressions<const N: usize>(
    vars: [&'static str; N]
) -> impl Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool {
    let parsed_vars = vars.map(parse_var);
    move |egraph, _, subst| {
        parsed_vars.iter().all(|&var| {
            let Some(var) = var else {
                return false;
            };
            class_is_unit_expression(egraph, subst[var], 3)
        })
    }
}

fn is_close_to_float(
    v: &'static str,
    value: f32,
    threshold: f32
) -> impl Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool {
    on_var(v, move |egraph, id| {
        class_has_variable(egraph, id, |name| {
            log_lock!("rules", crate::BOUNDED_FLOATS)
                .get(name)
                .is_some_and(|(min, max)| {
                    (min - value).abs() < threshold && (max - value).abs() < threshold
                })
        })
    })
}

fn constant_value(egraph: &EGraph<Math, GlslAnalysis>, id: Id) -> Option<f64> {
    match &egraph[id].data.constant {
        Some(Constant::Float(x)) => Some(*x as f64),
        Some(Constant::Int(x)) => Some(*x as f64),
        Some(Constant::UInt(x)) => Some(*x as f64),
        _ => None,
    }
}

fn int_range(egraph: &EGraph<Math, GlslAnalysis>, id: Id) -> Option<(i64, i64)> {
    let id = egraph.find(id);
    match &egraph[id].data.constant {
        Some(Constant::Int(x)) => {
            return Some((*x as i64, *x as i64));
        }
        Some(Constant::UInt(x)) => {
            return Some((*x as i64, *x as i64));
        }
        Some(_) => {
            return None;
        }
        None => {}
    }
    egraph[id].nodes.iter().find_map(|node| {
        match node {
            Math::Identifier(name) =>
                log_lock!("rules", crate::BOUNDED_INTS)
                    .get(name)
                    .map(|&(lo, hi)| (lo as i64, hi as i64)),
            _ => None,
        }
    })
}

/// `c` is a positive int constant and the int range of `x` is inside [0, c - 1]
fn int_in_range_of_divisor(
    x: &'static str,
    c: &'static str
) -> impl Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool {
    let x = parse_var(x);
    let c = parse_var(c);
    move |egraph, _, subst| {
        let (Some(x), Some(c)) = (x, c) else {
            return false;
        };
        let Some((c, c_max)) = int_range(egraph, subst[c]) else {
            return false;
        };
        if c != c_max || c <= 0 || constant_value(egraph, subst[x]).is_some() {
            return false;
        }
        int_range(egraph, subst[x]).is_some_and(|(min, max)| 0 <= min && max < c)
    }
}

fn is_int_uint_constant(
    v: &'static str,
    value: u32
) -> impl Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool {
    on_var(v, move |egraph, id| {
        egraph[id].nodes.iter().any(|node| {
            match node {
                Math::IntConstant(x) => u32::try_from(*x).is_ok_and(|x| x == value),
                Math::UIntConstant(x) => *x == value,
                _ => false,
            }
        })
    })
}

fn is_non_zero(v: &'static str) -> impl Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool {
    on_var(v, |egraph, id| {
        match &egraph[id].data.constant {
            Some(Constant::Float(x)) => *x != 0.0,
            Some(Constant::Int(x)) => *x != 0,
            Some(Constant::UInt(x)) => *x != 0,
            Some(Constant::Vector(v)) => v.iter().all(|x| *x != 0.0),
            None => true,
        }
    })
}

/// rule condition: the inferred type of every one of `vars` satisfies `accept` function
fn vars_have_type<const N: usize>(
    vars: [&'static str; N],
    accept: fn(&syntax::TypeSpecifierNonArray) -> bool
) -> impl Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool {
    let parsed_vars = vars.map(parse_var);

    // the type of every e-class is kept in its analysis data, so this is a lookup
    move |egraph, _, subst| {
        parsed_vars.iter().all(|&var| {
            let Some(var) = var else {
                return false;
            };
            egraph[subst[var]].data.ty.as_ref().is_some_and(accept)
        })
    }
}

fn are_floats<const N: usize>(
    vars: [&'static str; N]
) -> impl Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool {
    vars_have_type(vars, |t| *t == syntax::TypeSpecifierNonArray::Float)
}

fn are_float_scalars_or_vectors<const N: usize>(
    vars: [&'static str; N]
) -> impl Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool {
    vars_have_type(vars, |t| get_component_type(t) == Some(syntax::TypeSpecifierNonArray::Float))
}

fn are_ints_uints<const N: usize>(
    vars: [&'static str; N]
) -> impl Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool {
    vars_have_type(vars, |t| {
        matches!(t, syntax::TypeSpecifierNonArray::Int | syntax::TypeSpecifierNonArray::UInt)
    })
}

fn are_ints<const N: usize>(
    vars: [&'static str; N]
) -> impl Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool {
    vars_have_type(vars, |t| *t == syntax::TypeSpecifierNonArray::Int)
}

fn are_uints<const N: usize>(
    vars: [&'static str; N]
) -> impl Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool {
    vars_have_type(vars, |t| *t == syntax::TypeSpecifierNonArray::UInt)
}

fn are_scalars_or_vectors<const N: usize>(
    vars: [&'static str; N]
) -> impl Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool {
    // only scalars and vectors have a component type
    vars_have_type(vars, |t| get_component_type(t).is_some())
}

fn and<F1, F2>(cond1: F1, cond2: F2) -> impl Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool
    where
        F1: Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool,
        F2: Fn(&mut EGraph<Math, GlslAnalysis>, Id, &Subst) -> bool
{
    move |egraph, id, subst| { cond1(egraph, id, subst) && cond2(egraph, id, subst) }
}

pub fn rules() -> Vec<egg::Rewrite<Math, GlslAnalysis>> {
    let mut rules: Vec<egg::Rewrite<Math, GlslAnalysis>> = vec![
        // commutativity
        rewrite!("comm_add"; "(+ ?a ?b)" => "(+ ?b ?a)"),
        rewrite!("comm_mul"; "(* ?a ?b)" => "(* ?b ?a)" if (are_scalars_or_vectors(["?a", "?b"]))),

        // associativity
        rewrite!("associate-+r+"; "(+ ?a (+ ?b ?c))" => "(+ (+ ?a ?b) ?c)"),
        rewrite!("associate-+l+"; "(+ (+ ?a ?b) ?c)" => "(+ ?a (+ ?b ?c))"),
        rewrite!("associate-+r-"; "(+ ?a (- ?b ?c))" => "(- (+ ?a ?b) ?c)"),
        rewrite!("associate-+l-"; "(+ (- ?a ?b) ?c)" => "(- ?a (- ?b ?c))"),
        rewrite!("associate--r+"; "(- ?a (+ ?b ?c))" => "(- (- ?a ?b) ?c)"),
        rewrite!("associate--l+"; "(- (+ ?a ?b) ?c)" => "(+ ?a (- ?b ?c))"),
        rewrite!("associate--l-"; "(- (- ?a ?b) ?c)" => "(- ?a (+ ?b ?c))"),
        rewrite!("associate--r-"; "(- ?a (- ?b ?c))" => "(+ (- ?a ?b) ?c)"),
        rewrite!("associate-*r*"; "(* ?a (* ?b ?c))" => "(* (* ?a ?b) ?c)" if (are_scalars_or_vectors(["?a", "?b", "?c"]))),
        rewrite!("associate-*l*"; "(* (* ?a ?b) ?c)" => "(* ?a (* ?b ?c))" if (are_scalars_or_vectors(["?a", "?b", "?c"]))),
        rewrite!("associate-*r/"; "(* ?a (/ ?b ?c))" => "(/ (* ?a ?b) ?c)" if (are_floats(["?a", "?b", "?c"]))),
        rewrite!("associate-*l/"; "(* (/ ?a ?b) ?c)" => "(/ (* ?a ?c) ?b)" if (are_floats(["?a", "?b", "?c"]))),
        rewrite!("associate-/r*"; "(/ ?a (* ?b ?c))" => "(/ (/ ?a ?b) ?c)" if (are_floats(["?a", "?b", "?c"]))),
        rewrite!("associate-/r/"; "(/ ?a (/ ?b ?c))" => "(* (/ ?a ?b) ?c)" if (are_floats(["?a", "?b", "?c"]))),
        rewrite!("associate-/l/"; "(/ (/ ?b ?c) ?a)" => "(/ ?b (* ?c ?a))" if (are_floats(["?a", "?b", "?c"]))),
        rewrite!("associate-/l*"; "(/ (* ?b ?c) ?a)" => "(* ?b (/ ?c ?a))" if (are_floats(["?a", "?b", "?c"]))),

        // 0 and 1
        rewrite!("add_zero"; "(+ ?a 0)" => "?a" if (are_ints_uints(["?a"]))),
        rewrite!("add_zero_float"; "(+ ?a 0.0)" => "?a" if (are_floats(["?a"]))),
        rewrite!("mul_one";  "(* ?a 1)" => "?a" if (are_ints_uints(["?a"]))),
        rewrite!("mul_one_float";  "(* ?a 1.0)" => "?a" if (are_floats(["?a"]))),

        rewrite!("sub_zero"; "(- ?a 0)" => "?a" if (are_ints_uints(["?a"]))),
        rewrite!("sub_zero_float"; "(- ?a 0.0)" => "?a" if (are_floats(["?a"]))),
        rewrite!("mul_zero"; "(* ?a 0)" => "0" if (are_ints(["?a"]))),
        rewrite!("mul_zero_float"; "(* ?a 0.0)" => "0.0" if (are_floats(["?a"]))),
        rewrite!("div_one"; "(/ ?a 1)" => "?a" if (are_ints_uints(["?a"]))),
        rewrite!("div_one_float"; "(/ ?a 1.0)" => "?a" if (are_floats(["?a"]))),

        rewrite!("sub_self"; "(- ?a ?a)" => "0" if (are_ints(["?a"]))),
        rewrite!("sub_self_float"; "(- ?a ?a)" => "0.0" if (are_floats(["?a"]))),
        rewrite!("div_self"; "(/ ?a ?a)" => "1" if (and(is_non_zero("?a"), are_ints(["?a"])))),
        rewrite!("div_self_float"; "(/ ?a ?a)" => "1.0" if (and(is_non_zero("?a"), are_floats(["?a"])))),

        // distributivity
        rewrite!("distribute-lft-in"; "(* ?a (+ ?b ?c))" => "(+ (* ?a ?b) (* ?a ?c))" if (are_scalars_or_vectors(["?a", "?b", "?c"]))),
        rewrite!("distribute-rgt-in"; "(* ?a (+ ?b ?c))" => "(+ (* ?b ?a) (* ?c ?a))" if (are_scalars_or_vectors(["?a", "?b", "?c"]))),
        rewrite!("distribute-lft-out"; "(+ (* ?a ?b) (* ?a ?c))" => "(* ?a (+ ?b ?c))" if (are_scalars_or_vectors(["?a", "?b", "?c"]))),
        rewrite!("distribute-lft-out--"; "(- (* ?a ?b) (* ?a ?c))" => "(* ?a (- ?b ?c))" if (are_scalars_or_vectors(["?a", "?b", "?c"]))),
        rewrite!("distribute-rgt-out"; "(+ (* ?b ?a) (* ?c ?a))" => "(* ?a (+ ?b ?c))" if (are_scalars_or_vectors(["?a", "?b", "?c"]))),
        rewrite!("distribute-rgt-out--"; "(- (* ?b ?a) (* ?c ?a))" => "(* ?a (- ?b ?c))" if (are_scalars_or_vectors(["?a", "?b", "?c"]))),

        rewrite!("distribute-lft1-in"; "(+ (* ?b ?a) ?a)" => "(* (+ ?b 1) ?a)" if (are_ints(["?a", "?b"]))),
        rewrite!("distribute-rgt1-in"; "(+ ?a (* ?c ?a))" => "(* (+ ?c 1) ?a)" if (are_ints(["?a", "?c"]))),

        rewrite!("distribute-lft1-in-float"; "(+ (* ?b ?a) ?a)" => "(* (+ ?b 1.0) ?a)"  if (are_floats(["?a", "?b"]))),
        rewrite!("distribute-rgt1-in-float"; "(+ ?a (* ?c ?a))" => "(* (+ ?c 1.0) ?a)" if (are_floats(["?a", "?c"]))),

        rewrite!("distribute_div_mul"; "(/ (* ?a ?b) ?c)" => "(* (/ ?a ?c) ?b)" if (are_floats(["?a", "?b", "?c"]))),

        // negations
        rewrite!("neg_add";  "(- (+ ?a ?b))" => "(+ (- ?a) (- ?b))"),
        rewrite!("double_neg"; "(- (- ?a))" => "?a"),
        rewrite!("neg_div_up"; "(/ (- ?a) ?b)" => "(- (/ ?a ?b))" if (are_floats(["?a", "?b"]))),
        rewrite!("neg_div_down"; "(- (/ ?a ?b))" => "(/ ?a (- ?b))" if (are_floats(["?a", "?b"]))),

        // booleans
        rewrite!("not_true"; "(! true)" => "false"),
        rewrite!("not_false"; "(! false)" => "true"),
        rewrite!("double_not"; "(! (! ?a))" => "?a"),
        rewrite!("and_true"; "(&& ?a true)" => "?a"),
        rewrite!("and_false"; "(&& ?a false)" => "false"),
        rewrite!("or_true"; "(|| ?a true)" => "true"),
        rewrite!("or_false"; "(|| ?a false)" => "?a"),
        rewrite!("and_self"; "(&& ?a ?a)" => "?a"),
        rewrite!("or_self"; "(|| ?a ?a)" => "?a"),
        rewrite!("de_morgan_and"; "(! (&& ?a ?b))" => "(|| (! ?a) (! ?b))"),
        rewrite!("de_morgan_or"; "(! (|| ?a ?b))" => "(&& (! ?a) (! ?b))"),

        // min/max
        rewrite!("min_self"; "(call min ?a ?a)" => "?a"),
        rewrite!("max_self"; "(call max ?a ?a)" => "?a"),
        rewrite!(
            "clamp_min_eq_max";
            "(call clamp ?x ?a ?a)" => "?a" if (are_floats(["?x"]))
        ),

        // other
        rewrite!("sub_squares"; "(- (* ?a ?a) (* ?b ?b))" => "(* (+ ?a ?b) (- ?a ?b))" if (are_scalars_or_vectors(["?a", "?b"]))),

        // abs
        rewrite!("sqrt_to_abs"; "(call sqrt (* ?a ?a))" => "(call abs ?a)"),
        rewrite!("abs_neg"; "(call abs (- ?a))" => "(call abs ?a)"),

        // exp and pow
        rewrite!("exp_add"; "(call exp (+ ?a ?b))" => "(* (call exp ?a) (call exp ?b))"),
        rewrite!("exp_sub"; "(call exp (- ?a ?b))" => "(/ (call exp ?a) (call exp ?b))"),
        rewrite!("exp_mul"; "(call pow (call exp ?a) ?b)" => "(call exp (* ?a ?b))"),

        // trigonometry
        rewrite!("sin_cos_1"; "(+ (* (call sin ?x) (call sin ?x)) (* (call cos ?x) (call cos ?x)))" => "1.0" if (are_floats(["?x"]))),
        rewrite!("sin_add"; "(call sin (+ ?x ?y))" => "(+ (* (call sin ?x) (call cos ?y)) (* (call cos ?x) (call sin ?y)))"),
        rewrite!("sin_sub"; "(call sin (- ?x ?y))" => "(- (* (call sin ?x) (call cos ?y)) (* (call cos ?x) (call sin ?y)))"),
        rewrite!("cos_add"; "(call cos (+ ?x ?y))" => "(- (* (call cos ?x) (call cos ?y)) (* (call sin ?x) (call sin ?y)))"),
        rewrite!("cos_sub"; "(call cos (- ?x ?y))" => "(+ (* (call cos ?x) (call cos ?y)) (* (call sin ?x) (call sin ?y)))"),

        rewrite!("sin_2x"; "(call sin (* 2 ?x))" => "(* 2.0 (* (call sin ?x) (call cos ?x)))"),
        rewrite!("cos_2x"; "(call cos (* 2 ?x))" => "(- (* (call cos ?x) (call cos ?x)) (* (call sin ?x) (call sin ?x)))"),
        rewrite!("cos_2x_cos"; "(call cos (* 2 ?x))" => "(- 1.0 (* 2.0 (* (call sin ?x) (call sin ?x))))"),
        rewrite!("cos_2x_sin"; "(call cos (* 2 ?x))" => "(- (* 2.0 (* (call cos ?x) (call cos ?x))) 1.0)"),

        rewrite!("sin_2x_float"; "(call sin (* 2.0 ?x))" => "(* 2.0 (* (call sin ?x) (call cos ?x)))"),
        rewrite!("cos_2x_float"; "(call cos (* 2.0 ?x))" => "(- (* (call cos ?x) (call cos ?x)) (* (call sin ?x) (call sin ?x)))"),
        rewrite!("cos_2x_cos_float"; "(call cos (* 2.0 ?x))" => "(- 1.0 (* 2.0 (* (call sin ?x) (call sin ?x))))"),
        rewrite!("cos_2x_sin_float"; "(call cos (* 2.0 ?x))" => "(- (* 2.0 (* (call cos ?x) (call cos ?x))) 1.0)"),

        rewrite!("tan_def"; "(call tan ?x)" => "(/ (call sin ?x) (call cos ?x))"),

        rewrite!("sinh_def"; "(call sinh ?x)" => "(/ (- (call exp ?x) (call exp (- ?x))) 2)"),
        rewrite!("cosh_def"; "(call cosh ?x)" => "(/ (+ (call exp ?x) (call exp (- ?x))) 2)"),
        rewrite!("cosh_sinh_1"; "(- (* (call cosh ?x) (call cosh ?x)) (* (call sinh ?x) (call sinh ?x)))" => "1.0" if (are_floats(["?x"]))),
        rewrite!("cosh_sinh_exp"; "(+ (call cosh ?x) (call sinh ?x))" => "(call exp ?x)"),

        // frac
        rewrite!("frac_add"; "(+ (/ ?a ?b) (/ ?c ?d))" => "(/ (+ (* ?a ?d) (* ?b ?c)) (* ?b ?d))" if (are_floats(["?a", "?b", "?c", "?d"]))),
        rewrite!("frac_mul"; "(* (/ ?a ?b) (/ ?c ?d))" => "(/ (* ?a ?c) (* ?b ?d))" if (are_floats(["?a", "?b", "?c", "?d"]))),
        rewrite!("add_self_float"; "(+ ?a ?a)" => "(* 2.0 ?a)" if (are_floats(["?a"]))),
        rewrite!("frac_sub_same_denominator"; "(- (/ ?a ?c) (/ ?b ?c))" => "(/ (- ?a ?b) ?c)" if (are_floats(["?a", "?b", "?c"]))),

        // shifts
        rewrite!("div_2_to_shift"; "(/ ?a ?n)" => "(>> ?a 1)" if (and(are_uints(["?a"]), is_int_uint_constant("?n", 2)))),
        rewrite!("div_4_to_shift"; "(/ ?a ?n)" => "(>> ?a 2)" if (and(are_uints(["?a"]), is_int_uint_constant("?n", 4)))),
        rewrite!("div_8_to_shift"; "(/ ?a ?n)" => "(>> ?a 3)" if (and(are_uints(["?a"]), is_int_uint_constant("?n", 8)))),
        rewrite!("div_16_to_shift"; "(/ ?a ?n)" => "(>> ?a 4)" if (and(are_uints(["?a"]), is_int_uint_constant("?n", 16)))),
        rewrite!("div_32_to_shift"; "(/ ?a ?n)" => "(>> ?a 5)" if (and(are_uints(["?a"]), is_int_uint_constant("?n", 32)))),

        rewrite!("mul_2_to_shift"; "(* ?a ?n)" => "(<< ?a 1)" if (and(are_ints_uints(["?a"]), is_int_uint_constant("?n", 2)))),
        rewrite!("mul_4_to_shift"; "(* ?a ?n)" => "(<< ?a 2)" if (and(are_ints_uints(["?a"]), is_int_uint_constant("?n", 4)))),
        rewrite!("mul_8_to_shift"; "(* ?a ?n)" => "(<< ?a 3)" if (and(are_ints_uints(["?a"]), is_int_uint_constant("?n", 8)))),
        rewrite!("mul_16_to_shift"; "(* ?a ?n)" => "(<< ?a 4)" if (and(are_ints_uints(["?a"]), is_int_uint_constant("?n", 16)))),
        rewrite!("mul_32_to_shift"; "(* ?a ?n)" => "(<< ?a 5)" if (and(are_ints_uints(["?a"]), is_int_uint_constant("?n", 32)))),

        // pow
        rewrite!("pow_0"; "(call pow ?a 0)" => "1.0" if (are_floats(["?a"]))),
        rewrite!("pow_0_float"; "(call pow ?a 0.0)" => "1.0" if (are_floats(["?a"]))),
        // pow of an int base is a float, while a product of ints is an int
        rewrite!("pow_1"; "(call pow ?a 1)" => "?a" if (are_float_scalars_or_vectors(["?a"]))),
        rewrite!("pow_1_float"; "(call pow ?a 1.0)" => "?a" if (are_float_scalars_or_vectors(["?a"]))),
        rewrite!("pow_2"; "(call pow ?a 2)" => "(* ?a ?a)" if (are_float_scalars_or_vectors(["?a"]))),
        rewrite!("pow_3"; "(call pow ?a 3)" => "(* ?a (* ?a ?a))" if (are_float_scalars_or_vectors(["?a"]))),
        rewrite!("pow_4"; "(call pow ?a 4)" => "(* ?a (* ?a (* ?a ?a)))" if (are_float_scalars_or_vectors(["?a"]))),
        rewrite!("pow_5"; "(call pow ?a 5)" => "(* ?a (* ?a (* ?a (* ?a ?a))))" if (are_float_scalars_or_vectors(["?a"]))),
        rewrite!("pow_6"; "(call pow ?a 6)" => "(* ?a (* ?a (* ?a (* ?a (* ?a ?a)))))" if (are_float_scalars_or_vectors(["?a"]))),
        rewrite!("pow_7"; "(call pow ?a 7)" => "(* ?a (* ?a (* ?a (* ?a (* ?a (* ?a ?a))))))" if (are_float_scalars_or_vectors(["?a"]))),
        rewrite!("pow_8"; "(call pow ?a 8)" => "(* ?a (* ?a (* ?a (* ?a (* ?a (* ?a (* ?a ?a)))))))" if (are_float_scalars_or_vectors(["?a"]))),

        rewrite!("pow_2_float"; "(call pow ?a 2.0)" => "(* ?a ?a)" if (are_float_scalars_or_vectors(["?a"]))),
        rewrite!("pow_3_float"; "(call pow ?a 3.0)" => "(* ?a (* ?a ?a))" if (are_float_scalars_or_vectors(["?a"]))),
        rewrite!("pow_4_float"; "(call pow ?a 4.0)" => "(* ?a (* ?a (* ?a ?a)))" if (are_float_scalars_or_vectors(["?a"]))),
        rewrite!("pow_5_float"; "(call pow ?a 5.0)" => "(* ?a (* ?a (* ?a (* ?a ?a))))" if (are_float_scalars_or_vectors(["?a"]))),
        rewrite!("pow_6_float"; "(call pow ?a 6.0)" => "(* ?a (* ?a (* ?a (* ?a (* ?a ?a)))))" if (are_float_scalars_or_vectors(["?a"]))),
        rewrite!("pow_7_float"; "(call pow ?a 7.0)" => "(* ?a (* ?a (* ?a (* ?a (* ?a (* ?a ?a))))))" if (are_float_scalars_or_vectors(["?a"]))),
        rewrite!("pow_8_float"; "(call pow ?a 8.0)" => "(* ?a (* ?a (* ?a (* ?a (* ?a (* ?a (* ?a ?a)))))))" if (are_float_scalars_or_vectors(["?a"]))),

        rewrite!(
            "small_sin";
            "(call sin ?x)" => "?x" if is_close_to_float("?x", 0.0, DEFAULT_THRESHOLD)
        ),
        rewrite!(
            "small_asin";
            "(call asin ?x)" => "?x" if is_close_to_float("?x", 0.0, DEFAULT_THRESHOLD)
        ),
        rewrite!(
            "small_cos";
            "(call cos ?x)" => "(- 1.0 (* 0.5 (* ?x ?x)))" if is_close_to_float("?x", 0.0, COS_TAN_THRESHOLD)
        ),
        rewrite!(
            "small_acos";
            "(call acos ?x)" => "(- 1.570796 ?x)" if is_close_to_float("?x", 0.0, DEFAULT_THRESHOLD)
        ),
        rewrite!(
            "small_tan";
            "(call tan ?x)" => "(+ ?x (* 0.333333 (* ?x (* ?x ?x))))" if is_close_to_float("?x", 0.0, COS_TAN_THRESHOLD)
        ),
        rewrite!(
            "small_atan";
            "(call atan ?x)" => "(- ?x (* 0.333333 (* ?x (* ?x ?x))))" if is_close_to_float("?x", 0.0, 0.2)
        ),
        rewrite!(
            "small_exp";
            "(call exp ?x)" => "(+ 1.0 ?x)" if is_close_to_float("?x", 0.0, EXP_THRESHOLD)
        ),
        rewrite!(
            "sqrt_one_plus_minus_small";
            "(call sqrt ?x)" => "(+ 0.5 (* 0.5 ?x))" if is_close_to_float("?x", 1.0, SQRT_THRESHOLD)
        ),
        rewrite!(
            "div_one_plus_minus_small";
            "(/ 1 ?x)" => "(- 2 ?x)" if is_close_to_float("?x", 1.0, RECIPROCAL_THRESHOLD)
        ),
        rewrite!(
            "div_one_plus_minus_small_float";
            "(/ 1.0 ?x)" => "(- 2.0 ?x)" if is_close_to_float("?x", 1.0, RECIPROCAL_THRESHOLD)
        ),

        // rotation matrices
        rewrite!(
            "rotation_matrix_inverse";
            "(call inverse ?m)" => "(call transpose ?m)" if is_orthogonal("?m")
        ),
        rewrite!(
            "rotation_matrix_det";
            "(call determinant ?m)" => "1.0" if is_orthogonal("?m")
        ),

        // unit vectors
        rewrite!(
            "unit_vector_length";
            "(call length ?v)" => "1.0" if are_unit_expressions(["?v"])
        ),
        rewrite!(
            "unit_vector_dot";
            "(call dot ?v ?v)" => "1.0" if are_unit_expressions(["?v"])
        ),
        rewrite!(
            "unit_vector_normalize";
            "(call normalize ?v)" => "?v" if are_unit_expressions(["?v"])
        ),
        // normalizing a zero vector from `refract` is undefined, so this rule is still valid
        rewrite!(
            "unit_vector_normalize_refract";
            "(call normalize (call refract ?i ?n ?eta))" => "(call refract ?i ?n ?eta)" if are_unit_expressions(["?i", "?n"])
        ),

        // int_b(0, n) with n < c: x % c = x, x / c = 0
        rewrite!("int_mod_in_range"; "(% ?x ?c)" => "?x" if int_in_range_of_divisor("?x", "?c")),
        rewrite!("int_div_in_range"; "(/ ?x ?c)" => "0" if (and(are_ints(["?c"]), int_in_range_of_divisor("?x", "?c"))))
    ];

    // the loop unrollers below are not wrapped: their bodies have side effects, and they check them
    for rule in &mut rules {
        rule.applier = Arc::new(SkipSideEffects {
            vars: rule.searcher.vars(),
            inner: rule.applier.clone(),
        });
    }

    // loop unrolling only when enabled (`--unroll <FACTOR>`, `crate::sets::unroll_factor`)
    if crate::sets::unroll_factor() > 0 {
        let declaration = parse_var("?ty")
            .zip(parse_var("?arr"))
            .map(|(ty, arr)| InitPattern::Declaration { ty, arr });

        let unroll_rules = [
            (
                "unroll-for-loop-decl",
                "(statement (simple_statement (iteration_statement (iteration_statement_for (for_init_statement (declaration (init_declarator_list (single_declaration ?ty ?var ?arr (initializer (initializer_simple ?start)))))) (for_rest_statement (condition ?cond) ?inc) ?body))))",
                loop_unroller(declaration),
            ),
            (
                "unroll-for-loop-expr",
                "(statement (simple_statement (iteration_statement (iteration_statement_for (for_init_statement (= ?var ?start)) (for_rest_statement (condition ?cond) ?inc) ?body))))",
                loop_unroller(Some(InitPattern::Assignment)),
            ),
        ];

        for (name, search, unroller) in unroll_rules {
            if let Some(rule) = unroller.and_then(|applier| build_rule(name, search, applier)) {
                rules.push(rule);
            }
        }
    }

    rules
}

#[cfg(test)]
mod tests {
    // parser combinators
    use chumsky::prelude::*;

    use crate::parser::{ translation_unit, token_stream };
    use crate::test_support::{ guard, optimize_src };
    use crate::Optimize;

    #[test]
    fn optimizing_an_undeclared_bare_identifier_does_not_panic() {
        let _guard = guard();

        let src = "void main() { float x = undeclared_builtin + 0.0; }";

        let stream = token_stream(src).unwrap_or_else(|e| panic!("failed to lex: {e:?}"));

        let ast = translation_unit()
            .parse(stream)
            .into_result()
            .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e:?}"));

        // must not panic
        ast.optimize_expr(
            crate::DEFAULT_TIME_LIMIT_SECS,
            crate::DEFAULT_NODE_LIMIT,
            crate::DEFAULT_ITER_LIMIT
        );
    }

    #[test]
    fn matrix_products_are_not_factored() {
        let optimized = optimize_src(
            "mat3 f(mat3 M, mat3 N, float s) { return M * N + M * s; }
             vec3 g(vec3 v, mat3 M, float s) { return v * M + v * s; }"
        );

        // `+` with a scalar is component-wise, so M * (N + s) would be a different matrix
        assert!(optimized.contains("M * N"), "{optimized}");
        assert!(optimized.contains("v * M"), "{optimized}");
    }

    const RND: &str = "float seed = 0.0; float rnd() { seed += 1.0; return fract(sin(seed)); } ";

    #[test]
    fn calls_with_side_effects_keep_their_number() {
        let src = format!("{RND} float f() {{ return pow(rnd(), 2.0) + (rnd() - rnd()); }}");
        let optimized = optimize_src(&src);

        // the definition and the three calls
        assert_eq!(optimized.matches("rnd()").count(), 4, "{optimized}");
    }

    #[test]
    fn side_effects_of_callees_count() {
        let src = format!("{RND} float h() {{ return rnd(); }} float f() {{ return h() * 0.0; }}");
        let optimized = optimize_src(&src);

        assert!(optimized.contains("h() * 0.0"), "{optimized}");
    }

    #[test]
    fn discarding_call_is_not_dropped_or_shared() {
        let definition = "float d(float x) { if (x < 0.0) { discard; } return x; } ";

        let dropped = optimize_src(
            &format!("{definition} float f(float x) {{ return d(x) * 0.0; }}")
        );
        assert!(dropped.contains("* 0.0"), "{dropped}");

        let shared = optimize_src(
            &format!(
                "{definition} float f(float x) {{ float a = d(x); float b = d(x); return a * b; }}"
            )
        );
        assert!(!shared.contains("_tmp_"), "{shared}");
    }

    #[test]
    fn read_only_function_is_still_optimized() {
        let src = "float s; float g() { return s; } float f() { return g() * 1.0; }";
        let optimized = optimize_src(src);

        assert!(!optimized.contains("* 1.0"), "{optimized}");
    }

    #[test]
    fn rules_do_not_reorder_side_effects() {
        let _guard = guard();
        let original: egg::RecExpr<crate::Math> = "(+ (postinc x) y)".parse().unwrap();
        let swapped: egg::RecExpr<crate::Math> = "(+ y (postinc x))".parse().unwrap();

        let runner: egg::Runner<crate::Math, crate::GlslAnalysis, ()> = egg::Runner
            ::default()
            .with_expr(&original)
            .run(&super::rules());

        assert!(runner.egraph.lookup_expr(&swapped).is_none());
    }

    #[test]
    fn nested_assignment_keeps_its_parentheses() {
        let optimized = optimize_src(
            "float f(float x) { float y; float z = (y = x) * 2.0; return z + y; }"
        );

        assert!(optimized.contains("(y = x)"), "y must get x, not x * 2.0: {optimized}");
    }

    #[test]
    fn reused_undeclared_identifier_expression_does_not_panic() {
        let src =
            "void f() { \
             float x = undeclared_builtin + 1.0; \
             float y = undeclared_builtin + 1.0; \
             }";

        // must not panic
        optimize_src(src);
    }

    #[test]
    fn full_unroll_sums_small_range() {
        let src = "int f() { int sum = 0; for (int i = 0; i < 3; i++) { sum += i; } return sum; }";
        let optimized = optimize_src(src);

        assert!(!optimized.contains("for ("), "should be fully unrolled: {optimized}");
        for expected in ["sum += 0", "sum += 1", "sum += 2"] {
            assert!(optimized.contains(expected), "missing {expected:?}: {optimized}");
        }
    }

    #[test]
    fn assignment_init_preserves_final_loop_variable() {
        let src =
            "int f() { int i; int sum = 0; for (i = 0; i < 3; i++) { sum += i; } return sum + i; }";
        let optimized = optimize_src(src);

        assert!(
            optimized.contains("i = 3"),
            "loop variable's final value was not preserved: {optimized}"
        );
    }

    #[test]
    fn global_loop_variable_read_by_callee_is_not_unrolled() {
        let src =
            "int i; int g() { return i; } int f() { int s = 0; for (i = 0; i < 3; i++) { s += g(); } return s; }";
        let optimized = optimize_src(src);

        assert!(optimized.contains("for ("), "global loop variable must stay a loop: {optimized}");
    }

    #[test]
    fn chunked_unroll_covers_all_iterations() {
        let src = "int f() { int sum = 0; for (int i = 0; i < 10; i++) { sum += i; } return sum; }";
        let optimized = optimize_src(src);

        // 10 iterations, factor 3: a loop over i = 0..8 doing 3 iterations per step, then i = 9
        for expected in ["i < 9", "i += 3", "sum += 9"] {
            assert!(optimized.contains(expected), "missing {expected:?}: {optimized}");
        }
        assert_eq!(optimized.matches("sum +=").count(), 4, "3 copies in the loop + 1: {optimized}");
    }

    #[test]
    fn descending_loop_unrolls_correctly() {
        let src = "int f() { int sum = 0; for (int i = 5; i > 0; i--) { sum += i; } return sum; }";
        let optimized = optimize_src(src);

        // 5 iterations (i = 5,4,3,2,1): the loop covers 5,4,3, the remainder 2 and 1
        for expected in ["i > 2", "i -= 3", "sum += 2", "sum += 1"] {
            assert!(optimized.contains(expected), "missing {expected:?}: {optimized}");
        }
    }

    #[test]
    fn chunked_inclusive_bounds_are_adjusted() {
        for (header, expected) in [
            // 10 iterations: the loop covers i = 0..8, then i = 9
            ("int i = 0; i <= 9; i++", ["i <= 8", "sum += 9"]),
            // 10 iterations: the loop covers i = 9..1, then i = 0
            ("int i = 9; i >= 0; i--", ["i >= 1", "sum += 0"]),
        ] {
            let optimized = optimize_src(
                &format!("int f() {{ int sum = 0; for ({header}) {{ sum += i; }} return sum; }}")
            );
            for expected in expected {
                assert!(
                    optimized.contains(expected),
                    "{header}: missing {expected:?}: {optimized}"
                );
            }
        }
    }

    #[test]
    fn iteration_counts_around_the_unroll_factor() {
        let unrolled = |bound: i32| {
            optimize_src(
                &format!(
                    "int f() {{ int sum = 0; for (int i = 0; i < {bound}; i++) {{ sum += i; }} return sum; }}"
                )
            )
        };

        // as many iterations as the factor (3): unrolled completely
        let exact = unrolled(3);
        assert!(!exact.contains("for ("), "{exact}");

        // one more: a loop for 3 iterations and one copy after it
        let one_more = unrolled(4);
        assert!(one_more.contains("i < 3") && one_more.contains("sum += 3"), "{one_more}");

        // a multiple of the factor: nothing after the loop
        let multiple = unrolled(9);
        assert!(multiple.contains("i < 9"), "{multiple}");
        assert_eq!(multiple.matches("sum +=").count(), 3, "no remainder expected: {multiple}");
    }

    #[test]
    fn chunked_assignment_init_keeps_init_and_final_value() {
        let src =
            "int f() { int i; int sum = 0; for (i = 0; i < 10; i++) { sum += i; } return sum + i; }";
        let optimized = optimize_src(src);

        assert!(optimized.contains("for (i = 0"), "init must stay an assignment: {optimized}");
        assert!(optimized.contains("i = 10"), "final value of i was not set: {optimized}");
    }

    #[test]
    fn loop_without_iterations_is_kept() {
        let src = "int f() { int sum = 0; for (int i = 0; i < 0; i++) { sum += i; } return sum; }";
        let optimized = optimize_src(src);

        assert!(optimized.contains("for ("), "{optimized}");
    }

    #[test]
    fn field_named_like_loop_variable_is_not_substituted() {
        let src =
            "float f(vec3 v) { float s = 0.0; for (int x = 0; x < 3; x++) { s += v.x * float(x); } return s; }";
        let (optimized, skipped) = crate::test_support::optimize_src_and_check_skip(src);

        assert!(!skipped, "the optimization was skipped: {optimized}");
        assert!(!optimized.contains("for ("), "should be fully unrolled: {optimized}");
        assert!(optimized.contains("v.x"), "the field `.x` was replaced: {optimized}");
    }

    #[test]
    fn variable_shadowing_loop_variable_is_not_substituted() {
        let src =
            "float f() { float s = 0.0; for (int i = 0; i < 3; i++) { s += float(i); { int i = 5; s += float(i); } } return s; }";
        let (optimized, skipped) = crate::test_support::optimize_src_and_check_skip(src);

        assert!(!skipped, "the optimization was skipped: {optimized}");
        assert!(optimized.contains("int i = 5"), "the shadowing declaration changed: {optimized}");
    }

    #[test]
    fn pcf_shadow_kernel_unrolls_both_loops() {
        // nested loop from https://learnopengl.com/Advanced-Lighting/Shadows/Shadow-Mapping
        let src =
            "uniform sampler2D shadowMap;
             float pcf(vec3 projCoords, float currentDepth, float bias) {
                 float shadow = 0.0;
                 vec2 texelSize = 1.0 / vec2(textureSize(shadowMap, 0));
                 for (int x = -1; x <= 1; ++x) {
                     for (int y = -1; y <= 1; ++y) {
                         float pcfDepth = texture(shadowMap, projCoords.xy + vec2(x, y) * texelSize).r;
                         shadow += currentDepth - bias > pcfDepth ? 1.0 : 0.0;
                     }
                 }
                 return shadow / 9.0;
             }";
        let (optimized, skipped) = crate::test_support::optimize_src_and_check_skip(src);

        assert!(!skipped, "the optimization was skipped: {optimized}");
        assert!(!optimized.contains("for ("), "both loops should be unrolled: {optimized}");
        assert_eq!(optimized.matches("texture(shadowMap").count(), 9, "{optimized}");
    }

    #[test]
    fn gaussian_blur_unrolls_with_constant_indices() {
        // blur loop from https://learnopengl.com/Advanced-Lighting/Bloom
        // (`float(i)` added: the original multiplies a float by an int)
        let src =
            "uniform sampler2D image;
             uniform float weight[5];
             vec3 blur(vec2 uv) {
                 vec2 off = 1.0 / vec2(textureSize(image, 0));
                 vec3 result = texture(image, uv).rgb * weight[0];
                 for (int i = 1; i < 5; ++i) {
                     result += texture(image, uv + vec2(off.x * float(i), 0.0)).rgb * weight[i];
                     result += texture(image, uv - vec2(off.x * float(i), 0.0)).rgb * weight[i];
                 }
                 return result;
             }";
        let optimized = optimize_src(src);

        // 4 iterations: a loop over i = 1..3, then i = 4
        for expected in ["i < 4", "i += 3", "weight[4]"] {
            assert!(optimized.contains(expected), "missing {expected:?}: {optimized}");
        }
    }

    #[test]
    fn fbm_keeps_loop_carried_state() {
        // octave loop from https://iquilezles.org/articles/fbm/ (the body doesn't read `i`)
        let src =
            "float noise(vec2 p) { return sin(p.x) * sin(p.y); }
             float fbm(vec2 p) {
                 float f = 0.0;
                 float a = 0.5;
                 for (int i = 0; i < 4; i++) { f += a * noise(p); p *= 2.0; a *= 0.5; }
                 return f;
             }";
        let optimized = optimize_src(src);

        // definition + 3 copies in the loop + 1 after it
        assert_eq!(optimized.matches("noise(").count(), 5, "{optimized}");
        assert!(optimized.contains("i += 3"), "{optimized}");
    }

    #[test]
    fn custom_stride_with_plus_equals() {
        let src =
            "int f() { int sum = 0; for (int i = 0; i < 10; i += 2) { sum += i; } return sum; }";
        let optimized = optimize_src(src);

        // 5 iterations (i = 0,2,4,6,8): must not be treated as a step of 1.
        assert!(optimized.contains("sum += 8"), "custom += stride was not respected: {optimized}");
    }

    #[test]
    fn custom_stride_with_minus_equals() {
        let src =
            "int f() { int sum = 0; for (int i = 10; i > 0; i -= 3) { sum += i; } return sum; }";
        let optimized = optimize_src(src);

        // iterations: i = 10, 7, 4, 1.
        assert!(optimized.contains("sum += 1"), "custom -= stride was not respected: {optimized}");
    }

    #[test]
    fn negative_step_keeps_direction() {
        for (header, expected) in [
            ("int i = 0; i < 10; i -= -1", "i += 3"),
            ("int i = 10; i > 0; i += -1", "i -= 3"),
        ] {
            let optimized = optimize_src(
                &format!(
                    "float f(float x) {{ float s = 0.0; for ({header}) {{ s += x; }} return s; }}"
                )
            );
            assert!(optimized.contains(expected), "{header}: expected `{expected}`: {optimized}");
        }
    }

    #[test]
    fn inclusive_bound_unrolls_correctly() {
        let src = "int f() { int sum = 0; for (int i = 0; i <= 3; i++) { sum += i; } return sum; }";
        let optimized = optimize_src(src);

        // <= 3 must include i = 3, unlike a strict < 3 bound.
        assert!(
            optimized.contains("sum += 3"),
            "inclusive bound dropped the last iteration: {optimized}"
        );
    }

    #[test]
    fn reversed_comparison_unrolls_correctly() {
        let src = "int f() { int sum = 0; for (int i = 0; 3 > i; i++) { sum += i; } return sum; }";
        let optimized = optimize_src(src);

        assert!(
            !optimized.contains("for ("),
            "`3 > i` (equivalent to i < 3) should still unroll: {optimized}"
        );
        for expected in ["sum += 0", "sum += 1", "sum += 2"] {
            assert!(optimized.contains(expected), "missing {expected:?}: {optimized}");
        }
    }

    #[test]
    fn loop_with_break_is_not_unrolled() {
        let src =
            "int f() { int sum = 0; for (int i = 0; i < 10; i++) { if (sum > 5) break; sum += i; } return sum; }";
        let optimized = optimize_src(src);

        assert!(
            optimized.contains("for (") && optimized.contains("break"),
            "a loop containing break must not be unrolled: {optimized}"
        );
    }

    #[test]
    fn loop_modifying_its_variable_in_body_is_not_unrolled() {
        let src =
            "float f(float x) { float s = 0.0; for (int i = 0; i < 3; i++) { s += x; i += 1; } return s; }";
        let optimized = optimize_src(src);

        assert!(
            optimized.contains("for (") && optimized.contains("i += 1"),
            "a loop whose body writes the loop variable must not be unrolled: {optimized}"
        );
    }

    #[test]
    fn loop_passing_its_variable_to_out_parameter_is_not_unrolled() {
        let src =
            "void modify(inout int k) { k += 1; } \
             float f(float x) { float s = 0.0; for (int i = 0; i < 3; i++) { s += x; modify(i); } return s; }";
        let optimized = optimize_src(src);

        assert!(
            optimized.contains("for (") && optimized.contains("modify(i)"),
            "a loop passing the loop variable to an inout parameter must not be unrolled: {optimized}"
        );
    }

    #[test]
    fn loop_passing_its_variable_to_in_parameter_is_unrolled() {
        let src =
            "float g(int k) { return float(k); } \
             float f(float x) { float s = 0.0; for (int i = 0; i < 3; i++) { s += g(i); } return s; }";
        let optimized = optimize_src(src);

        assert!(
            !optimized.contains("for ("),
            "an `in` parameter does not modify the loop variable: {optimized}"
        );
    }

    #[test]
    fn loop_passing_its_variable_to_builtin_out_parameter_is_not_unrolled() {
        let src =
            "float f(float x) { float s = 0.0; for (int i = 0; i < 3; i++) { s += frexp(x, i); } return s; }";
        let optimized = optimize_src(src);

        assert!(
            optimized.contains("for ("),
            "frexp writes its second argument, so the loop must not be unrolled: {optimized}"
        );
    }

    #[test]
    fn unrelated_increment_is_not_mistaken_for_loop_step() {
        let src =
            "int f() { int i; int j; int sum = 0; for (i = 0; i < 5; j++) { sum += i; } return sum; }";
        let optimized = optimize_src(src);

        assert!(
            optimized.contains("for ("),
            "incrementing an unrelated variable must not trigger unrolling: {optimized}"
        );
    }

    #[test]
    fn loops_with_bounds_at_the_i32_limits_do_not_a_panic() {
        for header in [
            "int i = 0; i <= 2147483647; i++",
            "int i = 5; i >= -2147483648; i--",
            "int i = 0; i < 2147483647; i += 2147483000",
            "int i = 0; i < 4; i -= -2147483648",
        ] {
            let src = format!("void main() {{ float x = 0.0; for ({header}) {{ x += 1.0; }} }}");
            let optimized = optimize_src(&src);

            assert!(optimized.contains("for ("), "{header:?} should stay a loop: {optimized}");
        }
    }

    #[test]
    fn matrix_vector_product_keeps_operand_order() {
        let src =
            "uniform mat3 M;
             vec3 f(vec3 v) { return M * v; }
             vec2 g(vec2 p, float co, float si) { p = mat2(co, si, -si, co) * p; return p; }";

        let optimized = optimize_src(src);

        assert!(optimized.contains("M * v"), "matrix * vector was reordered: {optimized}");
        assert!(
            !optimized.contains("p * mat2"),
            "matrix constructor * vector was reordered: {optimized}"
        );
    }

    #[test]
    fn scalar_products_are_still_reordered() {
        // `2.0 * a * 3.0` folds to `6.0 * a` only if the scalar operands may be reordered
        let optimized = optimize_src("float f(float a) { return 2.0 * a * 3.0; }");

        assert!(optimized.contains("6.0"), "scalar product was not folded: {optimized}");
    }

    #[test]
    fn overload_with_other_return_type_is_not_treated_as_float() {
        // `mul_zero_float` (`x * 0.0 => 0.0`) must not turn the vec2 call into a float
        let optimized = optimize_src(
            "vec2 s(vec2 a) { return a; }\n\
             float s(float a) { return a; }\n\
             vec2 f(vec2 v) { return s(v) * 0.0; }"
        );

        assert!(!optimized.contains("return 0.0;"), "vec2 call was folded to a float: {optimized}");
    }

    #[test]
    fn vector_identities_do_not_become_scalars() {
        for (src, scalar) in [
            ("vec2 f(vec2 v) { return sin(v) * sin(v) + cos(v) * cos(v); }", "return 1.0;"),
            ("vec2 f(vec2 v) { return cosh(v) * cosh(v) - sinh(v) * sinh(v); }", "return 1.0;"),
            ("vec3 f(vec3 v) { return clamp(v, 0.5, 0.5); }", "return 0.5;"),
        ] {
            let optimized = optimize_src(src);
            assert!(!optimized.contains(scalar), "{src} became a scalar: {optimized}");
        }

        // the identity still applies to floats
        let optimized = optimize_src(
            "float f(float x) { return sin(x) * sin(x) + cos(x) * cos(x); }"
        );
        assert!(optimized.contains("return 1.0;"), "not simplified: {optimized}");
    }

    #[test]
    fn type_conditions_accept_compound_expressions() {
        // `mul_one_float` / `mul_one` need the operand's type, which is inferred through `+`
        let optimized = optimize_src(
            "float f(float a, float b) { return (a + b) * 1.0; }
             int g(int a, int b) { return (a - b) * 1; }"
        );

        assert!(!optimized.contains("1.0)"), "float `* 1.0` was not removed: {optimized}");
        assert!(!optimized.contains("* 1)"), "int `* 1` was not removed: {optimized}");
    }

    #[test]
    fn uint_constants_become_shifts() {
        // `2u`-style constants must match the shift rules, not only int `2`
        let optimized = optimize_src("uint f(uint a) { return a / 4u + a * 8u; }");

        assert!(optimized.contains(">> 2"), "`a / 4u` was not turned into a shift: {optimized}");
        assert!(optimized.contains("<< 3"), "`a * 8u` was not turned into a shift: {optimized}");
    }

    #[test]
    fn int_literal_rules_keep_uints_well_typed() {
        // an int `0` / `1` next to the folded `0u` / `1u` used to abort the whole run
        for (src, expected) in [
            ("uint f() { return 5u - 5u; }", "return 0u"),
            ("uint f(uint a) { return a - a; }", "a - a"),
            ("uint f(uint a) { return a / a; }", "a / a"),
            ("int f(int a) { return a - a; }", "return 0"),
            ("int_b(0, 3) x; int f() { return x / 4; }", "return 0"),
        ] {
            let (optimized, skipped) = crate::test_support::optimize_src_and_check_skip(src);

            assert!(!skipped, "{src:?} skipped the optimization: {optimized}");
            assert!(optimized.contains(expected), "{src:?} should have {expected:?}: {optimized}");
        }
    }

    #[test]
    fn float_division_is_not_a_shift() {
        let optimized = optimize_src("float f(float a) { return a / 4.0; }");

        assert!(!optimized.contains(">>"), "float division became a shift: {optimized}");
    }

    #[test]
    fn indexing_uses_array_information() {
        // `* 1.0` is only removed (mul_one_float) when the indexed value is known to be a float
        let optimized = optimize_src(
            "float component(vec3 v) { return v[1] * 1.0; }
             vec3 element(vec3 arr[2]) { return arr[1] * 1.0; }
             float matrix_entry(mat3 m) { return m[1][2] * 1.0; }
             vec3 matrix_column(mat3 m) { return m[1] * 1.0; }"
        );

        let body = |name: &str| {
            let start = optimized
                .find(name)
                .unwrap_or_else(|| panic!("{name} missing: {optimized}"));
            let end = optimized[start..].find('}').map_or(optimized.len(), |e| start + e);
            optimized[start..end].to_string()
        };

        assert!(!body("component").contains("1.0"), "v[1] of a vec3 is a float: {optimized}");
        assert!(
            body("element").contains("1.0"),
            "arr[1] of a vec3 array is not a float: {optimized}"
        );
        assert!(!body("matrix_entry").contains("1.0"), "m[1][2] of a mat3 is a float: {optimized}");
        assert!(
            body("matrix_column").contains("1.0"),
            "m[1] of a mat3 is not a float: {optimized}"
        );
    }

    #[test]
    fn array_dimensions_survive_cycles() {
        use super::{ EGraph, GlslAnalysis, Math };
        use crate::type_inference::get_array_dimensions_egraph;

        let _guard = guard();
        crate::ARRAY_DIMENSIONS.lock().unwrap().clear();

        // `v[0]` merged with `v`: the e-class contains an index into itself
        let mut egraph: EGraph<Math, GlslAnalysis> = EGraph::new(GlslAnalysis);
        let v = egraph.add(Math::Identifier("v".into()));
        let zero = egraph.add(Math::IntConstant(0));
        let indexed = egraph.add(Math::Index([v, zero]));
        egraph.union(v, indexed);
        egraph.rebuild();

        // must return (unknown) instead of recursing forever
        let dimensions = get_array_dimensions_egraph(&egraph, v);
        assert_eq!(dimensions, None);
    }

    #[test]
    fn struct_members_in_indexing() {
        // a non-array member: `u.dir[1]` of `vec3 dir` is a float, so `* 1.0` is removed
        let optimized = optimize_src(
            "struct U { vec3 dir; };\n\
             float f(U u) { return u.dir[1] * 1.0; }"
        );
        assert!(!optimized.contains("1.0"), "u.dir[1] of a vec3 member is a float: {optimized}");

        // a member named like a swizzle: `s.xy[1]` of `vec3 xy[2]` is a vec3, not a component
        let optimized = optimize_src(
            "struct S { vec3 xy[2]; };\n\
             vec3 g(S s) { return s.xy[1] * 1.0; }"
        );
        assert!(
            optimized.contains("1.0"),
            "s.xy[1] of a vec3 array member is not a float: {optimized}"
        );
    }

    #[test]
    fn struct_member_dimensions_use_the_base_struct() {
        // two structs with a member `data`, once a vector and once an array of vectors
        let optimized = optimize_src(
            "struct A { vec3 data; };\n\
             struct B { vec3 data[2]; };\n\
             float component(A a) { return a.data[1] * 1.0; }\n\
             vec3 element(B b) { return b.data[1] * 1.0; }"
        );

        let body = |name: &str| {
            let start = optimized
                .find(name)
                .unwrap_or_else(|| panic!("{name} missing: {optimized}"));
            let end = optimized[start..].find('}').map_or(optimized.len(), |e| start + e);
            optimized[start..end].to_string()
        };

        assert!(
            !body("component").contains("1.0"),
            "a.data[1] of `vec3 data` is a float: {optimized}"
        );
        assert!(
            body("element").contains("1.0"),
            "b.data[1] of `vec3 data[2]` is a vec3: {optimized}"
        );
    }

    #[test]
    fn calls_use_the_matching_overload() {
        // `s(x)` with a float picks `float s(float)`, so `* 1.0` is removed; with a vec2 it picks
        // `vec2 s(vec2)`, and the float-only rule must not fire
        let optimized = optimize_src(
            "float s(float a) { return a; }\n\
             vec2 s(vec2 a) { return a; }\n\
             float with_float(float x) { return s(x) * 1.0; }\n\
             vec2 with_vec2(vec2 v) { return s(v) * 1.0; }"
        );

        let body = |name: &str| {
            let start = optimized
                .find(name)
                .unwrap_or_else(|| panic!("{name} missing: {optimized}"));
            let end = optimized[start..].find('}').map_or(optimized.len(), |e| start + e);
            optimized[start..end].to_string()
        };

        assert!(!body("with_float").contains("1.0"), "s(float) is a float: {optimized}");
        assert!(body("with_vec2").contains("1.0"), "s(vec2) is not a float: {optimized}");
    }

    #[test]
    fn forward_declaration_is_not_an_overload() {
        // the declaration and the definition are one signature, so `h(x)` is still a float
        let optimized = optimize_src(
            "float h(float a);\n\
             float h(float a) { return a; }\n\
             float k(float x) { return h(x) * 1.0; }"
        );

        let start = optimized.find("float k").unwrap_or_else(|| panic!("k missing: {optimized}"));
        assert!(!optimized[start..].contains("1.0"), "h(float) is a float: {optimized}");
    }

    #[test]
    fn zero_divided_by_itself_is_not_one() {
        // `x - x` is 0.0, so this is 0 / 0 and must not become 1.0
        let optimized = optimize_src("float f(float x) { return (x - x) / (x - x); }");

        assert!(!optimized.contains("return 1.0"), "0 / 0 was turned into 1.0: {optimized}");
    }

    #[test]
    fn variable_divided_by_itself_is_still_one() {
        let optimized = optimize_src("float f(float x) { return x / x; }");

        assert!(optimized.contains("return 1.0"), "x / x of an unknown x is 1.0: {optimized}");
    }

    #[test]
    fn division_by_zero_is_not_folded_to_infinity() {
        let optimized = optimize_src("float f(float x) { return 1.0 / 0.0 * x; }");

        assert!(!optimized.contains("inf"), "1.0 / 0.0 was folded: {optimized}");
    }

    #[test]
    fn unfolded_constant_expression_is_kept_together() {
        // `1.0 + 1e10` is not folded (not exact in f32), but the driver computes it at compile
        // time, so multiplying by it must not be expanded into `x + x * 1e10`
        let optimized = optimize_src("float f(float x) { return (1.0 + 1e10) * x; }");

        assert!(optimized.contains("(1.0 + 10000000000.0)"), "{optimized}");
    }

    #[test]
    fn normalize_of_reflect_of_unit_vectors_is_removed() {
        let optimized = optimize_src(
            "vec3 f(vec3_unit v, vec3_unit h) { return normalize(reflect(-v, h)); }"
        );

        assert!(!optimized.contains("normalize"), "{optimized}");
        assert!(optimized.contains("reflect"), "{optimized}");
    }

    #[test]
    fn normalize_of_refract_of_unit_vectors_is_removed() {
        let optimized = optimize_src(
            "vec3 f(vec3_unit v, vec3_unit n, float eta) { return normalize(refract(-v, n, eta)); }"
        );

        assert!(!optimized.contains("normalize"), "{optimized}");
        assert!(optimized.contains("refract"), "{optimized}");
    }

    #[test]
    fn length_of_negated_unit_vector_is_one() {
        let optimized = optimize_src("float f(vec3_unit v) { return length(-v); }");

        assert!(!optimized.contains("length"), "{optimized}");
    }

    #[test]
    fn length_of_refract_is_kept() {
        // `refract` gives a zero vector on total internal reflection
        let optimized = optimize_src(
            "float f(vec3_unit v, vec3_unit n, float eta) { return length(refract(v, n, eta)); }"
        );

        assert!(optimized.contains("length"), "{optimized}");
    }

    #[test]
    fn normalize_of_reflect_of_non_unit_vector_is_kept() {
        let optimized = optimize_src(
            "vec3 f(vec3 v, vec3_unit h) { return normalize(reflect(v, h)); }"
        );

        assert!(optimized.contains("normalize"), "{optimized}");
    }
}
