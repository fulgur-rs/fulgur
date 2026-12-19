use super::*;

const DECORATION_CSS: &str = "<style>@page {size:200px 150px;margin:0} body {margin:0;font-size:20px;color:black} p {margin:0}</style>";

#[test]
fn all_decoration_styles_emit_pdf_paths() {
    for style in ["solid", "double", "dotted", "dashed", "wavy"] {
        let (pdf, ops) = operations(&format!(
            "{DECORATION_CSS}<p style='text-decoration:underline red;text-decoration-style:{style}'>Decorated</p>"
        ));
        assert!(pdf.extract_text(&[1]).unwrap().contains("Decorated"));
        assert!(
            ops.iter()
                .any(|op| matches!(op.operator.as_str(), "rg" | "RG")
                    && op
                        .operands
                        .iter()
                        .map(|v| v.as_float().unwrap())
                        .collect::<Vec<_>>()
                        == [1.0, 0.0, 0.0]),
            "{style}: no red decoration"
        );
        assert!(
            count(&ops, "f") + count(&ops, "S") > 0,
            "{style}: no line geometry"
        );
    }
}

#[test]
fn transparent_glyphs_keep_colored_decorations() {
    let (_, ops) = operations(&format!(
        "{DECORATION_CSS}<p style='color:transparent;text-decoration:underline red'>Transparent</p>"
    ));
    assert!(fill_colors(&ops).contains(&[255, 0, 0]));
    assert!(count(&ops, "f") + count(&ops, "S") > 0);
}

#[test]
fn decoration_phases_surround_the_glyphs() {
    let (_, ops) = operations(&format!(
        "{DECORATION_CSS}<p style='text-decoration:underline overline line-through red'>Phases</p>"
    ));
    let text = ops
        .iter()
        .position(|op| matches!(op.operator.as_str(), "Tj" | "TJ"))
        .unwrap();
    assert!(ops[..text].iter().any(|op| op.operator == "f"));
    assert!(ops[text + 1..].iter().any(|op| op.operator == "f"));
}

#[test]
fn margin_decorations_follow_text_and_page_counters() {
    for enabled in [false, true] {
        let header = if enabled { "underline red" } else { "none" };
        let footer = if enabled { "line-through blue" } else { "none" };
        let (pdf, _) = operations(&format!(
            "<style>@page {{ size:300px 200px; margin:40px;
                @top-center {{ content:'Report'; text-decoration:{header} }}
                @bottom-center {{ content:counter(page); text-decoration:{footer} }}
            }} body {{ margin:0 }} div {{ height:120px }}</style>
            <div>one</div><div>two</div>"
        ));
        assert_eq!(pdf.get_pages().len(), 2);
        for page in 1..=2 {
            let ops = page_operations(&pdf, page);
            let colors = fill_colors(&ops);
            assert_eq!(colors.contains(&[255, 0, 0]), enabled);
            assert_eq!(colors.contains(&[0, 0, 255]), enabled);
            let text = pdf.extract_text(&[page]).unwrap();
            assert!(text.contains("Report"));
            assert!(text.contains(&page.to_string()));
        }
    }
}
