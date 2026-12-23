use super::*;
use std::io::{self, Write};
use validation::{Diagnostic, Mode, PdfA, Profile, Targets, Verifier};

#[derive(Default)]
struct Reject(Vec<u8>, Option<PdfA>);
impl Write for Reject {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Verifier for Reject {
    fn verify(self, targets: Targets) -> io::Result<Vec<Diagnostic>> {
        assert_eq!(targets.archive, self.1);
        assert_eq!(targets.ua1, self.1.is_none());
        lopdf::Document::load_mem(&self.0).unwrap();
        assert_eq!(contains(&self.0, b"pdfuaid:part"), targets.ua1);
        assert_eq!(contains(&self.0, b"pdfaid:part"), self.1.is_some());
        Ok(vec![Diagnostic {
            profile: self.1.map_or(Profile::Ua1, Profile::Archive),
            rule: "example".into(),
            message: "rejected".into(),
        }])
    }
}
fn contains(pdf: &[u8], needle: &[u8]) -> bool {
    pdf.windows(needle.len()).any(|w| w == needle)
}
const HTML: &str = "<html lang=en><head><title>Report</title></head><body><h1>Report</h1><p>Body</p><p style='break-before:page'>End</p></body></html>";

#[test]
fn checked_stream_rejection() {
    let (_dir, path) = input(HTML);
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    let config = Config::builder().pdf_ua(true).build();
    for mode in [Mode::Report, Mode::Strict] {
        let mut out = Vec::new();
        let result = renderer.render_checked_streaming_to(
            &path,
            &config,
            &mut out,
            Validation {
                attachments: vec![],
                archive: None,
                mode,
                verifier: Reject::default(),
            },
        );
        assert!(!contains(&out, b"pdfuaid:part"));
        if mode == Mode::Report {
            assert_eq!(result.unwrap()[0].rule, "example");
            assert_eq!(
                lopdf::Document::load_mem(&out).unwrap().get_pages().len(),
                2
            );
        } else {
            let Error::Io(e) = result.unwrap_err() else {
                panic!()
            };
            assert!(e.get_ref().unwrap().is::<validation::Rejected>());
            assert!(!contains(&out, b"startxref"));
        }
    }
}

#[test]
fn checked_stream_invalid_targets_write_nothing() {
    let (_dir, path) = input(HTML);
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    for (ua, archive) in [
        (false, None),
        (true, Some(PdfA::A1b)),
        (false, Some(PdfA::A2a)),
    ] {
        let mut out = Vec::new();
        assert!(
            renderer
                .render_checked_streaming_to(
                    &path,
                    &Config::builder().pdf_ua(ua).tagged(false).build(),
                    &mut out,
                    Validation {
                        attachments: vec![],
                        archive,
                        mode: Mode::Strict,
                        verifier: Reject::default()
                    }
                )
                .is_err()
        );
        assert!(out.is_empty());
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn checked_stream_verapdf() {
    let (dir, path) = input(&HTML.replace("Body", "Body<img src='dot.png' alt='Dot'>"));
    // Width nine exercises a partial byte at the end of each stencil row.
    let mut icon = tiny_skia::Pixmap::new(9, 2).unwrap();
    icon.data_mut()[..4].copy_from_slice(&[255, 0, 0, 255]);
    icon.data_mut()[68..].copy_from_slice(&[0, 0, 255, 255]);
    std::fs::write(dir.path().join("dot.png"), icon.encode_png().unwrap()).unwrap();
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    use PdfA::*;
    for (archive, attach) in [
        None,
        Some(A1a),
        Some(A1b),
        Some(A2a),
        Some(A2b),
        Some(A2u),
        Some(A3a),
        Some(A3b),
        Some(A3u),
        Some(A4),
        Some(A4e),
        Some(A4f),
    ]
    .into_iter()
    .map(|a| (a, false))
    .chain([(Some(A4f), true)])
    {
        let ua = matches!(archive, None | Some(A2a | A2b | A2u | A3a | A3b | A3u));
        let mut out = Vec::new();
        let verifier = validation::VeraPdf::new(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
        )
        .unwrap();
        let mut source = b"report".as_slice();
        let mut file = Attachment::new("report.txt");
        file.mime_type = Some("text/plain");
        file.relationship = Some(AssociationKind::Data);
        file.description = Some("Report");
        file.modified = Some("2026-01-01".parse().unwrap());
        let errors = renderer
            .render_checked_streaming_to(
                &path,
                &Config::builder().pdf_ua(ua).tagged(true).build(),
                &mut out,
                Validation {
                    attachments: if attach {
                        vec![(file, &mut source)]
                    } else {
                        vec![]
                    },
                    archive,
                    mode: Mode::Report,
                    verifier,
                },
            )
            .unwrap();
        assert!(contains(&out, b"/Subtype /Image"));
        assert_eq!(contains(&out, b"/Interpolate true"), archive.is_none());
        let stencil = matches!(archive, Some(A1a | A1b));
        assert_eq!(contains(&out, b"/ImageMask true"), stencil);
        assert_eq!(contains(&out, b"/SMask "), !stencil);
        if archive == Some(A4f) && !attach {
            assert!(errors.iter().any(|e| e.rule == "6.9-5"));
            assert_eq!(errors.last().unwrap().rule, "yuba.embedded-files");
            assert!(!contains(&out, b"pdfaid:part"));
            continue;
        }
        assert!(errors.is_empty(), "{archive:?} {errors:?}");
        assert_eq!(contains(&out, b"pdfuaid:part"), ua);
        assert_eq!(contains(&out, b"pdfaid:part"), archive.is_some());
    }
}

#[test]
fn checked_stream_delivers_text_before_eof() {
    let renderer = Renderer::new(RenderOptions::default())
        .unwrap()
        .with_pdf_settings(PdfSettings {
            compress_content_streams: false,
            ..Default::default()
        });
    check_early_delivery(renderer, None);
}

#[test]
#[cfg(feature = "legacy")]
fn archive_validator_stream_delivers_text_before_eof() {
    use PdfA::*;
    use krilla::configure::{Configuration, Validator};
    for (validator, archive) in [
        (Validator::A1_A, A1a),
        (Validator::A1_B, A1b),
        (Validator::A2_A, A2a),
        (Validator::A2_B, A2b),
        (Validator::A2_U, A2u),
        (Validator::A3_A, A3a),
        (Validator::A3_B, A3b),
        (Validator::A3_U, A3u),
        (Validator::A4, A4),
        (Validator::A4E, A4e),
        (Validator::A4F, A4f),
    ] {
        let renderer = Renderer::new(RenderOptions::default())
            .unwrap()
            .with_serialize_settings(krilla::SerializeSettings {
                configuration: Configuration::new_with_validator(validator),
                compress_content_streams: false,
                ..Default::default()
            });
        check_early_delivery(renderer, Some(archive));
    }
}

fn check_early_delivery(renderer: Renderer<'_>, archive: Option<PdfA>) {
    check_early_delivery_mode(&renderer, archive, Mode::Report);
    let renderer = renderer.with_verifier(None, move || Ok(Reject(Vec::new(), archive)));
    check_early_delivery_mode(&renderer, archive, Mode::Strict);
}

fn check_early_delivery_mode(renderer: &Renderer<'_>, archive: Option<PdfA>, mode: Mode) {
    use std::io::Read;
    let (mut reader, mut writer) = io::pipe().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let consumer = std::thread::spawn(move || {
        let mut pdf = Vec::new();
        let mut buf = [0; 8192];
        loop {
            let n = reader.read(&mut buf).unwrap();
            if n == 0 {
                return pdf;
            }
            pdf.extend_from_slice(&buf[..n]);
            // Fractional advances and kerning use an adjusted glyph array.
            if (contains(&pdf, b" Tj\n") || contains(&pdf, b" TJ\n"))
                && contains(&pdf, b"endstream")
                && contains(&pdf, b"/Type /Page")
            {
                assert!(!contains(&pdf, b"startxref"));
                tx.send(()).unwrap();
                reader.read_to_end(&mut pdf).unwrap();
                return pdf;
            }
        }
    });
    let check = Validation {
        attachments: vec![],
        archive: None,
        mode: Mode::Report,
        verifier: Reject(Vec::new(), archive),
    };
    let config = Config::builder()
        .pdf_ua(archive.is_none())
        .tagged(true)
        .build();
    let produce = |input: &mut dyn Write| -> Result<()> {
        input.write_all(b"<html lang=en><head><title>Report</title><style>p{break-after:page}</style></head><body>")?;
        write!(
            input,
            "{}<!--{}-->",
            "<p>Body</p>".repeat(4),
            "x".repeat(70 * 1024)
        )?;
        input.flush()?;
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .expect("text before EOF");
        input.write_all(b"<p>End</p></body></html>")?;
        Ok(())
    };
    let check_diagnostics = |errors: &[Diagnostic]| {
        assert_eq!(errors[0].rule, "example");
        if archive == Some(PdfA::A4f) {
            assert_eq!(errors.len(), 2);
            assert_eq!(errors[1].profile, Profile::Archive(PdfA::A4f));
            assert_eq!(errors[1].rule, "yuba.embedded-files");
        } else {
            assert_eq!(errors.len(), 1);
        }
    };
    if mode == Mode::Strict {
        let before = crate::paint::COMPAT_DOCUMENTS.get();
        let error = renderer
            .render_generated_streaming_to(None, &config, &mut writer, produce)
            .unwrap_err();
        drop(writer);
        let prefix = consumer.join().unwrap();
        let Error::Io(error) = error else {
            panic!("expected rejection: {error}")
        };
        let rejection = error
            .get_ref()
            .unwrap()
            .downcast_ref::<validation::Rejected>()
            .unwrap();
        check_diagnostics(&rejection.0);
        assert!(!contains(&prefix, b"startxref"));
        assert!(!contains(&prefix, b"pdfaid:part"));
        assert!(!contains(&prefix, b"pdfuaid:part"));
        assert_eq!(crate::paint::COMPAT_DOCUMENTS.get(), before);
        return;
    }
    let errors = renderer
        .render_generated_checked_streaming_to(None, &config, &mut writer, check, produce)
        .unwrap();
    drop(writer);
    check_diagnostics(&errors);
    let output = consumer.join().unwrap();
    assert!(!contains(&output, b"pdfaid:part"));
    assert!(!contains(&output, b"pdfuaid:part"));
    assert_eq!(
        lopdf::Document::load_mem(&output)
            .unwrap()
            .get_pages()
            .len(),
        5
    );
}

#[cfg(feature = "verapdf")]
#[test]
fn checked_stream_missing_verifier_is_fatal_in_report_mode() {
    let (dir, path) = input(HTML);
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    let verifier = validation::VeraPdf::new(dir.path().join("missing")).unwrap();
    let mut out = Vec::new();
    let result = renderer.render_checked_streaming_to(
        &path,
        &Config::builder().pdf_ua(true).build(),
        &mut out,
        Validation {
            archive: None,
            mode: Mode::Report,
            verifier,
            attachments: vec![],
        },
    );
    assert!(matches!(result,Err(Error::Io(e)) if e.kind()==io::ErrorKind::NotFound));
    assert!(!contains(&out, b"pdfuaid:part"));
    assert!(!contains(&out, b"startxref"));
}

#[test]
fn checked_layout_retains_late_styles_and_navigation_without_a_retry() {
    let html = r##"<html lang="en"><title>Report</title><body>
        <h1>Start</h1><a href="#target">Jump</a>
        <h2 id="target">Destination</h2><style>
        @page{size:300px 240px;margin:24px;@bottom-center{content:counter(page) '/' counter(pages)}}
        h2 {break-before:page}
        </style></body></html>"##;
    let (_dir, path) = input(html);
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    let config = Config::builder().pdf_ua(true).build();
    let check = || Validation {
        attachments: vec![],
        archive: None,
        mode: Mode::Report,
        verifier: Reject::default(),
    };
    let before = crate::paint::COMPAT_DOCUMENTS.get();
    for (bytes, diagnostics) in [
        renderer
            .render_html_checked(html, None, &config, check())
            .unwrap(),
        renderer.render_checked(&path, &config, check()).unwrap(),
    ] {
        assert_eq!(diagnostics[0].rule, "example");
        assert!(!contains(&bytes, b"pdfuaid:part"));
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        assert_eq!(pdf.get_pages().len(), 2);
        let root = pdf.catalog().unwrap();
        assert!(root.has(b"StructTreeRoot") && root.has(b"Outlines"));
        assert!(
            pdf.get_dictionary(pdf.get_pages()[&1])
                .unwrap()
                .has(b"Annots")
        );
        for page in [1, 2] {
            let text = pdf
                .extract_text(&[page])
                .unwrap()
                .split_whitespace()
                .collect::<String>();
            assert!(text.contains(&format!("{page}/2")), "{text}");
        }
    }
    let mut out = Vec::new();
    let mut strict = check();
    strict.mode = Mode::Strict;
    let err = renderer
        .render_html_checked_to(html, None, &config, &mut out, strict)
        .unwrap_err();
    assert!(matches!(err, Error::Io(e) if e.get_ref().unwrap().is::<validation::Rejected>()));
    assert!(contains(&out, b"/Type /Page"));
    assert!(!contains(&out, b"startxref"));
    assert_eq!(crate::paint::COMPAT_DOCUMENTS.get(), before);
}

#[test]
fn checked_layout_errors_do_not_publish_or_retry() {
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    let config = Config::builder().pdf_ua(true).build();
    let check = || Validation {
        attachments: vec![],
        archive: None,
        mode: Mode::Strict,
        verifier: Reject::default(),
    };
    let mut out = Vec::new();
    let mut invalid = check();
    invalid.archive = Some(PdfA::A4);
    let result = renderer.render_html_checked_to(HTML, None, &config, &mut out, invalid);
    assert!(result.is_err());
    assert!(out.is_empty());
    let (_dir, path) = input(HTML);
    let result = renderer.render_checked_to(&path, &config, &mut Broken, check());
    assert!(matches!(result, Err(Error::Io(e)) if e.kind() == io::ErrorKind::BrokenPipe));
    let html = HTML.replace(
        "End",
        "End<svg width='4' height='4'><rect width='4' height='4' fill='red'/></svg>",
    );
    let err = renderer
        .render_html_checked_to(&html, None, &config, &mut out, check())
        .unwrap_err();
    assert!(matches!(err, Error::Io(e) if e.get_ref().unwrap().is::<validation::Rejected>()));
    assert!(!contains(&out, b"startxref"));
    assert!(!contains(&out, b"pdfuaid:part"));
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn checked_layout_pdfa_with_ua_and_attachments() {
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    let html = HTML
        .replace(
            "Body",
            "<a href='#end'>Jump</a> <a href='https://example.org'>External</a>",
        )
        .replace("<p style=", "<p id=end style=");
    let (_dir, path) = input(&html);
    let before = crate::paint::COMPAT_DOCUMENTS.get();
    for archive in [PdfA::A1a, PdfA::A2u, PdfA::A3a, PdfA::A4f] {
        let ua = matches!(archive, PdfA::A2u | PdfA::A3a);
        let config = Config::builder().tagged(true).pdf_ua(ua).build();
        let mut payload = b"evidence".as_slice();
        let mut file = Attachment::new("data.txt");
        file.mime_type = Some("text/plain");
        file.description = Some("Data");
        file.modified = Some("2026-01-01".parse().unwrap());
        file.relationship = Some(AssociationKind::Data);
        let attached = matches!(archive, PdfA::A3a | PdfA::A4f);
        let check = Validation {
            archive: Some(archive),
            mode: Mode::Strict,
            verifier: validation::VeraPdf::new(
                std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            )
            .unwrap(),
            attachments: if attached {
                vec![(file, &mut payload)]
            } else {
                vec![]
            },
        };
        let (bytes, diagnostics) = renderer.render_checked(&path, &config, check).unwrap();
        assert!(diagnostics.is_empty());
        assert!(contains(&bytes, b"pdfaid:part"));
        assert_eq!(contains(&bytes, b"pdfuaid:part"), ua);
        assert_eq!(contains(&bytes, b"evidence"), attached);
        let mut strict = flpdf::Pdf::open_with_options(
            io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(flpdf::pages::page_refs(&mut strict).unwrap().len(), 2);
        assert!(!strict.any_warnings());
    }
    assert_eq!(crate::paint::COMPAT_DOCUMENTS.get(), before);
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
#[cfg(feature = "legacy")]
fn archive_validator_stream_uses_the_final_page_tree() {
    use krilla::configure::{Configuration, Validator};
    let html = r##"<html lang="en"><head><title>Validation</title>
    <style>@page{size:320px 220px;margin:30px;page-orientation:rotate-right;@bottom-center{content:counter(page) '/' counter(pages)}}h2{break-before:page}</style>
    </head><body><h1>First</h1><a href="#end">Jump</a><h2 id="end">Last</h2></body></html>"##;
    let (_dir, path) = input(html);
    let renderer = Renderer::new(RenderOptions::default())
        .unwrap()
        .with_serialize_settings(krilla::SerializeSettings {
            configuration: Configuration::new_with_validator(Validator::A2_B),
            ..Default::default()
        });
    let config = Config::builder()
        .creation_date("2026-10-07T01:02:03Z")
        .bookmarks(true)
        .build();
    let data = renderer.render_streaming(&path, &config).unwrap();
    let mut verifier =
        validation::VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))
            .unwrap();
    verifier.write_all(&data).unwrap();
    let errors = verifier
        .verify(Targets {
            archive: Some(PdfA::A2b),
            ua1: false,
        })
        .unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    let before = crate::paint::COMPAT_DOCUMENTS.get();
    let mut native = Vec::new();
    let check = Validation {
        archive: None,
        mode: Mode::Strict,
        attachments: vec![],
        verifier: validation::VeraPdf::new(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
        )
        .unwrap(),
    };
    renderer
        .render_checked_streaming_to(&path, &config, &mut native, check)
        .unwrap();
    assert_eq!(crate::paint::COMPAT_DOCUMENTS.get(), before);
    for data in [data, native] {
        assert!(contains(&data, b"pdfaid:part"));
        let doc = lopdf::Document::load_mem(&data).unwrap();
        assert_eq!(doc.get_pages().len(), 2);
        assert!(doc.catalog().unwrap().has(b"Outlines"));
        assert!(
            doc.get_dictionary(doc.get_pages()[&1])
                .unwrap()
                .has(b"Annots")
        );
        for page in doc.get_pages().values() {
            assert_eq!(
                doc.get_dictionary(*page)
                    .unwrap()
                    .get(b"Rotate")
                    .unwrap()
                    .as_i64()
                    .unwrap(),
                90
            );
        }
    }
}

#[test]
#[cfg(feature = "legacy")]
fn archive_validator_stream_rejects_conflicting_profiles_before_writing() {
    use krilla::configure::{Configuration, Validator};
    let (_dir, path) = input(HTML);
    let renderer = Renderer::new(RenderOptions::default())
        .unwrap()
        .with_serialize_settings(krilla::SerializeSettings {
            configuration: Configuration::new_with_validator(Validator::A2_B),
            ..Default::default()
        });
    let mut out = Vec::new();
    let check = Validation {
        archive: Some(PdfA::A3b),
        mode: Mode::Strict,
        attachments: vec![],
        verifier: Reject::default(),
    };
    let err = renderer
        .render_checked_to(&path, &Config::builder().build(), &mut out, check)
        .unwrap_err();
    assert!(err.to_string().contains("conflicting PDF/A"), "{err}");
    assert!(out.is_empty());
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn strict_renderer_validates_every_entry_point() {
    let (_dir, path) = input(HTML);
    let before = crate::paint::COMPAT_DOCUMENTS.get();
    let renderer = Renderer::new(RenderOptions::default())
        .unwrap()
        .with_verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            Some(PdfA::A2b),
        );
    let config = Config::builder().pdf_ua(true).build();
    let produce = |out: &mut dyn Write| -> Result<()> {
        out.write_all(HTML.as_bytes())?;
        Ok(())
    };
    let mut file = Vec::new();
    renderer
        .render_streaming_to(&path, &config, &mut file)
        .unwrap();
    let mut generated = Vec::new();
    renderer
        .render_generated_streaming_to(None, &config, &mut generated, produce)
        .unwrap();
    for data in [
        file,
        generated,
        renderer.render(&path, &config).unwrap(),
        renderer.render_html(HTML, None, &config).unwrap(),
        renderer.render_streaming(&path, &config).unwrap(),
        renderer
            .render_generated_streaming(None, &config, produce)
            .unwrap(),
    ] {
        assert!(contains(&data, b"pdfaid:part"));
        assert!(contains(&data, b"pdfuaid:part"));
        assert_eq!(
            lopdf::Document::load_mem(&data).unwrap().get_pages().len(),
            2
        );
    }
    assert_eq!(crate::paint::COMPAT_DOCUMENTS.get(), before);
}

#[cfg(feature = "verapdf")]
#[test]
fn strict_renderer_never_retries_when_verification_fails() {
    let (dir, path) = input(HTML);
    let before = crate::paint::COMPAT_DOCUMENTS.get();
    let renderer = Renderer::new(RenderOptions::default())
        .unwrap()
        .with_verapdf(dir.path().join("missing"), None);
    let mut out = Vec::new();
    assert!(
        renderer
            .render_streaming_to(&path, &Config::builder().build(), &mut out)
            .is_err()
    );
    assert!(out.is_empty());
    let config = Config::builder().pdf_ua(true).build();
    assert!(
        renderer
            .render_streaming_to(&path, &config, &mut out)
            .is_err()
    );
    assert!(!out.is_empty());
    assert!(!contains(&out, b"startxref"));
    assert!(!contains(&out, b"pdfuaid:part"));
    assert!(renderer.render(&path, &config).is_err());
    assert_eq!(crate::paint::COMPAT_DOCUMENTS.get(), before);
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
#[cfg(feature = "legacy")]
fn checked_profiles_inherit_archive_with_ua() {
    use krilla::configure::{Configuration, Validator};
    let before = crate::paint::COMPAT_DOCUMENTS.get();
    let config = Config::builder().pdf_ua(true).build();
    let html = HTML
        .replace(
            "</head>",
            "<style>@page{margin:40px;@bottom-center{content:counter(pages)}}</style></head>",
        )
        .replace(
            "End</p>",
            &format!("End</p><!--{}-->", "x".repeat(70 * 1024)),
        );
    let (_dir, path) = input(&html);
    for validator in [Validator::A2_A, Validator::A3_U] {
        let renderer = Renderer::new(RenderOptions::default())
            .unwrap()
            .with_serialize_settings(krilla::SerializeSettings {
                configuration: Configuration::new_with_validator(validator),
                ..Default::default()
            });
        assert!(renderer.render(&path, &config).is_err());
        let renderer = renderer.with_verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            None,
        );
        for pdf in [
            renderer.render(&path, &config).unwrap(),
            renderer.render_streaming(&path, &config).unwrap(),
        ] {
            assert!(pdf.starts_with(b"%PDF-1.7"));
            assert!(contains(&pdf, b"pdfaid:part"));
            assert!(contains(&pdf, b"pdfuaid:part"));
        }
    }
    assert_eq!(crate::paint::COMPAT_DOCUMENTS.get(), before);
}

#[test]
fn checked_profiles_override_ordinary_version() {
    let renderer = Renderer::new(RenderOptions::default())
        .unwrap()
        .with_pdf_settings(PdfSettings {
            version: PdfVersion::V2_0,
            ..Default::default()
        });
    let config = Config::builder().pdf_ua(true).build();
    assert!(renderer.render_html(HTML, None, &config).is_err());
    let (bytes, diagnostics) = renderer
        .render_html_checked(
            HTML,
            None,
            &config,
            Validation {
                archive: None,
                mode: Mode::Report,
                attachments: vec![],
                verifier: Reject::default(),
            },
        )
        .unwrap();
    assert!(bytes.starts_with(b"%PDF-1.7"));
    assert_eq!(diagnostics.len(), 1);
    assert!(!contains(&bytes, b"pdfuaid:part"));
}

#[test]
#[cfg(feature = "legacy")]
fn checked_profiles_reject_incompatible_inherited_targets_before_input() {
    use krilla::configure::{Configuration, Validator};
    for (validator, ua) in [
        (Validator::A1_B, true),
        (Validator::A4, true),
        (Validator::A3_A, false),
        (Validator::UA1, false),
    ] {
        let renderer = Renderer::new(RenderOptions::default())
            .unwrap()
            .with_serialize_settings(krilla::SerializeSettings {
                configuration: Configuration::new_with_validator(validator),
                ..Default::default()
            });
        let mut bytes = Vec::new();
        let result = renderer.render_generated_checked_streaming_to(
            None,
            &Config::builder().tagged(false).pdf_ua(ua).build(),
            &mut bytes,
            Validation {
                archive: None,
                mode: Mode::Strict,
                attachments: vec![],
                verifier: Reject::default(),
            },
            |_| panic!("incompatible targets must fail before consuming input"),
        );
        assert!(result.is_err(), "{validator:?}");
        assert!(bytes.is_empty());
    }
}

#[test]
fn verifier_factory_gates_each_api_and_never_retries_rejected_documents() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (_dir, path) = input(HTML);
    let calls = AtomicUsize::new(0);
    let before = crate::paint::COMPAT_DOCUMENTS.get();
    let renderer = Renderer::new(RenderOptions::default())
        .unwrap()
        .with_verifier(None, || {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok(Reject::default())
        });
    let config = Config::builder().pdf_ua(true).build();
    let produce = |out: &mut dyn Write| -> Result<()> {
        out.write_all(HTML.as_bytes())?;
        Ok(())
    };
    let mut full_file = vec![];
    let mut full_html = vec![];
    let mut file = vec![];
    let mut generated = vec![];
    for err in [
        renderer.render(&path, &config).unwrap_err(),
        renderer
            .render_to(&path, &config, &mut full_file)
            .unwrap_err(),
        renderer
            .render_html_to(HTML, None, &config, &mut full_html)
            .unwrap_err(),
        renderer.render_html(HTML, None, &config).unwrap_err(),
        renderer.render_streaming(&path, &config).unwrap_err(),
        renderer
            .render_generated_streaming(None, &config, produce)
            .unwrap_err(),
        renderer
            .render_streaming_to(&path, &config, &mut file)
            .unwrap_err(),
        renderer
            .render_generated_streaming_to(None, &config, &mut generated, produce)
            .unwrap_err(),
    ] {
        let Error::Io(err) = err else { panic!("{err}") };
        let rejection = err
            .get_ref()
            .unwrap()
            .downcast_ref::<validation::Rejected>()
            .unwrap();
        assert_eq!(rejection.0[0].rule, "example");
    }
    for prefix in [full_file, full_html, file, generated] {
        assert!(contains(&prefix, b"/Type /Page"));
        assert!(!contains(&prefix, b"startxref"));
        assert!(!contains(&prefix, b"pdfuaid:part"));
    }
    assert_eq!(calls.load(Ordering::Relaxed), 8);
    let check = Validation {
        archive: None,
        attachments: vec![],
        mode: Mode::Report,
        verifier: Reject::default(),
    };
    let (bytes, diagnostics) = renderer
        .render_html_checked(HTML, None, &config, check)
        .unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert!(bytes.ends_with(b"%%EOF\n"));
    assert_eq!(calls.load(Ordering::Relaxed), 8);
    assert_eq!(crate::paint::COMPAT_DOCUMENTS.get(), before);
}

#[test]
fn full_layout_writers_reject_unverified_ua_before_opening_input() {
    let dir = tempfile::tempdir().unwrap();
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    let config = Config::builder().pdf_ua(true).build();
    let mut out = Vec::new();
    for error in [
        renderer
            .render_to(&dir.path().join("missing"), &config, &mut out)
            .unwrap_err(),
        renderer
            .render_html_to(HTML, None, &config, &mut out)
            .unwrap_err(),
    ] {
        assert!(error.to_string().contains("verifier"), "{error}");
    }
    assert!(out.is_empty());
}

#[test]
fn verifier_factory_errors_precede_input_and_output() {
    let mut out = vec![];
    let renderer = Renderer::new(RenderOptions::default())
        .unwrap()
        .with_verifier(Some(PdfA::A2b), || -> io::Result<Reject> {
            Err(io::ErrorKind::PermissionDenied.into())
        });
    let err = renderer
        .render_generated_streaming_to(None, &Config::default(), &mut out, |_| {
            panic!("consumed input")
        })
        .unwrap_err();
    assert!(matches!(err, Error::Io(e) if e.kind() == io::ErrorKind::PermissionDenied));
    assert!(out.is_empty());
    let renderer = renderer.with_verifier(Some(PdfA::A1b), || -> io::Result<Reject> {
        panic!("created verifier for incompatible profiles")
    });
    assert!(
        renderer
            .render_generated_streaming_to(
                None,
                &Config::builder().pdf_ua(true).build(),
                &mut out,
                |_| panic!("consumed input")
            )
            .is_err()
    );
    assert!(out.is_empty());
}

#[test]
#[ignore = "requires veraPDF"]
#[cfg(feature = "verapdf")]
fn checked_stream_css_opacity_verapdf() {
    let (_dir, path) = input(
        "<html lang='en'><head><title>Report</title></head><body><div style='opacity:0.5;background:red'>Body</div><p style='break-before:page'>End</p></body></html>",
    );
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    for archive in [PdfA::A1b, PdfA::A2b] {
        let mut out = Vec::new();
        let verifier = validation::VeraPdf::new(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
        )
        .unwrap();
        let errors = renderer
            .render_checked_streaming_to(
                &path,
                &Config::builder().build(),
                &mut out,
                Validation {
                    attachments: vec![],
                    archive: Some(archive),
                    mode: Mode::Report,
                    verifier,
                },
            )
            .unwrap();
        assert_eq!(
            lopdf::Document::load_mem(&out).unwrap().get_pages().len(),
            2
        );
        assert_eq!(contains(&out, b"pdfaid:part"), archive == PdfA::A2b);
        if archive == PdfA::A1b {
            for rule in [
                "6.4-3",
                "6.4-5",
                "6.4-6",
                "yuba.transparency-group",
                "yuba.fill-opacity",
                "yuba.stroke-opacity",
            ] {
                assert!(errors.iter().any(|e| e.rule == rule), "{errors:?}");
            }
        } else {
            assert!(errors.is_empty(), "{errors:?}");
        }
    }
}

#[test]
#[ignore = "requires veraPDF"]
#[cfg(feature = "verapdf")]
fn checked_opaque_sweep_verapdf() {
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    let config = Config::builder().tagged(true).build();
    for (archive, color) in [
        (PdfA::A1b, "red"),
        (PdfA::A1a, "red"),
        (PdfA::A2b, "red"),
        (PdfA::A1b, "transparent"),
    ] {
        let (_dir, path) = input(&format!(
            "<html lang='en'><title>Wheel</title><div style='height:100px;background:conic-gradient(from 45deg,{color},blue)'>Body</div><div style='height:60px;background:repeating-linear-gradient(red -10px,blue 10px)'></div><div style='height:60px;background:repeating-radial-gradient(circle 30px,red 0%,blue 50%)'></div><div style='height:60px;background:repeating-conic-gradient(red 0deg,blue 90deg)'></div></html>"
        ));
        let verifier = validation::VeraPdf::new(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
        )
        .unwrap();
        let mut out = Vec::new();
        let errors = renderer
            .render_checked_streaming_to(
                &path,
                &config,
                &mut out,
                Validation {
                    archive: Some(archive),
                    mode: Mode::Report,
                    verifier,
                    attachments: vec![],
                },
            )
            .unwrap();
        for kind in [1, 2, 3, 6] {
            assert!(
                contains(&out, format!("/ShadingType {kind}").as_bytes()),
                "missing shading {kind}"
            );
        }
        assert!(contains(&out, b"/FunctionType 4"));
        if color == "transparent" {
            assert!(
                errors.iter().any(|e| e.rule == "yuba.graphics-soft-mask"),
                "{errors:?}"
            );
            assert!(!contains(&out, b"pdfaid:part"));
        } else {
            assert!(errors.is_empty(), "{errors:?}");
            assert!(contains(&out, b"pdfaid:part"));
            assert_eq!(contains(&out, b"/SMask"), archive == PdfA::A2b);
        }
    }
}

#[test]
#[cfg(feature = "legacy")]
fn stream_writer_settings_are_checked_before_opening_a_file() {
    use krilla::configure::{Configuration, Validator};
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("absent");
    let config = Config::default();
    let mut out = Vec::new();
    let renderer = Renderer::new(RenderOptions::default())
        .unwrap()
        .with_serialize_settings(krilla::SerializeSettings {
            configuration: Configuration::new_with_validator(Validator::A2_B),
            ..Default::default()
        });
    let error = renderer
        .render_checked_streaming_to(
            &missing,
            &config,
            &mut out,
            Validation {
                archive: Some(PdfA::A3b),
                mode: Mode::Strict,
                attachments: vec![],
                verifier: Reject::default(),
            },
        )
        .unwrap_err();
    assert!(error.to_string().contains("conflicting PDF/A"), "{error}");
    let error = renderer
        .render_streaming_to(&missing, &config, &mut out)
        .unwrap_err();
    assert!(error.to_string().contains("verifier"), "{error}");
    let callbacks = Renderer::new(Default::default())
        .unwrap()
        .with_serialize_settings(krilla::SerializeSettings {
            render_svg_glyph_fn: |_, _, _, _, _| Some(()),
            ..Default::default()
        });
    let error = callbacks
        .render_streaming_to(&missing, &config, &mut out)
        .unwrap_err();
    assert!(error.to_string().contains("SVG"), "{error}");
    let error = Renderer::new(Default::default())
        .unwrap()
        .render_streaming_to(&missing, &config, &mut out)
        .unwrap_err();
    assert!(matches!(error,Error::Io(e) if e.kind()==io::ErrorKind::NotFound));
    assert!(out.is_empty());
}

#[test]
fn native_profiles_require_verification_and_stream_before_eof() {
    for profile in [Profile::Archive(PdfA::A2b), Profile::Ua1] {
        let renderer = Renderer::new(Default::default())
            .unwrap()
            .with_profiled_pdf_settings(
                PdfSettings {
                    compress_content_streams: false,
                    ..Default::default()
                },
                profile,
            );
        let config = Config::builder().pdf_ua(profile == Profile::Ua1).build();
        let mut bytes = Vec::new();
        let before = crate::paint::COMPAT_DOCUMENTS.get();
        for err in [
            renderer.render_html(HTML, None, &config).unwrap_err(),
            renderer
                .render_html_to(HTML, None, &config, &mut bytes)
                .unwrap_err(),
        ] {
            assert!(err.to_string().contains("verifier"), "{err}");
        }
        assert!(bytes.is_empty());
        assert_eq!(crate::paint::COMPAT_DOCUMENTS.get(), before);
        let archive = match profile {
            Profile::Archive(a) => Some(a),
            Profile::Ua1 => None,
        };
        check_early_delivery(renderer, archive);
    }
}

#[test]
#[ignore = "requires Ghostscript CMYK profile"]
#[cfg(feature = "legacy")]
fn legacy_cmyk_is_never_silently_dropped_by_native_output() {
    let data = std::fs::read("/usr/share/ghostscript/iccprofiles/default_cmyk.icc").unwrap();
    let profile = krilla::icc::ICCProfile::new(&data).unwrap();
    for verified in [false, true] {
        let mut builder = Renderer::new(RenderOptions::default())
            .unwrap()
            .with_serialize_settings(krilla::SerializeSettings {
                cmyk_profile: Some(profile.clone()),
                ..Default::default()
            });
        if verified {
            builder = builder.with_verifier(Some(PdfA::A2b), || -> io::Result<Reject> {
                panic!("profile must be checked before verifier creation")
            });
        }

        let mut out = Vec::new();
        let err = builder
            .render_html_to(HTML, None, &Config::default(), &mut out)
            .unwrap_err();
        assert!(err.to_string().contains("AssetBundle"), "{err}");
        assert!(out.is_empty());
    }
}

#[test]
#[cfg(feature = "legacy")]
fn legacy_validator_conflicts_fail_before_ordinary_rendering() {
    use krilla::configure::{Configuration, Validator};
    for (validator, ua, reason) in [
        (Validator::UA1, false, "requires pdf_ua"),
        (Validator::A2_A, false, "requires tagging"),
        (Validator::A2_B, true, "PDF/UA"),
    ] {
        let renderer = Renderer::new(RenderOptions::default())
            .unwrap()
            .with_serialize_settings(krilla::SerializeSettings {
                configuration: Configuration::new_with_validator(validator),
                ..Default::default()
            });
        let config = Config::builder().tagged(false).pdf_ua(ua).build();
        let err = renderer.render_html(HTML, None, &config).unwrap_err();
        assert!(err.to_string().contains(reason), "{validator:?} {err}");
        let mut out = Vec::new();
        assert!(
            renderer
                .render_html_to(HTML, None, &config, &mut out)
                .is_err()
        );
        assert!(out.is_empty());
    }
}
