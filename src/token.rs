// printing tokens
use std::fmt;

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Token::Identifier(s) => write!(f, "{s}"),
            Token::IntConstant(v) => write!(f, "{v}"),
            Token::UIntConstant(v) => write!(f, "{v}"),
            Token::FloatConstant(v) => write!(f, "{v}"),
            Token::BoolConstant(b) => write!(f, "{b}"),

            Token::Type(t) => write!(f, "{t:?}"),

            Token::Plus => write!(f, "+"),
            Token::Minus => write!(f, "-"),
            Token::Star => write!(f, "*"),
            Token::Slash => write!(f, "/"),
            Token::Percent => write!(f, "%"),

            Token::Equal => write!(f, "="),
            Token::EqOp => write!(f, "=="),
            Token::NeOp => write!(f, "!="),

            Token::LeftAngle => write!(f, "<"),
            Token::RightAngle => write!(f, ">"),
            Token::LeOp => write!(f, "<="),
            Token::GeOp => write!(f, ">="),

            Token::AndOp => write!(f, "&&"),
            Token::OrOp => write!(f, "||"),
            Token::XorOp => write!(f, "^^"),

            Token::Ampersand => write!(f, "&"),
            Token::Caret => write!(f, "^"),
            Token::VerticalBar => write!(f, "|"),

            Token::Bang => write!(f, "!"),
            Token::Tilde => write!(f, "~"),

            Token::Comma => write!(f, ","),
            Token::Dot => write!(f, "."),
            Token::Semicolon => write!(f, ";"),
            Token::Colon => write!(f, ":"),
            Token::Question => write!(f, "?"),

            Token::LeftParen => write!(f, "("),
            Token::RightParen => write!(f, ")"),
            Token::LeftBracket => write!(f, "["),
            Token::RightBracket => write!(f, "]"),
            Token::LeftBrace => write!(f, "{{"),
            Token::RightBrace => write!(f, "}}"),

            Token::If => write!(f, "if"),
            Token::Else => write!(f, "else"),
            Token::For => write!(f, "for"),
            Token::While => write!(f, "while"),
            Token::Return => write!(f, "return"),
            Token::Struct => write!(f, "struct"),

            Token::PreprocessorLine(s) => write!(f, "#{s}"),

            other => write!(f, "{other:?}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Type(Type),

    PreprocessorLine(String),

    Struct, // struct

    Const, // const
    Centroid, // centroid
    In, // in
    Out, // out
    InOut, // inout
    Uniform, // uniform
    Patch, // patch
    Sample, // sample
    Buffer, // buffer
    Shared, // shared
    Coherent, // coherent
    Volatile, // volatile
    Restrict, // restrict
    ReadOnly, // readonly
    WriteOnly, // writeonly
    Flat, // flat
    Smooth, // smooth
    Layout, // layout

    While,
    Break,
    Continue,
    Do,
    Else,
    For,
    If,
    Discard,
    Return,
    Switch,
    Case,
    Default,

    Identifier(String),
    // type name
    IntConstant(String),
    UIntConstant(String),
    FloatConstant(String),
    BoolConstant(bool),

    LeftOp, // <<
    RightOp, // >>
    IncOp, // ++
    DecOp, // --
    LeOp, // <=
    GeOp, // >=
    EqOp, // ==
    NeOp, // !=
    AndOp, // &&
    OrOp, // ||
    XorOp, // ^^
    MulAssign, // *=
    DivAssign, // /=
    AddAssign, // +=
    ModAssign, // %=
    LeftAssign, // <<=
    RightAssign, // >>=
    AndAssign, // &=
    XorAssign, // ^=
    OrAssign, // |=
    SubAssign, // -=

    LeftParen, // (
    RightParen, // )
    LeftBracket, // [
    RightBracket, // ]
    LeftBrace, // {
    RightBrace, // }

    Dot, // .
    Comma, // ,
    Colon, // :
    Equal, // =
    Semicolon, // ;
    Bang, // !
    Minus, // -
    Tilde, // ~
    Plus, // +

    Star, // *
    Slash, // /
    Percent, // %

    LeftAngle, // <
    RightAngle, // >

    VerticalBar, // |
    Caret, // ^
    Ampersand, // &
    Question, // ?

    Invariant, // invariant
    Precise, // precise
    Highp, // highp
    Mediump, // mediump
    Lowp, // lowp
    Precision,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Type {
    Void,
    Bool,
    Int,
    UInt,
    Float,

    Vec2,
    Vec3,
    Vec4,
    BVec2,
    BVec3,
    BVec4,
    IVec2,
    IVec3,
    IVec4,
    UVec2,
    UVec3,
    UVec4,

    Mat2,
    Mat3,
    Mat4,
    Mat2x2,
    Mat2x3,
    Mat2x4,
    Mat3x2,
    Mat3x3,
    Mat3x4,
    Mat4x2,
    Mat4x3,
    Mat4x4,

    AtomicUInt,

    Sampler2D,
    Sampler3D,
    SamplerCube,
    Sampler2DShadow,
    SamplerCubeShadow,
    Sampler2DArray,
    Sampler2DArrayShadow,

    ISampler2D,
    ISampler3D,
    ISamplerCube,
    ISampler2DArray,

    USampler2D,
    USampler3D,
    USamplerCube,
    USampler2DArray,

    SamplerBuffer,
    ISamplerBuffer,
    USamplerBuffer,

    SamplerCubeArray,
    SamplerCubeArrayShadow,
    ISamplerCubeArray,
    USamplerCubeArray,

    Sampler2DMS,
    ISampler2DMS,
    USampler2DMS,

    Sampler2DMSArray,
    ISampler2DMSArray,
    USampler2DMSArray,

    Image2D,
    IImage2D,
    UImage2D,

    Image3D,
    IImage3D,
    UImage3D,

    ImageCube,
    IImageCube,
    UImageCube,

    ImageBuffer,
    IImageBuffer,
    UImageBuffer,

    Image2DArray,
    IImage2DArray,
    UImage2DArray,

    ImageCubeArray,
    IImageCubeArray,
    UImageCubeArray,

    // new types
    FloatBounded(f32, f32),
    IntBounded(i32, i32),

    Mat2Ortho,
    Mat3Ortho,
    Mat4Ortho,

    Vec2Unit,
    Vec3Unit,
    Vec4Unit,
}
