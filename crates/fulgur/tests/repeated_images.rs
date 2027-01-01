//! Every use of an image shares one embedded copy, whatever the image cache
//! limit and however many names the bundle gives it.

use fulgur::{AssetBundle, Engine, PdfSettings};

/// A solid RGBA PNG. Its alpha channel becomes a second image object.
fn png(shade: u8) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(4, 4, image::Rgba([shade, 20, 30, 128]))
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn embedded(body: &str, limit: Option<usize>) -> usize {
    let mut assets = AssetBundle::new();
    for (name, shade) in [("a.png", 1), ("b.png", 2), ("c.png", 3), ("alias.png", 1)] {
        assets.add_image(name, png(shade));
    }
    let html = format!(
        "<html><head><style>@page {{ size: 200px 200px; margin: 20px }}
         div {{ width: 100px; height: 100px }}
         .page {{ break-after: page }}</style></head><body>{body}</body></html>"
    );
    let pdf = Engine::builder()
        .assets(assets)
        .pdf_settings(PdfSettings {
            image_cache_limit: limit,
            ..Default::default()
        })
        .build()
        .render(&html)
        .unwrap();
    let pdf = lopdf::Document::load_mem(&pdf).unwrap();
    pdf.objects
        .values()
        .filter_map(|object| object.as_stream().ok())
        .filter(|stream| {
            let name = |key: &[u8]| stream.dict.get(key).and_then(lopdf::Object::as_name).ok();
            name(b"Subtype") == Some(b"Image") && stream.dict.has(b"SMask")
        })
        .count()
}

#[test]
fn rotating_images_are_embedded_once_each() {
    let page = r#"<div class="page"><img src="a.png"><img src="b.png"><img src="c.png"></div>"#;
    assert_eq!(embedded(&page.repeat(4), None), 3);
}

#[test]
fn equal_images_with_different_names_share_one_copy() {
    let page = r#"<div class="page"><img src="a.png"><img src="alias.png"></div>"#;
    assert_eq!(embedded(&page.repeat(3), None), 1);
}

#[test]
fn background_tiles_share_one_copy_at_every_cache_limit() {
    // Rounded spacing gives each tile its own placement.
    let body = r#"<div style="background: url(a.png) space; background-size: 15px"></div>"#;
    for limit in [None, Some(1), Some(0)] {
        assert_eq!(embedded(body, limit), 1, "limit {limit:?}");
    }
}
