//! The fixture contains sixteen 16px ink patches in an Adobe CMYK JPEG.
use fulgur::{Backend, Engine, EngineExt, asset::AssetBundle};

const JPEG: &[u8] = include_bytes!("data/inks.jpg");
const HTML: &str = r#"<html lang="en"><title>Inks</title><img src="https://example.org/inks.jpg"><img style="display:block;break-before:page" src="https://example.org/inks.jpg"></html>"#;

fn engine() -> Engine {
    let mut assets = AssetBundle::new();
    assets.add_image("https://example.org/inks.jpg", JPEG.to_vec());
    Engine::builder().assets(assets).build()
}

fn check(bytes: &[u8]) {
    let doc = lopdf::Document::load_mem(bytes).unwrap();
    let images: Vec<_> = doc
        .objects
        .values()
        .filter_map(|object| object.as_stream().ok())
        .filter(|s| s.dict.get(b"Subtype").and_then(lopdf::Object::as_name).ok() == Some(b"Image"))
        .collect();
    assert_eq!(images.len(), 1);
    assert_eq!(
        images[0].dict.get(b"Filter").unwrap().as_name().unwrap(),
        b"DCTDecode"
    );
    assert!(images[0].content == JPEG);
}

#[test]
fn blitz_keeps_ink_samples() {
    check(&engine().render_html_with(Backend::Blitz, HTML).unwrap());
}

#[cfg(feature = "raikiri")]
#[test]
fn raikiri_keeps_ink_samples_in_layout_and_streaming() {
    let engine = engine();
    check(&engine.render_html_with(Backend::Raikiri, HTML).unwrap());
    let mut output = Vec::new();
    fulgur::raikiri_renderer(&engine)
        .unwrap()
        .render_generated_streaming_to(None, engine.config(), &mut output, |out| {
            out.write_all(HTML.as_bytes())?;
            Ok(())
        })
        .unwrap();
    check(&output);
}

#[cfg(feature = "raikiri")]
#[test]
fn jpeg_passthrough_obeys_source_and_metadata() {
    use std::fmt::Write;
    let dir = tempfile::tempdir().unwrap();
    let mut inline = String::from("data:image/jpeg,");
    for b in JPEG {
        write!(&mut inline, "%{b:02x}").unwrap();
    }
    let path = dir.path().join("inks.jpg");
    std::fs::write(&path, JPEG).unwrap();
    let engine = Engine::builder().base_path(dir.path()).build();
    for url in [&inline[..], "inks.jpg"] {
        let html = format!("<img src='{url}'>");
        check(&engine.render_html_with(Backend::Raikiri, &html).unwrap());
    }
    for marker in [0xe1, 0xe2] {
        let mut metadata = JPEG.to_vec();
        metadata.splice(2..2, [0xff, marker, 0, 6, 0, 0, 0, 0]);
        std::fs::write(&path, metadata).unwrap();
        let bytes = engine
            .render_html_with(Backend::Raikiri, "<img src='inks.jpg'>")
            .unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/Subtype /Image"));
        assert!(!text.contains("/DCTDecode"));
    }
}
