//! Shared helpers for this crate's `#[cfg(test)]` modules.
#![cfg(test)]

// locks
use std::sync::{ Mutex, MutexGuard };

// running the parser
use chumsky::Parser;

use crate::parser::{ token_stream, translation_unit };
use crate::{ Optimize, ToGlsl };

static LOCK: Mutex<()> = Mutex::new(());

pub fn guard() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Parses and optimizes `src`, returning the regenerated GLSL. Shared by
/// every test module that exercises the full pipeline.
pub fn optimize_src(src: &str) -> String {
    let _guard = guard();
    optimize_src_unguarded(src)
}

/// Like `optimize_src`, also returns whether an error made the optimization be skipped (the
/// output file wouldn't be written).
pub fn optimize_src_and_check_skip(src: &str) -> (String, bool) {
    let _guard = guard();
    crate::sets::set_skip_optimization(false);
    let optimized = optimize_src_unguarded(src);
    (optimized, crate::sets::should_skip_optimization())
}

fn optimize_src_unguarded(src: &str) -> String {
    crate::logger::set_quiet(true);

    crate::sets::VARIABLE_TYPES.lock().unwrap().clear();
    crate::sets::FUNCTION_SIGNATURES.lock().unwrap().clear();
    crate::sets::FUNCTION_OUT_PARAMETERS.lock().unwrap().clear();
    crate::sets::ARRAY_DIMENSIONS.lock().unwrap().clear();
    crate::sets::USER_STRUCTS.lock().unwrap().clear();
    crate::sets::CONST_VARIABLES.lock().unwrap().clear();
    crate::sets::UNIT_VECTORS.lock().unwrap().clear();
    crate::sets::ORTHOGONAL_MATRICES.lock().unwrap().clear();
    crate::sets::BOUNDED_FLOATS.lock().unwrap().clear();
    crate::sets::BOUNDED_INTS.lock().unwrap().clear();
    *crate::sets::CURRENT_FUNCTION_SCOPE.lock().unwrap() = crate::sets::GLOBAL_SCOPE.to_string();

    let stream = token_stream(src).unwrap_or_else(|e| panic!("failed to lex: {e:?}"));

    let ast = translation_unit()
        .parse(stream)
        .into_result()
        .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e:?}"));

    ast.optimize_expr(
        crate::DEFAULT_TIME_LIMIT_SECS,
        crate::DEFAULT_NODE_LIMIT,
        crate::DEFAULT_ITER_LIMIT
    ).to_glsl()
}
