//! Registering declared variables and their scopes

// parsing text into values
use std::str::FromStr;

// the GLSL AST
use glsl::syntax::{ self, StorageQualifier, TypeQualifierSpec };

use crate::glsl_helpers::var_to_unique_name;
use crate::{ log_error_and_skip_opt, log_lock };

/// goes back to the global scope and forgets the visible locals of the function
pub(super) fn leave_function_scope() {
    *log_lock!("adding to e-graph", crate::CURRENT_FUNCTION_SCOPE) =
        crate::GLOBAL_SCOPE.to_string();
    log_lock!("adding to e-graph", crate::VISIBLE_LOCALS).clear();
}

/// runs `body`, then hides the locals it declared
pub(super) fn in_block_scope<T>(body: impl FnOnce() -> T) -> T {
    let visible_before = log_lock!("adding to e-graph", crate::VISIBLE_LOCALS).len();
    let result = body();
    log_lock!("adding to e-graph", crate::VISIBLE_LOCALS).truncate(visible_before);
    result
}

/// min and max of a bounded type name, e.g. `float_bounded_0_1`
fn parse_bounds<T: FromStr>(type_name: &str) -> Option<(T, T)> {
    let mut parts = type_name.split('_').skip(2);
    let min = parts.next()?.parse().ok()?;
    let max = parts.next()?.parse().ok()?;
    Some((min, max))
}

/// number of array dimensions given by array specifiers, e.g. 2 for `float[2] a[3]`
pub(super) fn get_specifier_dimensions(specifiers: &[Option<&syntax::ArraySpecifier>]) -> usize {
    specifiers
        .iter()
        .flatten()
        .map(|spec| spec.dimensions.0.len())
        .sum()
}

/// records a declared local/global's type and its number of array dimensions
pub(super) fn register_variable(name: &str, ts: &syntax::TypeSpecifierNonArray, dimensions: usize) {
    log_lock!("adding to e-graph", crate::VARIABLE_TYPES).insert(name.to_string(), ts.clone());

    // save array dimensions
    {
        let mut array_dimensions = log_lock!("adding to e-graph", crate::ARRAY_DIMENSIONS);
        let known = array_dimensions.get(name).copied();
        // if the same name is already declared as an array with different number, insert unknown
        let dimensions = match known {
            Some(old) if old != dimensions => crate::UNKNOWN_ARRAY_DIMENSIONS,
            _ => dimensions,
        };
        array_dimensions.insert(name.to_string(), dimensions);
    }

    if let syntax::TypeSpecifierNonArray::TypeName(s) = ts {
        if matches!(s.0.as_str(), "mat2_ortho" | "mat3_ortho" | "mat4_ortho") {
            log_lock!("adding to e-graph", crate::ORTHOGONAL_MATRICES).insert(name.to_string());
        }
        if matches!(s.0.as_str(), "vec2_unit" | "vec3_unit" | "vec4_unit") {
            log_lock!("adding to e-graph", crate::UNIT_VECTORS).insert(name.to_string());
        }

        let bounds_valid = if s.0.starts_with("float_bounded_") {
            parse_bounds::<f32>(&s.0)
                .map(|bounds| {
                    log_lock!("adding to e-graph", crate::BOUNDED_FLOATS).insert(
                        name.to_string(),
                        bounds
                    );
                })
                .is_some()
        } else if s.0.starts_with("int_bounded_") {
            parse_bounds::<i32>(&s.0)
                .map(|bounds| {
                    log_lock!("adding to e-graph", crate::BOUNDED_INTS).insert(
                        name.to_string(),
                        bounds
                    );
                })
                .is_some()
        } else {
            true
        };
        if !bounds_valid {
            log_error_and_skip_opt!(
                "adding to e-graph",
                "invalid bounded type '{}' for '{name}'",
                s.0
            );
        }
    }
}

/// true if `name` is already declared with another type, annotation or array dimensions
fn conflicts_with_declaration(
    name: &str,
    ts: &syntax::TypeSpecifierNonArray,
    dimensions: usize
) -> bool {
    let known_dimensions = log_lock!("adding to e-graph", crate::ARRAY_DIMENSIONS)
        .get(name)
        .copied();
    known_dimensions.is_some_and(|known| {
        known != dimensions ||
            log_lock!("adding to e-graph", crate::VARIABLE_TYPES).get(name) != Some(ts)
    })
}

/// makes the type and annotations of `name` unknown, so that no rule depending on them fires
fn forget_variable_type(name: &str) {
    log_lock!("adding to e-graph", crate::VARIABLE_TYPES).remove(name);
    log_lock!("adding to e-graph", crate::ORTHOGONAL_MATRICES).remove(name);
    log_lock!("adding to e-graph", crate::UNIT_VECTORS).remove(name);
    log_lock!("adding to e-graph", crate::BOUNDED_FLOATS).remove(name);
    log_lock!("adding to e-graph", crate::BOUNDED_INTS).remove(name);
}

/// records `name` as a constant if it is declared `const` outside of functions
fn register_if_const(name: &str, qualifier: Option<&syntax::TypeQualifier>) {
    let Some(qualifier) = qualifier else {
        return;
    };
    let global =
        *log_lock!("adding to e-graph", crate::CURRENT_FUNCTION_SCOPE) == crate::GLOBAL_SCOPE;
    let has = |storage: StorageQualifier| {
        qualifier.qualifiers.0
            .iter()
            .any(|spec| matches!(spec, TypeQualifierSpec::Storage(s) if *s == storage))
    };
    if global && has(StorageQualifier::Const) {
        log_lock!("adding to e-graph", crate::CONST_VARIABLES).insert(name.to_string());
    }
}

/// Registers a declared variable and returns its unique name:
/// - its type and number of array dimensions (`register_variable`),
/// - global `const` (`register_if_const`).
/// `type_array` is the array specifier of the type (`float[2] a`), `name_array` the one of the
/// name (`float a[2]`)
pub(super) fn declare_variable(
    name: &str,
    ty: &syntax::TypeSpecifierNonArray,
    type_array: Option<&syntax::ArraySpecifier>,
    name_array: Option<&syntax::ArraySpecifier>,
    qualifier: Option<&syntax::TypeQualifier>
) -> String {
    let mangled = var_to_unique_name(name);
    let dimensions = get_specifier_dimensions(&[type_array, name_array]);
    // unique names are per function, not per block: same-named variables of different blocks share
    // this entry. If they differ, it is unknown.
    let conflict = conflicts_with_declaration(&mangled, ty, dimensions);
    register_variable(&mangled, ty, dimensions);
    if conflict {
        forget_variable_type(&mangled);
    }
    register_if_const(&mangled, qualifier);
    if mangled != name {
        log_lock!("adding to e-graph", crate::VISIBLE_LOCALS).push(mangled.clone());
    }
    mangled
}
