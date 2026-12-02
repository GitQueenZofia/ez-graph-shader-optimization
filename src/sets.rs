// maps and sets
use std::collections::{ HashSet, HashMap };
// global state
use std::sync::{ LazyLock, Mutex };
// global flags
use std::sync::atomic::{ AtomicBool, AtomicI32, Ordering };

// used in rules
pub static ORTHOGONAL_MATRICES: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| {
    Mutex::new(HashSet::new())
});

pub static UNIT_VECTORS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| {
    Mutex::new(HashSet::new())
});

pub static BOUNDED_FLOATS: LazyLock<Mutex<HashMap<String, (f32, f32)>>> = LazyLock::new(|| {
    Mutex::new(HashMap::new())
});

pub static BOUNDED_INTS: LazyLock<Mutex<HashMap<String, (i32, i32)>>> = LazyLock::new(|| {
    Mutex::new(HashMap::new())
});

/// global `const` variables (their value is known at compile time)
pub static CONST_VARIABLES: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| {
    Mutex::new(HashSet::new())
});

// global `struct` types, keyed by name, with their fields and types
pub static USER_STRUCTS: LazyLock<
    Mutex<HashMap<String, HashMap<String, glsl::syntax::TypeSpecifier>>>
> = LazyLock::new(|| { Mutex::new(HashMap::new()) });

// global scope name
pub const GLOBAL_SCOPE: &str = "global";

// current function scope, needed in add_to_rec.rs to register variable types
pub static CURRENT_FUNCTION_SCOPE: LazyLock<Mutex<String>> = LazyLock::new(|| {
    Mutex::new(GLOBAL_SCOPE.to_string())
});

// unique names of the locals and parameters in current scope
pub static VISIBLE_LOCALS: LazyLock<Mutex<Vec<String>>> = LazyLock::new(|| {
    Mutex::new(Vec::new())
});

// types of every variable/parameter/function, keyed by name.
// locals and parameters are keyed by their mangled `"functionName#nodeId$varName"`
// globals, uniforms, and function names are keyed by their bare name
// a local declared more than once with different types has no entry and unknown type
pub static VARIABLE_TYPES: LazyLock<
    Mutex<HashMap<String, glsl::syntax::TypeSpecifierNonArray>>
> = LazyLock::new(|| { Mutex::new(HashMap::new()) });

// unknown number of array dimensions
pub const UNKNOWN_ARRAY_DIMENSIONS: usize = usize::MAX;

// number of array dimensions of every variable/parameter/function (return value) in
// `VARIABLE_TYPES`, keyed by name: 0 = not an array, 1 = `vec3 a[4]`, ...
// entry has value `UNKNOWN_ARRAY_DIMENSIONS` if the same name was declared with different dimensions.
pub static ARRAY_DIMENSIONS: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(|| {
    Mutex::new(HashMap::new())
});

/// Declared signature of a user function: types with their array dimensions.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionSignature {
    pub parameters: Vec<(glsl::syntax::TypeSpecifierNonArray, usize)>,
    pub return_type: (glsl::syntax::TypeSpecifierNonArray, usize),
}

// every user function's signatures, keyed by name (several for overloads)
// a call's type comes from the overload its arguments match
pub static FUNCTION_SIGNATURES: LazyLock<
    Mutex<HashMap<String, Vec<FunctionSignature>>>
> = LazyLock::new(|| { Mutex::new(HashMap::new()) });

// for every user function. indices of  `out`/`inout` parameters, keyed by name
// (merged over all overloads)
pub static FUNCTION_OUT_PARAMETERS: LazyLock<
    Mutex<HashMap<String, HashSet<usize>>>
> = LazyLock::new(|| { Mutex::new(HashMap::new()) });

// names of the user functions whose call changes state, set before rewriting
pub static IMPURE_FUNCTIONS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| {
    Mutex::new(HashSet::new())
});

// #define NAME VALUE lines seen while parsing, keyed by name
pub static DEFINES: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(|| {
    Mutex::new(HashMap::new())
});

// flag to skip the optimization
pub static SKIP_OPTIMIZATION: LazyLock<Mutex<bool>> = LazyLock::new(|| { Mutex::new(false) });

pub fn set_skip_optimization(skip: bool) {
    *SKIP_OPTIMIZATION.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = skip;
}

pub fn should_skip_optimization() -> bool {
    *SKIP_OPTIMIZATION.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// why equality saturation stopped (e.g. "saturated"), set by `run_rules`
pub static STOP_REASON: LazyLock<Mutex<Option<String>>> = LazyLock::new(|| { Mutex::new(None) });

pub fn set_stop_reason(reason: String) {
    *STOP_REASON.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(reason);
}

// optimization switches, set from the command line in `main.rs`
static UNROLL_FACTOR: AtomicI32 = AtomicI32::new(3);

static CSE_ENABLED: AtomicBool = AtomicBool::new(true);

pub fn set_unroll_factor(factor: i32) {
    UNROLL_FACTOR.store(factor.max(0), Ordering::Relaxed);
}

pub fn unroll_factor() -> i32 {
    UNROLL_FACTOR.load(Ordering::Relaxed)
}

pub fn set_cse_enabled(enabled: bool) {
    CSE_ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn cse_enabled() -> bool {
    CSE_ENABLED.load(Ordering::Relaxed)
}

pub fn stop_reason() -> Option<String> {
    STOP_REASON.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}
