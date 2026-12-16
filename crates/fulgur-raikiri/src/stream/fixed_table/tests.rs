use super::*;

#[test]
fn single_line_sample_requires_default_wrapping_for_fixed_replay() {
    let fonts = raikiri_html::FontCollectionBuilder::new()
        .system_fonts(false)
        .font_bytes(
            "Noto Sans",
            include_bytes!("../../../../../examples/.fonts/NotoSans-Regular.ttf").to_vec(),
        )
        .build()
        .unwrap();
    let resources = raikiri_html::RenderResources::new().fonts(fonts);
    for (css, expected) in [("", true), ("td{white-space:nowrap}", false)] {
        let html = format!(
            "<!doctype html><style>body{{font-family:'Noto Sans'}}table{{width:600px;table-layout:fixed}}{css}</style><table><tbody><tr><td>ok</td></tr></tbody></table>"
        );
        let doc = raikiri_html::parse_html_with_resources(html.as_bytes(), &resources).unwrap();
        let raikiri_html::LayoutStatus::Completed(layout) = raikiri_html::layout(
            &doc,
            Default::default(),
            Default::default(),
            raikiri_html::LayoutOptions::new().resources(&resources),
        )
        .unwrap() else {
            panic!("expected completed layout")
        };
        let page = layout.page(0).unwrap();
        assert_eq!(page.text_runs().len(), 1);
        assert_eq!(
            collect_frame(&page, &ComputedValues::initial(), true).is_some(),
            expected
        );
    }
}
