// maps
use std::collections::HashMap;

// parser inputs
use chumsky::input::{ Stream, ValueInput };
// parser combinators
use chumsky::prelude::*;
// the GLSL AST
use glsl::syntax;

use crate::lexer::lexer;
use crate::log_error_and_skip_opt;
use crate::token::{ Token, Type };

/// Wraps lexed `tokens` into the input expected by parser
/// (`expr()`, `translation_unit()`, etc.).
pub fn to_token_stream(
    src: &str,
    tokens: Vec<(Token, SimpleSpan)>
) -> impl ValueInput<'static, Token = Token, Span = SimpleSpan> {
    let eof_span = SimpleSpan::new((), src.len()..src.len());
    Stream::from_iter(tokens).map(eof_span, |(t, s)| (t, s))
}

pub fn token_stream(
    src: &str
) -> Result<impl ValueInput<'static, Token = Token, Span = SimpleSpan>, Vec<Rich<'_, char>>> {
    lexer()
        .parse(src)
        .into_result()
        .map(|tokens| to_token_stream(src, tokens))
}

fn expr_and_assignment<'a, I>() -> (
        impl Parser<'a, I, syntax::Expr, extra::Err<Rich<'a, Token>>> + Clone,
        impl Parser<'a, I, syntax::Expr, extra::Err<Rich<'a, Token>>> + Clone,
    )
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    let mut assignment = Recursive::declare();
    let assignment_out = assignment.clone();

    let expression = recursive(move |expr| {
        // function to strip the floating-suffix from a numeric literal
        fn strip_suffix_f(s: &str) -> &str {
            s.strip_suffix('f')
                .or_else(|| s.strip_suffix('F'))
                .unwrap_or(s)
        }

        let literal = choice((
            (select! { Token::FloatConstant(v) => v }).try_map(|v: String, span| {
                let v = strip_suffix_f(&v);
                v.parse::<f32>()
                    .map(syntax::Expr::FloatConst)
                    .map_err(|_| Rich::custom(span, format!("invalid float: {}", v)))
            }),

            (select! { Token::IntConstant(v) => v }).try_map(|v: String, span| {
                v.parse::<u32>()
                    .map(|n| syntax::Expr::IntConst(n as i32))
                    .map_err(|_| Rich::custom(span, format!("invalid int: {}", v)))
            }),

            (select! { Token::UIntConstant(v) => v }).try_map(|v: String, span| {
                v.parse::<u32>()
                    .map(syntax::Expr::UIntConst)
                    .map_err(|_| Rich::custom(span, format!("invalid uint: {}", v)))
            }),

            (select! { Token::BoolConstant(v) => v }).map(syntax::Expr::BoolConst),
        ))
            .boxed();

        let ident =
            select! {
            Token::Identifier(name) => syntax::Expr::Variable(syntax::Identifier(name)),
        };

        let parens = expr.clone().delimited_by(just(Token::LeftParen), just(Token::RightParen));

        let type_primary = type_specifier_non_struct().map(|t| {
            let display_name = match &t {
                syntax::TypeSpecifierNonArray::TypeName(tn) => { tn.to_string() }
                syntax::TypeSpecifierNonArray::Struct(_s) => { format!("{:?}", t) }
                other => crate::glsl_helpers::GlslKeyword::keyword(other).to_string(),
            };
            syntax::Expr::Variable(syntax::Identifier(display_name))
        });

        // primary_expression :
        // variable_identifier
        // INTCONSTANT
        // UINTCONSTANT
        // FLOATCONSTANT
        // BOOLCONSTANT
        // LEFT_PAREN expression RIGHT_PAREN
        let primary: Boxed<'_, '_, I, syntax::Expr, extra::Full<Rich<'_, Token>, (), ()>> = choice((
            type_primary,
            literal,
            ident,
            parens,
        ))
            .labelled("primary expression")
            .boxed();

        #[derive(Clone, Debug)]
        enum PostfixOp {
            Field(String),
            Index(Option<syntax::Expr>),
            Call(Vec<syntax::Expr>),
            PostInc,
            PostDec,
        }

        // function_call :
        // postfix_expression LEFT_PAREN assignment_expression (COMMA assignment_expression)* RIGHT_PAREN
        // type_specifier LEFT_PAREN assignment_expression (COMMA assignment_expression)* RIGHT_PAREN
        // postfix_expression LEFT_PAREN VOID* RIGHT_PAREN
        // type_specifier LEFT_PAREN VOID* RIGHT_PAREN
        let function_call_args = just(Token::LeftParen)
            .ignore_then(
                assignment.clone().separated_by(just(Token::Comma)).collect::<Vec<_>>().or_not()
            )
            .then_ignore(just(Token::RightParen))
            .map(|args| args.unwrap_or_default())
            .labelled("function call args")
            .boxed();

        // postfix operators
        let postfix_ops = choice((
            function_call_args.map(PostfixOp::Call),
            just(Token::Dot).ignore_then(select! { Token::Identifier(f) => PostfixOp::Field(f) }),
            expr
                .clone()
                .or_not()
                .delimited_by(just(Token::LeftBracket), just(Token::RightBracket))
                .map(PostfixOp::Index),
            just(Token::IncOp).to(PostfixOp::PostInc),
            just(Token::DecOp).to(PostfixOp::PostDec),
        ))
            .labelled("postfix operator: '.', '[]', '()', '++', '--'")
            .repeated()
            .collect::<Vec<_>>()
            .boxed();

        // postfix_expression :
        // primary_expression
        // postfix_expression LEFT_BRACKET integer_expression RIGHT_BRACKET
        // function_call
        // postfix_expression DOT FIELD_SELECTION
        // postfix_expression INC_OP
        // postfix_expression DEC_OP
        let postfix = primary
            .clone()
            .then(postfix_ops)
            .map(|(base, ops)| {
                ops.into_iter().fold(base, |acc: syntax::Expr, op| {
                    match op {
                        PostfixOp::Call(args) => {
                            match acc {
                                syntax::Expr::Variable(ident) => {
                                    syntax::Expr::FunCall(
                                        syntax::FunIdentifier::Identifier(ident),
                                        args
                                    )
                                }
                                _ => {
                                    syntax::Expr::FunCall(
                                        syntax::FunIdentifier::Expr(Box::new(acc)),
                                        args
                                    )
                                }
                            }
                        }

                        PostfixOp::Field(f) =>
                            syntax::Expr::Dot(Box::new(acc), syntax::Identifier(f)),

                        PostfixOp::Index(expr_opt) => {
                            let dimension = match expr_opt {
                                Some(e) =>
                                    syntax::ArraySpecifierDimension::ExplicitlySized(Box::new(e)),
                                None => syntax::ArraySpecifierDimension::Unsized,
                            };

                            syntax::Expr::Bracket(Box::new(acc), syntax::ArraySpecifier {
                                dimensions: syntax::NonEmpty(vec![dimension]),
                            })
                        }
                        PostfixOp::PostInc => syntax::Expr::PostInc(Box::new(acc)),
                        PostfixOp::PostDec => syntax::Expr::PostDec(Box::new(acc)),
                    }
                })
            })
            .labelled("postfix expression")
            .boxed();

        // unary_operator :
        // PLUS
        // DASH
        // BANG
        // TILDE
        let unary_op = choice((
            just(Token::Plus).to(syntax::UnaryOp::Add),
            just(Token::Minus).to(syntax::UnaryOp::Minus),
            just(Token::Bang).to(syntax::UnaryOp::Not),
            just(Token::Tilde).to(syntax::UnaryOp::Complement),
            just(Token::IncOp).to(syntax::UnaryOp::Inc),
            just(Token::DecOp).to(syntax::UnaryOp::Dec),
        ))
            .labelled("unary operator: '-', '+', '!', '~'. '+', '-'")
            .boxed();

        // unary_expression :
        // postfix_expression
        // INC_OP unary_expression
        // DEC_OP unary_expression
        // unary_operator unary_expression
        let unary = unary_op
            .repeated()
            .foldr(postfix.clone(), |op, expr| { syntax::Expr::Unary(op, Box::new(expr)) })
            .labelled("unary expression")
            .boxed();

        // multiplicative_expression :
        // unary_expression
        // multiplicative_expression STAR unary_expression
        // multiplicative_expression SLASH unary_expression
        // multiplicative_expression PERCENT unary_expression
        let mul = unary
            .clone()
            .foldl(
                choice((
                    just(Token::Star).to(syntax::BinaryOp::Mult),
                    just(Token::Slash).to(syntax::BinaryOp::Div),
                    just(Token::Percent).to(syntax::BinaryOp::Mod),
                ))
                    .labelled("multiplicative expression: '*', '/', '%'")
                    .then(unary.clone())
                    .repeated(),
                |l, (op, r)| syntax::Expr::Binary(op, Box::new(l), Box::new(r))
            )
            .boxed();

        // additive_expression :
        // multiplicative_expression
        // additive_expression PLUS multiplicative_expression
        // additive_expression DASH multiplicative_expression
        let add = mul
            .clone()
            .foldl(
                choice((
                    just(Token::Plus).to(syntax::BinaryOp::Add),
                    just(Token::Minus).to(syntax::BinaryOp::Sub),
                ))
                    .labelled("additive expression: '+', '-'")
                    .then(mul.clone())
                    .repeated(),
                |l, (op, r)| syntax::Expr::Binary(op, Box::new(l), Box::new(r))
            )
            .boxed();

        // shift_expression :
        // additive_expression
        // shift_expression LEFT_OP additive_expression
        // shift_expression RIGHT_OP additive_expression
        let shift = add
            .clone()
            .foldl(
                choice((
                    just(Token::LeftOp).to(syntax::BinaryOp::LShift),
                    just(Token::RightOp).to(syntax::BinaryOp::RShift),
                ))
                    .labelled("shift expression: '<<', '>>'")
                    .then(add.clone())
                    .repeated(),
                |l, (op, r)| syntax::Expr::Binary(op, Box::new(l), Box::new(r))
            )
            .boxed();

        // relational_expression :
        // shift_expression
        // relational_expression LEFT_ANGLE shift_expression
        // relational_expression RIGHT_ANGLE shift_expression
        // relational_expression LE_OP shift_expression
        // relational_expression GE_OP shift_expression
        let rel = shift
            .clone()
            .foldl(
                choice((
                    just(Token::LeftAngle).to(syntax::BinaryOp::LT),
                    just(Token::RightAngle).to(syntax::BinaryOp::GT),
                    just(Token::LeOp).to(syntax::BinaryOp::LTE),
                    just(Token::GeOp).to(syntax::BinaryOp::GTE),
                ))
                    .labelled("relational expression: '<', '>', '<=', '>='")
                    .then(shift.clone())
                    .repeated(),
                |l, (op, r)| syntax::Expr::Binary(op, Box::new(l), Box::new(r))
            )
            .boxed();

        // equality_expression :
        // relational_expression
        // equality_expression EQ_OP relational_expression
        // equality_expression NE_OP relational_expression
        let eq = rel
            .clone()
            .foldl(
                choice((
                    just(Token::EqOp).to(syntax::BinaryOp::Equal),
                    just(Token::NeOp).to(syntax::BinaryOp::NonEqual),
                ))
                    .labelled("equality expression: '==', '!='")
                    .then(rel.clone())
                    .repeated(),
                |l, (op, r)| syntax::Expr::Binary(op, Box::new(l), Box::new(r))
            )
            .boxed();

        // and_expression :
        // equality_expression
        // and_expression AMPERSAND equality_expression
        let bit_and = eq
            .clone()
            .foldl(
                just(Token::Ampersand)
                    .labelled("and expression: '&'")
                    .to(syntax::BinaryOp::BitAnd)
                    .then(eq.clone())
                    .repeated(),
                |l, (op, r)| { syntax::Expr::Binary(op, Box::new(l), Box::new(r)) }
            )
            .boxed();

        // exclusive_or_expression :
        // and_expression
        // exclusive_or_expression CARET and_expression
        let bit_xor = bit_and
            .clone()
            .foldl(
                just(Token::Caret)
                    .labelled("xor expression: '^'")
                    .to(syntax::BinaryOp::BitXor)
                    .then(bit_and.clone())
                    .repeated(),
                |l, (op, r)| { syntax::Expr::Binary(op, Box::new(l), Box::new(r)) }
            )
            .boxed();

        // inclusive_or_expression :
        // exclusive_or_expression
        // inclusive_or_expression VERTICAL_BAR exclusive_or_expression
        let bit_or = bit_xor
            .clone()
            .foldl(
                just(Token::VerticalBar)
                    .labelled("or expression: '|'")
                    .to(syntax::BinaryOp::BitOr)
                    .then(bit_xor.clone())
                    .repeated(),
                |l, (op, r)| { syntax::Expr::Binary(op, Box::new(l), Box::new(r)) }
            )
            .boxed();

        // logical_and_expression :
        // inclusive_or_expression
        // logical_and_expression AND_OP inclusive_or_expression
        let and = bit_or
            .clone()
            .foldl(
                just(Token::AndOp)
                    .labelled("logical and expression: '&&'")
                    .to(syntax::BinaryOp::And)
                    .then(bit_or.clone())
                    .repeated(),
                |l, (op, r)| { syntax::Expr::Binary(op, Box::new(l), Box::new(r)) }
            )
            .boxed();

        // logical_xor_expression :
        // logical_and_expression
        // logical_xor_expression XOR_OP logical_and_expression
        let xor = and
            .clone()
            .foldl(
                just(Token::XorOp)
                    .labelled("logical xor expression: '^^'")
                    .to(syntax::BinaryOp::Xor)
                    .then(and.clone())
                    .repeated(),
                |l, (op, r)| { syntax::Expr::Binary(op, Box::new(l), Box::new(r)) }
            )
            .boxed();

        // logical_or_expression :
        // logical_xor_expression
        // logical_or_expression OR_OP logical_xor_expression
        let or = xor
            .clone()
            .foldl(
                just(Token::OrOp)
                    .labelled("logical or expression: '||'")
                    .to(syntax::BinaryOp::Or)
                    .then(xor.clone())
                    .repeated(),
                |l, (op, r)| { syntax::Expr::Binary(op, Box::new(l), Box::new(r)) }
            )
            .boxed();

        // conditional_expression :
        // logical_or_expression
        // logical_or_expression QUESTION expression COLON assignment_expression
        let cond = or
            .clone()
            .then(
                just(Token::Question)
                    .ignore_then(expr.clone())
                    .then_ignore(just(Token::Colon))
                    .then(assignment.clone())
                    .or_not()
            )
            .labelled("conditional expression")
            .map(|(cond, rest)| {
                if let Some((t, f)) = rest {
                    syntax::Expr::Ternary(Box::new(cond), Box::new(t), Box::new(f))
                } else {
                    cond
                }
            })
            .boxed();

        // assignment_operator :
        // EQUAL
        // MUL_ASSIGN
        // DIV_ASSIGN
        // MOD_ASSIGN
        // ADD_ASSIGN
        // SUB_ASSIGN
        // LEFT_ASSIGN
        // RIGHT_ASSIGN
        // AND_ASSIGN
        // XOR_ASSIGN
        // OR_ASSIGN
        let assign_op = choice((
            just(Token::Equal).to(syntax::AssignmentOp::Equal),
            just(Token::AddAssign).to(syntax::AssignmentOp::Add),
            just(Token::SubAssign).to(syntax::AssignmentOp::Sub),
            just(Token::MulAssign).to(syntax::AssignmentOp::Mult),
            just(Token::DivAssign).to(syntax::AssignmentOp::Div),
            just(Token::ModAssign).to(syntax::AssignmentOp::Mod),
            just(Token::LeftAssign).to(syntax::AssignmentOp::LShift),
            just(Token::RightAssign).to(syntax::AssignmentOp::RShift),
            just(Token::AndAssign).to(syntax::AssignmentOp::And),
            just(Token::XorAssign).to(syntax::AssignmentOp::Xor),
            just(Token::OrAssign).to(syntax::AssignmentOp::Or),
        ))
            .labelled("assignment operator: '=', '+=', '-=', '*=', '/='")
            .boxed();

        // assignment_expression :
        // conditional_expression
        // unary_expression assignment_operator assignment_expression
        assignment.define(
            cond
                .clone()
                .then(assign_op.clone().then(assignment.clone()).or_not())
                .map(|(lhs, rhs)| {
                    match rhs {
                        Some((op, rhs)) =>
                            syntax::Expr::Assignment(Box::new(lhs), op, Box::new(rhs)),
                        None => lhs,
                    }
                })
                .boxed()
        );

        // expression :
        // assignment_expression
        // expression COMMA assignment_expression
        let expression = assignment
            .clone()
            .then(just(Token::Comma).ignore_then(assignment.clone()).repeated().collect::<Vec<_>>())
            .map(|(first, rest): (syntax::Expr, Vec<syntax::Expr>)| {
                rest.into_iter().fold(first, |acc, expr| {
                    syntax::Expr::Comma(Box::new(acc), Box::new(expr))
                })
            });

        expression
    }).labelled("expression");

    (expression, assignment_out)
}

// expression :
// assignment_expression
// expression COMMA assignment_expression
pub fn expr<'a, I>() -> impl Parser<'a, I, syntax::Expr, extra::Err<Rich<'a, Token>>>
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    expr_and_assignment().0
}

// assignment_expression :
// conditional_expression
// unary_expression assignment_operator assignment_expression
pub fn assignment_expr<'a, I>() -> impl Parser<'a, I, syntax::Expr, extra::Err<Rich<'a, Token>>>
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    let (expression, assignment) = expr_and_assignment();

    assignment.map(move |e| {
        let _keep_expression_alive = &expression;
        e
    })
}

fn identifier<'a, I>() -> impl Parser<'a, I, syntax::Identifier, extra::Err<Rich<'a, Token>>>
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    (select! {
        Token::Identifier(name) => syntax::Identifier(name),
    })
        .labelled("identifier")
        .boxed()
}

fn type_name<'a, I>() -> impl Parser<'a, I, syntax::TypeName, extra::Err<Rich<'a, Token>>>
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    (select! {
        Token::Identifier(name) => syntax::TypeName::from(name),
    })
        .labelled("type name")
        .boxed()
}

pub fn type_specifier_non_struct<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::TypeSpecifierNonArray,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    use syntax::TypeSpecifierNonArray::*;

    let type_specifier_nonarray = (
        select! {
        Token::Type(t) => match t {
            Type::Void => Void,
            Type::Float => Float,
            Type::Int => Int,
            Type::UInt => UInt,
            Type::Bool => Bool,

            Type::Vec2 => Vec2,
            Type::Vec3 => Vec3,
            Type::Vec4 => Vec4,
            Type::BVec2 => BVec2,
            Type::BVec3 => BVec3,
            Type::BVec4 => BVec4,
            Type::IVec2 => IVec2,
            Type::IVec3 => IVec3,
            Type::IVec4 => IVec4,
            Type::UVec2 => UVec2,
            Type::UVec3 => UVec3,
            Type::UVec4 => UVec4,

            Type::Mat2 => Mat2,
            Type::Mat3 => Mat3,
            Type::Mat4 => Mat4,
            Type::Mat2x2 => Mat2,
            Type::Mat2x3 => Mat23,
            Type::Mat2x4 => Mat24,
            Type::Mat3x2 => Mat32,
            Type::Mat3x3 => Mat3,
            Type::Mat3x4 => Mat34,
            Type::Mat4x2 => Mat42,
            Type::Mat4x3 => Mat43,
            Type::Mat4x4 => Mat4,

            Type::AtomicUInt => AtomicUInt,

            Type::Sampler2D => Sampler2D,
            Type::Sampler3D => Sampler3D,
            Type::SamplerCube => SamplerCube,
            Type::Sampler2DShadow => Sampler2DShadow,
            Type::SamplerCubeShadow => SamplerCubeShadow,
            Type::Sampler2DArray => Sampler2DArray,
            Type::Sampler2DArrayShadow => Sampler2DArrayShadow,
            Type::SamplerCubeArray => SamplerCubeArray,
            Type::SamplerCubeArrayShadow => SamplerCubeArrayShadow,

            Type::ISampler2D => ISampler2D,
            Type::ISampler3D => ISampler3D,
            Type::ISamplerCube => ISamplerCube,
            Type::ISampler2DArray => ISampler2DArray,
            Type::ISamplerCubeArray => ISamplerCubeArray,

            Type::USampler2D => USampler2D,
            Type::USampler3D => USampler3D,
            Type::USamplerCube => USamplerCube,
            Type::USampler2DArray => USampler2DArray,
            Type::USamplerCubeArray => USamplerCubeArray,

            Type::SamplerBuffer => SamplerBuffer,
            Type::ISamplerBuffer => ISamplerBuffer,
            Type::USamplerBuffer => USamplerBuffer,

            Type::Sampler2DMS => Sampler2DMS,
            Type::ISampler2DMS => ISampler2DMS,
            Type::USampler2DMS => USampler2DMS,

            Type::Sampler2DMSArray => Sampler2DMSArray,
            Type::ISampler2DMSArray => ISampler2DMSArray,
            Type::USampler2DMSArray => USampler2DMSArray,

            Type::Image2D => Image2D,
            Type::IImage2D => IImage2D,
            Type::UImage2D => UImage2D,

            Type::Image3D => Image3D,
            Type::IImage3D => IImage3D,
            Type::UImage3D => UImage3D,

            Type::ImageCube => ImageCube,
            Type::IImageCube => IImageCube,
            Type::UImageCube => UImageCube,

            Type::ImageBuffer => ImageBuffer,
            Type::IImageBuffer => IImageBuffer,
            Type::UImageBuffer => UImageBuffer,

            Type::Image2DArray => Image2DArray,
            Type::IImage2DArray => IImage2DArray,
            Type::UImage2DArray => UImage2DArray,

            Type::ImageCubeArray => ImageCubeArray,
            Type::IImageCubeArray => IImageCubeArray,
            Type::UImageCubeArray => UImageCubeArray,

            Type::Vec2Unit => syntax::TypeSpecifierNonArray::TypeName(syntax::TypeName::from("vec2_unit")),
            Type::Vec3Unit => syntax::TypeSpecifierNonArray::TypeName(syntax::TypeName::from("vec3_unit")),
            Type::Vec4Unit => syntax::TypeSpecifierNonArray::TypeName(syntax::TypeName::from("vec4_unit")),

            Type::Mat2Ortho => syntax::TypeSpecifierNonArray::TypeName(syntax::TypeName::from("mat2_ortho")),
            Type::Mat3Ortho => syntax::TypeSpecifierNonArray::TypeName(syntax::TypeName::from("mat3_ortho")),
            Type::Mat4Ortho => syntax::TypeSpecifierNonArray::TypeName(syntax::TypeName::from("mat4_ortho")),
            
            Type::FloatBounded(min, max) => {
                let name = format!("float_bounded_{}_{}", min, max);
                syntax::TypeSpecifierNonArray::TypeName(syntax::TypeName::from(name))
            },
            Type::IntBounded(min, max) => {
                let name = format!("int_bounded_{}_{}", min, max);
                syntax::TypeSpecifierNonArray::TypeName(syntax::TypeName::from(name))
            },
        }
    }
    )
        .labelled("type specifier")
        .boxed();

    choice((type_specifier_nonarray, type_name().map(syntax::TypeSpecifierNonArray::TypeName)))
        .labelled("type specifier non struct")
        .boxed()
}

// type_specifier :
// type_specifier_nonarray
// type_specifier_nonarray array_specifier
pub fn type_specifier<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::TypeSpecifier,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    type_specifier_non_array()
        .then(array_specifier().or_not())
        .map(|(ty, arr)| syntax::TypeSpecifier {
            ty,
            array_specifier: arr,
        })
        .labelled("type specifier")
        .boxed()
}

// type_specifier_nonarray :
// VOID
// ...
// struct_specifier
// TYPE_NAME
pub fn type_specifier_non_array<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::TypeSpecifierNonArray,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    recursive(|type_specifier| {
        let builtin_type = type_specifier_non_struct();
        let non_struct = builtin_type.boxed();

        // struct_specifier :
        // STRUCT IDENTIFIER LEFT_BRACE struct_declaration_list RIGHT_BRACE
        // STRUCT LEFT_BRACE struct_declaration_list RIGHT_BRACE
        // struct_declaration_list :
        // struct_declaration
        // struct_declaration_list struct_declaration
        let struct_specifier = just(Token::Struct)
            .ignore_then(type_name().or_not())
            .then(
                struct_declaration(type_specifier.clone())
                    .repeated()
                    .at_least(1)
                    .collect::<Vec<_>>()
                    .delimited_by(just(Token::LeftBrace), just(Token::RightBrace))
            )
            .map(|(name, fields)| {
                if let Some(ref type_name) = name {
                    let struct_name = type_name.0.clone();

                    let mut field_map = HashMap::new();

                    for field in &fields {
                        let syntax::NonEmpty(idents) = &field.identifiers;
                        for arrayed_ident in idents {
                            let field_name = arrayed_ident.ident.0.clone();

                            // `float values[4]`
                            let mut field_type = field.ty.clone();
                            // array part after the name (`float b[4]`)
                            if let Some(name_array) = &arrayed_ident.array_spec {
                                field_type.array_specifier = Some(match field_type.array_specifier {
                                    // both (`float[2] c[3]`): append the name's dimensions -> [2][3]
                                    Some(mut type_array) => {
                                        type_array.dimensions.0.extend(
                                            name_array.dimensions.0.iter().cloned()
                                        );
                                        type_array
                                    }
                                    // only after the name: it becomes the type's array part
                                    None => name_array.clone(),
                                });
                            }

                            // member name -> full type (element type and array dimensions)
                            field_map.insert(field_name, field_type);
                        }
                    }

                    match crate::USER_STRUCTS.lock() {
                        Ok(mut structs) => {
                            structs.insert(struct_name, field_map);
                        }
                        Err(_) => {
                            log_error_and_skip_opt!(
                                "parsing",
                                "USER_STRUCTS lock is poisoned, struct '{struct_name}' was not registered"
                            );
                        }
                    }
                }

                syntax::TypeSpecifierNonArray::Struct(syntax::StructSpecifier {
                    name,
                    fields: syntax::NonEmpty(fields),
                })
            })
            .boxed();

        choice((struct_specifier, non_struct)).boxed()
    })
        .labelled("type specifier non-array")
        .boxed()
}

// struct_declaration :
// type_specifier struct_declarator_list SEMICOLON
// type_qualifier type_specifier struct_declarator_list SEMICOLON
fn struct_declaration<'a, I>(
    type_spec: impl Parser<'a, I, syntax::TypeSpecifierNonArray, extra::Err<Rich<'a, Token>>> +
        Clone +
        'a
) -> impl Parser<'a, I, syntax::StructFieldSpecifier, extra::Err<Rich<'a, Token>>>
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    type_qualifier()
        .or_not()
        .then(type_spec)
        .then(struct_declarator_list())
        .then_ignore(just(Token::Semicolon))
        .map(|((qual, ty), decls)| {
            syntax::StructFieldSpecifier {
                qualifier: qual,
                ty: ty.into(),
                identifiers: syntax::NonEmpty(decls),
            }
        })
        .labelled("struct declaration")
        .boxed()
}

// struct_declarator_list :
// struct_declarator
// struct_declarator_list COMMA struct_declarator
fn struct_declarator_list<'a, I>() -> impl Parser<
        'a,
        I,
        Vec<syntax::ArrayedIdentifier>,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    struct_declarator()
        .separated_by(just(Token::Comma))
        .at_least(1)
        .collect()
        .labelled("struct declarator list")
        .boxed()
}

// struct_declarator :
// IDENTIFIER
// IDENTIFIER array_specifier
fn struct_declarator<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::ArrayedIdentifier,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    identifier()
        .then(array_specifier().or_not())
        .map(|(id, arr)| syntax::ArrayedIdentifier::new(id, arr))
        .labelled("struct declarator")
        .boxed()
}

// storage_qualifier :
// CONST
// IN
// OUT
// INOUT
// CENTROID
// PATCH
// SAMPLE
// UNIFORM
// BUFFER
// SHARED
// COHERENT
// VOLATILE
// RESTRICT
// READONLY
// WRITEONLY
fn storage_qualifier<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::StorageQualifier,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    choice((
        just(Token::Const).to(syntax::StorageQualifier::Const),
        just(Token::InOut).to(syntax::StorageQualifier::InOut),
        just(Token::In).to(syntax::StorageQualifier::In),
        just(Token::Out).to(syntax::StorageQualifier::Out),
        just(Token::Centroid).to(syntax::StorageQualifier::Centroid),
        just(Token::Patch).to(syntax::StorageQualifier::Patch),
        just(Token::Sample).to(syntax::StorageQualifier::Sample),
        just(Token::Uniform).to(syntax::StorageQualifier::Uniform),
        just(Token::Buffer).to(syntax::StorageQualifier::Buffer),
        just(Token::Shared).to(syntax::StorageQualifier::Shared),
        just(Token::Coherent).to(syntax::StorageQualifier::Coherent),
        just(Token::Volatile).to(syntax::StorageQualifier::Volatile),
        just(Token::Restrict).to(syntax::StorageQualifier::Restrict),
        just(Token::ReadOnly).to(syntax::StorageQualifier::ReadOnly),
        just(Token::WriteOnly).to(syntax::StorageQualifier::WriteOnly),
    ))
        .labelled("storage qualifier")
        .boxed()
}

// layout_qualifier :
// LAYOUT LEFT_PAREN layout_qualifier_id_list RIGHT_PAREN
fn layout_qualifier<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::LayoutQualifier,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    just(Token::Layout)
        .ignore_then(
            layout_qualifier_id_list().delimited_by(just(Token::LeftParen), just(Token::RightParen))
        )
        .labelled("layout qualifier")
        .boxed()
}

// layout_qualifier_id_list :
// layout_qualifier_id
// layout_qualifier_id_list COMMA layout_qualifier_id
fn layout_qualifier_id_list<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::LayoutQualifier,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    layout_qualifier_id()
        .separated_by(just(Token::Comma))
        .allow_trailing()
        .collect::<Vec<_>>()
        .map(|ids| syntax::LayoutQualifier {
            ids: syntax::NonEmpty(ids),
        })
        .labelled("layout qualifier id list")
        .boxed()
}

// layout_qualifier_id :
// IDENTIFIER
// IDENTIFIER EQUAL INTCONSTANT
// IDENTIFIER EQUAL UINTCONSTANT
// SHARED
fn layout_qualifier_id<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::LayoutQualifierSpec,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    choice((
        just(Token::Shared).to(syntax::LayoutQualifierSpec::Shared),

        identifier()
            .then_ignore(just(Token::Equal))
            .then(
                choice((
                    (select! { Token::IntConstant(value) => value }).try_map(|value: String, span| {
                        value
                            .parse::<u32>()
                            .map(|n| syntax::Expr::IntConst(n as i32))
                            .map_err(|_| Rich::custom(span, format!("invalid int: {value}")))
                    }),
                    (select! { Token::UIntConstant(value) => value }).try_map(
                        |value: String, span| {
                            value
                                .parse::<u32>()
                                .map(syntax::Expr::UIntConst)
                                .map_err(|_| Rich::custom(span, format!("invalid uint: {value}")))
                        }
                    ),
                ))
            )
            .map(|(id, expr): (_, syntax::Expr)| {
                syntax::LayoutQualifierSpec::Identifier(id, Some(Box::new(expr)))
            }),

        identifier().map(|id| { syntax::LayoutQualifierSpec::Identifier(id, None) }),
    ))
        .labelled("layout qualifier spec")
        .boxed()
}

// precision_qualifier :
// HIGH_PRECISION
// MEDIUM_PRECISION
// LOW_PRECISION
fn precision_qualifier<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::PrecisionQualifier,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    choice((
        just(Token::Highp).to(syntax::PrecisionQualifier::High),
        just(Token::Mediump).to(syntax::PrecisionQualifier::Medium),
        just(Token::Lowp).to(syntax::PrecisionQualifier::Low),
    ))
        .labelled("precision qualifier")
        .boxed()
}

// interpolation_qualifier :
// SMOOTH
// FLAT
fn interpolation_qualifier<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::InterpolationQualifier,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    choice((
        just(Token::Smooth).to(syntax::InterpolationQualifier::Smooth),
        just(Token::Flat).to(syntax::InterpolationQualifier::Flat),
    ))
        .labelled("interpolation qualifier")
        .boxed()
}

// invariant_qualifier :
// INVARIANT
pub fn invariant_qualifier<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::TypeQualifierSpec,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    just(Token::Invariant)
        .to(syntax::TypeQualifierSpec::Invariant)
        .labelled("invariant qualifier")
        .boxed()
}

// interpolation_qualifier :
// SMOOTH
// FLAT
pub fn precise_qualifier<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::TypeQualifierSpec,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    just(Token::Precise)
        .to(syntax::TypeQualifierSpec::Precise)
        .labelled("precise qualifier")
        .boxed()
}

// type_qualifier :
// single_type_qualifier
// type_qualifier single_type_qualifier
fn type_qualifier<'a, I>() -> impl Parser<'a, I, syntax::TypeQualifier, extra::Err<Rich<'a, Token>>>
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    single_type_qualifier()
        .repeated()
        .at_least(1)
        .collect::<Vec<_>>()
        .map(|qlfs| syntax::TypeQualifier {
            qualifiers: syntax::NonEmpty(qlfs),
        })
        .labelled("type qualifier")
        .boxed()
}

// single_type_qualifier :
// storage_qualifier
// layout_qualifier
// precision_qualifier
// interpolation_qualifier
// invariant_qualifier
// precise_qualifier
fn single_type_qualifier<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::TypeQualifierSpec,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    choice((
        storage_qualifier().map(syntax::TypeQualifierSpec::Storage),
        layout_qualifier().map(syntax::TypeQualifierSpec::Layout),
        precision_qualifier().map(syntax::TypeQualifierSpec::Precision),
        interpolation_qualifier().map(syntax::TypeQualifierSpec::Interpolation),
        invariant_qualifier().to(syntax::TypeQualifierSpec::Invariant),
        precise_qualifier().to(syntax::TypeQualifierSpec::Precise),
    ))
        .labelled("type qualifier spec")
        .boxed()
}

// fully_specified_type :
// type_specifier
// type_qualifier type_specifier
fn fully_specified_type<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::FullySpecifiedType,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    type_qualifier()
        .or_not()
        .then(type_specifier())
        .map(|(qualifier, ty)| syntax::FullySpecifiedType {
            qualifier,
            ty,
        })
        .labelled("fully specified type")
        .boxed()
}

fn array_specifier_dimension<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::ArraySpecifierDimension,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    choice((
        just(Token::LeftBracket)
            .ignore_then(just(Token::RightBracket))
            .to(syntax::ArraySpecifierDimension::Unsized),
        expr()
            .delimited_by(just(Token::LeftBracket), just(Token::RightBracket))
            .try_map(|e, span| {
                match e {
                    syntax::Expr::Comma(_, _) | syntax::Expr::Assignment(_, _, _) => {
                        Err(
                            Rich::custom(
                                span,
                                "expected conditional expression in array specifier dimension"
                            )
                        )
                    }
                    _ => Ok(syntax::ArraySpecifierDimension::ExplicitlySized(Box::new(e))),
                }
            }),
    ))
        .boxed()
}

// array_specifier :
// LEFT_BRACKET RIGHT_BRACKET
// LEFT_BRACKET conditional_expression RIGHT_BRACKET
// array_specifier LEFT_BRACKET RIGHT_BRACKET
// array_specifier LEFT_BRACKET conditional_expression RIGHT_BRACKET
fn array_specifier<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::ArraySpecifier,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    array_specifier_dimension()
        .repeated()
        .at_least(1)
        .collect::<Vec<_>>()
        .map(|dimensions| syntax::ArraySpecifier {
            dimensions: syntax::NonEmpty(dimensions),
        })
        .labelled("array specifier")
        .boxed()
}

// identifier_list :
// COMMA IDENTIFIER
// identifier_list COMMA IDENTIFIER
fn identifier_list<'a, I>() -> impl Parser<
        'a,
        I,
        Vec<syntax::Identifier>,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    just(Token::Comma)
        .ignore_then(identifier())
        .repeated()
        .at_least(1)
        .collect()
        .labelled("identifier list")
        .boxed()
}

// declaration :
// function_prototype SEMICOLON
// init_declarator_list SEMICOLON
// PRECISION precision_qualifier type_specifier SEMICOLON
// 2. type_qualifier IDENTIFIER LEFT_BRACE struct_declaration_list RIGHT_BRACE SEMICOLON
// 3. type_qualifier IDENTIFIER LEFT_BRACE struct_declaration_list RIGHT_BRACE IDENTIFIER SEMICOLON
// 4. type_qualifier IDENTIFIER LEFT_BRACE struct_declaration_list RIGHT_BRACE IDENTIFIER array_specifier SEMICOLON
// type_qualifier SEMICOLON
// 5. type_qualifier IDENTIFIER SEMICOLON
// 6. type_qualifier IDENTIFIER identifier_list SEMICOLON
pub fn declaration<'a, I>() -> impl Parser<'a, I, syntax::Declaration, extra::Err<Rich<'a, Token>>>
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    let ident = select! { Token::Identifier(i) => i };
    let semicolon = just(Token::Semicolon);

    choice((
        function_prototype()
            .then_ignore(semicolon.clone())
            .map(syntax::Declaration::FunctionPrototype),

        just(Token::Precision)
            .ignore_then(precision_qualifier())
            .then(type_specifier())
            .then_ignore(semicolon.clone())
            .map(|(p, ty)| syntax::Declaration::Precision(p, ty)),

        block_declaration(),

        type_qualifier()
            .then_ignore(semicolon.clone())
            .map(|q| syntax::Declaration::Global(q, vec![])),

        type_qualifier()
            .then(ident.clone())
            .then_ignore(semicolon.clone())
            .map(|(q, id)| syntax::Declaration::Global(q, vec![syntax::Identifier(id)])),

        type_qualifier()
            .then(ident.clone())
            .then(identifier_list())
            .then_ignore(semicolon.clone())
            .map(|((q, first), mut rest)| {
                rest.insert(0, syntax::Identifier(first));
                syntax::Declaration::Global(q, rest)
            }),

        init_declarator_list()
            .then_ignore(semicolon.clone())
            .map(syntax::Declaration::InitDeclaratorList),
    ))
        .labelled("declaration")
        .boxed()
}

// struct_declaration :
// type_specifier struct_declarator_list SEMICOLON
// type_qualifier type_specifier struct_declarator_list SEMICOLON
fn block_declaration<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::Declaration,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    type_qualifier()
        .then(identifier())
        .then(
            struct_declaration(type_specifier_non_array().boxed())
                .repeated()
                .at_least(1)
                .collect::<Vec<_>>()
                .delimited_by(just(Token::LeftBrace), just(Token::RightBrace))
        )
        .then(identifier().then(array_specifier().or_not()).or_not())
        .then_ignore(just(Token::Semicolon))
        .map(|(((qual, name), fields), instance)| {
            syntax::Declaration::Block(syntax::Block {
                qualifier: qual,
                name,
                fields,
                identifier: instance.map(|(id, arr)| { syntax::ArrayedIdentifier::new(id, arr) }),
            })
        })
        .labelled("block declaration")
        .boxed()
}

// type_specifier IDENTIFIER
// type_specifier IDENTIFIER array_specifier
fn parameter_declarator<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::FunctionParameterDeclarator,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    type_specifier()
        .then(identifier())
        .then(array_specifier().or_not())
        .map(|((ty, ident), arr)| {
            syntax::FunctionParameterDeclarator {
                ty,
                ident: syntax::ArrayedIdentifier::new(ident, arr),
            }
        })
        .labelled("parameter declarator")
        .boxed()
}

// parameter_declaration :
// parameter_declarator
// type_qualifier parameter_declarator
// type_qualifier type_specifier
// type_specifier
fn parameter_declaration<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::FunctionParameterDeclaration,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    choice((
        type_qualifier()
            .then(parameter_declarator())
            .map(|(q, decl)| { syntax::FunctionParameterDeclaration::Named(Some(q), decl) }),
        parameter_declarator().map(|decl| {
            syntax::FunctionParameterDeclaration::Named(None, decl)
        }),
        type_qualifier()
            .then(type_specifier())
            .map(|(q, ty)| { syntax::FunctionParameterDeclaration::Unnamed(Some(q), ty) }),
        type_specifier().map(|ty| { syntax::FunctionParameterDeclaration::Unnamed(None, ty) }),
    ))
        .labelled("parameter declaration")
        .boxed()
}

// function_header_with_parameters :
// function_header parameter_declaration
// function_header_with_parameters COMMA parameter_declaration
fn parameter_list<'a, I>() -> impl Parser<
        'a,
        I,
        Vec<syntax::FunctionParameterDeclaration>,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    parameter_declaration()
        .separated_by(just(Token::Comma))
        .allow_trailing()
        .collect()
        .labelled("parameter list")
        .boxed()
}

// function_prototype :
// function_declarator RIGHT_PAREN
//
// function_declarator :
// function_header
// function_header_with_parameters
//
// function_header_with_parameters :
// function_header parameter_declaration
// function_header_with_parameters COMMA parameter_declaration
//
// function_header :
// fully_specified_type IDENTIFIER LEFT_PAREN
pub fn function_prototype<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::FunctionPrototype,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    fully_specified_type()
        .then(identifier())
        .then_ignore(just(Token::LeftParen))
        .then(parameter_list().or_not())
        .then_ignore(just(Token::RightParen))
        .map(|((ty, name), params)| {
            syntax::FunctionPrototype {
                ty,
                name,
                parameters: params.unwrap_or_default(),
            }
        })
        .labelled("function prototype")
        .boxed()
}

// init_declarator_list :
// single_declaration
// init_declarator_list COMMA IDENTIFIER
// init_declarator_list COMMA IDENTIFIER array_specifier
// init_declarator_list COMMA IDENTIFIER array_specifier EQUAL initializer
// init_declarator_list COMMA IDENTIFIER EQUAL initializer
pub fn init_declarator_list<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::InitDeclaratorList,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    let tail = just(Token::Comma)
        .ignore_then(identifier())
        .then(array_specifier().or_not())
        .then(just(Token::Equal).ignore_then(initializer()).or_not())
        .map(|((name, arr_spec), init)| {
            syntax::SingleDeclarationNoType {
                ident: syntax::ArrayedIdentifier::new(name, arr_spec),
                initializer: init,
            }
        })
        .repeated()
        .collect::<Vec<_>>();
    single_declaration()
        .then(tail)
        .map(|(head, tail)| { syntax::InitDeclaratorList { head, tail } })
        .labelled("init declarator list")
        .boxed()
}

// single_declaration :
// fully_specified_type
// fully_specified_type IDENTIFIER
// fully_specified_type IDENTIFIER array_specifier
// fully_specified_type IDENTIFIER array_specifier EQUAL initializer
// fully_specified_type IDENTIFIER EQUAL initializer
pub fn single_declaration<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::SingleDeclaration,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    fully_specified_type()
        .then(
            identifier()
                .then(array_specifier().or_not())
                .then(just(Token::Equal).ignore_then(initializer()).or_not())
                .or_not()
        )
        .map(|(ty, rest)| {
            match rest {
                Some(((name, array_specifier), initializer)) => {
                    syntax::SingleDeclaration {
                        ty,
                        name: Some(name),
                        array_specifier,
                        initializer,
                    }
                }
                None => {
                    syntax::SingleDeclaration {
                        ty,
                        name: None,
                        array_specifier: None,
                        initializer: None,
                    }
                }
            }
        })
        .labelled("single declaration")
        .boxed()
}

// initializer :
// assignment_expression
// LEFT_BRACE initializer_list RIGHT_BRACE            [non-spec extension]
// LEFT_BRACE initializer_list COMMA RIGHT_BRACE       [non-spec extension]
//
// initializer_list :                                  [non-spec extension]
// initializer
// initializer_list COMMA initializer
pub fn initializer<'a, I>() -> impl Parser<'a, I, syntax::Initializer, extra::Err<Rich<'a, Token>>>
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    recursive(|initializer| {
        let list = initializer
            .separated_by(just(Token::Comma))
            .at_least(1)
            .allow_trailing()
            .collect::<Vec<_>>()
            .delimited_by(just(Token::LeftBrace), just(Token::RightBrace))
            .map(|il| syntax::Initializer::List(syntax::NonEmpty(il)));

        let simple = assignment_expr().map(|e| syntax::Initializer::Simple(Box::new(e)));

        choice((list, simple)).boxed()
    })
        .labelled("initializer")
        .boxed()
}

// expression_statement :
// SEMICOLON
// expression SEMICOLON
pub fn expr_statement<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::ExprStatement,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    expr()
        .or_not()
        .then_ignore(just(Token::Semicolon).repeated().at_least(1))
        .labelled("expr statement")
        .boxed()
}

// case_label :
// CASE expression COLON
// DEFAULT COLON
pub fn case_label<'a, I>() -> impl Parser<'a, I, syntax::CaseLabel, extra::Err<Rich<'a, Token>>>
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    choice((
        just(Token::Case)
            .ignore_then(expr())
            .then_ignore(just(Token::Colon))
            .map(|e| syntax::CaseLabel::Case(Box::new(e))),

        just(Token::Default).then_ignore(just(Token::Colon)).to(syntax::CaseLabel::Def),
    ))
        .labelled("case label")
        .boxed()
}

// for_init_statement :
// expression_statement
// declaration_statement
pub fn for_init_statement<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::ForInitStatement,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    choice((
        expr_statement().map(syntax::ForInitStatement::Expression),
        declaration().map(|d| syntax::ForInitStatement::Declaration(Box::new(d))),
    ))
        .labelled("for init statement")
        .boxed()
}

// for_rest_statement :
// conditionopt SEMICOLON
// conditionopt SEMICOLON expression
pub fn for_rest_statement<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::ForRestStatement,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    condition()
        .or_not()
        .then_ignore(just(Token::Semicolon))
        .then(expr().or_not())
        .map(|(condition, post_expr): (Option<syntax::Condition>, Option<syntax::Expr>)| {
            syntax::ForRestStatement {
                condition,
                post_expr: post_expr.map(Box::new),
            }
        })
        .labelled("for rest statement")
        .boxed()
}

// jump_statement :
// CONTINUE SEMICOLON
// BREAK SEMICOLON
// RETURN SEMICOLON
// RETURN expression SEMICOLON
// DISCARD SEMICOLON // Fragment shader only.
pub fn jump_statement<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::JumpStatement,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    choice((
        jump_statement_continue(),
        jump_statement_break(),
        jump_statement_return(),
        jump_statement_discard(),
    ))
        .labelled("jump statement")
        .boxed()
}

pub fn jump_statement_continue<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::JumpStatement,
        extra::Err<Rich<'a, Token>>
    > +
        Clone
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    just(Token::Continue)
        .then_ignore(just(Token::Semicolon))
        .to(syntax::JumpStatement::Continue)
        .labelled("jump statement continue")
        .boxed()
}

pub fn jump_statement_break<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::JumpStatement,
        extra::Err<Rich<'a, Token>>
    > +
        Clone
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    just(Token::Break)
        .then_ignore(just(Token::Semicolon))
        .to(syntax::JumpStatement::Break)
        .labelled("jump statement break")
        .boxed()
}

pub fn jump_statement_discard<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::JumpStatement,
        extra::Err<Rich<'a, Token>>
    > +
        Clone
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    just(Token::Discard)
        .then_ignore(just(Token::Semicolon))
        .to(syntax::JumpStatement::Discard)
        .labelled("jump statement discard")
        .boxed()
}

pub fn jump_statement_return<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::JumpStatement,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    just(Token::Return)
        .ignore_then(expr().or_not())
        .then_ignore(just(Token::Semicolon))
        .map(|expr_opt| { syntax::JumpStatement::Return(expr_opt.map(Box::new)) })
        .labelled("jump statement return")
        .boxed()
}

// condition :
// expression
// fully_specified_type IDENTIFIER EQUAL initializer
pub fn condition<'a, I>() -> impl Parser<'a, I, syntax::Condition, extra::Err<Rich<'a, Token>>>
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    choice((condition_assignment(), expr().map(|e| syntax::Condition::Expr(Box::new(e)))))
        .labelled("condition")
        .boxed()
}

// fully_specified_type IDENTIFIER EQUAL initializer
pub fn condition_assignment<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::Condition,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    fully_specified_type()
        .then(identifier())
        .then_ignore(just(Token::Equal))
        .then(initializer())
        .map(|((ty, id), ini)| { syntax::Condition::Assignment(ty, id, ini) })
        .labelled("condition assignment")
        .boxed()
}

// statement :
// compound_statement
// simple_statement
pub fn statement<'a, I>() -> impl Parser<'a, I, syntax::Statement, extra::Err<Rich<'a, Token>>>
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    recursive(|statement| {
        // compound_statement :
        // LEFT_BRACE RIGHT_BRACE
        // LEFT_BRACE statement_list RIGHT_BRACE
        //
        // statement_list :
        // statement
        // statement_list statement
        let compound = just(Token::LeftBrace)
            .ignore_then(statement.clone().repeated().collect::<Vec<_>>())
            .then_ignore(just(Token::RightBrace))
            .map(|stmts|
                syntax::Statement::Compound(
                    Box::new(syntax::CompoundStatement { statement_list: stmts })
                )
            )
            .labelled("compound statement")
            .boxed();

        // selection_statement :
        // IF LEFT_PAREN expression RIGHT_PAREN selection_rest_statement
        //
        // selection_rest_statement :
        // statement ELSE statement
        // statement
        let selection = just(Token::If)
            .ignore_then(just(Token::LeftParen))
            .ignore_then(expr())
            .then_ignore(just(Token::RightParen))
            .then(statement.clone().then(just(Token::Else).ignore_then(statement.clone()).or_not()))
            .map(|(cond, (then_stmt, else_stmt))| {
                let rest = match else_stmt {
                    Some(e) =>
                        syntax::SelectionRestStatement::Else(Box::new(then_stmt), Box::new(e)),
                    None => syntax::SelectionRestStatement::Statement(Box::new(then_stmt)),
                };

                syntax::Statement::Simple(
                    Box::new(
                        syntax::SimpleStatement::Selection(syntax::SelectionStatement {
                            cond: Box::new(cond),
                            rest,
                        })
                    )
                )
            })
            .labelled("selection statement")
            .boxed();

        // SWITCH LEFT_PAREN expression RIGHT_PAREN LEFT_BRACE switch_statement_list
        // RIGHT_BRACE
        let switch = just(Token::Switch)
            .ignore_then(just(Token::LeftParen))
            .ignore_then(expr())
            .then_ignore(just(Token::RightParen))
            .then_ignore(just(Token::LeftBrace))
            .then(statement.clone().repeated().collect::<Vec<_>>())
            .then_ignore(just(Token::RightBrace))
            .map(|(head, body)| {
                syntax::Statement::Simple(
                    Box::new(
                        syntax::SimpleStatement::Switch(syntax::SwitchStatement {
                            head: Box::new(head),
                            body,
                        })
                    )
                )
            })
            .labelled("switch statement")
            .boxed();

        let iteration_while = just(Token::While)
            .ignore_then(just(Token::LeftParen))
            .ignore_then(condition())
            .then_ignore(just(Token::RightParen))
            .then(statement.clone())
            .map(|(cond, st)| {
                syntax::Statement::Simple(
                    Box::new(
                        syntax::SimpleStatement::Iteration(
                            syntax::IterationStatement::While(cond, Box::new(st))
                        )
                    )
                )
            })
            .labelled("while statement")
            .boxed();

        let iteration_do_while = just(Token::Do)
            .ignore_then(statement.clone())
            .then_ignore(just(Token::While))
            .then_ignore(just(Token::LeftParen))
            .then(expr())
            .then_ignore(just(Token::RightParen))
            .then_ignore(just(Token::Semicolon))
            .map(|(st, e)| {
                syntax::Statement::Simple(
                    Box::new(
                        syntax::SimpleStatement::Iteration(
                            syntax::IterationStatement::DoWhile(Box::new(st), Box::new(e))
                        )
                    )
                )
            })
            .labelled("do-while statement")
            .boxed();

        let iteration_for = just(Token::For)
            .ignore_then(just(Token::LeftParen))
            .ignore_then(for_init_statement())
            .then(for_rest_statement())
            .then_ignore(just(Token::RightParen))
            .then(statement.clone())
            .map(|((head, rest), body)| {
                syntax::Statement::Simple(
                    Box::new(
                        syntax::SimpleStatement::Iteration(
                            syntax::IterationStatement::For(head, rest, Box::new(body))
                        )
                    )
                )
            })
            .labelled("for statement")
            .boxed();

        // iteration_statement :
        // WHILE LEFT_PAREN condition RIGHT_PAREN statement_no_new_scope
        // DO statement WHILE LEFT_PAREN expression RIGHT_PAREN SEMICOLON
        // FOR LEFT_PAREN for_init_statement for_rest_statement RIGHT_PAREN statement_no_new_scope
        let iteration = choice((iteration_while, iteration_do_while, iteration_for))
            .labelled("iteration statement")
            .boxed();

        // simple_statement :
        // declaration_statement
        // expression_statement
        // selection_statement
        // switch_statement
        // case_label
        // iteration_statement
        // jump_statement
        let simple = choice((
            declaration().map(syntax::SimpleStatement::Declaration),
            expr_statement().map(syntax::SimpleStatement::Expression),
            jump_statement().map(syntax::SimpleStatement::Jump),
            case_label().map(syntax::SimpleStatement::CaseLabel),
        ))
            .then_ignore(just(Token::Semicolon).repeated())
            .labelled("simple statement")
            .map(|s| syntax::Statement::Simple(Box::new(s)))
            .boxed();

        // only global `#define`s are supported, a directive inside a function is a parse error
        let preprocessor_in_function = (select! { Token::PreprocessorLine(line) => line })
            .try_map(|line: String, span| {
                Err(
                    Rich::custom(
                        span,
                        format!(
                            "'#{line}' inside a function: preprocessor directives are supported only at global scope"
                        )
                    )
                )
            })
            .boxed();

        choice((compound, simple, selection, switch, iteration, preprocessor_in_function)).boxed()
    })
}

// compound_statement_no_new_scope :
// LEFT_BRACE RIGHT_BRACE
// LEFT_BRACE statement_list RIGHT_BRACE
//
// statement_list :
// statement
// statement_list statement
fn compound_statement_no_new_scope<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::CompoundStatement,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    just(Token::LeftBrace)
        .ignore_then(statement().repeated().collect::<Vec<_>>())
        .then_ignore(just(Token::RightBrace))
        .map(|stmts| syntax::CompoundStatement {
            statement_list: stmts,
        })
        .labelled("compound statement no new scope")
        .boxed()
}

// function_definition :
// function_prototype compound_statement_no_new_scope
fn function_definition<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::FunctionDefinition,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    function_prototype()
        .then(compound_statement_no_new_scope())
        .map(|(proto, body)| syntax::FunctionDefinition {
            prototype: proto,
            statement: body,
        })
        .labelled("function definition")
        .boxed()
}

// external_declaration :
// function_definition
// declaration
fn external_declaration<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::ExternalDeclaration,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    choice((
        function_definition().map(syntax::ExternalDeclaration::FunctionDefinition),
        declaration().map(syntax::ExternalDeclaration::Declaration),
        preprocessor().map(syntax::ExternalDeclaration::Preprocessor),
    ))
        .labelled("external declaration")
        .boxed()
}

// translation_unit :
// external_declaration
// translation_unit external_declaration
pub fn translation_unit<'a, I>() -> impl Parser<
        'a,
        I,
        syntax::TranslationUnit,
        extra::Err<Rich<'a, Token>>
    >
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    external_declaration()
        .repeated()
        .at_least(1)
        .collect::<Vec<_>>()
        .map(|decls| syntax::TranslationUnit(glsl::syntax::NonEmpty(decls)))
}

fn preprocessor<'a, I>() -> impl Parser<'a, I, syntax::Preprocessor, extra::Err<Rich<'a, Token>>>
    where I: ValueInput<'a, Token = Token, Span = SimpleSpan>
{
    (select! {
        Token::PreprocessorLine(line) => line,
    }).map(|line: String|
        parse_preprocessor_line(line)
    )
}

// only #define and #version are supported, if something else is present,
// optimization is skipped and a message is shown
fn parse_preprocessor_line(line: String) -> syntax::Preprocessor {
    let mut parts = line.split_whitespace();
    let directive = parts.next().unwrap_or("");

    match directive {
        "define" => {
            let rest = line.trim_start()[directive.len()..].trim();
            parse_define(rest).unwrap_or_else(|| {
                log_error_and_skip_opt!(
                    "parsing",
                    "invalid #define {rest:?}, skipping optimization for this file"
                );

                syntax::Preprocessor::Error(syntax::PreprocessorError {
                    message: format!("INVALID: {line}"),
                })
            })
        }

        "version" => {
            let version_text = parts.next().unwrap_or("");
            let Ok(version) = version_text.parse::<u16>() else {
                log_error_and_skip_opt!(
                    "parsing",
                    "invalid #version number {version_text:?}, skipping optimization for this file"
                );

                return syntax::Preprocessor::Error(syntax::PreprocessorError {
                    message: format!("INVALID: {line}"),
                });
            };

            let profile = match parts.next() {
                Some("core") => Some(syntax::PreprocessorVersionProfile::Core),
                Some("compatibility") => Some(syntax::PreprocessorVersionProfile::Compatibility),
                Some("es") => Some(syntax::PreprocessorVersionProfile::ES),
                _ => None,
            };

            syntax::Preprocessor::Version(syntax::PreprocessorVersion {
                version,
                profile: profile,
            })
        }

        other => {
            log_error_and_skip_opt!(
                "parsing",
                "unsupported preprocessor directive '#{other}', skipping optimization for this file"
            );

            syntax::Preprocessor::Error(syntax::PreprocessorError {
                message: format!("UNSUPPORTED: {line}"),
            })
        }
    }
}

/// Parses `NAME value` or `NAME(a, b) value`
///(the text after `#define`)
fn parse_define(rest: &str) -> Option<syntax::Preprocessor> {
    let name_end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    let name = &rest[..name_end];
    if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let after_name = &rest[name_end..];

    let define = match after_name.strip_prefix('(') {
        Some(params_and_value) => {
            let close = params_and_value.find(')')?;
            let params: Vec<&str> = params_and_value[..close].split(',').map(str::trim).collect();
            let params = match params.as_slice() {
                [""] => vec![],
                _ => params,
            };
            if params.iter().any(|p| p.is_empty()) {
                return None;
            }

            syntax::PreprocessorDefine::FunctionLike {
                ident: syntax::Identifier(name.to_string()),
                args: params
                    .iter()
                    .map(|p| syntax::Identifier(p.to_string()))
                    .collect(),
                value: params_and_value[close + 1..].trim().to_string(),
            }
        }
        None =>
            syntax::PreprocessorDefine::ObjectLike {
                ident: syntax::Identifier(name.to_string()),
                value: after_name.trim().to_string(),
            },
    };

    let (params, value) = match &define {
        syntax::PreprocessorDefine::ObjectLike { value, .. } => (&[][..], value.clone()),
        syntax::PreprocessorDefine::FunctionLike { args, value, .. } => (&args[..], value.clone()),
    };
    if let Err(reason) = single_value(params, &value) {
        log_error_and_skip_opt!(
            "parsing",
            "macro `{name}` (`{value}`) is not a single value: {reason}, skipping optimization for this file"
        );
    }

    match crate::sets::DEFINES.lock() {
        Ok(mut defines) => {
            defines.insert(name.to_string(), value);
        }
        Err(_) => {
            log_error_and_skip_opt!(
                "parsing",
                "DEFINES lock is poisoned, #define {name} was not registered"
            );
        }
    }

    Some(syntax::Preprocessor::Define(define))
}

/// check if the macro text `value` can be treated as single value
fn single_value(params: &[syntax::Identifier], value: &str) -> Result<(), String> {
    let value = value.split("//").next().unwrap_or("");
    if value.contains("/*") {
        return Err("Preprocessor value contains a /* */ comment, please remove it".to_string());
    }
    // a flag like `#define SOMETHING`
    if value.trim().is_empty() {
        return Ok(());
    }

    // only tokens are compared
    let tokens: Vec<Token> = lexer()
        .parse(value)
        .into_result()
        .map_err(|_| "its value can't be tokenized".to_string())?
        .into_iter()
        .map(|(token, _)| token)
        .collect();

    // the whole value must be one operand
    if !is_single_primary(&tokens) {
        return Err(
            "its value is not a literal, a call, or wrapped in parentheses, add `( )` around it".to_string()
        );
    }

    // every parameter must be one operand inside the macro
    for (i, token) in tokens.iter().enumerate() {
        let Token::Identifier(ident) = token else {
            continue;
        };
        // field or swizzle
        if i > 0 && tokens[i - 1] == Token::Dot {
            continue;
        }
        // not a parameter
        if !params.iter().any(|p| &p.0 == ident) {
            continue;
        }

        // the parameter must be separated from other tokens by parentheses or commas
        let token_before_param = i.checked_sub(1).map(|j| &tokens[j]);
        let token_after_param = tokens.get(i + 1);
        let param_is_separated =
            matches!(token_before_param, Some(Token::LeftParen | Token::Comma)) &&
            matches!(token_after_param, Some(Token::RightParen | Token::Comma));
        if !param_is_separated {
            return Err(format!("parameter `{ident}` is not wrapped in parentheses"));
        }
    }

    Ok(())
}

/// Whether `tokens` are one primary expression: a literal, an identifier, function call,
/// optionally followed by fields and indexing
fn is_single_primary(tokens: &[Token]) -> bool {
    let is_literal = |t: &Token| {
        matches!(
            t,
            Token::IntConstant(_) |
                Token::UIntConstant(_) |
                Token::FloatConstant(_) |
                Token::BoolConstant(_)
        )
    };

    // index just after the primary expression at the start of `tokens`
    let primary_end = match tokens {
        // `1.0`
        [t, ..] if is_literal(t) => Some(1),
        // `-1.0`
        [Token::Minus, t, ..] if is_literal(t) => Some(2),
        // `( ... )`
        [Token::LeftParen, ..] =>
            closing(tokens, 0, Token::LeftParen, Token::RightParen).map(|i| i + 1),
        // `f( ... )` or `vec3( ... )`
        [Token::Identifier(_) | Token::Type(_), Token::LeftParen, ..] =>
            closing(tokens, 1, Token::LeftParen, Token::RightParen).map(|i| i + 1),
        // `ID`
        [Token::Identifier(_), ..] => Some(1),
        _ => None,
    };
    let Some(mut i) = primary_end else {
        return false;
    };

    // `.field` and `[index]`
    while i < tokens.len() {
        match (&tokens[i], tokens.get(i + 1)) {
            (Token::Dot, Some(Token::Identifier(_))) => {
                i += 2;
            }
            (Token::LeftBracket, _) => {
                let Some(close) = closing(tokens, i, Token::LeftBracket, Token::RightBracket) else {
                    return false;
                };
                i = close + 1;
            }
            _ => {
                return false;
            }
        }
    }

    true
}

/// Index of the `close` token matching the `open` token at `start`
fn closing(tokens: &[Token], start: usize, open: Token, close: Token) -> Option<usize> {
    // nthe `)` of an inner `( ... )` is skipped
    let mut depth = 0usize;
    for (i, token) in tokens.iter().enumerate().skip(start) {
        if *token == open {
            depth += 1;
        } else if *token == close {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    // not closed
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_expr(src: &str) -> syntax::Expr {
        let stream = token_stream(src).unwrap_or_else(|e| panic!("failed to lex {src:?}: {e:?}"));

        expr()
            .parse(stream)
            .into_result()
            .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e:?}"))
    }

    fn parse_initializer(src: &str) -> syntax::Initializer {
        let stream = token_stream(src).unwrap_or_else(|e| panic!("failed to lex {src:?}: {e:?}"));

        initializer()
            .parse(stream)
            .into_result()
            .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e:?}"))
    }

    fn parse_initializer_fails(src: &str) -> bool {
        let stream = token_stream(src).unwrap_or_else(|e| panic!("failed to lex {src:?}: {e:?}"));

        initializer().then_ignore(end()).parse(stream).into_result().is_err()
    }

    fn parse_condition(src: &str) -> syntax::Condition {
        let stream = token_stream(src).unwrap_or_else(|e| panic!("failed to lex {src:?}: {e:?}"));

        condition()
            .then_ignore(end())
            .parse(stream)
            .into_result()
            .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e:?}"))
    }

    fn parse_translation_unit(src: &str) -> syntax::TranslationUnit {
        let stream = token_stream(src).unwrap_or_else(|e| panic!("failed to lex {src:?}: {e:?}"));

        translation_unit()
            .parse(stream)
            .into_result()
            .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e:?}"))
    }

    fn parse_declaration(src: &str) -> syntax::Declaration {
        let stream = token_stream(src).unwrap_or_else(|e| panic!("failed to lex {src:?}: {e:?}"));

        declaration()
            .then_ignore(end())
            .parse(stream)
            .into_result()
            .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e:?}"))
    }

    #[test]
    fn function_call_splits_comma_args_into_separate_arguments() {
        let e = parse_expr("max(1.0, 2.0)");
        match e {
            syntax::Expr::FunCall(_, args) => {
                assert_eq!(args.len(), 2, "expected 2 separate arguments, got {args:?}");
                assert_eq!(args[0], syntax::Expr::FloatConst(1.0));
                assert_eq!(args[1], syntax::Expr::FloatConst(2.0));
            }
            other => panic!("expected FunCall, got {other:?}"),
        }
    }

    #[test]
    fn function_call_three_args() {
        let e = parse_expr("clamp(a, b, c)");
        match e {
            syntax::Expr::FunCall(_, args) => assert_eq!(args.len(), 3, "got {args:?}"),
            other => panic!("expected FunCall, got {other:?}"),
        }
    }

    #[test]
    fn parenthesized_comma_expr_stays_one_argument() {
        // f((a, b), c)
        let e = parse_expr("f((a, b), c)");
        match e {
            syntax::Expr::FunCall(_, args) => {
                assert_eq!(args.len(), 2, "expected 2 arguments, got {args:?}");
                assert!(matches!(args[0], syntax::Expr::Comma(_, _)));
            }
            other => panic!("expected FunCall, got {other:?}"),
        }
    }

    #[test]
    fn ternary_false_branch_is_assignment_expression() {
        let e = parse_expr("a ? b : c = d");
        match e {
            syntax::Expr::Ternary(_, _, false_branch) => {
                assert!(matches!(*false_branch, syntax::Expr::Assignment(_, _, _)));
            }
            other => panic!("expected Ternary, got {other:?}"),
        }
    }

    #[test]
    fn parenthesized_expression_survives_assignment_expr() {
        let e = parse_expr("(1 + 2)");
        assert!(matches!(e, syntax::Expr::Binary(syntax::BinaryOp::Add, _, _)));
    }

    #[test]
    fn non_square_matrix_constructor_names_include_x_separator() {
        let cases = [
            ("mat2x3(1.0)", "mat2x3"),
            ("mat2x4(1.0)", "mat2x4"),
            ("mat3x2(1.0)", "mat3x2"),
            ("mat3x4(1.0)", "mat3x4"),
            ("mat4x2(1.0)", "mat4x2"),
            ("mat4x3(1.0)", "mat4x3"),
        ];
        for (src, expected_name) in cases {
            match parse_expr(src) {
                syntax::Expr::FunCall(syntax::FunIdentifier::Identifier(id), _) =>
                    assert_eq!(id.0, expected_name, "for {src:?}"),
                other => panic!("expected FunCall for {src:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn atomic_uint_constructor_name_is_snake_case() {
        match parse_expr("atomic_uint(1u)") {
            syntax::Expr::FunCall(syntax::FunIdentifier::Identifier(id), _) =>
                assert_eq!(id.0, "atomic_uint"),
            other => panic!("expected FunCall, got {other:?}"),
        }
    }

    #[test]
    fn simple_initializer_is_assignment_expression() {
        match parse_initializer("1") {
            syntax::Initializer::Simple(e) => assert_eq!(*e, syntax::Expr::IntConst(1)),
            other => panic!("expected Simple, got {other:?}"),
        }
    }

    #[test]
    fn array_constructor_call_is_a_valid_initializer() {
        match parse_initializer("float[3](1.0, 2.0, 3.0)") {
            syntax::Initializer::Simple(e) => assert!(matches!(*e, syntax::Expr::FunCall(_, _))),
            other => panic!("expected Simple, got {other:?}"),
        }
    }

    #[test]
    fn comma_operator_does_not_leak_into_a_single_initializer() {
        assert!(parse_initializer_fails("1, 2"));
    }

    #[test]
    fn list_splits_into_separate_elements() {
        match parse_initializer("{1, 2, 3}") {
            syntax::Initializer::List(syntax::NonEmpty(elems)) => {
                assert_eq!(elems.len(), 3, "expected 3 elements, got {elems:?}");
                for (elem, expected) in elems.iter().zip([1, 2, 3]) {
                    match elem {
                        syntax::Initializer::Simple(e) =>
                            assert_eq!(**e, syntax::Expr::IntConst(expected)),
                        other => panic!("expected Simple, got {other:?}"),
                    }
                }
            }
            other => panic!("expected List, got {other:?}"),
        }
    }

    #[test]
    fn nested_braces_are_legal() {
        match parse_initializer("{ {1, 2}, {3, 4} }") {
            syntax::Initializer::List(syntax::NonEmpty(elems)) => {
                assert_eq!(elems.len(), 2, "expected 2 elements, got {elems:?}");
                for elem in &elems {
                    assert!(matches!(elem, syntax::Initializer::List(_)), "got {elem:?}");
                }
            }
            other => panic!("expected List, got {other:?}"),
        }
    }

    #[test]
    fn trailing_comma_is_allowed() {
        match parse_initializer("{1, 2, 3,}") {
            syntax::Initializer::List(syntax::NonEmpty(elems)) => assert_eq!(elems.len(), 3),
            other => panic!("expected List, got {other:?}"),
        }
    }

    #[test]
    fn empty_braces_are_rejected() {
        assert!(parse_initializer_fails("{}"));
    }

    #[test]
    fn plain_expression_condition_still_works() {
        match parse_condition("i < 3") {
            syntax::Condition::Expr(e) =>
                assert!(matches!(*e, syntax::Expr::Binary(syntax::BinaryOp::LT, _, _))),
            other => panic!("expected Expr, got {other:?}"),
        }
    }

    #[test]
    fn condition_assignment_is_reachable() {
        // regression test: condition_assignment() used to be unreachable
        // because expr() (tried first) always succeeded on its own for a
        // bare type keyword like "bool" (via type_primary), consuming only
        // that one token and never giving condition_assignment() a chance.
        match parse_condition("bool c = i") {
            syntax::Condition::Assignment(_, id, _) => assert_eq!(id.0, "c"),
            other => panic!("expected Assignment, got {other:?}"),
        }
    }

    #[test]
    fn condition_assignment_uses_single_equals() {
        // regression test: this used to require '==' (Token::EqOp) instead
        // of the spec's '=' (Token::Equal).
        assert!(matches!(parse_condition("bool c = i"), syntax::Condition::Assignment(_, _, _)));
    }

    #[test]
    fn for_loop_with_condition_assignment_parses_end_to_end() {
        // the exact scenario from the bug report
        let src = "void f() { for(int i = 0; bool c = (i < 3); i++) {} }";
        let stream = token_stream(src).unwrap_or_else(|e| panic!("failed to lex: {e:?}"));

        translation_unit()
            .parse(stream)
            .into_result()
            .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e:?}"));
    }

    #[test]
    fn preprocessor_directives() {
        let _guard = crate::test_support::guard();
        crate::sets::DEFINES.lock().unwrap().clear();
        *crate::sets::SKIP_OPTIMIZATION.lock().unwrap() = false;

        let unit = parse_translation_unit("#define FOO 42\nvoid f() {}");
        assert_eq!(crate::sets::DEFINES.lock().unwrap().get("FOO"), Some(&"42".to_string()));
        assert!(!*crate::sets::SKIP_OPTIMIZATION.lock().unwrap());
        match &unit.0.0[0] {
            syntax::ExternalDeclaration::Preprocessor(
                syntax::Preprocessor::Define(
                    syntax::PreprocessorDefine::ObjectLike { ident, value },
                ),
            ) => {
                assert_eq!(ident.0, "FOO");
                assert_eq!(value, "42");
            }
            other => panic!("expected Define, got {other:?}"),
        }

        // #version is parsed
        *crate::sets::SKIP_OPTIMIZATION.lock().unwrap() = false;
        let unit = parse_translation_unit("#version 320 es\nvoid f() {}");
        match &unit.0.0[0] {
            syntax::ExternalDeclaration::Preprocessor(syntax::Preprocessor::Version(v)) => {
                assert_eq!(v.version, 320);
                assert_eq!(v.profile, Some(syntax::PreprocessorVersionProfile::ES));
            }
            other => panic!("expected Version, got {other:?}"),
        }
        assert!(!*crate::sets::SKIP_OPTIMIZATION.lock().unwrap());

        // an invalid #version number is logged (not a panic) and also flips SKIP_OPTIMIZATION
        *crate::sets::SKIP_OPTIMIZATION.lock().unwrap() = false;
        let unit = parse_translation_unit("#version abc\nvoid f() {}");
        assert!(*crate::sets::SKIP_OPTIMIZATION.lock().unwrap());
        match &unit.0.0[0] {
            syntax::ExternalDeclaration::Preprocessor(syntax::Preprocessor::Error(e)) => {
                assert!(e.message.contains("INVALID"), "{e:?}");
            }
            other => panic!("expected Error placeholder, got {other:?}"),
        }

        // anything else (#ifdef, #extension, #else, #include, #line, ...) must flip SKIP_OPTIMIZATION
        for directive in [
            "#ifdef FOO",
            "#ifndef FOO",
            "#else",
            "#endif",
            "#extension GL_foo : enable",
            "#include \"foo.glsl\"",
            "#line 1",
            "#pragma optimize(off)",
            "#undef FOO",
            "#error something",
        ] {
            *crate::sets::SKIP_OPTIMIZATION.lock().unwrap() = false;
            let src = format!("{directive}\nvoid f() {{}}");
            let unit = parse_translation_unit(&src);
            assert!(
                *crate::sets::SKIP_OPTIMIZATION.lock().unwrap(),
                "{directive:?} should have set SKIP_OPTIMIZATION"
            );
            match &unit.0.0[0] {
                syntax::ExternalDeclaration::Preprocessor(syntax::Preprocessor::Error(e)) => {
                    assert!(e.message.contains("UNSUPPORTED"), "for {directive:?}: {e:?}");
                }
                other => panic!("expected Error placeholder for {directive:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn function_like_defines() {
        let define = |src: &str| {
            match &parse_translation_unit(src).0.0[0] {
                syntax::ExternalDeclaration::Preprocessor(syntax::Preprocessor::Define(d)) =>
                    d.clone(),
                other => panic!("expected Define for {src:?}, got {other:?}"),
            }
        };

        match define("#define F(a, b)  max((a), (b))
void f() {}") {
            syntax::PreprocessorDefine::FunctionLike { ident, args, value } => {
                assert_eq!(ident.0, "F");
                assert_eq!(
                    args
                        .iter()
                        .map(|a| a.0.as_str())
                        .collect::<Vec<_>>(),
                    ["a", "b"]
                );
                assert_eq!(value, "max((a), (b))");
            }
            other => panic!("expected FunctionLike, got {other:?}"),
        }

        match define("#define NOARGS() 1.0
void f() {}") {
            syntax::PreprocessorDefine::FunctionLike { args, .. } => assert!(args.is_empty()),
            other => panic!("expected FunctionLike, got {other:?}"),
        }

        // a space before `(` makes it object-like
        match define("#define G (x)
void f() {}") {
            syntax::PreprocessorDefine::ObjectLike { ident, value } => {
                assert_eq!(ident.0, "G");
                assert_eq!(value, "(x)");
            }
            other => panic!("expected ObjectLike, got {other:?}"),
        }
    }

    #[test]
    fn define_inside_function_is_an_error() {
        let src = "void f() {
#define C 2.0
}";
        let stream = token_stream(src).unwrap();
        let errors = translation_unit().parse(stream).into_result().unwrap_err();

        assert!(
            errors.iter().any(|e| e.to_string().contains("only at global scope")),
            "{errors:?}"
        );
    }

    #[test]
    fn invariant_identifier_list_is_declaration_global() {
        match parse_declaration("invariant gl_Position, foo, bar;") {
            syntax::Declaration::Global(q, idents) => {
                assert!(
                    matches!(q.qualifiers.0.as_slice(), [syntax::TypeQualifierSpec::Invariant])
                );
                let names: Vec<&str> = idents
                    .iter()
                    .map(|i| i.0.as_str())
                    .collect();
                assert_eq!(names, vec!["gl_Position", "foo", "bar"]);
            }
            other => panic!("expected Declaration::Global, got {other:?}"),
        }
    }

    #[test]
    fn invariant_single_identifier_is_declaration_global() {
        match parse_declaration("invariant gl_Position;") {
            syntax::Declaration::Global(_, idents) => {
                assert_eq!(idents.len(), 1);
                assert_eq!(idents[0].0, "gl_Position");
            }
            other => panic!("expected Declaration::Global, got {other:?}"),
        }
    }

    #[test]
    fn identifier_list_requires_leading_comma() {
        let stream = token_stream("foo, bar").unwrap();
        assert!(identifier_list().then_ignore(end()).parse(stream).into_result().is_err());

        let stream2 = token_stream(", foo, bar").unwrap();
        let result = identifier_list().then_ignore(end()).parse(stream2).into_result().unwrap();
        assert_eq!(
            result
                .iter()
                .map(|i| i.0.as_str())
                .collect::<Vec<_>>(),
            vec!["foo", "bar"]
        );
    }

    #[test]
    fn qualified_multi_variable_declaration_of_a_type_still_works() {
        match parse_declaration("uniform Foo a, b, c;") {
            syntax::Declaration::InitDeclaratorList(list) => {
                assert_eq!(
                    list.head.name.as_ref().map(|i| i.0.as_str()),
                    Some("a")
                );
                assert_eq!(list.tail.len(), 2);
            }
            other => panic!("expected InitDeclaratorList, got {other:?}"),
        }
    }

    #[test]
    fn plain_single_variable_declaration_still_works() {
        match parse_declaration("float x;") {
            syntax::Declaration::InitDeclaratorList(list) => {
                assert_eq!(
                    list.head.name.as_ref().map(|i| i.0.as_str()),
                    Some("x")
                );
            }
            other => panic!("expected InitDeclaratorList, got {other:?}"),
        }
    }

    fn skipped(src: &str) -> bool {
        crate::test_support::optimize_src_and_check_skip(src).1
    }

    #[test]
    fn single_value_macros_are_optimized() {
        for src in [
            "#define PI 3.14159\nfloat f(float x) { return PI * x; }",
            "#define NEG -1.0\nfloat f(float x) { return NEG * x; }",
            "#define PI 3.14159\n#define TAU (2.0 * PI)\nfloat f(float x) { return TAU * x; }",
            "#define TAU (2.0 * PI)\n#define PI 3.14159\nfloat f(float x) { return TAU * x; }",
            "#define B (x + 1.0)\nfloat f(float x) { float a = B; x = 2.0; return a - B; }",
            "#define V vec3(1.0, 2.0, 3.0)\nvec3 f(vec3 p) { return p * V + p * V; }",
            "uniform float iTime;\n#define T (iTime * 2.0)\nfloat f(float x) { return T * x; }",
            "#define SQ(v) ((v) * (v))\nfloat f(float x) { return SQ(x + 1.0) + SQ(x); }",
            "#define MIX(a, b) mix((a), (b), 0.5)\nfloat f(float x) { return MIX(x, 1.0); }",
            "#define F sin\nfloat f(float x) { return F(x); }",
            "#define AA 2 // antialiasing\nfloat f(float x) { return x; }",
        ] {
            assert!(!skipped(src), "optimization was skipped for {src:?}");
        }
    }

    #[test]
    fn macros_that_are_not_single_values_skip_optimization() {
        for src in [
            // `A * y` means `1.0 + x * y`
            "#define A 1.0 + x\nfloat f(float x, float y) { return A * y + A * 3.0; }",
            // `SQ(x + 1.0)` means `x + 1.0 * x + 1.0`
            "#define SQ(v) (v * v)\nfloat f(float x) { return SQ(x + 1.0); }",
            // a field of only the second operand
            "#define R (a).x * 2.0
float f(vec2 a) { return R; }",
            // whole value not parenthesized
            "#define SQ(v) (v) * (v)\nfloat f(float x) { return SQ(x) / 2.0; }",
            // `/* */` comments in a macro value are not supported
            "#define AA /* antialiasing */ 2\nfloat f(float x) { return x; }",
            // unused, but still checked
            "#define A 1.0 + x\nfloat f(float x) { return x * 2.0; }",
        ] {
            assert!(skipped(src), "optimization was not skipped for {src:?}");
        }
    }

    #[test]
    fn defines_are_kept_unchanged() {
        let src =
            "#define SQ(v) ((v) * (v))\n#define F(a, b) max((a), (b))\n#define PI 3.14159\nfloat f(float x) { return F(SQ(x), PI); }";
        let (optimized, skipped) = crate::test_support::optimize_src_and_check_skip(src);

        assert!(!skipped);
        for line in [
            "#define SQ(v) ((v) * (v))",
            "#define F(a, b) max((a), (b))",
            "#define PI 3.14159",
        ] {
            assert!(optimized.contains(line), "{line:?} is missing in: {optimized}");
        }
    }
}
