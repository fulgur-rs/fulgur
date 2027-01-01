use super::ShapedGlyph;

#[test]
fn positive_divisor_returns_ratio() {
    assert_eq!(ShapedGlyph::normalize_by_font_size(10.0, 5.0), 2.0);
    assert_eq!(ShapedGlyph::normalize_by_font_size(0.0, 5.0), 0.0);
    assert_eq!(ShapedGlyph::normalize_by_font_size(-3.0, 6.0), -0.5);
}

#[test]
fn zero_divisor_returns_zero_not_nan() {
    assert_eq!(ShapedGlyph::normalize_by_font_size(0.0, 0.0), 0.0);
    assert_eq!(ShapedGlyph::normalize_by_font_size(10.0, 0.0), 0.0);
}

#[test]
fn negative_divisor_returns_zero() {
    assert_eq!(ShapedGlyph::normalize_by_font_size(10.0, -5.0), 0.0);
}

#[test]
fn nan_divisor_returns_zero() {
    assert_eq!(ShapedGlyph::normalize_by_font_size(10.0, f32::NAN), 0.0);
}

#[test]
fn subnormal_divisor_that_would_overflow_returns_zero() {
    let subnormal = f32::from_bits(1);
    assert!(subnormal > 0.0 && subnormal < f32::MIN_POSITIVE);
    assert!(!(1.0f32 / subnormal).is_finite());
    assert_eq!(
        ShapedGlyph::normalize_by_font_size(1.0, subnormal),
        0.0,
        "1.0 / subnormal overflows to Infinity; helper must not leak it \
         into `x_advance`",
    );
}

#[test]
fn non_finite_numerator_returns_zero() {
    assert_eq!(ShapedGlyph::normalize_by_font_size(f32::NAN, 5.0), 0.0);
    assert_eq!(ShapedGlyph::normalize_by_font_size(f32::INFINITY, 5.0), 0.0);
}
