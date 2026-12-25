mod support;
use fulgur::asset::AssetBundle;
use fulgur::config::{Margin, PageSize};
use fulgur::engine::Engine;
use support::content_stream::page_ops;

// Minimal 1x1 red PNG (69 bytes) — reused from background_test.rs pattern.
const MINIMAL_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0xC9, 0xFE, 0x92, 0xEF, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

fn build_engine() -> Engine {
    let mut assets = AssetBundle::new();
    assets.add_image("bullet.png", MINIMAL_PNG.to_vec());
    Engine::builder()
        .page_size(PageSize::A4)
        .margin(Margin::uniform(72.0))
        .assets(assets)
        .build()
}

#[test]
fn test_list_style_image_png_embeds_xobject() {
    let engine = build_engine();
    let html = r#"<html><body>
        <ul style="list-style: disc url(bullet.png)">
            <li>Item one</li>
            <li>Item two</li>
        </ul>
    </body></html>"#;
    let pdf = engine.render(html).unwrap();
    let draws = page_ops(pdf).images;
    assert_eq!(draws.len(), 1, "the two bullets must share one image");
    assert_eq!(draws.values().sum::<usize>(), 2);

    let text_only = Engine::builder()
        .page_size(PageSize::A4)
        .margin(Margin::uniform(72.0))
        .build()
        .render(r#"<html><body><ul><li>Item one</li><li>Item two</li></ul></body></html>"#)
        .unwrap();
    assert!(page_ops(text_only).images.is_empty());
}

#[test]
fn test_list_style_image_unresolved_url_falls_back_to_text() {
    let engine = build_engine(); // bundle has bullet.png but not missing.png
    let html = r#"<html><body>
        <ul style="list-style: disc url(missing.png)">
            <li>Item</li>
        </ul>
    </body></html>"#;
    // Must not panic — falls through to text marker silently.
    let pdf = engine.render(html).unwrap();
    let ops = page_ops(pdf);
    assert!(ops.images.is_empty());
    assert!(ops.bt > 0);
}

#[test]
fn test_list_style_none_with_image_url_embeds_xobject() {
    let engine = build_engine();
    let html = r#"<html><body>
        <ul style="list-style: none url(bullet.png)">
            <li>Item one</li>
            <li>Item two</li>
        </ul>
    </body></html>"#;
    let pdf = engine.render(html).unwrap();
    assert_eq!(page_ops(pdf).images.values().sum::<usize>(), 2);
}

#[test]
fn test_list_style_image_only_embeds_xobject() {
    let engine = build_engine();
    let html = r#"<html><body>
        <ul>
            <li style="list-style-image: url(bullet.png)">Item</li>
        </ul>
    </body></html>"#;
    let pdf = engine.render(html).unwrap();
    assert_eq!(page_ops(pdf).images.values().sum::<usize>(), 1);
}

const MINIMAL_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#;

#[test]
fn test_list_style_image_svg_renders() {
    let mut assets = AssetBundle::new();
    assets.add_image("bullet.svg", MINIMAL_SVG.to_vec());
    let engine = Engine::builder()
        .page_size(PageSize::A4)
        .margin(Margin::uniform(72.0))
        .assets(assets)
        .build();
    let html = r#"<html><body>
        <ul style="list-style: disc url(bullet.svg)">
            <li>SVG bullet item</li>
        </ul>
    </body></html>"#;
    let pdf = engine.render(html).unwrap();
    let ops = page_ops(pdf);
    assert!(ops.images.is_empty());
    assert!(ops.rgb_fills.contains(&[255, 0, 0]), "{ops:?}");

    let text_only = Engine::builder()
        .page_size(PageSize::A4)
        .margin(Margin::uniform(72.0))
        .build()
        .render(r#"<html><body><ul><li>SVG bullet item</li></ul></body></html>"#)
        .unwrap();
    assert!(!page_ops(text_only).rgb_fills.contains(&[255, 0, 0]));
}
