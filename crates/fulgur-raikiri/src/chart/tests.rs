use super::*;

const CHART: &str = r#"{"type":"bar","data":{"labels":["Jan","Feb","Mar"],"datasets":[{"label":"Sales","data":[3,5,4]}]},"options":{"plugins":{"title":{"display":true,"text":"Monthly <Revenue> & more"}}}}"#;

fn draw(html: &str) -> String {
    String::from_utf8(draw_charts(Cow::Borrowed(html.as_bytes())).into_owned()).unwrap()
}

#[test]
fn a_chart_block_gets_an_image_after_it() {
    let html = format!(
        r#"<p>a</p><script type=" Application/VND.fulgur.chart+JSON ; charset=utf-8" id="sales" class="wide" style="width:300px" aria-label="Monthly sales" data-x="1">{CHART}</script><p>b</p>"#
    );
    let out = draw(&html);
    let (before, image) = out.split_once("</script>").expect("the block stays");
    assert!(
        before.contains(r#"data-x="1""#),
        "other attributes stay on the block: {before}"
    );
    assert!(
        !before.contains("id=") && !before.contains("class="),
        "{before}"
    );
    assert!(image.starts_with(r#"<img id="sales" class="wide" style="width:300px" alt="Monthly sales" src="data:image/svg+xml,%3Csvg"#), "{image}");
    assert!(image.ends_with("\"><p>b</p>"), "{image}");
    // The JSON reaches fulgur-chart unescaped: its title is drawn.
    assert!(
        image.contains("%26lt;Revenue%26gt;%20%26amp;%20more"),
        "{image}"
    );
}

#[test]
fn the_title_names_the_image_without_an_aria_label() {
    let out = draw(&format!(
        r#"<script type="application/vnd.fulgur.chart+json" title="Sales &quot;Q1&quot;">{CHART}</script>"#
    ));
    assert!(
        out.contains(r#"<img title="Sales &quot;Q1&quot;" alt="Sales &quot;Q1&quot;" src="#),
        "{out}"
    );
}

#[test]
fn a_broken_specification_draws_nothing() {
    let html =
        r#"<script type="application/vnd.fulgur.chart+json" id="x">{"type":"nonsense"}</script>"#;
    let out = draw(html);
    assert!(!out.contains("<img"), "{out}");
    assert!(
        out.contains(r#"<script type="application/vnd.fulgur.chart+json">"#),
        "{out}"
    );
}

#[test]
fn other_scripts_are_left_alone() {
    let html = r#"<script>var t = "application/vnd.fulgur.chart+json";</script><script type="application/ld+json">{}</script>"#;
    assert_eq!(draw(html), html);
}

#[test]
fn html_without_charts_is_borrowed() {
    let html = b"<p>plain</p>";
    assert!(matches!(draw_charts(Cow::Borrowed(html)), Cow::Borrowed(_)));
    let not_utf8 = b"<p>\xff application/vnd.fulgur.chart+json</p>";
    assert!(matches!(
        draw_charts(Cow::Borrowed(not_utf8)),
        Cow::Borrowed(_)
    ));
}

#[test]
fn the_data_url_escapes_what_a_url_cannot_hold() {
    assert_eq!(
        svg_data_url("<a b=\"#%&\">é</a>"),
        "data:image/svg+xml,%3Ca%20b=%22%23%25%26%22%3E%C3%A9%3C/a%3E"
    );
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
