// e-graph nodes
use egg::{ Id, Language };

use crate::{ GlslAnalysis, Math::{ self, * } };

// Cost = number of GPU (AMD RDNA3) vector instructions
// transcendental count 4x
//
// Sources:
//   [ISA]  AMD RDNA3 ISA guide: https://docs.amd.com/v/u/en-US/rdna3-shader-instruction-set-architecture-feb-2023_0
//   [RDNA] AMD RDNA slides: https://gpuopen.com/download/RDNA_Architecture_public.pdf
//   [MESA] how Mesa expands GLSL built-ins (src/compiler/spirv/vtn_glsl450.c,
//          src/compiler/nir/nir_builtin_builder.{c,h}): https://gitlab.freedesktop.org/mesa/mesa
//   [GLSL] GLSL 4.60 spec: https://registry.khronos.org/OpenGL/specs/gl/GLSLangSpec.4.60.html
//   [RX7900] RX 7900 XTX specs (96 CU, 384 texture units, 960 GT/s):
//          https://www.amd.com/en/products/graphics/desktops/radeon/7000-series/amd-radeon-rx-7900xtx.html

const BIG: f64 = 100_000_000.0;
const SMALL: f64 = 0.001;

const OTHER: f64 = 1.0;
/// Integer `/` and `%`
const DIV_REM: f64 = 20.0;

/// One vector instruction
const VECTOR_OP: f64 = 1.0;

/// exp2, log2, rcp, rsq, sqrt, sin, cos run at 1/4 rate [RDNA]
const TRANSCENDENTAL: f64 = 4.0;

/// a / b = a * (1 / b)
const FLOAT_DIV: f64 = TRANSCENDENTAL + VECTOR_OP;

/// exp / log = exp2 / log2 with a multiply
const FLOAT_EXP_LOG: f64 = VECTOR_OP + TRANSCENDENTAL;

/// Hardware sin / cos take input scaled by 1 / 2pi, so one extra multiply
const FLOAT_SIN_COS: f64 = VECTOR_OP + TRANSCENDENTAL;

/// floor, ceil, trunc, round, fract: one instruction
const FLOAT_ROUND: f64 = VECTOR_OP;

/// sign(x): 2 compares + 2 selects
const FLOAT_SIGN: f64 = 4.0 * VECTOR_OP;

/// texture lookup (bilinear, cache hit): per compute unit 64 vector lanes / clock [RDNA]
const TEXTURE_FETCH: f64 = 16.0 * VECTOR_OP;

/// n multiplies + (n - 1) adds
fn float_dot(components: f64) -> f64 {
    (2.0 * components - 1.0) * VECTOR_OP
}

/// sqrt(dot(v, v))
fn float_length(components: f64) -> f64 {
    float_dot(components) + TRANSCENDENTAL
}

/// [MESA] range reduction + polynomial: 11 ops + rcp
const FLOAT_ATAN: f64 = 11.0 * VECTOR_OP + TRANSCENDENTAL;

/// [MESA] piecewise polynomial approximation: 14 ops + sqrt + div + sign
const FLOAT_ASIN: f64 = 14.0 * VECTOR_OP + TRANSCENDENTAL + FLOAT_DIV + FLOAT_SIGN;

/// [MESA] pi/2 - asin approximation: 7 ops + sqrt + sign
const FLOAT_ACOS: f64 = 7.0 * VECTOR_OP + TRANSCENDENTAL + FLOAT_SIGN;

/// [MESA] cofactor expansion: mat2 = 3, mat3 = 14, mat4 = 63
fn matrix_determinant(order: f64) -> f64 {
    if order <= 1.0 {
        0.0
    } else if order <= 2.0 {
        2.0 * VECTOR_OP + VECTOR_OP
    } else {
        order * (matrix_determinant(order - 1.0) + VECTOR_OP) + (order - 1.0) * VECTOR_OP
    }
}

/// [MESA] adjugate * (1 / det): mat2 = 11, mat3 = 54, mat4 = 307
fn matrix_inverse(order: f64) -> f64 {
    matrix_determinant(order) +
        TRANSCENDENTAL +
        order * order * (matrix_determinant(order - 1.0) + VECTOR_OP)
}

/// Size of an argument for `builtin_call_cost`
fn cost_size(t: &glsl::syntax::TypeSpecifierNonArray) -> Option<usize> {
    use glsl::syntax::TypeSpecifierNonArray as T;
    crate::glsl_helpers::get_component_count(t).or(match t {
        T::Mat2 | T::DMat2 => Some(2),
        T::Mat3 | T::DMat3 => Some(3),
        T::Mat4 | T::DMat4 => Some(4),
        _ => None,
    })
}

/// Cost of calling a built-in function without its arguments.
fn builtin_call_cost(name: &str, components: Option<usize>) -> Option<f64> {
    // unknown type: assume vec3 / mat3
    let n = components.unwrap_or(3) as f64;
    if let Some(cost) = component_wise_cost(name) {
        return Some(cost * n);
    }
    Some(match name {
        "transpose" => SMALL,

        "dot" => float_dot(n),
        // 2 multiplies + 1 subtract per component
        "cross" => 9.0 * VECTOR_OP,
        "length" => float_length(n),
        // subtract + length
        "distance" => n * VECTOR_OP + float_length(n),
        // length + rcp + multiply per component
        "normalize" => float_length(n) + TRANSCENDENTAL + n * VECTOR_OP,
        // I - 2 * dot(N, I) * N
        "reflect" => float_dot(n) + VECTOR_OP + n * VECTOR_OP,
        "refract" => float_dot(n) + 5.0 * VECTOR_OP + 3.0 * n * VECTOR_OP + TRANSCENDENTAL,
        // dot, compare, select per component
        "faceforward" => float_dot(n) + VECTOR_OP + n * VECTOR_OP,

        "determinant" => matrix_determinant(n),
        "inverse" => matrix_inverse(n),

        // one lookup, whatever the size of the coordinates
        | "texture"
        | "textureOffset"
        | "textureProj"
        | "textureProjOffset"
        | "textureLod"
        | "textureLodOffset"
        | "textureProjLod"
        | "textureProjLodOffset"
        | "textureGrad"
        | "textureGradOffset"
        | "textureProjGrad"
        | "textureProjGradOffset"
        | "textureGather"
        | "textureGatherOffset"
        | "textureGatherOffsets"
        | "texelFetch"
        | "texelFetchOffset"
        | "texture2D"
        | "texture2DLod"
        | "texture2DProj"
        | "texture3D"
        | "textureCube" => TEXTURE_FETCH,
        _ => {
            return None;
        }
    })
}

/// Cost of one component of a component-wise built-in
fn component_wise_cost(name: &str) -> Option<f64> {
    Some(match name {
        "exp2" | "log2" | "inversesqrt" | "sqrt" => TRANSCENDENTAL,
        "sin" | "cos" => FLOAT_SIN_COS,
        "min" | "max" => VECTOR_OP,
        "clamp" => 2.0 * VECTOR_OP,
        "floor" | "ceil" | "round" | "trunc" | "roundEven" | "fract" => FLOAT_ROUND,
        // a modifier of another instruction
        "abs" => 0.0,

        "exp" | "log" => FLOAT_EXP_LOG,
        // exp2(y * log2(x))
        "pow" => TRANSCENDENTAL + VECTOR_OP + TRANSCENDENTAL,
        // x - y * floor(x / y)
        "mod" => FLOAT_DIV + FLOAT_ROUND + VECTOR_OP,
        // x * (1 - a) + y * a
        "mix" => 3.0 * VECTOR_OP,
        // compare + select
        "step" => 2.0 * VECTOR_OP,
        "sign" => FLOAT_SIGN,
        // t = (x - e0) / (e1 - e0); t * t * (3 - 2t)
        "smoothstep" => 5.0 * VECTOR_OP + FLOAT_DIV,
        // sin / cos
        "tan" => VECTOR_OP + 2.0 * TRANSCENDENTAL + FLOAT_DIV,
        "asin" => FLOAT_ASIN,
        "acos" => FLOAT_ACOS,
        // atan(y_over_x) only, atan(y, x) is not detected
        "atan" => FLOAT_ATAN,
        // 0.5 * (e^x -+ e^-x)
        "sinh" | "cosh" => 2.0 * FLOAT_EXP_LOG + 2.0 * VECTOR_OP,
        // (e^x - e^-x) / (e^x + e^-x) with x clamped
        "tanh" => 2.0 * FLOAT_EXP_LOG + 5.0 * VECTOR_OP + FLOAT_DIV,
        // sign(x) * log(|x| + sqrt(x * x + 1))
        "asinh" => 3.0 * VECTOR_OP + TRANSCENDENTAL + FLOAT_EXP_LOG + FLOAT_SIGN,
        // log(x + sqrt(x * x - 1))
        "acosh" => 2.0 * VECTOR_OP + TRANSCENDENTAL + FLOAT_EXP_LOG,
        // 0.5 * log((1 + x) / (1 - x))
        "atanh" => 3.0 * VECTOR_OP + FLOAT_DIV + FLOAT_EXP_LOG,
        _ => {
            return None;
        }
    })
}

pub struct CostFn<'a> {
    pub egraph: &'a egg::EGraph<Math, GlslAnalysis>,
}

fn is_integer_type(ty: Option<&glsl::syntax::TypeSpecifierNonArray>) -> bool {
    ty.and_then(crate::glsl_helpers::get_component_type).is_some_and(|t| {
        matches!(
            t,
            glsl::syntax::TypeSpecifierNonArray::Int | glsl::syntax::TypeSpecifierNonArray::UInt
        )
    })
}

/// Cost of a built-in call without its arguments
pub(crate) fn call_cost<'a>(
    name: &str,
    ids: &[Id],
    type_of: impl Fn(Id) -> Option<&'a glsl::syntax::TypeSpecifierNonArray>
) -> Option<f64> {
    // the widest argument, e.g. vec3 for smoothstep(0.0, 1.0, v)
    let components = ids
        .iter()
        .skip(1)
        .filter_map(|arg| type_of(*arg))
        .filter_map(cost_size)
        .max();
    builtin_call_cost(name, components)
}

/// `operation_cost` per component of the widest operand (n * n for a matrix),
/// with integer `/` costing like `%` and a matrix product computed with dot products
pub(crate) fn typed_operation_cost<'a>(
    node: &Math,
    type_of: impl Fn(Id) -> Option<&'a glsl::syntax::TypeSpecifierNonArray>
) -> f64 {
    use crate::glsl_helpers::get_component_count;
    let types: Vec<_> = node.children().iter().filter_map(|id| type_of(*id)).collect();
    let matrices = types
        .iter()
        .filter(|t| get_component_count(t).is_none() && cost_size(t).is_some())
        .count();
    let vectors = types
        .iter()
        .filter(|t| get_component_count(t).is_some_and(|c| c > 1))
        .count();
    // unknown type: assume vec3, as for the built-ins
    let n = types.iter().filter_map(|t| cost_size(t)).max().unwrap_or(3) as f64;
    let components = if matrices > 0 { n * n } else { n };
    match node {
        Div([a, _]) | AssignDiv([a, _]) if is_integer_type(type_of(*a)) => DIV_REM * components,
        // matrix * matrix: n * n dot products, matrix * vector: n dot products
        Mult(_) | AssignMult(_) if matrices == 2 => n * n * float_dot(n),
        Mult(_) | AssignMult(_) if matrices == 1 && vectors == 1 => n * float_dot(n),
        | Add(_)
        | Sub(_)
        | Mult(_)
        | Div(_)
        | Mod(_)
        | AssignAdd(_)
        | AssignSub(_)
        | AssignMult(_)
        | AssignDiv(_)
        | AssignMod(_)
        | Inc(_)
        | Dec(_)
        | PostInc(_)
        | PostDec(_)
        | LShift(_)
        | RShift(_)
        | AssignLShift(_)
        | AssignRShift(_)
        | BitOr(_)
        | BitXor(_)
        | BitAnd(_)
        | Complement(_)
        | AssignAnd(_)
        | AssignXor(_)
        | AssignOr(_)
        | Equal(_)
        | NonEqual(_) => operation_cost(node) * components,
        _ => operation_cost(node),
    }
}

impl egg::CostFunction<Math> for CostFn<'_> {
    type Cost = f64;

    fn cost<C>(&mut self, enode: &Math, mut costs: C) -> Self::Cost where C: FnMut(Id) -> Self::Cost {
        if crate::glsl_helpers::is_constant_expression(self.egraph, enode) {
            return enode.fold(SMALL, |sum, i| sum + costs(i));
        }

        let egraph = self.egraph;
        let type_of = |id: Id| egraph[id].data.ty.as_ref();

        let cost = match enode {
            FunCall(ids) =>
                ids
                    .first()
                    .and_then(|name_id| {
                        egraph[*name_id].nodes.iter().find_map(|node| {
                            match node {
                                Identifier(name) => call_cost(name, ids, type_of),
                                _ => None,
                            }
                        })
                    })
                    .map_or(1.0, |cost| cost - SMALL),
            _ => typed_operation_cost(enode, type_of),
        };

        enode.fold(cost, |sum, i| sum + costs(i))
    }
}

/// Cost of the operation of `enode` alone, without its children.
fn operation_cost(enode: &Math) -> f64 {
    match enode {
        // arithmetic, shifts, bitwise: one instruction
        Add(_) | Sub(_) | Mult(_) | AssignAdd(_) | AssignSub(_) | AssignMult(_) => VECTOR_OP,
        Inc(_) | Dec(_) | PostInc(_) | PostDec(_) => VECTOR_OP,
        // one instruction too, but slightly cheaper so a tie with a multiply goes to the shift
        LShift(_) | RShift(_) | AssignLShift(_) | AssignRShift(_) => VECTOR_OP - SMALL,
        | BitOr(_)
        | BitXor(_)
        | BitAnd(_)
        | Complement(_)
        | AssignAnd(_)
        | AssignXor(_)
        | AssignOr(_) => VECTOR_OP,

        // Expr
        | FloatConstant(_)
        | IntConstant(_)
        | UIntConstant(_)
        | BoolConstant(_)
        | Identifier(_)
        | NoIdentifier => SMALL,
        Vec2(_) | Vec3(_) | Vec4(_) => SMALL,

        // binary
        // float `/`; integer `/` is handled in `CostFn`
        Div(_) => FLOAT_DIV,
        Mod(_) => DIV_REM,
        LT(_) | GT(_) | LTE(_) | GTE(_) | Equal(_) | NonEqual(_) => VECTOR_OP,
        Or(_) | Xor(_) | And(_) => VECTOR_OP,

        // unary
        // negation is a modifier of another instruction
        Plus(_) | Minus(_) => SMALL,
        Not(_) => VECTOR_OP,

        // assignments
        AssignEqual(_) => SMALL,
        AssignDiv(_) => FLOAT_DIV,
        AssignMod(_) => DIV_REM,

        // the cost of a call depends on the called function
        FunCall(_) => OTHER,

        // with unrolling, a loop must cost more than its unrolled form, so that form is extracted;
        // without it, no rule changes loops, so they cost like any other statement
        IterationStatementWhile(_) | IterationStatementDoWhile(_) | IterationStatementFor(_) => {
            if crate::sets::unroll_factor() > 0 { BIG } else { 1.0 }
        }
        UnrolledIterationStatementFor(_) => 1.0,

        // statements created or matched by the rules (loop unrolling)
        | Statement(_)
        | CompoundStatement(_)
        | SimpleStatement(_)
        | IterationStatement(_)
        | ForInitStatement(_)
        | ForRestStatement(_)
        | Condition(_) => 1.0,

        | NoExpr
        | TypeName(_)
        | NoTypeName
        | TypeSpecifierNonArray(_)
        | TypeSpecifierNonArrayOther(_)
        | TypeSpecifier(_)
        | StructSpecifier(_)
        | StructFieldSpecifier(_)
        | ArrayedIdentifier(_)
        | NoArrayedIdentifier
        | TypeQualifier(_)
        | TypeQualifierSpec(_)
        | NoTypeQualifier
        | StorageQualifier(_)
        | PrecisionQualifier(_)
        | InterpolationQualifier(_)
        | InvariantQualifier(_)
        | PreciseQualifier(_)
        | Layout(_)
        | LayoutQualifierSpec(_)
        | SharedQualifier(_)
        | LayoutQualifierSpecIdentifier(_)
        | FullySpecifiedType(_)
        | ArraySpecifier(_)
        | NoArraySpecifier
        | ArraySpecifierUnsized
        | ArraySpecifierExplicitlySized(_)
        | Declaration(_)
        | FunctionPrototype(_) => SMALL,
        | FunctionParameterDeclaration(_)
        | FunctionParameterDeclarationNamed(_)
        | FunctionParameterDeclarationUnnamed(_)
        | FunctionParameterDeclarator(_)
        | InitDeclaratorList(_)
        | SingleDeclaration(_)
        | SingleDeclarationNoType(_)
        | Initializer(_)
        | NoInitializer
        | InitializerSimple(_)
        | InitializerList(_)
        | Precision(_)
        | Block(_)
        | Global(_) => SMALL,
        // no rule creates, removes or matches these: the same cost in every equivalent
        // program, so they do not affect the extraction
        | Ternary(_)
        | Index(_)
        | Unsized(_)
        | Field(_)
        | Comma(_)
        | TranslationUnit(_)
        | ExternalDeclaration(_)
        | Preprocessor(_)
        | Version(_)
        | Math::Define(_)
        | FunctionDefinition(_)
        | NoStatement
        | StatementList(_)
        | SelectionStatement(_)
        | SelectionRestStatement(_)
        | SelectionRestStatementElse(_)
        | SwitchStatement(_)
        | SwitchBody(_)
        | SwitchHead(_)
        | CaseLabel(_)
        | CaseLabelDefault
        | NoCondition
        | ConditionAssignment(_)
        | JumpStatement(_)
        | Continue
        | Break
        | Return(_)
        | Discard
        | ProfileCore
        | ProfileCompatibility
        | ProfileEs
        | ProfileNone
        | DefineObjectLike(_)
        | DefineFunctionLike(_)
        | DefineValue(_)
        | DefineArgs(_) => SMALL,
    }
}
