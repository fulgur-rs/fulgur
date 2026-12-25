use fulgur_blitz::{Config, Engine, PdfSettings, render::render_v2};

#[test]
fn layout_replay_preserves_writer_bytes_and_rejects_conflicting_settings() {
    let engine = Engine::builder().system_fonts(false).tagged(true).build();
    let html = "<!doctype html><style>div {width:20px;height:20px;background:red}div+div{break-before:page;background:blue}</style><div></div><div></div>";
    let layout = engine.layout(html).unwrap();
    let replay = |config: &Config, settings: PdfSettings| {
        render_v2(
            config,
            &layout.geometry,
            &layout.drawables,
            &Default::default(),
            &Default::default(),
            &[],
            false,
            &Default::default(),
            None,
            settings,
            None,
            &Default::default(),
        )
    };
    let settings = engine.pdf_settings().unwrap();
    let bytes = replay(engine.config(), settings).unwrap();
    let mut stream = Vec::new();
    engine.render_to(html, &mut stream).unwrap();
    assert!(
        bytes == stream,
        "geometry replay must use the same PDF writer"
    );
    let raw = String::from_utf8_lossy(&bytes);
    assert_eq!(raw.matches("/Type /Page\n").count(), 2);
    assert!(raw.contains("/StructTreeRoot"));

    let mut ua = engine.config().clone();
    ua.pdf_ua = true;
    assert!(replay(&ua, settings).is_err());

    let mut disabled = settings;
    disabled.enable_tagging = false;
    assert!(replay(engine.config(), disabled).is_err());
}
