use super::*;

const CHART: &str = r#"{"type":"bar","data":{"labels":["Jan","Feb","Mar"],"datasets":[{"label":"Sales","data":[3,5,4]}]}}"#;

fn script(attributes: &[(&str, &str)]) -> Vec<(String, String)> {
    attributes
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

#[test]
fn the_hook_asks_only_about_html_scripts() {
    assert_eq!(
        ChartRenderer.element_names(),
        Some(vec![raikiri_traits::ElementName::html("script")])
    );
}

#[test]
fn the_hook_takes_only_chart_scripts() {
    let chart = script(&[("type", " Application/VND.fulgur.chart+JSON ; charset=utf-8")]);
    assert!(ChartRenderer.matches(&HookedElement::new(HTML_NAMESPACE, "script", &chart)));
    assert!(!ChartRenderer.matches(&HookedElement::new(HTML_NAMESPACE, "div", &chart)));
    assert!(!ChartRenderer.matches(&HookedElement::new(
        "http://www.w3.org/2000/svg",
        "script",
        &chart
    )));
    let json = script(&[("type", "application/ld+json")]);
    assert!(!ChartRenderer.matches(&HookedElement::new(HTML_NAMESPACE, "script", &json)));
    assert!(!ChartRenderer.matches(&HookedElement::new(HTML_NAMESPACE, "script", &[])));
}

fn render(text: &str) -> Result<String, ElementHookError> {
    let attributes = script(&[("type", CHART_MIME_TYPE)]);
    ChartRenderer.render_svg(
        &HookedElement::new(HTML_NAMESPACE, "script", &attributes),
        &HookedContent::new(text, text),
    )
}

#[test]
fn a_chart_specification_draws_svg() {
    let svg = render(CHART).expect("the chart draws");
    assert!(svg.starts_with("<svg"), "{svg}");
}

#[test]
fn a_broken_specification_is_an_error() {
    assert!(render(r#"{"type":"nonsense"}"#).is_err());
    assert!(render("not json").is_err());
}

#[test]
fn a_broken_block_still_renders_the_document() {
    let config = fulgur_core::Config::default();
    let html = r#"<!doctype html><p>a</p><script type="application/vnd.fulgur.chart+json">{"type":"nonsense"}</script>"#;
    let pdf = crate::render_html(html, None, &config).expect("the document renders");
    assert!(!pdf.is_empty());
}

/// The base names of the fonts `html` renders with.
fn fonts_of(html: &str) -> Vec<String> {
    let config = fulgur_core::Config::default();
    let pdf = crate::render_html(html, None, &config).expect("the document renders");
    let document = lopdf::Document::load_mem(&pdf).expect("a PDF");
    document
        .objects
        .values()
        .filter_map(|object| object.as_dict().ok())
        .filter_map(|dict| dict.get(b"BaseFont").ok())
        .filter_map(|name| name.as_name().ok())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect()
}

#[test]
fn only_the_chart_labels_use_the_chart_font() {
    let chart = fonts_of(&format!(
        r#"<!doctype html><body><script type="application/vnd.fulgur.chart+json">{CHART}</script></body>"#
    ));
    assert!(
        chart.iter().any(|font| font.contains("NotoSansJP")),
        "the chart's SVG text uses the chart font: {chart:?}"
    );
    let text = fonts_of(
        r#"<!doctype html><body><p style="font-family: 'Noto Sans JP', sans-serif">Sales</p><img alt="Sales" src="missing.png"></body>"#,
    );
    assert!(
        !text.iter().any(|font| font.contains("NotoSansJP")),
        "the document's own text keeps its fonts: {text:?}"
    );
}

#[test]
fn other_svg_text_falls_back_to_the_document_fonts() {
    let fonts = ChartSvgFonts::new(Arc::new(raikiri_html::RenderFonts::without_fonts()));
    let request = SvgFontRequest::new(vec![SvgFontFamily::SansSerif]);
    assert!(fonts.select(&request).is_none());
    assert!(fonts.fallback(&request, 'a').is_none());
    let chart = SvgFontRequest::new(vec![SvgFontFamily::Named("noto sans jp".into())]);
    assert!(
        fonts
            .select(&chart)
            .is_some_and(|face| face.is_same_face(chart_face()))
    );
}

#[test]
fn a_streamed_chart_is_drawn_like_a_batch_one() {
    // The comment pushes the input past the first layout checkpoint, so the
    // chart is drawn in a copy of the document while the input still grows.
    let html = format!(
        r#"<!doctype html><body><p>before</p><script type="application/vnd.fulgur.chart+json">{CHART}</script><!--{}--><p>after</p></body>"#,
        "x".repeat(70 * 1024)
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.html");
    std::fs::write(&path, &html).unwrap();
    let config = fulgur_core::Config::default();
    let streamed = crate::render_streaming(&path, &config, &crate::RenderOptions::default())
        .expect("the streamed document renders");
    let document = lopdf::Document::load_mem(&streamed).expect("a PDF");
    let fonts: Vec<String> = document
        .objects
        .values()
        .filter_map(|object| object.as_dict().ok())
        .filter_map(|dict| dict.get(b"BaseFont").ok())
        .filter_map(|name| name.as_name().ok())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect();
    assert!(
        fonts.iter().any(|font| font.contains("NotoSansJP")),
        "the streamed chart draws its labels: {fonts:?}"
    );
    let batch = crate::render_html(&html, None, &config).expect("the batch document renders");
    let batch = lopdf::Document::load_mem(&batch).expect("a PDF");
    assert_eq!(document.get_pages().len(), batch.get_pages().len());
}
