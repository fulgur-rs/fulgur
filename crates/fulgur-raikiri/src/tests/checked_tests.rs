use super::*;
use std::io::{self, Write};
use validation::{Diagnostic, Mode, PdfA, Profile, Targets, Verifier};

#[derive(Default)]
struct Reject(Vec<u8>);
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
        assert_eq!(targets, Targets::UA1);
        lopdf::Document::load_mem(&self.0).unwrap();
        assert!(contains(&self.0, b"pdfuaid:part"));
        Ok(vec![Diagnostic {
            profile: Profile::Ua1,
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
    let (_dir, path) = input(HTML);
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
        if archive == Some(A4f) && !attach {
            assert!(errors.iter().any(|e| e.rule == "6.9-5"));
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
            if contains(&pdf, b" Tj") && contains(&pdf, b"/Type /Page") {
                assert!(!contains(&pdf, b"startxref"));
                tx.send(()).unwrap();
                reader.read_to_end(&mut pdf).unwrap();
                return pdf;
            }
        }
    });
    let renderer = Renderer::new(RenderOptions::default())
        .unwrap()
        .with_serialize_settings(krilla::SerializeSettings {
            compress_content_streams: false,
            ..Default::default()
        });
    let check = Validation {
        attachments: vec![],
        archive: None,
        mode: Mode::Report,
        verifier: Reject::default(),
    };
    let config = Config::builder().pdf_ua(true).build();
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
    let errors = renderer
        .render_generated_checked_streaming_to(None, &config, &mut writer, check, produce)
        .unwrap();
    drop(writer);
    assert_eq!(errors.len(), 1);
    assert_eq!(
        lopdf::Document::load_mem(&consumer.join().unwrap())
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
