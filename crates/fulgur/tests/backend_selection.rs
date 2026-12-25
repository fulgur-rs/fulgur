mod support;

use fulgur::{Backend, Engine, EngineExt};

const BACKENDS: &[Backend] = &[
    Backend::Blitz,
    #[cfg(feature = "raikiri")]
    Backend::Raikiri,
];

const HTML: &str = "<html><body><p>Hello</p></body></html>";

#[test]
fn default_backend_is_blitz() {
    assert_eq!(Backend::default(), Backend::Blitz);
}

#[test]
fn blitz_backend_matches_render() {
    let engine = Engine::builder().build();
    assert_eq!(
        engine.render_html_with(Backend::Blitz, HTML).unwrap(),
        engine.render(HTML).unwrap()
    );
}

#[test]
fn expand_template_to_reports_buffered_write_failure() {
    // The short output fits in the buffer. Only flushing reaches the full slice.
    let engine = Engine::builder().template("short.html", "hello").build();
    let writer = std::io::BufWriter::new(&mut [][..]);
    let err = engine.expand_template_to(writer).unwrap_err();
    assert!(
        matches!(err, fulgur::Error::Io(ref e) if e.kind() == std::io::ErrorKind::WriteZero),
        "{err:?}"
    );
}

#[test]
fn blitz_backend_matches_render_template() {
    let engine = Engine::builder()
        .creation_date("2020-01-01T00:00:00Z")
        .template("t.html", "<p>{{ name }}</p>")
        .data(serde_json::json!({ "name": "Ada" }))
        .build();
    assert_eq!(
        engine.render_template_with(Backend::Blitz).unwrap(),
        engine.render_template().unwrap()
    );
}

#[test]
fn blitz_backend_matches_render_batch() {
    let engine = Engine::builder()
        .creation_date("2020-01-01T00:00:00Z")
        .build();
    let htmls = [HTML, "<p>Second</p>"];
    let with: Vec<Vec<u8>> = engine
        .render_batch_with(Backend::Blitz, &htmls)
        .into_iter()
        .map(Result::unwrap)
        .collect();
    let plain: Vec<Vec<u8>> = engine
        .render_batch(&htmls)
        .into_iter()
        .map(Result::unwrap)
        .collect();
    assert_eq!(with, plain);
}

#[test]
fn blitz_backend_matches_page_layout() {
    let engine = Engine::builder().build();
    let layout = engine.page_layout_with(Backend::Blitz, HTML).unwrap();
    assert_eq!(layout, engine.page_layout(HTML).unwrap());
    assert_eq!(layout.page_count(), 1);
}

#[test]
fn blitz_rejects_streaming_before_opening_the_file() {
    let err = Engine::builder()
        .build()
        .render_streaming_with(Backend::Blitz, std::path::Path::new("missing.html"))
        .unwrap_err();
    assert!(err.to_string().contains("Raikiri"));
}

#[cfg(feature = "raikiri")]
mod raikiri {
    use super::*;

    #[test]
    fn raikiri_renders_a_pdf_with_the_title() {
        let engine = Engine::builder().title("Backend test").build();
        let pdf = engine.render_html_with(Backend::Raikiri, HTML).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        assert!(String::from_utf8_lossy(&pdf).contains("Backend test"));
    }

    #[test]
    fn raikiri_accepts_explicit_default_pdf_settings() {
        let plain = pinned().build();
        let explicit = pinned().pdf_settings(Default::default()).build();
        assert_eq!(
            explicit.render_html_with(Backend::Raikiri, HTML).unwrap(),
            plain.render_html_with(Backend::Raikiri, HTML).unwrap()
        );
    }

    fn custom_settings() -> fulgur::PdfSettings {
        fulgur::PdfSettings {
            version: fulgur::PdfVersion::V1_6,
            compress_content_streams: false,
            xmp_metadata: false,
            ..Default::default()
        }
    }

    fn with_custom_settings(builder: fulgur::EngineBuilder) -> fulgur::EngineBuilder {
        builder.pdf_settings(custom_settings())
    }

    fn check_settings(bytes: &[u8]) {
        assert!(bytes.starts_with(b"%PDF-1.6"));
        let pdf = lopdf::Document::load_mem(bytes).unwrap();
        assert!(!pdf.catalog().unwrap().has(b"Metadata"));
        let streams = pdf.get_page_contents(pdf.get_pages()[&1]);
        assert!(!streams.is_empty());
        for id in streams {
            assert!(
                !pdf.get_object(id)
                    .unwrap()
                    .as_stream()
                    .unwrap()
                    .dict
                    .has(b"Filter")
            );
        }
    }

    /// An engine whose PDFs do not depend on the time they were made.
    fn pinned() -> fulgur::EngineBuilder {
        Engine::builder().creation_date("2020-01-01T00:00:00Z")
    }

    #[test]
    fn raikiri_render_html_ignores_a_registered_template() {
        let engine = pinned().template("t.html", "<p>{{ x }}</p>").build();
        assert_eq!(
            engine.render_html_with(Backend::Raikiri, HTML).unwrap(),
            pinned()
                .build()
                .render_html_with(Backend::Raikiri, HTML)
                .unwrap()
        );
    }

    #[test]
    fn raikiri_render_template_renders_the_expanded_html() {
        let engine = pinned()
            .template("t.html", "<p>Hello {{ name }}</p>")
            .data(serde_json::json!({ "name": "Ada" }))
            .build();
        let pdf = engine.render_template_with(Backend::Raikiri).unwrap();
        assert_eq!(
            pdf,
            engine
                .render_html_with(Backend::Raikiri, "<p>Hello Ada</p>")
                .unwrap()
        );
    }

    #[test]
    fn template_self_links_use_the_document_name_only_for_template_output() {
        let dir = tempfile::tempdir().unwrap();
        let engine = pinned().base_path(dir.path())
            .template("report.html", "<a href='report.html#{{ name }}'>Next</a><p id=end style='break-before:page'>End</p>")
            .data(serde_json::json!({"name":"end"})).build();
        let backend = Backend::Raikiri;
        let mut full = Vec::new();
        engine.render_template_to_with(backend, &mut full).unwrap();
        let mut stream = Vec::new();
        engine
            .render_template_streaming_to_with(backend, &mut stream)
            .unwrap();
        for bytes in [
            full,
            stream,
            engine.render_template_with(backend).unwrap(),
            engine.render_template_streaming_with(backend).unwrap(),
        ] {
            let pdf = lopdf::Document::load_mem(&bytes).unwrap();
            let pages = pdf.get_pages();
            let annots = pdf
                .get_dictionary(pages[&1])
                .unwrap()
                .get_deref(b"Annots", &pdf)
                .unwrap()
                .as_array()
                .unwrap();
            let action = pdf
                .get_dictionary(annots[0].as_reference().unwrap())
                .unwrap()
                .get_deref(b"A", &pdf)
                .unwrap()
                .as_dict()
                .unwrap();
            assert_eq!(action.get(b"S").unwrap().as_name().unwrap(), b"GoTo");
            assert_eq!(
                action.get_deref(b"D", &pdf).unwrap().as_array().unwrap()[0]
                    .as_reference()
                    .unwrap(),
                pages[&2]
            );
        }
        let other = engine
            .render_html_with(backend, &engine.expand_template().unwrap())
            .unwrap();
        assert!(String::from_utf8_lossy(&other).contains("/S /URI"));
    }

    #[test]
    fn template_names_with_directories_do_not_rebase_links_or_images() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("dot.png"),
            include_bytes!("../../../examples/list-style-image/bullet.png"),
        )
        .unwrap();
        for name in ["sub/report.html", "../report.html"] {
            let engine = pinned()
                .base_path(dir.path())
                .template(
                    name,
                    "<img src='dot.png'><a href='report.html#end'>Next</a><p id=end>End</p>",
                )
                .build();
            let pdf = engine
                .render_template_streaming_with(Backend::Raikiri)
                .unwrap();
            let raw = String::from_utf8_lossy(&pdf);
            assert!(raw.contains("/S /URI"), "{name}");
            assert!(raw.contains("/Subtype /Image"), "{name}");
        }
    }

    #[test]
    fn streaming_template_matches_expanded_file() {
        let engine = pinned()
            .template(
                "report.txt",
                r#"<p>{{ name }} {{ amount | numformat(",") }}</p>"#,
            )
            .data(serde_json::json!({"name": "<b>Ada</b>", "amount": 1234}))
            .build();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("expanded.html");
        std::fs::write(&path, engine.expand_template().unwrap()).unwrap();
        let actual = engine
            .render_template_streaming_with(Backend::Raikiri)
            .unwrap();
        let expected = engine
            .render_streaming_with(Backend::Raikiri, &path)
            .unwrap();
        // Each render assigns fresh XMP identifiers. Compare all other bytes.
        let normalize = |mut bytes: Vec<u8>| {
            for field in ["InstanceID", "DocumentID"] {
                let marker = format!("<xmpMM:{field}>urn:uuid:");
                let start = bytes
                    .windows(marker.len())
                    .position(|w| w == marker.as_bytes())
                    .unwrap()
                    + marker.len();
                assert_eq!(bytes[start + 36], b'<');
                bytes[start..start + 36].fill(b'0');
            }
            bytes
        };
        assert!(normalize(actual) == normalize(expected));
        assert!(
            engine
                .render_template_streaming_with(Backend::Blitz)
                .is_err()
        );
    }

    #[test]
    fn template_writer_delivers_first_body_before_a_late_template_error() {
        let render = |fail, output: &mut Vec<u8>| {
            pinned()
                .template("live.html", r#"<style>@page{size:300px 240px;margin:32px;@bottom-center{content:counter(pages)}}
                p{break-after:page;border:2px dashed red;background:linear-gradient(white,blue)}</style>
                {% for i in range(8) %}<p>Live {{ i }}</p>{% endfor %}
                <!--{% for i in range(70000) %}x{% endfor %}-->
                {% if fail %}{{ missing() }}{% endif %}<p>Tail</p>"#)
                .data(serde_json::json!({"fail":fail})).build()
                .render_template_streaming_to_with(Backend::Raikiri,output)
        };
        let mut prefix = Vec::new();
        let err = render(true, &mut prefix).unwrap_err();
        assert!(matches!(err, fulgur::Error::Template(_)), "{err:?}");
        assert!(!prefix.windows(5).any(|s| s == b"%%EOF"));
        let mut complete = Vec::new();
        render(false, &mut complete).unwrap();
        assert!(complete.starts_with(&prefix));
        let pdf = lopdf::Document::load_mem(&complete).unwrap();
        assert_eq!(pdf.get_pages().len(), 9);
        assert!(pdf.extract_text(&[1]).unwrap().contains("Live 0"));
        let streams = pdf.get_page_contents(pdf.get_pages()[&1]);
        assert!(!streams.is_empty());
        for id in streams {
            let contents = &pdf.get_object(id).unwrap().as_stream().unwrap().content;
            assert!(!contents.is_empty());
            assert!(
                prefix
                    .windows(contents.len())
                    .any(|bytes| bytes == contents)
            );
        }
    }

    #[test]
    fn streaming_template_preserves_layout_failure_during_expansion() {
        // Force the depth violation through the writer before the final flush.
        let engine = pinned()
            .template(
                "deep.html",
                "{% for i in range(300) %}<div>{% endfor %}<!--{% for i in range(70000) %}x{% endfor %}-->{{ missing() }}",
            )
            .build();
        let err = engine
            .render_template_streaming_with(Backend::Raikiri)
            .unwrap_err();
        assert!(matches!(err, fulgur::Error::Layout(_)), "{err:?}");
    }

    #[test]
    fn streaming_template_propagates_errors_even_after_output() {
        for engine in [
            pinned().build(),
            pinned().template("bad.html", "{{").build(),
            pinned()
                .template(
                    "late.html",
                    "{% for i in range(70000) %}x{% endfor %}{{ missing() }}",
                )
                .build(),
        ] {
            let err = engine
                .render_template_streaming_with(Backend::Raikiri)
                .unwrap_err();
            assert!(matches!(err, fulgur::Error::Template(_)), "{err:?}");
        }
    }

    #[test]
    fn raikiri_render_template_without_template_errors() {
        let err = Engine::builder()
            .build()
            .render_template_with(Backend::Raikiri)
            .unwrap_err();
        assert!(matches!(err, fulgur::Error::Template(_)), "{err:?}");
    }

    #[test]
    fn streaming_uses_the_file_and_engine_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("document.html");
        std::fs::write(&path, "<p style=\"font-family: 'Noto Sans'\">Hello</p>").unwrap();
        let mut assets = fulgur::AssetBundle::new();
        assets
            .add_font_file("tests/fixtures/fonts/NotoSans-Regular.woff2")
            .unwrap();
        let engine = with_custom_settings(pinned().assets(assets).system_fonts(false)).build();
        let pdf = engine
            .render_streaming_with(Backend::Raikiri, &path)
            .unwrap();
        check_settings(&pdf);
        assert!(String::from_utf8_lossy(&pdf).contains("NotoSans-Regular"));
    }

    #[test]
    fn streaming_rejects_pdf_ua_before_opening_the_file() {
        let err = pinned()
            .pdf_ua(true)
            .build()
            .render_streaming_with(Backend::Raikiri, std::path::Path::new("missing.html"))
            .unwrap_err();
        assert!(err.to_string().contains("streaming"), "{err}");
    }

    #[test]
    fn tagged_template_stream_preserves_structure_in_both_apis() {
        let engine = pinned()
            .tagged(true)
            .template("tag.html", "<h1>Title</h1><p>{{ name }}</p>")
            .data(serde_json::json!({"name":"Hello"}))
            .build();
        let mut bytes = Vec::new();
        engine
            .render_template_streaming_to_with(Backend::Raikiri, &mut bytes)
            .unwrap();
        for data in [
            bytes,
            engine
                .render_template_streaming_with(Backend::Raikiri)
                .unwrap(),
        ] {
            let pdf = lopdf::Document::load_mem(&data).unwrap();
            assert!(pdf.catalog().unwrap().has(b"StructTreeRoot"));
            assert!(pdf.extract_text(&[1]).unwrap().contains("Hello"));
        }
    }

    #[test]
    fn native_pdf_settings_reach_both_backends_and_forward_only_outputs() {
        use fulgur::{PdfSettings, PdfVersion};
        let settings = PdfSettings {
            version: PdfVersion::V1_6,
            compress_content_streams: false,
            xmp_metadata: false,
            ..Default::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("document.html");
        std::fs::write(&path, HTML).unwrap();
        let engine = pinned()
            .template("page.html", HTML)
            .pdf_settings(settings)
            .build();
        assert_eq!(engine.pdf_settings(), Some(settings));
        for backend in [Backend::Raikiri, Backend::Blitz] {
            check_settings(&engine.render_html_with(backend, HTML).unwrap());
            check_settings(&engine.render_template_with(backend).unwrap());
            for pdf in engine.render_batch_with(backend, &[HTML, HTML]) {
                check_settings(&pdf.unwrap());
            }
        }
        let backend = Backend::Raikiri;
        check_settings(&engine.render_streaming_with(backend, &path).unwrap());
        check_settings(&engine.render_template_streaming_with(backend).unwrap());
        let mut out = Vec::new();
        engine
            .render_streaming_to_with(backend, &path, &mut out)
            .unwrap();
        check_settings(&out);
        out.clear();
        engine
            .render_template_streaming_to_with(backend, &mut out)
            .unwrap();
        check_settings(&out);
    }

    #[test]
    fn native_pdf_settings_replace_previous_options_and_preserve_tagged_versions() {
        let settings = fulgur::raikiri::PdfSettings {
            version: fulgur::PdfVersion::V1_6,
            ..Default::default()
        };
        let engine = pinned()
            .tagged(true)
            .pdf_settings(custom_settings())
            .pdf_settings(settings)
            .build();
        assert_eq!(engine.pdf_settings(), Some(settings));
        for backend in [Backend::Raikiri, Backend::Blitz] {
            let bytes = engine.render_html_with(backend, HTML).unwrap();
            assert!(bytes.starts_with(b"%PDF-1.6"), "{backend:?}");
            let pdf = lopdf::Document::load_mem(&bytes).unwrap();
            assert!(pdf.catalog().unwrap().has(b"Metadata"));
            assert!(pdf.catalog().unwrap().has(b"StructTreeRoot"));
        }
        let engine = pinned()
            .pdf_settings(Default::default())
            .pdf_settings(custom_settings())
            .build();
        assert_eq!(engine.pdf_settings(), Some(custom_settings()));
        assert_eq!(
            engine.native_pdf_settings(),
            Some(fulgur::PdfSettings {
                version: fulgur::PdfVersion::V1_6,
                compress_content_streams: false,
                xmp_metadata: false,
                ..Default::default()
            })
        );
        check_settings(&engine.render_html_with(Backend::Raikiri, HTML).unwrap());
    }

    #[test]
    fn native_pdf_settings_reject_disabled_tagging() {
        let engine = pinned()
            .tagged(true)
            .pdf_settings(fulgur::PdfSettings {
                enable_tagging: false,
                ..Default::default()
            })
            .build();
        for backend in [Backend::Raikiri, Backend::Blitz] {
            let error = engine.render_html_with(backend, HTML).unwrap_err();
            assert!(
                error.to_string().contains("tagging"),
                "{backend:?}: {error}"
            );
        }
    }

    #[test]
    fn native_pdf_settings_reject_invalid_ua_before_serializing() {
        use fulgur::{PdfSettings, PdfVersion};
        for (settings, reason) in [
            (
                PdfSettings {
                    version: PdfVersion::V2_0,
                    ..Default::default()
                },
                "1.7",
            ),
            (
                PdfSettings {
                    xmp_metadata: false,
                    ..Default::default()
                },
                "XMP",
            ),
        ] {
            let engine = pinned()
                .lang("en")
                .title("Report")
                .pdf_ua(true)
                .pdf_settings(settings)
                .build();
            for backend in [Backend::Raikiri, Backend::Blitz] {
                let error = engine.render_html_with(backend, HTML).unwrap_err();
                assert!(error.to_string().contains(reason), "{backend:?}: {error}");
            }
        }
    }

    #[test]
    fn custom_settings_reach_html_templates_and_batches() {
        let engine = with_custom_settings(
            pinned()
                .template("t.html", "<p>{{ name }}</p>")
                .data(serde_json::json!({"name":"Hello"})),
        )
        .build();
        for &backend in crate::BACKENDS {
            check_settings(&engine.render_html_with(backend, HTML).unwrap());
            check_settings(&engine.render_template_with(backend).unwrap());
            let batch = engine.render_batch_with(backend, &[HTML, "<p>Second</p>"]);
            assert_eq!(batch.len(), 2);
            for doc in batch {
                check_settings(&doc.unwrap());
            }
        }
    }

    #[test]
    fn raikiri_render_batch_matches_single_renders() {
        // Reusing the same registered font must keep each PDF independent.
        let mut assets = fulgur::AssetBundle::new();
        assets
            .add_font_file(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../examples/.fonts/NotoSans-Regular.ttf"
            ))
            .unwrap();
        let engine = pinned().assets(assets).system_fonts(false).build();
        let htmls: Vec<String> = (0..8)
            .map(|i| format!("<h1>Document {i}</h1>{}", "<p>Text</p>".repeat(i * 20)))
            .collect();
        let batch = engine.render_batch_with(Backend::Raikiri, &htmls);
        assert_eq!(batch.len(), htmls.len());
        for (html, pdf) in htmls.iter().zip(batch) {
            assert_eq!(
                pdf.unwrap(),
                engine.render_html_with(Backend::Raikiri, html).unwrap()
            );
        }
    }

    #[test]
    fn bundled_woff2_is_embedded_by_both_backends_without_system_fonts() {
        let mut assets = fulgur::AssetBundle::new();
        assets
            .add_font_file("tests/fixtures/fonts/NotoSans-Regular.woff2")
            .unwrap();
        let engine = pinned().assets(assets).system_fonts(false).build();
        for &backend in crate::BACKENDS {
            let pdf = engine
                .render_html_with(backend, r#"<p style="font-family: 'Noto Sans'">Hello</p>"#)
                .unwrap();
            assert!(String::from_utf8_lossy(&pdf).contains("NotoSans-Regular"));
        }
    }

    #[test]
    fn fontless_graphics_and_text_are_handled_per_document() {
        let engine = pinned().system_fonts(false).build();
        let shapes = r#"<body style="background:red"><svg width="40" height="20"><rect width="40" height="20" fill="blue"/></svg></body>"#;
        for &backend in crate::BACKENDS {
            let single = engine.render_html_with(backend, shapes).unwrap();
            let pdf = lopdf::Document::load_mem(&single).unwrap();
            let id = pdf.get_pages()[&1];
            assert!(!pdf.get_page_content(id).is_empty());
            let batch = engine.render_batch_with(backend, &[shapes, HTML, shapes]);
            assert_eq!(batch.len(), 3);
            assert_eq!(batch[0].as_ref().unwrap(), &single);
            assert_eq!(batch[2].as_ref().unwrap(), &single);
            let text = engine.render_html_with(backend, HTML);
            if backend == Backend::Raikiri {
                assert!(matches!(text, Err(fulgur::Error::Asset(_))));
                assert!(matches!(batch[1], Err(fulgur::Error::Asset(_))));
            } else {
                assert!(text.is_ok());
                assert!(batch[1].is_ok());
            }
        }
        assert!(
            engine
                .render_batch_with::<&str>(Backend::Raikiri, &[])
                .is_empty()
        );
    }

    #[test]
    #[cfg(feature = "verapdf")]
    #[ignore = "requires veraPDF"]
    fn raikiri_batch_keeps_document_errors_local() {
        let valid = "<html lang=en><title>Test</title><body><p>Hello</p></body></html>";
        let builder = pinned().pdf_ua(true);

        let builder = builder.verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            None,
        );
        let engine = builder.build();
        let mixed = engine.render_batch_with(Backend::Raikiri, &[valid, HTML, valid]);
        assert_eq!(mixed.len(), 3);
        assert!(mixed[1].is_err());
        assert_eq!(mixed[0].as_ref().unwrap(), mixed[2].as_ref().unwrap());
    }

    #[test]
    fn raikiri_rejects_settings_that_conflict_with_tagging_or_pdf_ua() {
        use fulgur::{PdfSettings, PdfVersion};
        for (settings, reason) in [
            (custom_settings(), "XMP"),
            (
                PdfSettings {
                    enable_tagging: false,
                    ..Default::default()
                },
                "tagging",
            ),
            (
                PdfSettings {
                    version: PdfVersion::V2_0,
                    ..Default::default()
                },
                "1.7",
            ),
        ] {
            let engine = pinned()
                .title("Report")
                .lang("en")
                .pdf_ua(true)
                .pdf_settings(settings)
                .build();
            let results = engine.render_batch_with(Backend::Raikiri, &[HTML, HTML]);
            assert_eq!(results.len(), 2);
            for result in results {
                let error = result.unwrap_err().to_string();
                assert!(error.contains(reason), "{error}");
            }
        }
    }

    #[test]
    #[cfg(feature = "verapdf")]
    #[cfg_attr(feature = "verapdf", ignore = "requires veraPDF")]
    fn raikiri_accepts_compatible_pdf_ua_settings() {
        let builder = pinned();
        #[cfg(feature = "verapdf")]
        let builder = builder.verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            None,
        );
        let engine = builder
            .title("Report")
            .lang("en")
            .pdf_ua(true)
            .pdf_settings(fulgur::PdfSettings {
                compress_content_streams: false,
                ..Default::default()
            })
            .build();
        let bytes = engine.render_html_with(Backend::Raikiri, HTML).unwrap();
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        assert!(pdf.catalog().unwrap().has(b"StructTreeRoot"));
        assert!(pdf.catalog().unwrap().has(b"Metadata"));
    }

    #[test]
    fn raikiri_preserves_custom_settings_in_tagged_output() {
        let engine = with_custom_settings(pinned().tagged(true)).build();
        let pdf = engine.render_html_with(Backend::Raikiri, HTML).unwrap();
        check_settings(&pdf);
        assert!(
            lopdf::Document::load_mem(&pdf)
                .unwrap()
                .catalog()
                .unwrap()
                .has(b"StructTreeRoot")
        );
    }

    #[test]
    fn landscape_preserves_each_css_sheet_in_layout_and_pdf() {
        let html = "<style>@page { size:200pt 300pt; margin:0 }
            @page :first { size:A5 portrait } p { break-before:page }
            </style>one<p>two</p>";
        let a5 = fulgur::PageSize::A5;
        for (engine, expected) in [
            (pinned().build(), [(a5.width, a5.height), (200., 300.)]),
            (
                pinned().landscape(true).build(),
                [(a5.height, a5.width), (300., 200.)],
            ),
            (
                pinned().page_size(a5).landscape(true).build(),
                [(a5.height, a5.width); 2],
            ),
        ] {
            let layout = engine.page_layout_with(Backend::Raikiri, html).unwrap();
            let bytes = engine.render_html_with(Backend::Raikiri, html).unwrap();
            let pdf = lopdf::Document::load_mem(&bytes).unwrap();
            assert_eq!(layout.page_count(), 2);
            assert_eq!(pdf.get_pages().len(), 2);
            for ((page, id), (width, height)) in layout
                .pages
                .iter()
                .zip(pdf.get_pages().into_values())
                .zip(expected)
            {
                let dict = pdf.get_dictionary(id).unwrap();
                let media = dict.get(b"MediaBox").unwrap().as_array().unwrap();
                assert!((page.size.width - width).abs() < 0.02, "{page:?}");
                assert!((page.size.height - height).abs() < 0.02, "{page:?}");
                assert!((media[2].as_float().unwrap() - width).abs() < 0.02);
                assert!((media[3].as_float().unwrap() - height).abs() < 0.02);
                assert_eq!(
                    dict.get(b"Rotate")
                        .and_then(lopdf::Object::as_i64)
                        .unwrap_or(0),
                    0
                );
            }
        }
    }

    #[test]
    fn raikiri_page_layout_agrees_with_blitz_on_a_simple_page() {
        let engine = Engine::builder()
            .page_size(fulgur::PageSize::A5)
            .landscape(true)
            .build();
        let raikiri = engine.page_layout_with(Backend::Raikiri, HTML).unwrap();
        let blitz = engine.page_layout_with(Backend::Blitz, HTML).unwrap();
        assert_eq!(raikiri.page_count(), 1);
        assert_eq!(blitz.page_count(), 1);
        let (r, b) = (raikiri.pages[0], blitz.pages[0]);
        assert!((r.size.width - b.size.width).abs() < 0.01, "{r:?} vs {b:?}");
        assert!(
            (r.size.height - b.size.height).abs() < 0.01,
            "{r:?} vs {b:?}"
        );
        assert!((r.margin.top - b.margin.top).abs() < 0.01, "{r:?} vs {b:?}");
        assert!(
            (r.margin.left - b.margin.left).abs() < 0.01,
            "{r:?} vs {b:?}"
        );
    }

    #[test]
    fn raikiri_page_layout_is_independent_of_serialize_settings() {
        let engine = with_custom_settings(pinned()).build();
        assert_eq!(
            engine.page_layout_with(Backend::Raikiri, HTML).unwrap(),
            pinned()
                .build()
                .page_layout_with(Backend::Raikiri, HTML)
                .unwrap()
        );
    }
}

#[test]
fn complete_layout_writers_preserve_late_styles_and_flush_before_eof() {
    use std::io::{self, Write};
    #[derive(Default)]
    struct Sink {
        bytes: Vec<u8>,
        first_flush: Option<usize>,
        fail: bool,
    }
    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.bytes.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.first_flush.get_or_insert(self.bytes.len());
            if self.fail {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            Ok(())
        }
    }
    const HTML: &str = "<!doctype html><body><p>First</p><p>Second</p><style>p+p{break-before:page}</style></body>";
    let engine = Engine::builder()
        .creation_date("2020-01-01T00:00:00Z")
        .template("test.html", HTML)
        .build();
    for &backend in BACKENDS {
        let expected = engine.render_html_with(backend, HTML).unwrap();
        let mut sink = Sink::default();
        engine
            .render_html_to_with(backend, HTML, &mut sink)
            .unwrap();
        assert!(sink.bytes == expected);
        let prefix = String::from_utf8_lossy(&sink.bytes[..sink.first_flush.unwrap()]);
        assert!(prefix.contains("endstream") && !prefix.contains("%%EOF"));
        assert_eq!(support::page_count(&sink.bytes), 2);
        let mut template = Vec::new();
        engine
            .render_template_to_with(backend, &mut template)
            .unwrap();
        assert!(template == expected);
        let mut broken = Sink {
            fail: true,
            ..Default::default()
        };
        let error = engine
            .render_html_to_with(backend, HTML, &mut broken)
            .unwrap_err();
        assert!(
            matches!(error, fulgur::Error::Io(ref err) if err.kind()==io::ErrorKind::BrokenPipe),
            "{error:?}"
        );
        assert!(!String::from_utf8_lossy(&broken.bytes).contains("%%EOF"));
    }
}

#[test]
fn blitz_rejects_reader_without_consuming_it() {
    let mut input = HTML.as_bytes();
    let mut out = Vec::new();
    let engine = Engine::builder().build();
    assert!(
        engine
            .render_reader_streaming_to_with(Backend::Blitz, &mut input, &mut out)
            .is_err()
    );
    assert!(
        engine
            .render_reader_streaming_with(Backend::Blitz, &mut input)
            .is_err()
    );
    assert_eq!(input, HTML.as_bytes());
    assert!(out.is_empty());
}

#[cfg(feature = "raikiri")]
#[test]
fn reader_delivers_first_page_before_requesting_the_tail() -> Result<(), Box<dyn std::error::Error>>
{
    check_reader_prefix(false, 0)?;
    check_reader_prefix(true, 0)?;
    check_reader_prefix(false, 16 * 1024)
}

#[cfg(feature = "raikiri")]
fn check_reader_prefix(
    padded: bool,
    header_bytes: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    use flpdf::content_stream::{ParseControl, parse_content_operations};
    use fulgur::{PdfSettings, PdfVersion};
    use std::{
        cell::Cell,
        io::{self, Read, Write},
    };
    use support::links::{self, Target};

    struct Output<'a> {
        bytes: Vec<u8>,
        flushed: &'a Cell<usize>,
    }
    impl Write for Output<'_> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.bytes.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.flushed.set(self.bytes.len());
            Ok(())
        }
    }
    // Split a multibyte character across two reads and interrupt the
    // next one. No bytes may be skipped or fed twice on retry.
    struct InterruptOnce(bool);
    impl Read for InterruptOnce {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            if std::mem::take(&mut self.0) {
                Err(io::ErrorKind::Interrupted.into())
            } else {
                Ok(0)
            }
        }
    }
    struct Tail<'a> {
        bytes: &'a [u8],
        flushed: &'a Cell<usize>,
        arrived: Option<usize>,
    }
    impl Read for Tail<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.arrived.get_or_insert(self.flushed.get());
            self.bytes.read(buf)
        }
    }

    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("dot.png"),
        include_bytes!("../../../examples/list-style-image/bullet.png"),
    )?;
    let mut assets = fulgur::AssetBundle::new();
    assets.add_font_file("../../examples/.fonts/NotoSansJP-Regular.otf")?;
    let mut head = String::from(concat!(
        "<html lang=ja><title>Pages</title><style>@page{@bottom-center{content:counter(pages)}}",
        "p{break-after:page;font-family:'Noto Sans JP'}</style><body>",
        "<p><a href='#last'>先頭</a><img src='dot.png' alt='dot'></p>"
    ));
    head.push_str(&"<p>Body</p>".repeat(7));
    head.push_str("<!--");
    // A long header can take an entire pipe read before the first paragraph.
    head.insert_str(head.find("<title>").unwrap(), &" ".repeat(header_bytes));
    let split = head.find('先').unwrap() + 1;
    let mut head = head.into_bytes();
    assert!(head.len() - header_bytes < 1024);
    if padded {
        head.resize(1024, b'x');
    }
    let tail = "--><p id='last'>最終</p></body></html>".as_bytes();
    let complete = [head.as_slice(), tail].concat();
    for (version, ascii) in [
        (PdfVersion::V1_4, false),
        (PdfVersion::V1_5, true),
        (PdfVersion::V1_6, false),
        (PdfVersion::V1_7, true),
        (PdfVersion::V2_0, false),
    ] {
        let engine = Engine::builder()
            .creation_date("2020-01-01T00:00:00Z")
            .assets(assets.clone())
            .system_fonts(false)
            .base_path(dir.path())
            .template("ignore.html", "<p>Ignored</p>")
            .tagged(true)
            .pdf_settings(PdfSettings {
                version,
                ascii_compatible: ascii,
                ..Default::default()
            })
            .build();
        let flushed = Cell::new(0);
        let mut sink = Output {
            bytes: Vec::new(),
            flushed: &flushed,
        };
        let mut end = Tail {
            bytes: tail,
            flushed: &flushed,
            arrived: None,
        };
        engine.render_reader_streaming_to_with(
            Backend::Raikiri,
            head[..split]
                .chain(InterruptOnce(true))
                .chain(&head[split..])
                .chain(&mut end),
            &mut sink,
        )?;
        let early = &sink.bytes[..end.arrived.unwrap()];
        let (major, minor) = version.numbers();
        assert!(early.starts_with(format!("%PDF-{major}.{minor}").as_bytes()));
        assert!(!early.windows(5).any(|w| w == b"%%EOF"));
        assert!(!ascii || sink.bytes.is_ascii());
        // Match layout pauses for the Vec comparison. With a padded
        // prefix the normal first checkpoint already falls at the pause.
        let full = if padded {
            engine.render_reader_streaming_with(Backend::Raikiri, complete.as_slice())?
        } else {
            engine.render_reader_streaming_with(Backend::Raikiri, head.as_slice().chain(tail))?
        };
        assert!(sink.bytes == full);
        let mut pdf = support::open_pdf(sink.bytes.clone());
        let pages = flpdf::PageDocumentHelper::new(&mut pdf).get_all_pages()?;
        assert_eq!(pages.len(), 9);
        let xref = pdf.get_xref_table();
        let mut text = false;
        for stream in pages[0].get_page_contents()? {
            let id = stream.object_ref().unwrap();
            let flpdf::XrefEntry::Uncompressed { offset } = xref[&id] else {
                panic!("missing stream offset")
            };
            let object = &early[usize::try_from(offset)?..];
            assert!(object.starts_with(format!("{} {} obj", id.number, id.generation).as_bytes()));
            let start = object.windows(7).position(|w| w == b"stream\n").unwrap() + 7;
            let raw = stream.get_raw_stream_data()?;
            assert_eq!(object.get(start..start + raw.len()), Some(raw.as_slice()));
            let data = stream.get_stream_data(flpdf::DecodeLevel::Generalized)?;
            parse_content_operations(data.as_slice(), |args, op| {
                text |= matches!(op, b"Tj" | b"TJ") && !args.is_empty();
                Ok(ParseControl::Continue)
            })?;
        }
        assert!(text);
        assert!(pdf.root_handle()?.try_has_key(b"/StructTreeRoot")?);
        assert!(!pdf.any_warnings());
        assert!(early.windows(15).any(|w| w == b"/Subtype /Image"));
        let links = links::read(sink.bytes);
        assert_eq!(links[0].page, 1);
        assert_eq!(links[0].target, Target::Page(9));
    }
    Ok(())
}
