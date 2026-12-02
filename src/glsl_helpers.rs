// e-graphs
use egg::{ EGraph, Id, Language };
// the GLSL AST
use glsl::syntax::{
    self,
    InterpolationQualifier,
    PrecisionQualifier,
    StorageQualifier,
    TypeSpecifierNonArray,
};

use crate::{ log_error_and_skip_opt, log_lock, GlslAnalysis, Math };

// keywords

/// helper mappings that are used in `add_to_rec`, `to_glsl`, and `from_egraph` when convertin to/from GLSL
pub trait GlslKeyword: Sized {
    fn keyword(&self) -> &'static str;
    fn from_keyword(s: &str) -> Option<Self>;
}

impl GlslKeyword for PrecisionQualifier {
    fn keyword(&self) -> &'static str {
        match self {
            PrecisionQualifier::High => "highp",
            PrecisionQualifier::Medium => "mediump",
            PrecisionQualifier::Low => "lowp",
        }
    }

    fn from_keyword(s: &str) -> Option<Self> {
        Some(match s {
            "highp" => PrecisionQualifier::High,
            "mediump" => PrecisionQualifier::Medium,
            "lowp" => PrecisionQualifier::Low,
            _ => {
                return None;
            }
        })
    }
}

impl GlslKeyword for InterpolationQualifier {
    fn keyword(&self) -> &'static str {
        match self {
            InterpolationQualifier::Smooth => "smooth",
            InterpolationQualifier::Flat => "flat",
            InterpolationQualifier::NoPerspective => "noperspective",
        }
    }

    fn from_keyword(s: &str) -> Option<Self> {
        Some(match s {
            "smooth" => InterpolationQualifier::Smooth,
            "flat" => InterpolationQualifier::Flat,
            "noperspective" => InterpolationQualifier::NoPerspective,
            _ => {
                return None;
            }
        })
    }
}

impl GlslKeyword for StorageQualifier {
    fn keyword(&self) -> &'static str {
        match self {
            StorageQualifier::Const => "const",
            StorageQualifier::InOut => "inout",
            StorageQualifier::In => "in",
            StorageQualifier::Out => "out",
            StorageQualifier::Centroid => "centroid",
            StorageQualifier::Patch => "patch",
            StorageQualifier::Sample => "sample",
            StorageQualifier::Uniform => "uniform",
            StorageQualifier::Attribute => "attribute",
            StorageQualifier::Varying => "varying",
            StorageQualifier::Buffer => "buffer",
            StorageQualifier::Shared => "shared",
            StorageQualifier::Coherent => "coherent",
            StorageQualifier::Volatile => "volatile",
            StorageQualifier::Restrict => "restrict",
            StorageQualifier::ReadOnly => "readonly",
            StorageQualifier::WriteOnly => "writeonly",
            StorageQualifier::Subroutine(_) => {
                log_error_and_skip_opt!("qualifiers", "unsupported StorageQualifier: {self:?}");
                "subroutine"
            }
        }
    }

    fn from_keyword(s: &str) -> Option<Self> {
        Some(match s {
            "const" => StorageQualifier::Const,
            "inout" => StorageQualifier::InOut,
            "in" => StorageQualifier::In,
            "out" => StorageQualifier::Out,
            "centroid" => StorageQualifier::Centroid,
            "patch" => StorageQualifier::Patch,
            "sample" => StorageQualifier::Sample,
            "uniform" => StorageQualifier::Uniform,
            "attribute" => StorageQualifier::Attribute,
            "varying" => StorageQualifier::Varying,
            "buffer" => StorageQualifier::Buffer,
            "shared" => StorageQualifier::Shared,
            "coherent" => StorageQualifier::Coherent,
            "volatile" => StorageQualifier::Volatile,
            "restrict" => StorageQualifier::Restrict,
            "readonly" => StorageQualifier::ReadOnly,
            "writeonly" => StorageQualifier::WriteOnly,
            _ => {
                return None;
            }
        })
    }
}

/// Generates `GlslKeyword for TypeSpecifierNonArray` from `Variant => "keyword"` pairs, so both
/// directions come from one list.
macro_rules! type_keywords {
    ($($variant:ident => $keyword:literal,)*) => {
        impl GlslKeyword for TypeSpecifierNonArray {
            /// `Vec2` -> `vec2`; `""` for `Struct` and `TypeName`, which have no keyword
            fn keyword(&self) -> &'static str {
                match self {
                    $(TypeSpecifierNonArray::$variant => $keyword,)*
                    TypeSpecifierNonArray::Struct(_) | TypeSpecifierNonArray::TypeName(_) => "",
                }
            }

            /// `vec2` -> `Vec2`, `None` for names that are not built-in types
            fn from_keyword(s: &str) -> Option<Self> {
                Some(match s {
                    $($keyword => TypeSpecifierNonArray::$variant,)*
                    _ => {
                        return None;
                    }
                })
            }
        }
    };
}

type_keywords! {
    Void => "void",
    Bool => "bool",
    Int => "int",
    UInt => "uint",
    Float => "float",
    Double => "double",

    Vec2 => "vec2",
    Vec3 => "vec3",
    Vec4 => "vec4",
    DVec2 => "dvec2",
    DVec3 => "dvec3",
    DVec4 => "dvec4",
    BVec2 => "bvec2",
    BVec3 => "bvec3",
    BVec4 => "bvec4",
    IVec2 => "ivec2",
    IVec3 => "ivec3",
    IVec4 => "ivec4",
    UVec2 => "uvec2",
    UVec3 => "uvec3",
    UVec4 => "uvec4",

    Mat2 => "mat2",
    Mat3 => "mat3",
    Mat4 => "mat4",
    Mat23 => "mat2x3",
    Mat24 => "mat2x4",
    Mat32 => "mat3x2",
    Mat34 => "mat3x4",
    Mat42 => "mat4x2",
    Mat43 => "mat4x3",
    DMat2 => "dmat2",
    DMat3 => "dmat3",
    DMat4 => "dmat4",
    DMat23 => "dmat2x3",
    DMat24 => "dmat2x4",
    DMat32 => "dmat3x2",
    DMat34 => "dmat3x4",
    DMat42 => "dmat4x2",
    DMat43 => "dmat4x3",

    Sampler1D => "sampler1D",
    Image1D => "image1D",
    Sampler2D => "sampler2D",
    Image2D => "image2D",
    Sampler3D => "sampler3D",
    Image3D => "image3D",
    SamplerCube => "samplerCube",
    ImageCube => "imageCube",
    Sampler2DRect => "sampler2DRect",
    Image2DRect => "image2DRect",
    Sampler1DArray => "sampler1DArray",
    Image1DArray => "image1DArray",
    Sampler2DArray => "sampler2DArray",
    Image2DArray => "image2DArray",
    SamplerBuffer => "samplerBuffer",
    ImageBuffer => "imageBuffer",
    Sampler2DMS => "sampler2DMS",
    Image2DMS => "image2DMS",
    Sampler2DMSArray => "sampler2DMSArray",
    Image2DMSArray => "image2DMSArray",
    SamplerCubeArray => "samplerCubeArray",
    ImageCubeArray => "imageCubeArray",
    Sampler1DShadow => "sampler1DShadow",
    Sampler2DShadow => "sampler2DShadow",
    Sampler2DRectShadow => "sampler2DRectShadow",
    Sampler1DArrayShadow => "sampler1DArrayShadow",
    Sampler2DArrayShadow => "sampler2DArrayShadow",
    SamplerCubeShadow => "samplerCubeShadow",
    SamplerCubeArrayShadow => "samplerCubeArrayShadow",

    ISampler1D => "isampler1D",
    IImage1D => "iimage1D",
    ISampler2D => "isampler2D",
    IImage2D => "iimage2D",
    ISampler3D => "isampler3D",
    IImage3D => "iimage3D",
    ISamplerCube => "isamplerCube",
    IImageCube => "iimageCube",
    ISampler2DRect => "isampler2DRect",
    IImage2DRect => "iimage2DRect",
    ISampler1DArray => "isampler1DArray",
    IImage1DArray => "iimage1DArray",
    ISampler2DArray => "isampler2DArray",
    IImage2DArray => "iimage2DArray",
    ISamplerBuffer => "isamplerBuffer",
    IImageBuffer => "iimageBuffer",
    ISampler2DMS => "isampler2DMS",
    IImage2DMS => "iimage2DMS",
    ISampler2DMSArray => "isampler2DMSArray",
    IImage2DMSArray => "iimage2DMSArray",
    ISamplerCubeArray => "isamplerCubeArray",
    IImageCubeArray => "iimageCubeArray",

    AtomicUInt => "atomic_uint",
    USampler1D => "usampler1D",
    UImage1D => "uimage1D",
    USampler2D => "usampler2D",
    UImage2D => "uimage2D",
    USampler3D => "usampler3D",
    UImage3D => "uimage3D",
    USamplerCube => "usamplerCube",
    UImageCube => "uimageCube",
    USampler2DRect => "usampler2DRect",
    UImage2DRect => "uimage2DRect",
    USampler1DArray => "usampler1DArray",
    UImage1DArray => "uimage1DArray",
    USampler2DArray => "usampler2DArray",
    UImage2DArray => "uimage2DArray",
    USamplerBuffer => "usamplerBuffer",
    UImageBuffer => "uimageBuffer",
    USampler2DMS => "usampler2DMS",
    UImage2DMS => "uimage2DMS",
    USampler2DMSArray => "usampler2DMSArray",
    UImage2DMSArray => "uimage2DMSArray",
    USamplerCubeArray => "usamplerCubeArray",
    UImageCubeArray => "uimageCubeArray",
}

// types

pub(crate) fn is_scalar(t: &TypeSpecifierNonArray) -> bool {
    get_component_count(t) == Some(1)
}

pub(crate) fn is_matrix(t: &TypeSpecifierNonArray) -> bool {
    matches!(
        t,
        TypeSpecifierNonArray::Mat2 |
            TypeSpecifierNonArray::Mat3 |
            TypeSpecifierNonArray::Mat4 |
            TypeSpecifierNonArray::Mat23 |
            TypeSpecifierNonArray::Mat24 |
            TypeSpecifierNonArray::Mat32 |
            TypeSpecifierNonArray::Mat34 |
            TypeSpecifierNonArray::Mat42 |
            TypeSpecifierNonArray::Mat43 |
            TypeSpecifierNonArray::DMat2 |
            TypeSpecifierNonArray::DMat3 |
            TypeSpecifierNonArray::DMat4 |
            TypeSpecifierNonArray::DMat23 |
            TypeSpecifierNonArray::DMat24 |
            TypeSpecifierNonArray::DMat32 |
            TypeSpecifierNonArray::DMat34 |
            TypeSpecifierNonArray::DMat42 |
            TypeSpecifierNonArray::DMat43
    )
}

/// size of a square float matrix (`mat3` -> 3), `None` for other types.
pub(crate) fn get_square_matrix_size(t: &TypeSpecifierNonArray) -> Option<usize> {
    use TypeSpecifierNonArray as T;
    match t {
        T::Mat2 => Some(2),
        T::Mat3 => Some(3),
        T::Mat4 => Some(4),
        _ => None,
    }
}

/// component type of a scalar or vector type (`vec3` -> `float`, `int` -> `int`), `None` otherwise.
pub(crate) fn get_component_type(t: &TypeSpecifierNonArray) -> Option<TypeSpecifierNonArray> {
    use TypeSpecifierNonArray as T;
    Some(match t {
        T::Float | T::Vec2 | T::Vec3 | T::Vec4 => T::Float,
        T::Int | T::IVec2 | T::IVec3 | T::IVec4 => T::Int,
        T::UInt | T::UVec2 | T::UVec3 | T::UVec4 => T::UInt,
        T::Bool | T::BVec2 | T::BVec3 | T::BVec4 => T::Bool,
        _ => {
            return None;
        }
    })
}

/// number of components of a scalar (1) or vector type, `None` for other types
pub(crate) fn get_component_count(t: &TypeSpecifierNonArray) -> Option<usize> {
    use TypeSpecifierNonArray as T;
    Some(match t {
        T::Float | T::Int | T::UInt | T::Bool => 1,
        T::Vec2 | T::IVec2 | T::UVec2 | T::BVec2 => 2,
        T::Vec3 | T::IVec3 | T::UVec3 | T::BVec3 => 3,
        T::Vec4 | T::IVec4 | T::UVec4 | T::BVec4 => 4,
        _ => {
            return None;
        }
    })
}

/// scalar or vector type with `component` components, e.g. (`float`, 3) -> `vec3`.
pub(crate) fn get_type_from_components(
    component: &TypeSpecifierNonArray,
    size: usize
) -> Option<TypeSpecifierNonArray> {
    use TypeSpecifierNonArray as T;
    Some(match (component, size) {
        (t, 1) => t.clone(),
        (T::Float, 2) => T::Vec2,
        (T::Float, 3) => T::Vec3,
        (T::Float, 4) => T::Vec4,
        (T::Int, 2) => T::IVec2,
        (T::Int, 3) => T::IVec3,
        (T::Int, 4) => T::IVec4,
        (T::UInt, 2) => T::UVec2,
        (T::UInt, 3) => T::UVec3,
        (T::UInt, 4) => T::UVec4,
        (T::Bool, 2) => T::BVec2,
        (T::Bool, 3) => T::BVec3,
        (T::Bool, 4) => T::BVec4,
        _ => {
            return None;
        }
    })
}

/// Type and number of components of the vector constructor `name`, e.g. `ivec3` -> (`ivec3`, 3).
pub(crate) fn get_vector_constructor_type(name: &str) -> Option<(TypeSpecifierNonArray, usize)> {
    let constructed_type = TypeSpecifierNonArray::from_keyword(name)?;
    let size = get_component_count(&constructed_type).filter(|size| *size > 1)?;
    Some((constructed_type, size))
}

// swizzles

pub(crate) const SWIZZLE_SETS: [&str; 3] = ["xyzw", "rgba", "stpq"];

pub(crate) fn is_swizzle(name: &str) -> bool {
    (1..=4).contains(&name.len()) &&
        SWIZZLE_SETS.iter().any(|set| name.chars().all(|c| set.contains(c)))
}

// built-in functions

/// Built-in functions which call with constant arguments is a constant expression
const PURE_BUILTINS: &[&str] = &[
    "abs",
    "sign",
    "floor",
    "ceil",
    "fract",
    "round",
    "trunc",
    "mod",
    "min",
    "max",
    "clamp",
    "mix",
    "step",
    "smoothstep",
    "radians",
    "degrees",
    "sin",
    "cos",
    "tan",
    "asin",
    "acos",
    "atan",
    "sinh",
    "cosh",
    "tanh",
    "asinh",
    "acosh",
    "atanh",
    "pow",
    "exp",
    "exp2",
    "log",
    "log2",
    "sqrt",
    "inversesqrt",
    "length",
    "distance",
    "dot",
    "cross",
    "normalize",
    "float",
    "int",
    "uint",
    "bool",
    "vec2",
    "vec3",
    "vec4",
    "ivec2",
    "ivec3",
    "ivec4",
    "uvec2",
    "uvec3",
    "uvec4",
    "bvec2",
    "bvec3",
    "bvec4",
    "mat2",
    "mat3",
    "mat4",
];

/// true if the GLSL built-in `name` changes state other than through an `out` parameter
/// (those are in `builtin_out_parameters`): images, atomics, barriers, geometry output.
pub(crate) fn is_state_changing_builtin(name: &str) -> bool {
    name.starts_with("atomic") ||
        name.starts_with("imageAtomic") ||
        name.contains("Barrier") ||
        matches!(
            name,
            "imageStore" |
                "barrier" |
                "EmitVertex" |
                "EndPrimitive" |
                "EmitStreamVertex" |
                "EndStreamPrimitive"
        )
}

/// Indices of the `out`/`inout` parameters of GLSL built-in functions.
pub(crate) fn builtin_out_parameters(name: &str) -> &'static [usize] {
    match name {
        "modf" | "frexp" => &[1],
        "uaddCarry" | "usubBorrow" => &[2],
        "umulExtended" | "imulExtended" => &[2, 3],
        _ => &[],
    }
}

// function parameters

/// True if the parameter is declared `out` or `inout`.
pub(crate) fn is_out_or_inout_parameter(parameter: &syntax::FunctionParameterDeclaration) -> bool {
    let qualifier = match parameter {
        syntax::FunctionParameterDeclaration::Named(qualifier, _) => qualifier,
        syntax::FunctionParameterDeclaration::Unnamed(qualifier, _) => qualifier,
    };

    qualifier
        .as_ref()
        .is_some_and(|qualifier| {
            qualifier.qualifiers.0
                .iter()
                .any(|spec| {
                    matches!(
                        spec,
                        syntax::TypeQualifierSpec::Storage(
                            syntax::StorageQualifier::Out | syntax::StorageQualifier::InOut
                        )
                    )
                })
        })
}

// e-graph nodes

/// Left and right side of an assignment (`=`, `*=`, ...).
pub(crate) fn assignment_operands(node: &Math) -> Option<(Id, Id)> {
    match node {
        | Math::AssignEqual([lhs, rhs])
        | Math::AssignMult([lhs, rhs])
        | Math::AssignDiv([lhs, rhs])
        | Math::AssignMod([lhs, rhs])
        | Math::AssignAdd([lhs, rhs])
        | Math::AssignSub([lhs, rhs])
        | Math::AssignLShift([lhs, rhs])
        | Math::AssignRShift([lhs, rhs])
        | Math::AssignAnd([lhs, rhs])
        | Math::AssignXor([lhs, rhs])
        | Math::AssignOr([lhs, rhs]) => Some((*lhs, *rhs)),
        _ => None,
    }
}

/// name of the function called by a `call` node (its first child)
pub(crate) fn called_function<'a>(
    egraph: &'a EGraph<Math, GlslAnalysis>,
    ids: &[Id]
) -> Option<&'a str> {
    let name_id = ids.first()?;
    egraph[*name_id].nodes.iter().find_map(|node| {
        match node {
            Math::Identifier(name) => Some(name.as_str()),
            _ => None,
        }
    })
}

/// true if `enode` is a constant expression: its value is the same for every invocation (pixel)
/// of a draw.
pub(crate) fn is_constant_expression(egraph: &EGraph<Math, GlslAnalysis>, enode: &Math) -> bool {
    let constant = |id: &Id| egraph[*id].data.constant_expression;

    match enode {
        | Math::FloatConstant(_)
        | Math::IntConstant(_)
        | Math::UIntConstant(_)
        | Math::BoolConstant(_) => true,

        Math::Identifier(name) => log_lock!("analysis", crate::CONST_VARIABLES).contains(name),

        | Math::Add(_)
        | Math::Sub(_)
        | Math::Mult(_)
        | Math::Div(_)
        | Math::Mod(_)
        | Math::Plus(_)
        | Math::Minus(_)
        | Math::Complement(_)
        | Math::LShift(_)
        | Math::RShift(_)
        | Math::BitAnd(_)
        | Math::BitOr(_)
        | Math::BitXor(_)
        | Math::Vec2(_)
        | Math::Vec3(_)
        | Math::Vec4(_)
        | Math::Index(_) => enode.children().iter().all(constant),

        // `u.x`: the field name is not a value, only the object matters
        Math::Field([object, _]) => constant(object),

        Math::FunCall(ids) => {
            let Some((name_id, args)) = ids.split_first() else {
                return false;
            };
            let is_pure = || {
                egraph[*name_id].nodes
                    .iter()
                    .any(
                        |node|
                            matches!(node, Math::Identifier(name) if PURE_BUILTINS.contains(&name.as_str()))
                    )
            };
            args.iter().all(constant) && is_pure()
        }

        _ => false,
    }
}

// unique names of functions and variables

/// separates the function name from the id in a function scope key
const SCOPE_ID_SEPARATOR: char = '#';

/// separates the function scope key from the variable name in a mangled variable
pub(crate) const SCOPE_VARIABLE_SEPARATOR: char = '$';

/// Scope key `function#id` of the function `name` identified by `id`.
pub(crate) fn function_scope_key(name: &str, id: Id) -> String {
    format!("{name}{SCOPE_ID_SEPARATOR}{id}")
}

/// Function name of a function scope key `function#id`.
pub(crate) fn function_from_unique_name(key: &str) -> &str {
    key.split_once(SCOPE_ID_SEPARATOR)
        .map(|(name, _)| name)
        .unwrap_or(key)
}

/// Unique name `function#id$name` of a variable declared in the current function, or `name`
/// itself outside of functions, so same-named variables of different functions never collide.
pub(crate) fn var_to_unique_name(name: &str) -> String {
    let scope: std::sync::MutexGuard<'_, String> = log_lock!("adding to e-graph", crate::CURRENT_FUNCTION_SCOPE);
    if *scope == crate::GLOBAL_SCOPE {
        name.to_string()
    } else {
        format!("{scope}{SCOPE_VARIABLE_SEPARATOR}{name}")
    }
}

/// Original name of a variable from its unique name (removes the `function#id$` prefix).
pub fn var_from_unique_name(name: &str) -> &str {
    name.split_once(SCOPE_VARIABLE_SEPARATOR)
        .map(|(_, rest)| rest)
        .unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_keyword_and_from_keyword_are_inverse() {
        use TypeSpecifierNonArray as T;
        let types = [
            T::Void,
            T::Bool,
            T::Int,
            T::UInt,
            T::Float,
            T::Vec2,
            T::Vec4,
            T::IVec3,
            T::UVec2,
            T::BVec4,
            T::Mat3,
            T::Mat23,
            T::Mat43,
            T::Sampler2D,
            T::SamplerCube,
            T::ISampler2DArray,
            T::AtomicUInt,
        ];
        for t in types {
            let keyword = t.keyword();
            assert_eq!(TypeSpecifierNonArray::from_keyword(keyword), Some(t), "{keyword}");
        }
        assert_eq!(TypeSpecifierNonArray::DMat23.keyword(), "dmat2x3");
        assert_eq!(TypeSpecifierNonArray::from_keyword("MyStruct"), None);
    }
}

