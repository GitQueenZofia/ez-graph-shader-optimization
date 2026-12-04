// maps
use std::collections::HashMap;

// e-graphs
use egg::{ EGraph, Id, Language, RecExpr };
// the GLSL AST
use glsl::syntax::{ self, TypeSpecifierNonArray };

use crate::glsl_helpers::{
    get_component_count,
    get_component_type,
    get_square_matrix_size,
    get_type_from_components,
    is_matrix,
    is_scalar,
    is_swizzle,
    GlslKeyword,
};
use crate::{ log_lock, FunctionSignature, GlslAnalysis, Math };

/// true if `node` computes a value that can't be an array
pub(crate) fn is_non_array(node: &crate::Math) -> bool {
    use crate::Math;
    matches!(
        node,
        Math::FloatConstant(_) |
            Math::IntConstant(_) |
            Math::UIntConstant(_) |
            Math::BoolConstant(_) |
            Math::Add(_) |
            Math::Sub(_) |
            Math::Mult(_) |
            Math::Div(_) |
            Math::Mod(_) |
            Math::Minus(_) |
            Math::Plus(_) |
            Math::Not(_) |
            Math::Complement(_) |
            Math::LShift(_) |
            Math::RShift(_) |
            Math::BitAnd(_) |
            Math::BitOr(_) |
            Math::BitXor(_) |
            Math::LT(_) |
            Math::GT(_) |
            Math::LTE(_) |
            Math::GTE(_) |
            Math::Equal(_) |
            Math::NonEqual(_) |
            Math::And(_) |
            Math::Or(_) |
            Math::Xor(_) |
            Math::Vec2(_) |
            Math::Vec3(_) |
            Math::Vec4(_)
    )
}

/// type of `a op b` for component-wise arithmetic on scalars and vectors (`float * vec3` -> `vec3`);
pub(crate) fn get_componentwise_result_type(
    a: TypeSpecifierNonArray,
    b: TypeSpecifierNonArray
) -> Option<TypeSpecifierNonArray> {
    if get_component_type(&a)? != get_component_type(&b)? {
        return None;
    }
    match (get_component_count(&a)?, get_component_count(&b)?) {
        (x, y) if x == y => Some(a),
        (1, _) => Some(b),
        (_, 1) => Some(a),
        _ => None,
    }
}

/// Type of `a + b`, `a - b`, `a / b`: component-wise, or a matrix with a matrix of the same type
/// or with a float.
pub(crate) fn get_additive_result_type(
    a: TypeSpecifierNonArray,
    b: TypeSpecifierNonArray
) -> Option<TypeSpecifierNonArray> {
    use TypeSpecifierNonArray as T;
    match (is_matrix(&a), is_matrix(&b)) {
        (false, false) => get_componentwise_result_type(a, b),
        (true, true) if a == b => Some(a),
        (true, false) if b == T::Float => Some(a),
        (false, true) if a == T::Float => Some(b),
        _ => None,
    }
}

/// type of `a * b`, including matrix products (only square float matrices are handled)
pub(crate) fn get_mult_result_type(
    a: TypeSpecifierNonArray,
    b: TypeSpecifierNonArray
) -> Option<TypeSpecifierNonArray> {
    use TypeSpecifierNonArray as T;
    match (get_square_matrix_size(&a), get_square_matrix_size(&b)) {
        (None, None) if !is_matrix(&a) && !is_matrix(&b) => get_componentwise_result_type(a, b),
        // matN * matN
        (Some(_), Some(_)) if a == b => Some(a),
        // matN * vecN, matN * float
        (Some(n), None) if
            b == T::Float ||
            (get_component_count(&b) == Some(n) && get_component_type(&b)? == T::Float)
        => Some(if b == T::Float { a } else { b }),
        // vecN * matN, float * matN
        (None, Some(n)) if
            a == T::Float ||
            (get_component_count(&a) == Some(n) && get_component_type(&a)? == T::Float)
        => Some(if a == T::Float { b } else { a }),
        _ => None,
    }
}

/// types of built-in variables such as `gl_FragCoord`.
pub(crate) fn get_builtin_variable_type(name: &str) -> Option<TypeSpecifierNonArray> {
    use TypeSpecifierNonArray as T;
    Some(match name {
        "gl_FragCoord" => T::Vec4,
        "gl_FrontFacing" | "gl_HelperInvocation" => T::Bool,
        "gl_PointCoord" | "gl_SamplePosition" => T::Vec2,

        | "gl_SampleID"
        | "gl_SampleMaskIn"
        | "gl_SampleMask"
        | "gl_VertexID"
        | "gl_InstanceID"
        | "gl_InvocationID"
        | "gl_PatchVerticesIn"
        | "gl_PrimitiveID"
        | "gl_PrimitiveIDIn"
        | "gl_Layer"
        | "gl_ViewportIndex" => T::Int,

        "gl_TessCoord" => T::Vec3,

        "gl_TessLevelOuter" | "gl_TessLevelInner" | "gl_FragDepth" => T::Float,

        _ => {
            return None;
        }
    })
}

/// builtins whose result has the type of their first argument
pub(crate) fn is_first_arg_typed_builtin_function(name: &str) -> bool {
    matches!(
        name,
        "abs" |
            "sign" |
            "floor" |
            "ceil" |
            "fract" |
            "round" |
            "roundEven" |
            "trunc" |
            "min" |
            "max" |
            "clamp" |
            "mix" |
            "mod" |
            "modf" |
            "pow" |
            "exp" |
            "exp2" |
            "log" |
            "log2" |
            "sqrt" |
            "inversesqrt" |
            "sin" |
            "cos" |
            "tan" |
            "asin" |
            "acos" |
            "atan" |
            "sinh" |
            "cosh" |
            "tanh" |
            "asinh" |
            "acosh" |
            "atanh" |
            "radians" |
            "degrees" |
            "normalize" |
            "reflect" |
            "refract" |
            "faceforward" |
            "inverse" |
            "dFdx" |
            "dFdy" |
            "fwidth"
    )
}

/// type of `x[i]` when `x` is not an array
pub(crate) fn get_index_type(t: &TypeSpecifierNonArray) -> Option<TypeSpecifierNonArray> {
    use TypeSpecifierNonArray as T;
    Some(match t {
        T::Mat2 | T::Mat32 | T::Mat42 => T::Vec2,
        T::Mat23 | T::Mat3 | T::Mat43 => T::Vec3,
        T::Mat24 | T::Mat34 | T::Mat4 => T::Vec4,
        vector if get_component_count(vector).is_some_and(|count| count > 1) =>
            get_component_type(vector)?,
        _ => {
            return None;
        }
    })
}

/// array dimensions of the variable `name`
pub(crate) fn get_array_dimensions(name: &str) -> Option<usize> {
    log_lock!("inferring types", crate::ARRAY_DIMENSIONS)
        .get(name)
        .copied()
        .filter(|dimensions| *dimensions != crate::UNKNOWN_ARRAY_DIMENSIONS)
}

/// array dimensions of the value returned by a call
pub(crate) fn get_function_array_dimensions(
    signatures: Option<&Vec<FunctionSignature>>
) -> Option<usize> {
    let Some(signatures) = signatures else {
        return Some(0);
    };
    let first = signatures.first()?.return_type.1;
    signatures
        .iter()
        .all(|signature| signature.return_type.1 == first)
        .then_some(first)
}

/// Return type (element type, array dimensions) of the overload
fn resolve_overload(
    signatures: &[FunctionSignature],
    arguments: &[(TypeSpecifierNonArray, usize)]
) -> Option<(TypeSpecifierNonArray, usize)> {
    let mut matching = signatures.iter().filter(|signature| signature.parameters == arguments);
    let found = matching.next()?;
    if matching.next().is_some() {
        return None;
    }
    Some(found.return_type.clone())
}

pub(crate) fn get_field_array_dimensions(name: &str, struct_name: Option<&str>) -> Option<usize> {
    let user_structs = log_lock!("inferring types", crate::USER_STRUCTS);
    let get_member_dimensions = |member: &glsl::syntax::TypeSpecifier| {
        member.array_specifier.as_ref().map_or(0, |array| array.dimensions.0.len())
    };

    // the struct is known: its member decides
    if let Some(fields) = struct_name.and_then(|struct_name| user_structs.get(struct_name)) {
        return fields.get(name).map(get_member_dimensions);
    }

    let mut candidates: Vec<usize> = user_structs
        .values()
        .filter_map(|fields| fields.get(name))
        .map(get_member_dimensions)
        .collect();

    if is_swizzle(name) {
        candidates.push(0);
    }

    let first = *candidates.first()?;
    candidates
        .iter()
        .all(|&dimensions| dimensions == first)
        .then_some(first)
}

/// name of a struct type (`S` for `S s;`), `None` for other types.
pub(crate) fn get_struct_name(t: &TypeSpecifierNonArray) -> Option<&str> {
    match t {
        TypeSpecifierNonArray::TypeName(glsl::syntax::TypeName(name)) => Some(name.as_str()),
        _ => None,
    }
}

// type inference

/// Where `TypeInference` finds the nodes of an id.
#[derive(Clone, Copy)]
enum Nodes<'a> {
    /// an e-class has several nodes, all of the same type: the first one whose type is known decides
    EGraph(&'a EGraph<Math, GlslAnalysis>),
    /// an extracted expression has one node per id
    RecExpr(&'a RecExpr<Math>),
}

/// Infers the GLSL types and array dimensions of the values in an e-graph or in an extracted
/// expression; the same rules for both.
struct TypeInference<'a> {
    nodes: Nodes<'a>,
    variable_types: &'a HashMap<String, TypeSpecifierNonArray>,
    function_signatures: &'a HashMap<String, Vec<FunctionSignature>>,
    /// types already inferred; `None` while an e-class is being inferred, so a cycle in the
    /// e-graph gives `None`
    cache: HashMap<Id, Option<TypeSpecifierNonArray>>,
    /// array dimensions already inferred; `None` while an e-class is being inferred, so a cycle
    /// in the e-graph gives `None`
    dimensions_cache: HashMap<Id, Option<usize>>,
}

impl<'a> TypeInference<'a> {
    fn new(
        nodes: Nodes<'a>,
        variable_types: &'a HashMap<String, TypeSpecifierNonArray>,
        function_signatures: &'a HashMap<String, Vec<FunctionSignature>>
    ) -> Self {
        TypeInference {
            nodes,
            variable_types,
            function_signatures,
            cache: HashMap::new(),
            dimensions_cache: HashMap::new(),
        }
    }

    /// the nodes of `id`
    fn nodes(&self, id: Id) -> &'a [Math] {
        match self.nodes {
            Nodes::EGraph(egraph) => &egraph[id].nodes,
            Nodes::RecExpr(expr) => std::slice::from_ref(&expr[id]),
        }
    }

    /// the e-class `id` belongs to now (merging e-classes changes their ids), `id` in an expression
    fn canonical(&self, id: Id) -> Id {
        match self.nodes {
            Nodes::EGraph(egraph) => egraph.find(id),
            Nodes::RecExpr(_) => id,
        }
    }

    /// name of an identifier among the nodes of `id`
    fn identifier_name(&self, id: Id) -> Option<&'a str> {
        self.nodes(id)
            .iter()
            .find_map(|node| {
                match node {
                    Math::Identifier(name) => Some(name.as_str()),
                    _ => None,
                }
            })
    }

    /// GLSL type of `id`
    fn type_of(&mut self, id: Id) -> Option<TypeSpecifierNonArray> {
        let id = self.canonical(id);
        if let Some(known) = self.cache.get(&id) {
            return known.clone();
        }
        self.cache.insert(id, None);

        let result = self
            .nodes(id)
            .iter()
            .find_map(|node| self.node_type(node));

        self.cache.insert(id, result.clone());
        result
    }

    /// number of array dimensions of `id` (0 = not an array), `None` if unknown; each e-class is
    /// inferred once, a cycle in the e-graph gives `None`
    fn array_dimensions(&mut self, id: Id) -> Option<usize> {
        let id = self.canonical(id);
        if let Some(known) = self.dimensions_cache.get(&id) {
            return *known;
        }
        self.dimensions_cache.insert(id, None);

        let dimensions = self
            .nodes(id)
            .iter()
            .find_map(|node| self.node_array_dimensions(node));

        self.dimensions_cache.insert(id, dimensions);
        dimensions
    }

    /// array dimensions of one node
    fn node_array_dimensions(&mut self, node: &Math) -> Option<usize> {
        match node {
            Math::Identifier(name) => get_array_dimensions(name),
            Math::FunCall(ids) => {
                let name = self.identifier_name(*ids.first()?)?;
                get_function_array_dimensions(self.function_signatures.get(name))
            }
            // a struct member (dimensions from its declaration) or a swizzle (never an array)
            Math::Field([base, field]) => {
                let base_type = self.type_of(*base);
                get_field_array_dimensions(
                    self.identifier_name(*field)?,
                    base_type.as_ref().and_then(get_struct_name)
                )
            }
            // indexing removes one dimension (a component or column of a non-array has none)
            Math::Index([base, _]) =>
                self
                    .array_dimensions(*base)
                    .map(|dimensions| dimensions.saturating_sub(1)),
            // `c ? a : b`: known if both branches agree
            Math::Ternary([_, a, b]) => {
                let dimensions = self.array_dimensions(*a)?;
                (self.array_dimensions(*b)? == dimensions).then_some(dimensions)
            }
            node => is_non_array(node).then_some(0),
        }
    }

    /// type of one node
    fn node_type(&mut self, node: &Math) -> Option<TypeSpecifierNonArray> {
        use Math::*;
        use glsl::syntax::TypeSpecifierNonArray as T;

        Some(match node {
            FloatConstant(_) => T::Float,
            IntConstant(_) => T::Int,
            UIntConstant(_) => T::UInt,
            BoolConstant(_) => T::Bool,

            Identifier(name) => {
                return self.variable_types
                    .get(name)
                    .cloned()
                    .or_else(|| get_builtin_variable_type(name));
            }

            Vec2(_) => T::Vec2,
            Vec3(_) => T::Vec3,
            Vec4(_) => T::Vec4,

            | LT(_)
            | GT(_)
            | LTE(_)
            | GTE(_)
            | Equal(_)
            | NonEqual(_)
            | Or(_)
            | And(_)
            | Not(_)
            | Xor(_) => T::Bool,

            // shifts: type of the left operand (`ivec3 << int` is allowed)
            LShift([a, _]) | RShift([a, _]) => self.type_of(*a)?,

            Mod([a, b]) | BitAnd([a, b]) | BitOr([a, b]) | BitXor([a, b]) => {
                let (a, b) = (self.type_of(*a)?, self.type_of(*b)?);
                get_componentwise_result_type(a, b)?
            }

            | Complement([a])
            | Plus([a])
            | Minus([a])
            | Inc([a])
            | Dec([a])
            | PostInc([a])
            | PostDec([a])
            | Unsized([a]) => self.type_of(*a)?,

            Mult([a, b]) => {
                let (a, b) = (self.type_of(*a)?, self.type_of(*b)?);
                get_mult_result_type(a, b)?
            }

            Add([a, b]) | Sub([a, b]) | Div([a, b]) => {
                let (a, b) = (self.type_of(*a)?, self.type_of(*b)?);
                get_additive_result_type(a, b)?
            }

            Ternary([_, t, f]) => {
                let (t, f) = (self.type_of(*t)?, self.type_of(*f)?);
                if t != f {
                    return None;
                }
                t
            }

            // `arr[i]` of an array is its element type, `v[i]` of a vector a component, `m[i]` of a
            // matrix a column
            Index([base_id, _]) => {
                // type of the indexed value; for an array (`vec3 arr[4]`) this is the element type
                // (`vec3`), because `VARIABLE_TYPES` doesn't store array dimensions
                let base = self.type_of(*base_id)?;
                // is the indexed value an array (0 = no, 1 = `a[4]`, 2 = `a[2][3]`, None = unknown)
                match self.array_dimensions(*base_id) {
                    // not an array: `v[1]` of a `vec3` is a `float`, `m[1]` of a `mat3` a `vec3`
                    Some(0) => get_index_type(&base)?,
                    // an array: `arr[1]` of `vec3 arr[4]` is a `vec3`
                    Some(1) => base,
                    // an array of arrays: `a[i]` is an array
                    Some(_) => {
                        return None;
                    }
                    // a scalar can only be indexed if it's an array
                    None if is_scalar(&base) => base,
                    None => {
                        return None;
                    }
                }
            }

            Field([base, field]) => {
                let field_name = self.identifier_name(*field)?;
                let base_type = self.type_of(*base)?;

                if let T::TypeName(syntax::TypeName(struct_name)) = &base_type {
                    let user_structs = log_lock!("inferring types", crate::USER_STRUCTS);
                    return user_structs
                        .get(struct_name)
                        .and_then(|fields| fields.get(field_name))
                        .map(|field_spec| field_spec.ty.clone());
                }

                if !is_swizzle(field_name) {
                    return None;
                }
                get_type_from_components(&get_component_type(&base_type)?, field_name.len())?
            }

            FunCall(ids) => {
                let name = self.identifier_name(*ids.first()?)?;
                return self.call_type(name, &ids[1..]);
            }

            _ => {
                return None;
            }
        })
    }

    /// Type of a call to a user function, constructor or builtin
    fn call_type(&mut self, name: &str, args: &[Id]) -> Option<TypeSpecifierNonArray> {
        // a user function: its only signature, or the overload the arguments match
        let all_signatures = self.function_signatures;
        if let Some(signatures) = all_signatures.get(name) {
            if let [only] = signatures.as_slice() {
                return Some(only.return_type.0.clone());
            }
            let mut arguments = Vec::new();
            for &arg in args {
                let arg_type = self.type_of(arg)?;
                let arg_dimensions = self.array_dimensions(arg)?;
                arguments.push((arg_type, arg_dimensions));
            }
            return resolve_overload(signatures, &arguments).map(|(return_type, _)| return_type);
        }

        self.builtin_call_type(name, args)
    }

    /// Type of a call to a constructor or builtin (`vec3(...)`, `sin(x)`, ...)
    fn builtin_call_type(&mut self, name: &str, args: &[Id]) -> Option<TypeSpecifierNonArray> {
        use TypeSpecifierNonArray as T;

        // constructors: `float(...)`, `vec3(...)`, `mat2x3(...)`, ...
        let constructed = T::from_keyword(name).filter(|t| {
            get_component_count(t).is_some() || is_matrix(t)
        });
        if constructed.is_some() {
            return constructed;
        }

        Some(match name {
            // texture lookups give a vec4 only on float samplers
            name if
                name.starts_with("texel") ||
                (name.starts_with("texture") &&
                    !name.starts_with("textureQuery") &&
                    !matches!(name, "textureSize" | "textureSamples"))
            => {
                let sampler = self.type_of(*args.first()?)?.keyword();
                if !sampler.starts_with("sampler") || sampler.ends_with("Shadow") {
                    return None;
                }
                T::Vec4
            }

            "length" | "distance" | "dot" | "determinant" => T::Float,
            "cross" => T::Vec3,

            // `step(edge, x)`, `smoothstep(e0, e1, x)`: type of `x`
            "step" | "smoothstep" => self.type_of(*args.last()?)?,

            "transpose" => {
                match self.type_of(*args.first()?)? {
                    T::Mat23 => T::Mat32,
                    T::Mat32 => T::Mat23,
                    T::Mat24 => T::Mat42,
                    T::Mat42 => T::Mat24,
                    T::Mat34 => T::Mat43,
                    T::Mat43 => T::Mat34,
                    T::DMat23 => T::DMat32,
                    T::DMat32 => T::DMat23,
                    T::DMat24 => T::DMat42,
                    T::DMat42 => T::DMat24,
                    T::DMat34 => T::DMat43,
                    T::DMat43 => T::DMat34,
                    square if is_matrix(&square) => square,
                    _ => {
                        return None;
                    }
                }
            }

            name if is_first_arg_typed_builtin_function(name) => self.type_of(*args.first()?)?,

            "isnan" | "isinf" => {
                let t = self.type_of(*args.first()?)?;
                get_type_from_components(&T::Bool, get_component_count(&t)?)?
            }

            "floatBitsToInt" | "floatBitsToUint" | "intBitsToFloat" | "uintBitsToFloat" => {
                let t = self.type_of(*args.first()?)?;
                let component = match name {
                    "floatBitsToInt" => T::Int,
                    "floatBitsToUint" => T::UInt,
                    _ => T::Float,
                };
                get_type_from_components(&component, get_component_count(&t)?)?
            }

            "outerProduct" => {
                let (col, row) = (self.type_of(*args.first()?)?, self.type_of(*args.get(1)?)?);
                match (col, row) {
                    (T::Vec2, T::Vec2) => T::Mat2,
                    (T::Vec3, T::Vec3) => T::Mat3,
                    (T::Vec4, T::Vec4) => T::Mat4,
                    (T::Vec3, T::Vec2) => T::Mat23,
                    (T::Vec2, T::Vec3) => T::Mat32,
                    (T::Vec4, T::Vec2) => T::Mat24,
                    (T::Vec2, T::Vec4) => T::Mat42,
                    (T::Vec4, T::Vec3) => T::Mat34,
                    (T::Vec3, T::Vec4) => T::Mat43,
                    _ => {
                        return None;
                    }
                }
            }

            | "lessThan"
            | "lessThanEqual"
            | "greaterThan"
            | "greaterThanEqual"
            | "equal"
            | "notEqual"
            | "not" => {
                let t = self.type_of(*args.first()?)?;
                get_type_from_components(&T::Bool, get_component_count(&t)?)?
            }

            "any" | "all" => T::Bool,

            _ => {
                return None;
            }
        })
    }
}

/// GLSL type of a new e-node
pub(crate) fn infer_enode_type_egraph(
    egraph: &EGraph<Math, GlslAnalysis>,
    enode: &Math
) -> Option<TypeSpecifierNonArray> {
    // constants have a known type, without the variable and function tables
    match enode {
        Math::FloatConstant(_) => {
            return Some(TypeSpecifierNonArray::Float);
        }
        Math::IntConstant(_) => {
            return Some(TypeSpecifierNonArray::Int);
        }
        Math::UIntConstant(_) => {
            return Some(TypeSpecifierNonArray::UInt);
        }
        Math::BoolConstant(_) => {
            return Some(TypeSpecifierNonArray::Bool);
        }
        _ => {}
    }

    let variable_types = log_lock!("e-graph analysis", crate::VARIABLE_TYPES);
    let function_signatures = log_lock!("e-graph analysis", crate::FUNCTION_SIGNATURES);
    let mut inference = TypeInference::new(
        Nodes::EGraph(egraph),
        &variable_types,
        &function_signatures
    );
    inference.cache = enode
        .children()
        .iter()
        .map(|child| (egraph.find(*child), egraph[*child].data.ty.clone()))
        .collect();
    inference.node_type(enode)
}

/// GLSL type of the expression at `id` of an extracted expression
pub(crate) fn infer_glsl_type_recexpr(
    expr: &RecExpr<Math>,
    id: Id
) -> Option<TypeSpecifierNonArray> {
    let variable_types = log_lock!("inferring types", crate::VARIABLE_TYPES);
    let function_signatures = log_lock!("inferring types", crate::FUNCTION_SIGNATURES);
    TypeInference::new(Nodes::RecExpr(expr), &variable_types, &function_signatures).type_of(id)
}

/// GLSL types of all nodes of an extracted expression, indexed by id
pub(crate) fn infer_all_glsl_types_recexpr(
    expr: &RecExpr<Math>
) -> Vec<Option<TypeSpecifierNonArray>> {
    let variable_types = log_lock!("inferring types", crate::VARIABLE_TYPES);
    let function_signatures = log_lock!("inferring types", crate::FUNCTION_SIGNATURES);
    let mut inference = TypeInference::new(
        Nodes::RecExpr(expr),
        &variable_types,
        &function_signatures
    );
    (0..expr.as_ref().len()).map(|index| inference.type_of(Id::from(index))).collect()
}

/// number of array dimensions of the value at `id` of an extracted expression (0 = not an array),
/// `None` if unknown
pub(crate) fn get_array_dimensions_recexpr(expr: &RecExpr<Math>, id: Id) -> Option<usize> {
    let variable_types = log_lock!("inferring types", crate::VARIABLE_TYPES);
    let function_signatures = log_lock!("inferring types", crate::FUNCTION_SIGNATURES);
    TypeInference::new(
        Nodes::RecExpr(expr),
        &variable_types,
        &function_signatures
    ).array_dimensions(id)
}

/// number of array dimensions of e-class `id` (0 = not an array), `None` if unknown
#[cfg(test)] // only the e-graph analysis infers on the e-graph, through `infer_enode_type_egraph`
pub(crate) fn get_array_dimensions_egraph(
    egraph: &EGraph<Math, GlslAnalysis>,
    id: Id
) -> Option<usize> {
    let variable_types = log_lock!("inferring types", crate::VARIABLE_TYPES);
    let function_signatures = log_lock!("inferring types", crate::FUNCTION_SIGNATURES);
    TypeInference::new(
        Nodes::EGraph(egraph),
        &variable_types,
        &function_signatures
    ).array_dimensions(id)
}
