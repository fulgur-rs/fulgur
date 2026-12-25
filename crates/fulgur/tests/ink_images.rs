//! The fixture contains sixteen 16px ink patches in an Adobe CMYK JPEG.
mod support;
use fulgur::{Backend, Engine, EngineExt, asset::AssetBundle};

#[path = "../../../tests/fixtures/ghostscript.rs"]
mod ghostscript;

const JPEG: &[u8] = include_bytes!("data/inks.jpg");
const HTML: &str = r#"<html lang="en"><title>Inks</title><img src="https://example.org/inks.jpg"><img style="display:block;break-before:page" src="https://example.org/inks.jpg"></html>"#;

fn engine() -> Engine {
    let mut assets = AssetBundle::new();
    assets.add_image("https://example.org/inks.jpg", JPEG.to_vec());
    Engine::builder().assets(assets).build()
}

#[test]
fn only_visible_image_placement_gets_a_link() {
    let mut assets = AssetBundle::new();
    assets.add_image("https://example.org/inks.jpg", JPEG.to_vec());
    let engine = Engine::builder().assets(assets).tagged(true).build();
    for style in ["width:0;height:20px", "width:20px;height:0"] {
        // Collapse the anchor too. An ordinary inline anchor can retain
        // a nonempty line box even when the image has zero height.
        let html = format!(
            r#"<!doctype html><html lang="en"><title>Inks</title>
            <p>First <a style="display:inline-block;{style}" href="https://hidden.test/">
              <img src="https://example.org/inks.jpg" alt="Hidden" style="display:block;{style}"></a></p>
            <p style="break-before:page">Second <a href="https://visible.test/"><img
              src="https://example.org/inks.jpg" alt="Swatches" width="40" height="20"></a></p>"#
        );
        let check = |bytes: Vec<u8>| {
            let mut pdf = support::open_pdf(bytes);
            let ops = support::content_stream::inspect_pdf(&mut pdf);
            assert_eq!(ops.page_images, [0, 1], "{style}");
            assert_eq!(ops.images.len(), 1);
            let id = *ops.images.keys().next().unwrap();
            check_jpeg(&pdf.get_object_handle(id), JPEG);
            let links = support::links::collect(&mut pdf).unwrap();
            assert!(!pdf.any_warnings());
            assert_eq!(links.len(), 1, "{style} {links:?}");
            let link = &links[0];
            assert_eq!(link.page, 2);
            assert_eq!(
                link.target,
                support::links::Target::Uri("https://visible.test/".into())
            );
            assert_eq!(link.figures, ["Swatches"]);
        };
        check(engine.render_html_with(Backend::Blitz, &html).unwrap());
        #[cfg(feature = "raikiri")]
        {
            check(engine.render_html_with(Backend::Raikiri, &html).unwrap());
            let mut output = Vec::new();
            fulgur::raikiri_renderer(&engine)
                .unwrap()
                .render_generated_streaming_to(None, engine.config(), &mut output, |out| {
                    out.write_all(html.as_bytes())?;
                    Ok(())
                })
                .unwrap();
            check(output);
        }
    }
}

fn with_image(
    bytes: Vec<u8>,
    expected_draws: usize,
    check: impl FnOnce(&flpdf::ObjectHandle, &support::content_stream::PageOps),
) {
    let mut pdf = support::open_pdf(bytes);
    let ops = support::content_stream::inspect_pdf(&mut pdf);
    assert_eq!(ops.images.len(), 1, "one image resource across all draws");
    let (&id, &count) = ops.images.iter().next().unwrap();
    assert_eq!(count, expected_draws);
    assert_eq!(ops.page_images, vec![1; expected_draws]);
    check(&pdf.get_object_handle(id), &ops);
    assert!(
        !pdf.any_warnings(),
        "unexpected warnings while decoding image"
    );
}

fn check_jpeg(image: &flpdf::ObjectHandle, expected: &[u8]) {
    let dict = image.try_get_stream_dict().unwrap();
    assert_eq!(
        dict.try_get_key(b"/Filter")
            .unwrap()
            .try_get_name()
            .unwrap(),
        b"/DCTDecode"
    );
    assert!(
        image.get_raw_stream_data().unwrap().as_slice() == expected,
        "JPEG payload changed"
    );
}

fn check(bytes: Vec<u8>, draws: usize) {
    with_image(bytes, draws, |image, _| check_jpeg(image, JPEG));
}

#[test]
fn blitz_keeps_ink_samples() {
    check(engine().render_html_with(Backend::Blitz, HTML).unwrap(), 2);
}

#[cfg(feature = "raikiri")]
#[test]
fn raikiri_keeps_ink_samples_in_layout_and_streaming() {
    let engine = engine();
    check(engine.render_html_with(Backend::Raikiri, HTML).unwrap(), 2);
    let mut output = Vec::new();
    fulgur::raikiri_renderer(&engine)
        .unwrap()
        .render_generated_streaming_to(None, engine.config(), &mut output, |out| {
            out.write_all(HTML.as_bytes())?;
            Ok(())
        })
        .unwrap();
    check(output, 2);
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
        check(engine.render_html_with(Backend::Raikiri, &html).unwrap(), 1);
    }
    for marker in [0xe1, 0xe2] {
        let mut metadata = JPEG.to_vec();
        metadata.splice(2..2, [0xff, marker, 0, 6, 0, 0, 0, 0]);
        std::fs::write(&path, metadata).unwrap();
        let bytes = engine
            .render_html_with(Backend::Raikiri, "<img src='inks.jpg'>")
            .unwrap();
        with_image(bytes, 1, |image, _| {
            let filter = image
                .try_get_stream_dict()
                .unwrap()
                .try_get_key(b"/Filter")
                .unwrap();
            assert_eq!(filter.try_get_name().unwrap(), b"/FlateDecode");
        });
    }
}

fn check_icc(image: &flpdf::ObjectHandle, icc: &[u8], channels: i64) {
    let space = image
        .try_get_stream_dict()
        .unwrap()
        .try_get_key(b"/ColorSpace")
        .unwrap();
    assert_eq!(
        space.try_get_array_item(0).unwrap().try_get_name().unwrap(),
        b"/ICCBased"
    );
    let profile = space.try_get_array_item(1).unwrap();
    let n = profile
        .try_get_stream_dict()
        .unwrap()
        .try_get_key(b"/N")
        .unwrap();
    assert_eq!(n.try_get_int_value().unwrap(), channels);
    assert!(
        profile
            .get_stream_data(flpdf::DecodeLevel::Generalized)
            .unwrap()
            .as_slice()
            == icc,
        "embedded ICC differs from source"
    );
}

fn check_profile(bytes: Vec<u8>, icc: &[u8]) {
    with_image(bytes, 2, |image, _| {
        check_jpeg(image, JPEG);
        check_icc(image, icc, 4);
    });
}

#[test]
#[ignore = "requires Ghostscript CMYK profiles"]
fn managed_ink_samples_use_the_selected_profile() {
    for name in ["default_cmyk", "ps_cmyk"] {
        let data = std::sync::Arc::new(std::fs::read(ghostscript::profile(name)).unwrap());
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
        check_profile(output, &data);
        #[cfg(feature = "raikiri")]
        {
            check_profile(
                engine.render_html_with(Backend::Raikiri, HTML).unwrap(),
                &data,
            );
            let mut output = Vec::new();
            fulgur::raikiri_renderer(&engine)
                .unwrap()
                .render_generated_streaming_to(None, engine.config(), &mut output, |out| {
                    out.write_all(HTML.as_bytes())?;
                    Ok(())
                })
                .unwrap();
            check_profile(output, &data);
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
        let profile = std::fs::read(ghostscript::profile(name)).unwrap();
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
        with_image(out, 2, |image, ops| {
            if rotate {
                let values = ops.first_placement.expect("cm before the first image");
                assert_eq!((values[0], values[3]), (0., 0.));
                assert!(values[1] < 0. && values[2] > 0. && values[1].abs() > values[2]);
            }
            check_jpeg(image, &jpeg);
            check_icc(image, icc, 4);
        });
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
    let icc = std::fs::read(ghostscript::profile("a98")).unwrap();
    let samples: Vec<u8> = (0..32u8)
        .flat_map(|i| [i * 8, 255 - i * 8, (i % 4) * 64])
        .collect();
    for (format, exif, animated) in [
        ("png", false, false),
        ("webp", false, false),
        ("webp", true, false),
        ("webp", false, true),
        ("webp", true, true),
        ("png", true, false),
        ("gif", false, false),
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
        if animated {
            // Keep the global profile. A different second frame makes
            // selecting the wrong image observable in the decoded samples.
            let start = 38 + icc.len().next_multiple_of(2);
            assert_eq!(&bytes[start..start + 4], b"VP8L");
            let first = bytes.split_off(start);
            let mut second = Vec::new();
            WebPEncoder::new_lossless(&mut second)
                .write_image(&[0; 8 * 4 * 3], 8, 4, ExtendedColorType::Rgb8)
                .unwrap();
            bytes[20] |= 2;
            bytes.extend(b"ANIM\x06\0\0\0\0\0\0\0\0\0");
            for frame in [&first[..], &second[12..]] {
                bytes.extend(b"ANMF");
                bytes.extend((16 + frame.len() as u32).to_le_bytes());
                bytes.extend([0, 0, 0, 0, 0, 0, 7, 0, 0, 3, 0, 0, 100, 0, 0, 2]);
                bytes.extend(frame);
            }
            let n = (bytes.len() - 8) as u32;
            bytes[4..8].copy_from_slice(&n.to_le_bytes());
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
            with_image(bytes, 2, |image, ops| {
                let values = ops.first_placement.expect("cm before the first image");
                // image 0.25.6 uses WebP Exif but ignores PNG eXIf during layout.
                if webp && exif {
                    assert_eq!(&values[..4], &[0., -8., 4., 0.]);
                } else {
                    assert_eq!(&values[..4], &[8., 0., 0., 4.]);
                }
                check_icc(image, &icc, 3);
                let pixels = image
                    .get_stream_data(flpdf::DecodeLevel::Generalized)
                    .unwrap();
                assert_eq!(
                    pixels.as_slice(),
                    samples,
                    "source pixels, format={format} animated={animated}"
                );
            });
        }
    }
}
