use fulgur::{
    Backend, Engine, EngineExt, PdfSettings, PdfVersion,
    validation::{Diagnostic, PdfA, Profile, Targets, Verifier},
};
use std::{
    io::{self, Write},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

const HTML: &str = "<!doctype html><html lang=en><title>Report</title><body><h1>Report</h1><p>Body</p></body></html>";
const BACKENDS: &[Backend] = &[
    Backend::Blitz,
    #[cfg(feature = "raikiri")]
    Backend::Raikiri,
];

#[derive(Default)]
struct Reject(Vec<u8>);
impl Write for Reject {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Verifier for Reject {
    fn verify(self, targets: Targets) -> io::Result<Vec<Diagnostic>> {
        assert_eq!(targets.archive, Some(PdfA::A2a));
        assert!(targets.ua1);
        assert!(self.0.starts_with(b"%PDF-1.7"));
        let text = String::from_utf8_lossy(&self.0);
        assert!(text.contains("pdfuaid:part") && text.contains("pdfaid:part"));
        lopdf::Document::load_mem(&self.0).unwrap();
        Ok(vec![Diagnostic {
            profile: Profile::Ua1,
            rule: "test".into(),
            message: "rejected".into(),
        }])
    }
}

#[test]
fn strict_verification_never_retries_and_is_fresh_per_document() {
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let engine = Engine::builder()
        .pdf_settings(PdfSettings {
            version: PdfVersion::V2_0,
            ..Default::default()
        })
        .pdf_ua(true)
        .template("report", HTML)
        .verifier(Some(PdfA::A2a), move || {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok(Reject::default())
        })
        .build();
    for &backend in BACKENDS {
        let before = count.load(Ordering::Relaxed);
        assert!(engine.render_html_with(backend, HTML).is_err());
        assert!(engine.render_template_with(backend).is_err());
        let mut out = Vec::new();
        assert!(engine.render_html_to_with(backend, HTML, &mut out).is_err());
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("endstream"));
        assert!(
            !text.contains("startxref")
                && !text.contains("pdfuaid:part")
                && !text.contains("pdfaid:part")
        );
        let batch = engine.render_batch_with(backend, &[HTML, HTML]);
        assert_eq!(batch.len(), 2);
        assert!(batch.into_iter().all(|r| r.is_err()));
        assert_eq!(count.load(Ordering::Relaxed) - before, 5);
    }
    #[cfg(feature = "raikiri")]
    {
        let mut out = Vec::new();
        assert!(
            engine
                .render_template_streaming_to_with(Backend::Raikiri, &mut out)
                .is_err()
        );
        assert!(String::from_utf8_lossy(&out).contains("endstream"));
        assert_eq!(count.load(Ordering::Relaxed), 11);
    }
}

#[test]
fn invalid_targets_fail_before_factory_or_output() {
    for &backend in BACKENDS {
        let engine = Engine::builder()
            .verifier(None, || -> io::Result<Reject> { panic!("no target") })
            .build();
        let mut bytes = Vec::new();
        assert!(
            engine
                .render_html_to_with(backend, HTML, &mut bytes)
                .is_err()
        );
        assert!(bytes.is_empty());
    }
}

#[cfg(feature = "blitz-verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn verified_vec_and_writer() {
    let engine = Engine::builder()
        .pdf_ua(true)
        .verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            Some(PdfA::A2a),
        )
        .build();
    for &backend in BACKENDS {
        let bytes = engine.render_html_with(backend, HTML).unwrap();
        let mut out = Vec::new();
        engine.render_html_to_with(backend, HTML, &mut out).unwrap();
        for pdf in [bytes, out] {
            let text = String::from_utf8_lossy(&pdf);
            assert!(text.contains("pdfuaid:part") && text.contains("pdfaid:part"));
            lopdf::Document::load_mem(&pdf).unwrap();
        }
    }
}

#[test]
fn factory_errors_precede_delivery_and_preserve_io_details() {
    let engine = Engine::builder()
        .verifier(Some(PdfA::A2b), || -> io::Result<Reject> {
            Err(io::Error::new(io::ErrorKind::NotFound, "missing verifier"))
        })
        .build();
    for &backend in BACKENDS {
        let mut bytes = Vec::new();
        let err = engine
            .render_html_to_with(backend, HTML, &mut bytes)
            .unwrap_err();
        assert!(matches!(err, fulgur::Error::Io(ref e) if e.kind()==io::ErrorKind::NotFound));
        assert!(bytes.is_empty());
        assert!(
            engine
                .render_html_with(backend, HTML)
                .unwrap_err()
                .to_string()
                .contains("missing verifier")
        );
    }
}

#[test]
fn incompatible_settings_do_not_start_verification() {
    for settings in [
        PdfSettings {
            ascii_compatible: true,
            ..Default::default()
        },
        PdfSettings {
            xmp_metadata: false,
            ..Default::default()
        },
        PdfSettings {
            enable_tagging: false,
            ..Default::default()
        },
    ] {
        let engine = Engine::builder()
            .pdf_ua(true)
            .pdf_settings(settings)
            .verifier(None, || -> io::Result<Reject> {
                panic!("invalid settings")
            })
            .build();
        for &backend in BACKENDS {
            let mut out = Vec::new();
            assert!(engine.render_html_to_with(backend, HTML, &mut out).is_err());
            assert!(out.is_empty());
        }
    }
}

#[cfg(feature = "raikiri")]
#[test]
#[ignore = "requires Ghostscript CMYK profile"]
fn legacy_cmyk_is_never_silently_dropped_by_native_output() {
    let data = std::fs::read("/usr/share/ghostscript/iccprofiles/default_cmyk.icc").unwrap();
    let profile = krilla::icc::ICCProfile::new(&data).unwrap();
    for verified in [false, true] {
        let mut builder = Engine::builder().serialize_settings(krilla::SerializeSettings {
            cmyk_profile: Some(profile.clone()),
            ..Default::default()
        });
        if verified {
            builder = builder.verifier(Some(PdfA::A2b), || -> io::Result<Reject> {
                panic!("profile must be checked before verifier creation")
            });
        }
        let engine = builder.build();
        let mut out = Vec::new();
        let err = engine
            .render_html_to_with(Backend::Raikiri, HTML, &mut out)
            .unwrap_err();
        assert!(err.to_string().contains("AssetBundle"), "{err}");
        assert!(out.is_empty());
    }
}

#[cfg(feature = "blitz-verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn skipped_heading_on_a_later_page_prevents_ua_publication() {
    let engine = Engine::builder()
        .pdf_ua(true)
        .verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            None,
        )
        .build();
    let html = "<!doctype html><html lang=en><title>Report</title><body><h1>Report</h1><h3 style='break-before:page'>Skipped</h3></body></html>";
    for &backend in BACKENDS {
        let mut out = Vec::new();
        let result = engine.render_html_to_with(backend, html, &mut out);
        let Err(fulgur::Error::Io(error)) = result else {
            panic!("{backend:?}: {result:?}");
        };
        let rejected = error
            .get_ref()
            .unwrap()
            .downcast_ref::<fulgur::validation::Rejected>()
            .unwrap();
        for rule in ["7.4.2-1", "yuba.heading-level"] {
            assert!(
                rejected
                    .0
                    .iter()
                    .any(|d| d.rule == rule && d.profile == Profile::Ua1),
                "{backend:?}: {rejected:?}"
            );
        }
        let text = String::from_utf8_lossy(&out);
        assert_eq!(text.matches("/Type /Page\n").count(), 2);
        assert!(!text.contains("pdfuaid:part") && !text.contains("startxref"));
    }
}

#[cfg(feature = "blitz-verapdf")]
#[test]
#[ignore = "requires veraPDF, pdftotext and Noto Sans"]
fn verified_combining_mark_is_extracted_once() {
    use std::process::{Command, Stdio};
    let mut assets = fulgur::AssetBundle::new();
    assets
        .add_font_file(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/.fonts/NotoSans-Regular.ttf"
        ))
        .unwrap();
    // No precomposed letter exists and neither glyph appears on its own.
    let html = "<!doctype html><html lang=en><title>Marks</title><style>body{font-family:'Noto Sans'}</style><body><p>x\u{301} ffi</p></body></html>";
    let engine = Engine::builder()
        .assets(assets)
        .template("marks", html)
        .system_fonts(false)
        .pdf_ua(true)
        .verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            Some(PdfA::A2a),
        )
        .build();
    let check = |pdf: &[u8], backend: Backend| {
        let mut child = Command::new("pdftotext")
            .args(["-raw", "-", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(pdf).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8(out.stdout).unwrap().trim(),
            "x\u{301} ffi",
            "{backend:?}"
        );
    };
    for &backend in BACKENDS {
        let mut pdf = Vec::new();
        engine.render_html_to_with(backend, html, &mut pdf).unwrap();
        check(&pdf, backend);
    }
    #[cfg(feature = "raikiri")]
    {
        let mut pdf = Vec::new();
        engine
            .render_template_streaming_to_with(Backend::Raikiri, &mut pdf)
            .unwrap();
        check(&pdf, Backend::Raikiri);
    }
}

#[cfg(feature = "blitz-verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn checked_links_and_figures_use_accessible_names() {
    let html = r#"<!doctype html><html lang="en"><title>Links</title><body>
    <p id="a">Chart</p><p id="b">one</p>
    <p><a href="https://example.org/" aria-label="Other" aria-labelledby="a missing b a">Read</a></p>
    <p><a href="https://example.org/two" aria-label="Second chapter">Next</a></p>
    <p><a href="https://example.org/plot"><img alt="Fallback" aria-labelledby="a b" width="20" height="20" src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABAQAAAAA3bvkkAAAAB0lEQVR42mNgAAAAAgABc3UBGAAAAABJRU5ErkJggg=="></a></p>
    </body></html>"#;
    let engine = Engine::builder()
        .pdf_ua(true)
        .template("links", html)
        .verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            None,
        )
        .build();
    let check = |pdf: &[u8], backend: Backend| {
        let doc = lopdf::Document::load_mem(pdf).unwrap();
        let mut names = Vec::new();
        let mut images = Vec::new();
        for dict in doc.objects.values().filter_map(|o| o.as_dict().ok()) {
            if dict.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(b"Link") {
                names.push(lopdf::decode_text_string(dict.get(b"Contents").unwrap()).unwrap());
                assert!(dict.has(b"StructParent"));
            }
            if dict.get(b"S").and_then(|o| o.as_name()).ok() == Some(b"Figure") {
                images.push(lopdf::decode_text_string(dict.get(b"Alt").unwrap()).unwrap());
            }
        }
        names.sort();
        assert_eq!(
            names,
            ["Chart one", "Chart one", "Second chapter"],
            "{backend:?}"
        );
        assert_eq!(images, ["Chart one"], "{backend:?}");
    };
    for &backend in BACKENDS {
        let pdf = engine.render_html_with(backend, html).unwrap();
        check(&pdf, backend);
    }
    #[cfg(feature = "raikiri")]
    {
        let mut out = Vec::new();
        engine
            .render_template_streaming_to_with(Backend::Raikiri, &mut out)
            .unwrap();
        check(&out, Backend::Raikiri);
    }
}

fn archive_settings(validator: krilla::configure::Validator) -> krilla::SerializeSettings {
    krilla::SerializeSettings {
        configuration: krilla::configure::Configuration::new_with_validator(validator),
        ..Default::default()
    }
}

#[test]
fn inherited_profile_conflicts_precede_verifier_creation() {
    use krilla::configure::Validator;
    for (validator, archive, ua, reason) in [
        (Validator::A2_B, Some(PdfA::A3b), false, "conflicting PDF/A"),
        (Validator::UA1, Some(PdfA::A2b), false, "pdf_ua"),
        (Validator::A2_A, None, false, "tagging"),
        (Validator::A1_B, None, true, "incompatible"),
    ] {
        let engine = Engine::builder()
            .serialize_settings(archive_settings(validator))
            .pdf_ua(ua)
            .verifier(archive, || -> io::Result<Reject> {
                panic!("invalid settings")
            })
            .build();
        for &backend in BACKENDS {
            let mut out = Vec::new();
            let error = engine
                .render_html_to_with(backend, HTML, &mut out)
                .unwrap_err();
            assert!(error.to_string().contains(reason), "{backend:?} {error}");
            assert!(out.is_empty());
        }
    }
}

#[test]
fn inherited_archive_is_validated_alongside_ua() {
    let engine = Engine::builder()
        .pdf_ua(true)
        .serialize_settings(archive_settings(krilla::configure::Validator::A2_A))
        .verifier(None, || Ok(Reject::default()))
        .build();
    for &backend in BACKENDS {
        let mut out = Vec::new();
        let error = engine
            .render_html_to_with(backend, HTML, &mut out)
            .unwrap_err();
        assert!(
            out.starts_with(b"%PDF-1.7") && !out.windows(9).any(|b| b == b"startxref"),
            "{backend:?} {error}"
        );
    }
}

#[cfg(feature = "blitz-verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn inherited_archive_verifies_native_vec_writer_and_template() {
    let engine = Engine::builder()
        .pdf_ua(true)
        .serialize_settings(archive_settings(krilla::configure::Validator::A2_A))
        .template("report", HTML)
        .verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            None,
        )
        .build();
    let check = |pdf: &[u8]| {
        let text = String::from_utf8_lossy(pdf);
        assert!(text.contains("pdfuaid:part") && text.contains("pdfaid:part"));
        lopdf::Document::load_mem(pdf).unwrap();
    };
    for &backend in BACKENDS {
        check(&engine.render_html_with(backend, HTML).unwrap());
        let mut out = Vec::new();
        engine.render_template_to_with(backend, &mut out).unwrap();
        check(&out);
    }
    #[cfg(feature = "raikiri")]
    {
        let mut out = Vec::new();
        engine
            .render_template_streaming_to_with(Backend::Raikiri, &mut out)
            .unwrap();
        check(&out);
    }
}

#[test]
fn unchecked_ua_never_overwrites_an_archive_request() {
    let engine = Engine::builder()
        .pdf_ua(true)
        .serialize_settings(archive_settings(krilla::configure::Validator::A2_A))
        .build();
    for &backend in BACKENDS {
        let result = engine.render_html_with(backend, HTML);
        assert!(result.is_err(), "{backend:?} silently dropped PDF/A");
        let mut out = Vec::new();
        assert!(engine.render_html_to_with(backend, HTML, &mut out).is_err());
        assert!(out.is_empty());
    }
}
