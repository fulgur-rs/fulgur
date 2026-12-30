mod support;
#[path = "../../../tests/fixtures/svg_font.rs"]
mod svg_font;
use fulgur::{
    Backend, Engine, EngineExt,
    svg_glyph::{geom, paint},
};

const HTML: &str = "<html lang=en><title>Color</title><style>@page{size:240px 120px;margin:0}body{margin:0;font:72px/1.5 'Noto Sans';color:blue}</style><body>ABA</body></html>";

fn engine() -> fulgur::EngineBuilder {
    Engine::builder()
        .assets(svg_font::svg_font_assets())
        .system_fonts(false)
}

fn check(bytes: &[u8]) {
    let doc = lopdf::Document::load_mem(bytes).unwrap();
    assert!(
        doc.objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .any(|s| {
                let data = s
                    .decompressed_content()
                    .unwrap_or_else(|_| s.content.clone());
                String::from_utf8_lossy(&data).contains("0 1 0 rg")
            }),
        "missing custom green glyph"
    );
}

fn custom() -> fulgur::EngineBuilder {
    engine().svg_glyph_renderer(|glyph, surface| {
        assert!(glyph.xml.contains("currentColor"));
        assert_eq!(glyph.foreground, [0, 0, 255]);
        let rect = geom::Rect::from_xywh(0., -600., 500., 600.).unwrap();
        surface.set_fill(Some(paint::Color::Rgb(0, 255, 0).into()));
        surface.draw_path(&geom::PathBuilder::from_rect(rect))?;
        Ok(Some(rect))
    })
}

#[test]
fn svg_glyph_palette_is_used_for_both_instances() {
    let engine = Engine::builder()
        .assets(svg_font::palette_font_assets())
        .system_fonts(false)
        .svg_glyph_renderer(|glyph, _| {
            assert!(glyph.xml.contains("var(--color0, yellow)"));
            assert_eq!(glyph.palette_color(0), Some([255, 0, 0, 255]));
            assert_eq!(glyph.palette_color(1), None);
            Ok(None)
        })
        .template("glyphs", HTML)
        .build();
    let check_red = |bytes| {
        let ops = support::content_stream::page_ops(bytes);
        assert_eq!(ops.count_fills([255, 0, 0]), 2);
    };
    check_red(engine.render_html_with(Backend::Blitz, HTML).unwrap());
    #[cfg(feature = "raikiri")]
    {
        check_red(engine.render_html_with(Backend::Raikiri, HTML).unwrap());
        check_red(
            engine
                .render_template_streaming_with(Backend::Raikiri)
                .unwrap(),
        );
    }
}

#[test]
fn native_glyphs() {
    let engine = custom().build();
    check(&engine.render_html_with(Backend::Blitz, HTML).unwrap());
    let mut out = Vec::new();
    engine.render_to(HTML, &mut out).unwrap();
    check(&out);
    #[cfg(feature = "raikiri")]
    {
        check(&engine.render_html_with(Backend::Raikiri, HTML).unwrap());
        let mut stream = Vec::new();
        fulgur::raikiri_renderer(&engine)
            .unwrap()
            .render_generated_streaming_to(None, engine.config(), &mut stream, |out| {
                out.write_all(HTML.as_bytes())?;
                Ok(())
            })
            .unwrap();
        check(&stream);
    }
}

#[test]
fn glyph_error_reaches_caller() {
    let engine = engine()
        .svg_glyph_renderer(|_, _| Err(std::io::Error::other("glyph failed")))
        .build();
    assert!(
        engine
            .render(HTML)
            .unwrap_err()
            .to_string()
            .contains("glyph failed")
    );
    #[cfg(feature = "raikiri")]
    assert!(
        engine
            .render_html_with(Backend::Raikiri, HTML)
            .unwrap_err()
            .to_string()
            .contains("glyph failed")
    );
}

#[cfg(feature = "blitz-verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn checked_blitz_glyph() {
    use fulgur::{Validation, validation};
    let verifier =
        validation::VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))
            .unwrap();
    let mut out = Vec::new();
    let engine = custom().pdf_ua(true).tagged(true).build();
    let diagnostics = engine
        .render_html_checked_to(
            HTML,
            &mut out,
            Validation {
                archive: Some(validation::PdfA::A2a),
                mode: validation::Mode::Strict,
                verifier,
                attachments: vec![],
            },
        )
        .unwrap();
    assert!(diagnostics.is_empty());
    check(&out);
}
