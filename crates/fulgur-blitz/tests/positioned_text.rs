use fulgur_blitz::{AssetBundle, Engine, paragraph::LineItem};
use std::{process::Command, sync::Arc};

#[test]
#[ignore = "requires Noto Sans CJK JP, qpdf and pdftotext"]
fn bundled_collection_is_shared_across_layouts_and_late_glyphs_extract() {
    let mut assets = AssetBundle::new();
    assets
        .add_font_file(
            std::env::var_os("YUBA_TEST_FONT")
                .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )
        .unwrap();
    let original = assets.fonts[0].clone();
    let engine = Engine::builder().assets(assets).system_fonts(false).build();
    let mut out = Vec::new();
    let mut doc = engine.pdf_settings().unwrap().start(&mut out).unwrap();
    let labels = ["日本語", "後続頁", "終端"];
    for label in labels {
        let layout = engine.layout(&format!(
            "<!doctype html><html lang='ja'><style>p{{font-family:'Noto Sans CJK JP';color:rgba(24,78,96,.7)}}</style><p>{label}</p></html>"
        )).unwrap();
        let mut page = doc.start_page(200., 100.).unwrap();
        for entry in layout.drawables.paragraphs.values() {
            for item in entry.lines.iter().flat_map(|line| &line.items) {
                if let LineItem::Text(run) = item {
                    assert!(Arc::ptr_eq(&run.font_data, &original));
                    run.draw_on_page(&mut page, [20., 72.]).unwrap();
                }
            }
        }
        page.finish().unwrap();
    }
    assert_eq!(doc.stats().fonts, 1);
    doc.finish().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let pdf = dir.path().join("text.pdf");
    std::fs::write(&pdf, out).unwrap();
    assert!(
        Command::new("qpdf")
            .args(["--suppress-recovery", "--check"])
            .arg(&pdf)
            .status()
            .unwrap()
            .success()
    );
    let result = Command::new("pdftotext")
        .arg(pdf)
        .arg("-")
        .output()
        .unwrap();
    assert!(result.status.success());
    let text = String::from_utf8(result.stdout).unwrap();
    assert_eq!(
        text.trim_end()
            .split('\u{c}')
            .map(str::trim)
            .collect::<Vec<_>>(),
        labels
    );
}
