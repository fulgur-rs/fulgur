mod support;
use fulgur::asset::AssetBundle;
use fulgur::config::PageSize;
use fulgur::engine::Engine;

#[test]
fn woff2_font_renders_to_pdf() -> Result<(), Box<dyn std::error::Error>> {
    use skrifa::raw::TableProvider;
    let mut assets = AssetBundle::new();
    assets
        .add_font_file("tests/fixtures/fonts/NotoSans-Regular.woff2")
        .expect("WOFF2 load must succeed");
    assets.add_css("body { font-family: 'Noto Sans', sans-serif; }");

    let engine = Engine::builder()
        .page_size(PageSize::A4)
        .system_fonts(false)
        .assets(assets)
        .build();

    let html = r#"<html><body>
        <h1>WOFF2 Font Test</h1>
        <p>Hello — WOFF2 fixture rendering via AssetBundle.</p>
    </body></html>"#;

    let pdf = engine.render(html).expect("PDF render must succeed");
    let mut pdf = support::open_pdf(pdf);
    let pages = flpdf::PageDocumentHelper::new(&mut pdf).get_all_pages()?;
    assert_eq!(pages.len(), 1);
    let fonts = pages[0].try_get_key(b"/Resources")?.try_get_key(b"/Font")?;
    let mut found = false;
    for font in fonts.try_get_dict_as_map()?.into_values() {
        let name = font.try_get_key(b"/BaseFont")?.try_get_name()?;
        if !name.ends_with(b"+NotoSans-Regular") {
            continue;
        }
        let file = font
            .try_get_key(b"/DescendantFonts")?
            .try_get_array_item(0)?
            .try_get_key(b"/FontDescriptor")?
            .try_get_key(b"/FontFile2")?;
        let data = file.get_stream_data(flpdf::DecodeLevel::Generalized)?;
        let subset = skrifa::FontRef::new(&data)?;
        assert!(subset.maxp()?.num_glyphs() > 1);
        assert!(
            subset
                .table_data(skrifa::Tag::new(b"glyf"))
                .is_some_and(|t| !t.as_bytes().is_empty())
        );
        found = true;
    }
    assert!(found, "expected an embedded Noto Sans subset");
    assert!(!pdf.any_warnings());
    Ok(())
}
