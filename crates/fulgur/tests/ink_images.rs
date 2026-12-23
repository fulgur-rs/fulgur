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

fn check_profile(bytes: &[u8], icc: &[u8]) {
    check(bytes);
    let pdf = lopdf::Document::load_mem(bytes).unwrap();
    let image = pdf
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .find(|s| s.dict.get(b"Subtype").and_then(lopdf::Object::as_name).ok() == Some(b"Image"))
        .unwrap();
    let cs = image.dict.get(b"ColorSpace").unwrap().as_array().unwrap();
    assert_eq!(cs[0].as_name().unwrap(), b"ICCBased");
    let stream = pdf
        .get_object(cs[1].as_reference().unwrap())
        .unwrap()
        .as_stream()
        .unwrap();
    assert_eq!(stream.dict.get(b"N").unwrap().as_i64().unwrap(), 4);
    assert!(stream.get_plain_content().unwrap() == icc);
}
#[test]
#[ignore = "requires Ghostscript CMYK profiles"]
fn managed_ink_samples_use_the_selected_profile() {
    for name in ["default_cmyk", "ps_cmyk"] {
        let data = std::sync::Arc::new(
            std::fs::read(format!("/usr/share/ghostscript/iccprofiles/{name}.icc")).unwrap(),
        );
        let mut assets = AssetBundle::new();
        assets.add_image("https://example.org/inks.jpg", JPEG.to_vec());
        assets.cmyk_profile = Some(data.clone());
        let engine = Engine::builder()
            .assets(assets)
            .pdf_settings(fulgur::PdfSettings {
                no_device_cs: true,
                ..Default::default()
            })
            .build();
        let mut output = Vec::new();
        engine.render_to(HTML, &mut output).unwrap();
        check_profile(&output, &data);
        #[cfg(feature = "raikiri")]
        {
            check_profile(
                &engine.render_html_with(Backend::Raikiri, HTML).unwrap(),
                &data,
            );
            output.clear();
            fulgur::raikiri_renderer(&engine)
                .unwrap()
                .render_generated_streaming_to(None, engine.config(), &mut output, |out| {
                    out.write_all(HTML.as_bytes())?;
                    Ok(())
                })
                .unwrap();
            check_profile(&output, &data);
        }
    }
}

#[test]
fn invalid_ink_profile_is_not_silently_ignored() {
    let mut assets = AssetBundle::new();
    assets.cmyk_profile = Some(std::sync::Arc::new(vec![0; 128]));
    let engine = Engine::builder().assets(assets).build();
    assert!(engine.render(HTML).is_err());
    #[cfg(feature = "raikiri")]
    assert!(engine.render_html_with(Backend::Raikiri, HTML).is_err());
}

#[cfg(feature = "raikiri")]
#[test]
#[ignore = "requires Ghostscript CMYK profile"]
fn embedded_icc_is_preserved_in_both_backends() {
    for name in ["ps_cmyk", "default_cmyk"] {
        let profile =
            std::fs::read(format!("/usr/share/ghostscript/iccprofiles/{name}.icc")).unwrap();
        check_embedded_cmyk(&profile, false);
        if name == "ps_cmyk" {
            check_embedded_cmyk(&profile, true);
        }
    }
}

#[cfg(feature = "raikiri")]
fn check_embedded_cmyk(icc: &[u8], rotate: bool) {
    use std::fmt::Write;
    let mut jpeg = JPEG.to_vec();
    let chunks = icc.chunks(32_000.min(icc.len().div_ceil(2)));
    let count = chunks.len() as u8;
    for (i, part) in chunks.enumerate() {
        let mut marker = vec![0xff, 0xe2];
        marker.extend(((part.len() + 16) as u16).to_be_bytes());
        marker.extend(b"ICC_PROFILE\0");
        marker.extend([i as u8 + 1, count]);
        marker.extend(part);
        jpeg.splice(2..2, marker);
    }
    if rotate {
        // Little-endian TIFF orientation 6, clockwise quarter turn.
        let app = b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        jpeg.splice(2..2, app.iter().copied());
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("local.jpg"), &jpeg).unwrap();
    let mut inline = String::from("data:image/jpeg,");
    for b in &jpeg {
        write!(&mut inline, "%{b:02x}").unwrap();
    }
    let mut assets = AssetBundle::new();
    assets.add_image("https://example.org/inks.jpg", jpeg.clone());
    let engine = Engine::builder()
        .base_path(dir.path())
        .assets(assets)
        .pdf_settings(fulgur::PdfSettings {
            no_device_cs: true,
            ..Default::default()
        })
        .build();
    let check = |out: Vec<u8>| {
        let pdf = lopdf::Document::load_mem(&out).unwrap();
        let images: Vec<_> = pdf
            .objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .filter(|s| {
                s.dict.get(b"Subtype").and_then(lopdf::Object::as_name).ok() == Some(b"Image")
            })
            .collect();
        assert_eq!(images.len(), 1);
        if rotate {
            let stream = pdf.get_page_content(pdf.get_pages()[&1]);
            let ops = lopdf::content::Content::decode(&stream).unwrap().operations;
            let paint = ops.iter().position(|op| op.operator == "Do").unwrap();
            let matrix = &ops[paint - 1];
            assert_eq!(matrix.operator, "cm");
            let values: Vec<_> = matrix
                .operands
                .iter()
                .map(|v| v.as_float().unwrap())
                .collect();
            assert_eq!((values[0], values[3]), (0., 0.));
            assert!(values[1] < 0. && values[2] > 0. && values[1].abs() > values[2]);
        }
        assert!(images[0].content == jpeg);
        let space = images[0]
            .dict
            .get(b"ColorSpace")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(space[0].as_name().unwrap(), b"ICCBased");
        let profile = pdf
            .get_object(space[1].as_reference().unwrap())
            .unwrap()
            .as_stream()
            .unwrap();
        assert_eq!(profile.dict.get(b"N").unwrap().as_i64().unwrap(), 4);
        assert!(profile.get_plain_content().unwrap() == icc);
    };
    if !rotate {
        check(engine.render_html_with(Backend::Blitz, HTML).unwrap());
    }
    let renderer = fulgur::raikiri_renderer(&engine).unwrap();
    for url in ["https://example.org/inks.jpg", "local.jpg", &inline] {
        let html = HTML.replace("https://example.org/inks.jpg", url);
        check(engine.render_html_with(Backend::Raikiri, &html).unwrap());
        let mut out = Vec::new();
        renderer
            .render_generated_streaming_to(Some(dir.path()), engine.config(), &mut out, |dst| {
                dst.write_all(html.as_bytes())?;
                Ok(())
            })
            .unwrap();
        check(out);
    }
}

#[cfg(feature = "raikiri")]
#[test]
#[ignore = "requires Ghostscript A98 profile"]
fn rgb_profiles_survive_raikiri_layout_and_streaming() {
    use image::{
        ExtendedColorType, ImageEncoder,
        codecs::{png::PngEncoder, webp::WebPEncoder},
    };
    let icc = std::fs::read("/usr/share/ghostscript/iccprofiles/a98.icc").unwrap();
    let samples = [128, 64, 192].repeat(8 * 4);
    for (format, exif) in [
        ("png", false),
        ("webp", false),
        ("webp", true),
        ("png", true),
        ("gif", false),
    ] {
        let webp = format == "webp";
        let mut bytes = Vec::new();
        if format == "gif" {
            image::codecs::gif::GifEncoder::new(&mut bytes)
                .encode(&samples, 8, 4, ExtendedColorType::Rgb8)
                .unwrap();
            let palette = if bytes[10] & 128 == 0 {
                0
            } else {
                6 << (bytes[10] & 7)
            };
            let mut ext = b"!\xff\x0bICCRGBG1012".to_vec();
            for part in icc.chunks(255) {
                ext.push(part.len() as u8);
                ext.extend_from_slice(part);
            }
            ext.push(0);
            bytes.splice(13 + palette..13 + palette, ext);
        } else if webp {
            let mut enc = WebPEncoder::new_lossless(&mut bytes);
            enc.set_icc_profile(icc.clone()).unwrap();
            enc.write_image(&samples, 8, 4, ExtendedColorType::Rgb8)
                .unwrap();
        } else {
            let mut enc = PngEncoder::new(&mut bytes);
            enc.set_icc_profile(icc.clone()).unwrap();
            enc.write_image(&samples, 8, 4, ExtendedColorType::Rgb8)
                .unwrap();
        }
        if exif {
            // Primary TIFF orientation 6 (90 degrees clockwise).
            let tiff = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
            if webp {
                assert_eq!(&bytes[12..16], b"VP8X");
                bytes[20] |= 8;
                bytes.extend(b"EXIF");
                bytes.extend((tiff.len() as u32).to_le_bytes());
                bytes.extend(tiff);
                let n = (bytes.len() - 8) as u32;
                bytes[4..8].copy_from_slice(&n.to_le_bytes());
            } else {
                let mut chunk = (tiff.len() as u32).to_be_bytes().to_vec();
                chunk.extend(b"eXIf");
                chunk.extend(tiff);
                // CRC32 of the eXIf tag and the fixture above.
                chunk.extend(0xb7481129u32.to_be_bytes());
                bytes.splice(33..33, chunk);
            }
        }
        use std::fmt::Write;
        let mut inline = format!("data:image/{format},");
        for b in &bytes {
            write!(&mut inline, "%{b:02x}").unwrap();
        }
        let mut assets = AssetBundle::new();
        assets.add_image("https://example.org/picture", bytes);
        let engine = Engine::builder().assets(assets).build();
        let html = "<img src='https://example.org/picture'><img style='display:block;break-before:page' src='https://example.org/picture'>";
        let mut out = Vec::new();
        fulgur::raikiri_renderer(&engine)
            .unwrap()
            .render_generated_streaming_to(None, engine.config(), &mut out, |dst| {
                dst.write_all(html.as_bytes())?;
                Ok(())
            })
            .unwrap();
        for bytes in [
            engine.render_html_with(Backend::Raikiri, html).unwrap(),
            engine
                .render_html_with(
                    Backend::Raikiri,
                    &html.replace("https://example.org/picture", &inline),
                )
                .unwrap(),
            out,
        ] {
            let pdf = lopdf::Document::load_mem(&bytes).unwrap();
            let images: Vec<_> = pdf
                .objects
                .values()
                .filter_map(|o| o.as_stream().ok())
                .filter(|s| {
                    s.dict.get(b"Subtype").and_then(lopdf::Object::as_name).ok() == Some(b"Image")
                })
                .collect();
            assert_eq!(images.len(), 1);
            let stream = pdf.get_page_content(pdf.get_pages()[&1]);
            let ops = lopdf::content::Content::decode(&stream).unwrap().operations;
            let paint = ops.iter().position(|op| op.operator == "Do").unwrap();
            let matrix = &ops[paint - 1];
            assert_eq!(matrix.operator, "cm");
            let values: Vec<_> = matrix
                .operands
                .iter()
                .map(|v| v.as_float().unwrap())
                .collect();
            // image 0.25.6 uses WebP Exif but ignores PNG eXIf during layout.
            if webp && exif {
                assert_eq!(&values[..4], &[0., -8., 4., 0.]);
            } else {
                assert_eq!(&values[..4], &[8., 0., 0., 4.]);
            }
            let space = images[0]
                .dict
                .get(b"ColorSpace")
                .unwrap()
                .as_array()
                .unwrap();
            assert_eq!(space[0].as_name().unwrap(), b"ICCBased");
            let profile = pdf
                .get_object(space[1].as_reference().unwrap())
                .unwrap()
                .as_stream()
                .unwrap();
            assert!(profile.get_plain_content().unwrap() == icc);
            assert!(
                images[0].get_plain_content().unwrap() == samples,
                "source pixels, format={format}"
            );
        }
    }
}
