use crate::error::Result;

/// Insert commas as thousands separators into the integer part of a numeric string.
fn insert_commas(s: &str) -> String {
    let (integer, decimal) = match s.split_once('.') {
        Some((int, dec)) => (int, Some(dec)),
        None => (s, None),
    };

    let negative = integer.starts_with('-');
    let digits = if negative { &integer[1..] } else { integer };

    let mut result = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            result.push(',');
        }
        result.push(ch);
    }

    let mut out = String::new();
    if negative {
        out.push('-');
    }
    out.push_str(&result);
    if let Some(dec) = decimal {
        out.push('.');
        out.push_str(dec);
    }
    out
}

/// Python-style numeric format filter.
///
/// Supports a subset of Python's format spec for numbers:
/// - `","` — thousands comma separator (integer)
/// - `",.Nf"` — comma separator with N decimal places
/// - `".Nf"` — N decimal places without comma
/// - `"0Nd"` — zero-padded integer to width N
fn format_filter(value: &minijinja::Value, spec: &str) -> String {
    let as_f64 = f64::try_from(value.clone()).ok();
    let as_i64 = i64::try_from(value.clone()).ok();

    // "," — comma-separated integer
    if spec == "," {
        return match as_i64 {
            Some(n) => insert_commas(&n.to_string()),
            None => match as_f64 {
                Some(f) => insert_commas(&f.to_string()),
                None => value.to_string(),
            },
        };
    }

    // ",.Nf" — comma + N decimal places
    if let Some(rest) = spec.strip_prefix(',') {
        if let Some(prec_str) = rest.strip_prefix('.').and_then(|s| s.strip_suffix('f')) {
            if let Ok(prec) = prec_str.parse::<usize>() {
                if let Some(f) = as_f64 {
                    return insert_commas(&format!("{:.prec$}", f));
                }
            }
        }
    }

    // ".Nf" — N decimal places
    if let Some(inner) = spec.strip_prefix('.').and_then(|s| s.strip_suffix('f')) {
        if let Ok(prec) = inner.parse::<usize>() {
            if let Some(f) = as_f64 {
                return format!("{:.prec$}", f);
            }
        }
    }

    // "0Nd" — zero-padded integer
    if spec.starts_with('0') && spec.ends_with('d') {
        if let Ok(width) = spec[..spec.len() - 1].parse::<usize>() {
            if let Some(n) = as_i64 {
                return format!("{:0width$}", n);
            }
        }
    }

    value.to_string()
}

/// Render a MiniJinja template with JSON data.
pub fn render_template(name: &str, template_str: &str, data: &serde_json::Value) -> Result<String> {
    render_with_fuel(name, template_str, data, None)
}

pub(crate) fn render_with_fuel(
    name: &str,
    template_str: &str,
    data: &serde_json::Value,
    fuel: Option<u64>,
) -> Result<String> {
    let env = environment(name, template_str, fuel)?;
    Ok(env
        .get_template(name)?
        .render(minijinja::value::Serde(data))?)
}

pub(crate) fn environment<'a>(
    name: &'a str,
    template_str: &'a str,
    fuel: Option<u64>,
) -> Result<minijinja::Environment<'a>> {
    let mut env = minijinja::Environment::new();
    env.set_fuel(fuel);
    env.set_auto_escape_callback(|_| minijinja::AutoEscape::Html);
    env.add_filter("numformat", format_filter);
    env.add_template(name, template_str)?;
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_variable_substitution() {
        let tmpl = "<h1>{{ title }}</h1>";
        let data = json!({"title": "Hello"});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "<h1>Hello</h1>");
    }

    #[test]
    fn test_loop() {
        let tmpl = "{% for item in items %}<li>{{ item }}</li>{% endfor %}";
        let data = json!({"items": ["a", "b"]});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "<li>a</li><li>b</li>");
    }

    #[test]
    fn test_conditional() {
        let tmpl = "{% if show %}yes{% else %}no{% endif %}";
        let data = json!({"show": true});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "yes");
    }

    #[test]
    fn test_filter() {
        let tmpl = "{{ name | upper }}";
        let data = json!({"name": "hello"});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "HELLO");
    }

    #[test]
    fn test_syntax_error() {
        let tmpl = "{% if %}";
        let data = json!({});
        let result = render_template("test.html", tmpl, &data);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("Template error"));
    }

    #[test]
    fn test_empty_data() {
        let tmpl = "<p>static</p>";
        let data = json!({});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "<p>static</p>");
    }

    #[test]
    fn test_html_autoescaping() {
        let tmpl = "{{ text }}";
        let data = json!({"text": "<script>alert(1)</script>"});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert!(!result.contains("<script>"));
        // Also works with non-.html names due to forced autoescape
        let result = render_template("test.txt", tmpl, &data).unwrap();
        assert!(!result.contains("<script>"));
    }

    #[test]
    fn test_undefined_variable_renders_empty() {
        // MiniJinja renders undefined variables as empty string by default
        let tmpl = "{{ missing }}";
        let data = json!({});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "");
    }

    #[test]
    fn test_format_comma() {
        let tmpl = r#"{{ n | numformat(",") }}"#;
        let data = json!({"n": 1234567});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "1,234,567");
    }

    #[test]
    fn test_format_comma_decimal() {
        let tmpl = r#"{{ n | numformat(",.2f") }}"#;
        let data = json!({"n": 1234567.891});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "1,234,567.89");
    }

    #[test]
    fn test_format_decimal_only() {
        let tmpl = r#"{{ n | numformat(".2f") }}"#;
        let data = json!({"n": 1.23456});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "1.23");
    }

    #[test]
    fn test_format_zero_pad() {
        let tmpl = r#"{{ n | numformat("04d") }}"#;
        let data = json!({"n": 5});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "0005");
    }

    #[test]
    fn test_format_comma_negative() {
        let tmpl = r#"{{ n | numformat(",") }}"#;
        let data = json!({"n": -1234567});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "-1,234,567");
    }

    #[test]
    fn test_format_zero_pad_negative() {
        let tmpl = r#"{{ n | numformat("04d") }}"#;
        let data = json!({"n": -5});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "-005");
    }

    #[test]
    fn test_format_comma_small() {
        let tmpl = r#"{{ n | numformat(",") }}"#;
        let data = json!({"n": 42});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "42");
    }

    #[test]
    fn test_invalid_filter() {
        let tmpl = "{{ name | nonexistent_filter }}";
        let data = json!({"name": "hello"});
        let result = render_template("test.html", tmpl, &data);
        assert!(result.is_err());
    }

    #[test]
    fn test_format_comma_float_fallback() {
        // Value is f64 (1234.5 is not exactly representable as i64),
        // so "," falls back through the as_f64 branch.
        let tmpl = r#"{{ n | numformat(",") }}"#;
        let data = json!({"n": 1234.5_f64});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "1,234.5");
    }

    #[test]
    fn test_format_comma_string_fallback() {
        // Non-numeric string: both i64 and f64 conversions fail;
        // returns value.to_string() unchanged.
        let tmpl = r#"{{ n | numformat(",") }}"#;
        let data = json!({"n": "hello"});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "hello");
    }

    #[test]
    fn test_format_comma_decimal_non_numeric() {
        // ",.Nf" with a non-numeric string: as_f64 is None, falls through
        // all branches and returns value.to_string().
        let tmpl = r#"{{ n | numformat(",.2f") }}"#;
        let data = json!({"n": "hello"});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "hello");
    }

    #[test]
    fn test_format_decimal_only_non_numeric() {
        // ".Nf" with a non-numeric string: as_f64 is None, falls through.
        let tmpl = r#"{{ n | numformat(".2f") }}"#;
        let data = json!({"n": "hello"});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "hello");
    }

    #[test]
    fn test_format_zero_pad_float() {
        // "0Nd" with a float (as_i64 is None for 1.5): condition matched but
        // inner as_i64 guard fails, falls through to value.to_string().
        let tmpl = r#"{{ n | numformat("04d") }}"#;
        let data = json!({"n": 1.5_f64});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "1.5");
    }

    #[test]
    fn test_format_unknown_spec_fallthrough() {
        // An unrecognised format spec matches no branch; returns value.to_string().
        let tmpl = r#"{{ n | numformat("xyz") }}"#;
        let data = json!({"n": 42});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "42");
    }

    #[test]
    fn test_for_loop_over_string_iterates_chars() {
        // MiniJinja iterates over characters of a string
        let tmpl = "{% for c in items %}[{{ c }}]{% endfor %}";
        let data = json!({"items": "ab"});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "[a][b]");
    }

    #[test]
    fn test_unclosed_block() {
        let tmpl = "{% for item in items %}{{ item }}";
        let data = json!({"items": ["a"]});
        let result = render_template("test.html", tmpl, &data);
        assert!(result.is_err());
    }

    #[test]
    fn test_nested_access_missing_key_renders_empty() {
        // MiniJinja renders missing nested keys as empty string
        let tmpl = "{{ user.name }}";
        let data = json!({"user": {}});
        let result = render_template("test.html", tmpl, &data).unwrap();
        assert_eq!(result, "");
    }

    // --- Direct format_filter unit tests ---
    //
    // These call format_filter directly (bypassing MiniJinja's template dispatch)
    // to cover the "else" paths of inner if-let guards that are only reachable
    // when the precision/width token is not a valid usize.  MiniJinja's indirect
    // dispatch can obscure those paths from LLVM's region-level instrumentor.

    #[test]
    fn format_filter_direct_comma_nf_invalid_precision() {
        // ",.xf": strip succeeds ("x" is the precision token) but "x".parse::<usize>()
        // fails — exercises the else path of `if let Ok(prec)` in the ",.Nf" branch.
        let v = minijinja::Value::from(1_000_i64);
        assert_eq!(format_filter(&v, ",.xf"), "1000");
    }

    #[test]
    fn format_filter_direct_comma_prefix_without_dot_f_suffix() {
        // "," is a prefix but rest ("2f") does not start with '.' so the inner
        // `if let Some(prec_str) = rest.strip_prefix('.')...` returns None.
        // This exercises the else-path at line 63 (the closing `}` of that if-let).
        let v = minijinja::Value::from(1_000_i64);
        assert_eq!(format_filter(&v, ",2f"), "1000");
    }

    #[test]
    fn format_filter_direct_dot_nf_invalid_precision() {
        // ".xf": same pattern for the ".Nf" branch.
        let v = minijinja::Value::from(1_000_i64);
        assert_eq!(format_filter(&v, ".xf"), "1000");
    }

    #[test]
    fn format_filter_direct_zero_pad_invalid_width() {
        // "0xd": starts with '0' and ends with 'd', but "0x".parse::<usize>() fails —
        // exercises the else path of `if let Ok(width)` in the "0Nd" branch.
        let v = minijinja::Value::from(42_i64);
        assert_eq!(format_filter(&v, "0xd"), "42");
    }

    #[test]
    fn format_filter_direct_comma_nf_non_numeric_value() {
        // ",.2f" with a non-numeric minijinja::Value: as_f64 is None.
        // Exercises the else path of `if let Some(f) = as_f64` in the ",.Nf" branch
        // via a direct call, ensuring LLVM tracks the branch without MiniJinja dispatch.
        let v = minijinja::Value::from("hello");
        assert_eq!(format_filter(&v, ",.2f"), "hello");
    }

    #[test]
    fn format_filter_direct_dot_nf_non_numeric_value() {
        // ".2f" with a non-numeric value: as_f64 is None.
        let v = minijinja::Value::from("hello");
        assert_eq!(format_filter(&v, ".2f"), "hello");
    }

    #[test]
    fn format_filter_direct_zero_pad_non_integer_value() {
        // "04d" with a float that is not a whole number: as_i64 is None.
        // Exercises the else path of `if let Some(n) = as_i64` in the "0Nd" branch.
        let v = minijinja::Value::from(1.5_f64);
        assert_eq!(format_filter(&v, "04d"), "1.5");
    }

    #[test]
    fn format_filter_direct_comma_non_numeric_value() {
        // "," with a non-numeric value: both as_i64 and as_f64 are None,
        // so the function returns value.to_string() unchanged.
        let v = minijinja::Value::from("abc");
        assert_eq!(format_filter(&v, ","), "abc");
    }

    #[test]
    fn format_filter_direct_comma_integer_value() {
        // "," with an integer: as_i64 is Some, returns comma-separated digits.
        let v = minijinja::Value::from(1_234_567_i64);
        assert_eq!(format_filter(&v, ","), "1,234,567");
    }

    #[test]
    fn format_filter_direct_comma_float_value() {
        // "," with a float that has no integer representation: falls through
        // to the as_f64 branch of the "," arm.
        let v = minijinja::Value::from(1_234.5_f64);
        let result = format_filter(&v, ",");
        assert!(
            result.contains("1,234"),
            "expected comma-grouped integer part, got {result}"
        );
    }

    // --- Direct insert_commas unit tests ---

    #[test]
    fn insert_commas_negative_integer() {
        assert_eq!(insert_commas("-1234567"), "-1,234,567");
    }

    #[test]
    fn insert_commas_negative_with_decimal() {
        // Exercises the negative=true AND decimal=Some(...) paths together.
        assert_eq!(insert_commas("-1234.56"), "-1,234.56");
    }

    #[test]
    fn insert_commas_small_number_no_commas() {
        assert_eq!(insert_commas("42"), "42");
    }

    #[test]
    fn insert_commas_exactly_three_digits() {
        assert_eq!(insert_commas("123"), "123");
    }

    #[test]
    fn insert_commas_exactly_four_digits() {
        assert_eq!(insert_commas("1234"), "1,234");
    }

    #[test]
    fn insert_commas_with_decimal_no_integer_grouping() {
        assert_eq!(insert_commas("12.345"), "12.345");
    }
}
