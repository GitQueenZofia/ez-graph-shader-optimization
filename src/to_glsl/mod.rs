//! Printing a GLSL AST as source code

mod nodes;

pub trait ToGlsl {
    fn to_glsl(&self) -> String;
}

/// prints all `items`, with `sep` between them
fn join_glsl<T: ToGlsl>(items: &[T], sep: &str) -> String {
    items
        .iter()
        .map(|item| item.to_glsl())
        .collect::<Vec<String>>()
        .join(sep)
}

/// prints `value` between `before` and `after`, nothing if it is absent
fn optional_glsl<T: ToGlsl>(value: Option<&T>, before: &str, after: &str) -> String {
    match value {
        Some(value) => format!("{before}{}{after}", value.to_glsl()),
        None => String::new(),
    }
}

/// adds `.0` to the text of a whole number, so that it stays a floating point constant
fn with_decimal_point(number: String) -> String {
    if number.contains('.') { number } else { format!("{number}.0") }
}

/// Maps the annotated types (`float_b(min, max)`, `int_b(min, max)`, `vecN_unit`, `matN_ortho`)
/// back to the plain GLSL type they annotate; other type names are returned unchanged.
fn annotated_type_to_glsl(name: &str) -> &str {
    if name.starts_with("float_bounded_") {
        return "float";
    }
    if name.starts_with("int_bounded_") {
        return "int";
    }
    match name {
        "vec2_unit" => "vec2",
        "vec3_unit" => "vec3",
        "vec4_unit" => "vec4",
        "mat2_ortho" => "mat2",
        "mat3_ortho" => "mat3",
        "mat4_ortho" => "mat4",
        _ => name,
    }
}

#[cfg(test)]
mod type_name_tests {
    use glsl::syntax::TypeSpecifierNonArray;

    use super::*;

    #[test]
    fn non_square_matrices_get_the_x_separator() {
        let cases = [
            (TypeSpecifierNonArray::Mat23, "mat2x3"),
            (TypeSpecifierNonArray::Mat24, "mat2x4"),
            (TypeSpecifierNonArray::Mat32, "mat3x2"),
            (TypeSpecifierNonArray::Mat34, "mat3x4"),
            (TypeSpecifierNonArray::Mat42, "mat4x2"),
            (TypeSpecifierNonArray::Mat43, "mat4x3"),
        ];
        for (ty, expected) in cases {
            assert_eq!(ty.to_glsl(), expected);
        }
    }

    #[test]
    fn atomic_uint_is_snake_case() {
        assert_eq!(TypeSpecifierNonArray::AtomicUInt.to_glsl(), "atomic_uint");
    }

    #[test]
    fn unaffected_types_still_use_the_generic_heuristic() {
        assert_eq!(TypeSpecifierNonArray::Vec2.to_glsl(), "vec2");
        assert_eq!(TypeSpecifierNonArray::Mat2.to_glsl(), "mat2");
        assert_eq!(TypeSpecifierNonArray::Sampler2D.to_glsl(), "sampler2D");
        assert_eq!(TypeSpecifierNonArray::ISamplerCube.to_glsl(), "isamplerCube");
    }
}
