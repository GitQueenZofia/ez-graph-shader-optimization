// parser combinators
use chumsky::prelude::*;

use crate::token::{ Token, Type };

pub fn lexer<'src>() -> impl Parser<
    'src,
    &'src str,
    Vec<(Token, SimpleSpan)>,
    extra::Err<Rich<'src, char>>
> {
    let comment = just("//")
        .then(any().and_is(just('\n').not()).repeated())
        .ignored()
        .or(
            just("/*")
                .then(any().and_is(just("*/").not()).repeated())
                .ignore_then(just("*/"))
                .ignored()
        );

    // floats in hexadecimal, octal, or decimal notation, with optional suffixes
    let digit = one_of("0123456789");
    let nonzero_digit = one_of("123456789");
    let octal_digit = one_of("01234567");
    let hexadecimal_digit = one_of("0123456789abcdefABCDEF");
    let integer_suffix = one_of("uU");
    let floating_suffix = one_of("fF");

    // digit-sequence :
    // digit
    // digit-sequence digit
    let digit_sequence = digit.repeated().at_least(1);

    // hexadecimal-constant :
    // 0x hexadecimal-digit
    // 0X hexadecimal-digit
    // hexadecimal-constant hexadecimal-digit
    let hexadecimal_constant = just('0')
        .then(one_of("xX"))
        .then(hexadecimal_digit.repeated().at_least(1))
        .to_slice()
        .then(integer_suffix.or_not())
        .validate(|(text, suffix): (&str, Option<char>), extra, emitter| {
            let Some(digits) = text.get(2..) else {
                emitter.emit(
                    Rich::custom(
                        extra.span(),
                        format!("hexadecimal constant '{text}' has no digits after the prefix")
                    )
                );
                return Token::IntConstant("0".to_string());
            };
            let n = u32::from_str_radix(digits, 16).unwrap_or_else(|_| {
                emitter.emit(
                    Rich::custom(
                        extra.span(),
                        format!("hexadecimal constant '{text}' out of range")
                    )
                );
                0
            });
            if suffix.is_some() {
                Token::UIntConstant(n.to_string())
            } else {
                Token::IntConstant(n.to_string())
            }
        });

    // octal-constant :
    // 0
    // octal-constant octal-digit
    let octal_constant = just('0')
        .then(octal_digit.repeated())
        .to_slice()
        .then(integer_suffix.or_not())
        .validate(|(text, suffix): (&str, Option<char>), extra, emitter| {
            let n = u32::from_str_radix(text, 8).unwrap_or_else(|_| {
                emitter.emit(
                    Rich::custom(extra.span(), format!("octal constant '{text}' out of range"))
                );
                0
            });
            if suffix.is_some() {
                Token::UIntConstant(n.to_string())
            } else {
                Token::IntConstant(n.to_string())
            }
        });

    // decimal-constant :
    // nonzero-digit
    // decimal-constant digit
    let decimal_constant = nonzero_digit
        .then(digit.repeated())
        .to_slice()
        .then(integer_suffix.or_not())
        .map(|(text, suffix): (&str, Option<char>)| {
            if suffix.is_some() {
                Token::UIntConstant(text.to_string())
            } else {
                Token::IntConstant(text.to_string())
            }
        });

    // integer-constant :
    // decimal-constant integer-suffixopt
    // octal-constant integer-suffixopt
    // hexadecimal-constant integer-suffixopt
    let integer_constant = choice((hexadecimal_constant, octal_constant, decimal_constant));

    // exponent-part :
    // e signopt digit-sequence
    // E signopt digit-sequence
    let exponent_part = one_of("eE").then(one_of("+-").or_not()).then(digit_sequence);

    // floating-constant :
    // fractional-constant exponent-partopt floating-suffixopt
    // digit-sequence exponent-part floating-suffixopt
    //
    // fractional-constant :
    // digit-sequence . digit-sequence
    // digit-sequence .
    // . digit-sequence
    let floating_constant = choice((
        digit_sequence
            .then_ignore(just('.'))
            .then(digit_sequence.or_not())
            .then(exponent_part.or_not())
            .to_slice(),
        just('.').then(digit_sequence).then(exponent_part.or_not()).to_slice(),
        digit_sequence.then(exponent_part).to_slice(),
    ))
        .then(floating_suffix.or_not())
        .to_slice()
        .map(|s: &str| Token::FloatConstant(s.to_string()));

    let number = choice((floating_constant, integer_constant));

    // helpers for bounded types
    let float_value = just('-')
        .or_not()
        .then(floating_constant.clone())
        .validate(|(sign, tok), extra, emitter| {
            let Token::FloatConstant(s) = tok else {
                emitter.emit(
                    Rich::custom(extra.span(), format!("expected a float constant token, got {tok:?}"))
                );
                return 0.0;
            };
            let magnitude = s
                .trim_end_matches(['f', 'F'])
                .parse::<f32>()
                .unwrap_or_else(|_| {
                    emitter.emit(Rich::custom(extra.span(), format!("invalid float: {s}")));
                    0.0
                });
            if sign.is_some() {
                -magnitude
            } else {
                magnitude
            }
        });

    let decimal_value = just('-')
        .or_not()
        .then(integer_constant.clone())
        .validate(|(sign, tok), extra, emitter| {
            let (Token::IntConstant(s) | Token::UIntConstant(s)) = tok else {
                emitter.emit(
                    Rich::custom(
                        extra.span(),
                        format!("expected an int/uint constant token, got {tok:?}")
                    )
                );
                return 0;
            };
            let magnitude = s.parse::<u32>().unwrap_or_else(|_| {
                emitter.emit(Rich::custom(extra.span(), format!("invalid int: {s}")));
                0
            }) as i32;
            if sign.is_some() {
                // -2147483648 is valid: its magnitude wraps to i32::MIN, which plain `-` overflows on
                magnitude.wrapping_neg()
            } else {
                magnitude
            }
        });

    let decimal_value_as_float = decimal_value.clone().map(|v| v as f32);

    // bounded float
    let float_bounded = text
        ::keyword("float_b")
        .ignore_then(
            choice((float_value, decimal_value_as_float))
                .padded()
                .then_ignore(just(','))
                .then(choice((float_value, decimal_value_as_float)).padded())
                .delimited_by(just('('), just(')'))
        )
        .map(|(min, max)| Token::Type(Type::FloatBounded(min, max)));

    // bounded int
    let int_bounded = text
        ::keyword("int_b")
        .ignore_then(
            decimal_value
                .padded()
                .then_ignore(just(','))
                .then(decimal_value.padded())
                .delimited_by(just('('), just(')'))
        )
        .map(|(min, max)| Token::Type(Type::IntBounded(min, max)));

    let preprocessor = just('#')
        .ignore_then(any().and_is(just('\n').not()).repeated().to_slice())
        .map(|s: &str| Token::PreprocessorLine(s.trim().to_string()));

    let token = choice((
        preprocessor,

        // bounded float and int
        float_bounded,
        int_bounded,

        number,

        text::ident().map(|s: &str| {
            match s {
                "struct" => Token::Struct,

                "const" => Token::Const,
                "centroid" => Token::Centroid,
                "in" => Token::In,
                "out" => Token::Out,
                "inout" => Token::InOut,
                "uniform" => Token::Uniform,
                "patch" => Token::Patch,
                "sample" => Token::Sample,
                "buffer" => Token::Buffer,
                "shared" => Token::Shared,
                "coherent" => Token::Coherent,
                "volatile" => Token::Volatile,
                "restrict" => Token::Restrict,
                "readonly" => Token::ReadOnly,
                "writeonly" => Token::WriteOnly,
                "smooth" => Token::Smooth,
                "flat" => Token::Flat,
                "layout" => Token::Layout,

                "while" => Token::While,
                "break" => Token::Break,
                "continue" => Token::Continue,
                "do" => Token::Do,
                "else" => Token::Else,
                "for" => Token::For,
                "if" => Token::If,
                "discard" => Token::Discard,
                "return" => Token::Return,
                "switch" => Token::Switch,
                "case" => Token::Case,
                "default" => Token::Default,

                // types
                "void" => Token::Type(Type::Void),
                "bool" => Token::Type(Type::Bool),
                "int" => Token::Type(Type::Int),
                "uint" => Token::Type(Type::UInt),
                "float" => Token::Type(Type::Float),

                "vec2_unit" => Token::Type(Type::Vec2Unit),
                "vec3_unit" => Token::Type(Type::Vec3Unit),
                "vec4_unit" => Token::Type(Type::Vec4Unit),

                "mat2_ortho" => Token::Type(Type::Mat2Ortho),
                "mat3_ortho" => Token::Type(Type::Mat3Ortho),
                "mat4_ortho" => Token::Type(Type::Mat4Ortho),

                "vec2" => Token::Type(Type::Vec2),
                "vec3" => Token::Type(Type::Vec3),
                "vec4" => Token::Type(Type::Vec4),
                "bvec2" => Token::Type(Type::BVec2),
                "bvec3" => Token::Type(Type::BVec3),
                "bvec4" => Token::Type(Type::BVec4),
                "ivec2" => Token::Type(Type::IVec2),
                "ivec3" => Token::Type(Type::IVec3),
                "ivec4" => Token::Type(Type::IVec4),
                "uvec2" => Token::Type(Type::UVec2),
                "uvec3" => Token::Type(Type::UVec3),
                "uvec4" => Token::Type(Type::UVec4),

                "mat2" => Token::Type(Type::Mat2),
                "mat3" => Token::Type(Type::Mat3),
                "mat4" => Token::Type(Type::Mat4),
                "mat2x2" => Token::Type(Type::Mat2x2),
                "mat2x3" => Token::Type(Type::Mat2x3),
                "mat2x4" => Token::Type(Type::Mat2x4),
                "mat3x2" => Token::Type(Type::Mat3x2),
                "mat3x3" => Token::Type(Type::Mat3x3),
                "mat3x4" => Token::Type(Type::Mat3x4),
                "mat4x2" => Token::Type(Type::Mat4x2),
                "mat4x3" => Token::Type(Type::Mat4x3),
                "mat4x4" => Token::Type(Type::Mat4x4),

                "atomic_uint" => Token::Type(Type::AtomicUInt),

                "sampler2D" => Token::Type(Type::Sampler2D),
                "sampler3D" => Token::Type(Type::Sampler3D),
                "samplerCube" => Token::Type(Type::SamplerCube),
                "sampler2DShadow" => Token::Type(Type::Sampler2DShadow),
                "samplerCubeShadow" => Token::Type(Type::SamplerCubeShadow),
                "sampler2DArray" => Token::Type(Type::Sampler2DArray),
                "sampler2DArrayShadow" => Token::Type(Type::Sampler2DArrayShadow),

                "isampler2D" => Token::Type(Type::ISampler2D),
                "isampler3D" => Token::Type(Type::ISampler3D),
                "isamplerCube" => Token::Type(Type::ISamplerCube),
                "isampler2DArray" => Token::Type(Type::ISampler2DArray),

                "usampler2D" => Token::Type(Type::USampler2D),
                "usampler3D" => Token::Type(Type::USampler3D),
                "usamplerCube" => Token::Type(Type::USamplerCube),
                "usampler2DArray" => Token::Type(Type::USampler2DArray),

                "samplerBuffer" => Token::Type(Type::SamplerBuffer),
                "isamplerBuffer" => Token::Type(Type::ISamplerBuffer),
                "usamplerBuffer" => Token::Type(Type::USamplerBuffer),

                "samplerCubeArray" => Token::Type(Type::SamplerCubeArray),
                "samplerCubeArrayShadow" => Token::Type(Type::SamplerCubeArrayShadow),
                "isamplerCubeArray" => Token::Type(Type::ISamplerCubeArray),
                "usamplerCubeArray" => Token::Type(Type::USamplerCubeArray),

                "sampler2DMS" => Token::Type(Type::Sampler2DMS),
                "isampler2DMS" => Token::Type(Type::ISampler2DMS),
                "usampler2DMS" => Token::Type(Type::USampler2DMS),

                "sampler2DMSArray" => Token::Type(Type::Sampler2DMSArray),
                "isampler2DMSArray" => Token::Type(Type::ISampler2DMSArray),
                "usampler2DMSArray" => Token::Type(Type::USampler2DMSArray),

                "image2D" => Token::Type(Type::Image2D),
                "iimage2D" => Token::Type(Type::IImage2D),
                "uimage2D" => Token::Type(Type::UImage2D),

                "image3D" => Token::Type(Type::Image3D),
                "iimage3D" => Token::Type(Type::IImage3D),
                "uimage3D" => Token::Type(Type::UImage3D),

                "imageCube" => Token::Type(Type::ImageCube),
                "iimageCube" => Token::Type(Type::IImageCube),
                "uimageCube" => Token::Type(Type::UImageCube),

                "imageBuffer" => Token::Type(Type::ImageBuffer),
                "iimageBuffer" => Token::Type(Type::IImageBuffer),
                "uimageBuffer" => Token::Type(Type::UImageBuffer),

                "image2DArray" => Token::Type(Type::Image2DArray),
                "iimage2DArray" => Token::Type(Type::IImage2DArray),
                "uimage2DArray" => Token::Type(Type::UImage2DArray),

                "imageCubeArray" => Token::Type(Type::ImageCubeArray),
                "iimageCubeArray" => Token::Type(Type::IImageCubeArray),
                "uimageCubeArray" => Token::Type(Type::UImageCubeArray),

                "true" => Token::BoolConstant(true),
                "false" => Token::BoolConstant(false),

                "invariant" => Token::Invariant,
                "precise" => Token::Precise,
                "highp" => Token::Highp,
                "mediump" => Token::Mediump,
                "lowp" => Token::Lowp,
                "precision" => Token::Precision,

                _ => Token::Identifier(s.to_string()),
            }
        }),

        choice((
            just("+=").to(Token::AddAssign),
            just("-=").to(Token::SubAssign),
            just("*=").to(Token::MulAssign),
            just("/=").to(Token::DivAssign),
            just("%=").to(Token::ModAssign),
            just("<<=").to(Token::LeftAssign),
            just(">>=").to(Token::RightAssign),
            just("&=").to(Token::AndAssign),
            just("^=").to(Token::XorAssign),
            just("|=").to(Token::OrAssign),
        )),

        choice((just("<<").to(Token::LeftOp), just(">>").to(Token::RightOp))),
        choice((just("++").to(Token::IncOp), just("--").to(Token::DecOp))),

        choice((
            just("<=").to(Token::LeOp),
            just(">=").to(Token::GeOp),
            just("==").to(Token::EqOp),
            just("!=").to(Token::NeOp),
            just("&&").to(Token::AndOp),
            just("^^").to(Token::XorOp),
            just("||").to(Token::OrOp),
        )),

        choice((
            just('(').to(Token::LeftParen),
            just(')').to(Token::RightParen),
            just('[').to(Token::LeftBracket),
            just(']').to(Token::RightBracket),
            just('{').to(Token::LeftBrace),
            just('}').to(Token::RightBrace),

            just('.').to(Token::Dot),
            just(',').to(Token::Comma),
            just(':').to(Token::Colon),
            just('=').to(Token::Equal),
            just(';').to(Token::Semicolon),
            just('!').to(Token::Bang),
            just('-').to(Token::Minus),
            just('~').to(Token::Tilde),
            just('+').to(Token::Plus),

            just('*').to(Token::Star),
            just('/').to(Token::Slash),
            just('%').to(Token::Percent),

            just('<').to(Token::LeftAngle),
            just('>').to(Token::RightAngle),

            just('|').to(Token::VerticalBar),
            just('^').to(Token::Caret),
            just('&').to(Token::Ampersand),
            just('?').to(Token::Question),
        )),
    ));

    let whitespace = one_of(" \t\r\n\x0B\x0C").repeated().at_least(1).ignored();
    let skip = choice((whitespace, comment)).repeated();
    token
        .map_with(|t, e| (t, e.span()))
        .padded_by(skip)
        .recover_with(skip_then_retry_until(any().ignored(), end()))
        .repeated()
        .collect()
}

#[cfg(test)]
mod lexer_tests {
    // running the lexer
    use chumsky::Parser;

    use super::*;

    fn toks(src: &str) -> Vec<Token> {
        lexer().parse(src).into_result()
            .unwrap_or_else(|errs| panic!("failed to lex {src:?}: {errs:?}"))
            .into_iter()
            .map(|(t, _)| t)
            .collect()
    }

    fn int(v: &str) -> Token {
        Token::IntConstant(v.to_string())
    }

    fn uint(v: &str) -> Token {
        Token::UIntConstant(v.to_string())
    }

    fn float(v: &str) -> Token {
        Token::FloatConstant(v.to_string())
    }

    // decimal-constant
    #[test]
    fn decimal_int() {
        assert_eq!(toks("123"), vec![int("123")]);
    }

    #[test]
    fn decimal_uint_suffix() {
        assert_eq!(toks("123u"), vec![uint("123")]);
        assert_eq!(toks("123U"), vec![uint("123")]);
    }

    #[test]
    fn decimal_cannot_start_with_zero() {
        assert_eq!(toks("07"), vec![int("7")]);
        assert_eq!(toks("089"), vec![int("0"), int("89")]);
    }

    // octal-constant
    #[test]
    fn octal_int() {
        assert_eq!(toks("017"), vec![int("15")]);
    }

    #[test]
    fn octal_uint_suffix() {
        assert_eq!(toks("017u"), vec![uint("15")]);
    }

    #[test]
    fn octal_zero() {
        assert_eq!(toks("0"), vec![int("0")]);
    }

    #[test]
    fn octal_overflow_is_a_reported_error_not_a_panic() {
        let (_, errs) = lexer().parse("077777777777").into_output_errors();
        assert!(!errs.is_empty());
    }

    // hexadecimal-constant
    #[test]
    fn hex_int_lowercase() {
        assert_eq!(toks("0x1a"), vec![int("26")]);
    }

    #[test]
    fn hex_int_uppercase_prefix_and_digits() {
        assert_eq!(toks("0X1A"), vec![int("26")]);
    }

    #[test]
    fn hex_uint_suffix() {
        assert_eq!(toks("0xFFu"), vec![uint("255")]);
    }

    #[test]
    fn hex_full_u32_range() {
        assert_eq!(toks("0xFFFFFFFF"), vec![int(&u32::MAX.to_string())]);
    }

    #[test]
    fn hex_overflow_is_a_reported_error_not_a_panic_or_misparse() {
        let (_, errs) = lexer().parse("0x100000000").into_output_errors();
        assert!(!errs.is_empty());
    }

    // floating-constant
    #[test]
    fn float_leading_and_trailing_dot() {
        assert_eq!(toks(".5"), vec![float(".5")]);
        assert_eq!(toks("5."), vec![float("5.")]);
    }

    #[test]
    fn float_plain_fraction() {
        assert_eq!(toks("1.5"), vec![float("1.5")]);
    }

    #[test]
    fn float_exponent_forms() {
        assert_eq!(toks("5e3"), vec![float("5e3")]);
        assert_eq!(toks("5E3"), vec![float("5E3")]);
        assert_eq!(toks("5e+3"), vec![float("5e+3")]);
        assert_eq!(toks("5e-3"), vec![float("5e-3")]);
        assert_eq!(toks("1.5e-3"), vec![float("1.5e-3")]);
    }

    #[test]
    fn float_suffix() {
        assert_eq!(toks("1.5f"), vec![float("1.5f")]);
        assert_eq!(toks("1.5F"), vec![float("1.5F")]);
    }

    #[test]
    fn float_before_octal_ambiguity() {
        assert_eq!(toks("07.5"), vec![float("07.5")]);
    }

    // whitespace / separation between adjacent numbers
    #[test]
    fn vertical_tab_and_form_feed_separate_tokens() {
        assert_eq!(toks("1\x0B2\x0C3"), vec![int("1"), int("2"), int("3")]);
    }

    // bounded types (float_b / int_b)
    #[test]
    fn bounded_float_negative_and_positive() {
        assert_eq!(toks("float_b(-1.5, 2.5)"), vec![Token::Type(Type::FloatBounded(-1.5, 2.5))]);
    }

    #[test]
    fn bounded_float_accepts_bare_integers() {
        assert_eq!(toks("float_b(-1, 2)"), vec![Token::Type(Type::FloatBounded(-1.0, 2.0))]);
    }

    #[test]
    fn bounded_int_negative_and_positive() {
        assert_eq!(toks("int_b(-3, 3)"), vec![Token::Type(Type::IntBounded(-3, 3))]);
    }

    #[test]
    fn bounded_int_accepts_hex_and_octal() {
        assert_eq!(toks("int_b(0x10, 017)"), vec![Token::Type(Type::IntBounded(16, 15))]);
    }

    #[test]
    fn bounded_int_accepts_i32_min_and_max() {
        assert_eq!(
            toks("int_b(-2147483648, 2147483647)"),
            vec![Token::Type(Type::IntBounded(i32::MIN, i32::MAX))]
        );
    }

    #[test]
    fn bounded_hex_overflow_is_a_reported_error() {
        let (_, errs) = lexer().parse("int_b(0xFFFFFFFFF, 0)").into_output_errors();
        assert!(!errs.is_empty());
    }
}
