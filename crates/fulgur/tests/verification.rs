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

#[test]
fn inherited_profile_conflicts_precede_verifier_creation() {
    for (profile, archive, ua, reason) in [
        (
            Profile::Archive(PdfA::A2b),
            Some(PdfA::A3b),
            false,
            "conflicting PDF/A",
        ),
        (Profile::Ua1, Some(PdfA::A2b), false, "pdf_ua"),
        (Profile::Archive(PdfA::A2a), None, false, "tagging"),
        (Profile::Archive(PdfA::A1b), None, true, "incompatible"),
    ] {
        let engine = Engine::builder()
            .profiled_pdf_settings(PdfSettings::default(), profile)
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
        .profiled_pdf_settings(PdfSettings::default(), Profile::Archive(PdfA::A2a))
        .pdf_ua(true)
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
        .profiled_pdf_settings(PdfSettings::default(), Profile::Archive(PdfA::A2a))
        .pdf_ua(true)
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
        .profiled_pdf_settings(PdfSettings::default(), Profile::Archive(PdfA::A2a))
        .build();
    for &backend in BACKENDS {
        let result = engine.render_html_with(backend, HTML);
        assert!(result.is_err(), "{backend:?} silently dropped PDF/A");
        let mut out = Vec::new();
        assert!(engine.render_html_to_with(backend, HTML, &mut out).is_err());
        assert!(out.is_empty());
    }
}

#[test]
fn file_output_checks_destination_before_render_and_discards_rejected_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let engine = Engine::builder()
        .pdf_ua(true)
        .verifier(Some(PdfA::A2a), move || {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok(Reject::default())
        })
        .build();
    let path = dir.path().join("report.pdf");
    assert!(
        engine
            .render_file(HTML, dir.path().join("missing/report.pdf"))
            .is_err()
    );
    assert_eq!(count.load(Ordering::Relaxed), 0);
    assert!(engine.render_file(HTML, &path).is_err());
    assert_eq!(count.load(Ordering::Relaxed), 1);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    std::fs::write(&path, b"original").unwrap();
    assert!(engine.render_file(HTML, &path).is_err());
    assert_eq!(count.load(Ordering::Relaxed), 2);
    assert_eq!(std::fs::read(&path).unwrap(), b"original");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn file_output_matches_writer_and_preserves_existing_links() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("report.pdf");
    let link = dir.path().join("copy.pdf");
    let engine = Engine::builder().build();
    engine.render_file(HTML, &path).unwrap();
    let mut out = Vec::new();
    engine.render_to(HTML, &mut out).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), out);
    std::fs::hard_link(&path, &link).unwrap();
    let replacement = "<p>replacement</p>";
    engine.render_file(replacement, &path).unwrap();
    assert_eq!(
        std::fs::read(&link).unwrap(),
        engine.render(replacement).unwrap()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn render_file_delivers_page_body_to_fifo_even_when_validation_rejects_the_tail() {
    for symlink in [false, true] {
        check_rejected_fifo(symlink);
    }
}

#[cfg(target_os = "linux")]
fn check_rejected_fifo(symlink: bool) {
    use std::io::Read;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pages");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    // Opening both ends on Linux lets the reader finish even if the renderer
    // fails before it opens the pipe.
    let guard = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    let mut reader = std::fs::File::open(&path).unwrap();
    let received = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        bytes
    });
    let engine = Engine::builder()
        .pdf_ua(true)
        .verifier(Some(PdfA::A2a), || Ok(Reject::default()))
        .build();
    let dest = if symlink {
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        link
    } else {
        path
    };
    let result = engine.render_file(HTML, &dest);
    drop(guard);
    let bytes = received.join().unwrap();
    assert!(result.is_err());
    let prefix = String::from_utf8_lossy(&bytes);
    assert!(prefix.starts_with("%PDF-") && prefix.contains("endstream"));
    assert!(!prefix.contains("startxref") && !prefix.contains("pdfuaid:part"));
}

#[cfg(unix)]
#[test]
fn ordinary_file_output_follows_dangling_and_existing_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target.pdf");
    let link = dir.path().join("alias.pdf");
    std::os::unix::fs::symlink("target.pdf", &link).unwrap();
    let engine = Engine::builder().build();
    for input in [HTML, "<p>updated</p>"] {
        engine.render_file(input, &link).unwrap();
        assert!(link.is_symlink());
        assert_eq!(
            std::fs::read(&target).unwrap(),
            engine.render(input).unwrap()
        );
    }
}

#[test]
fn required_profiles_survive_backend_selection_and_reject_unverified_output() {
    use PdfA::*;
    for profile in [A1a, A1b, A2a, A2b, A2u, A3a, A3b, A3u, A4, A4e, A4f]
        .into_iter()
        .map(Profile::Archive)
        .chain([Profile::Ua1])
    {
        let engine = Engine::builder()
            .tagged(true)
            .pdf_ua(profile == Profile::Ua1)
            .profiled_pdf_settings(PdfSettings::default(), profile)
            .build();
        assert_eq!(
            engine.pdf_settings_for_validation().unwrap().1,
            Some(profile)
        );
        assert_eq!(engine.native_pdf_settings(), None);
        for &backend in BACKENDS {
            let mut out = Vec::new();
            let err = engine
                .render_html_to_with(backend, HTML, &mut out)
                .unwrap_err();
            assert!(
                err.to_string().contains("verifier"),
                "{backend:?} {profile} {err}"
            );
            assert!(out.is_empty());
            assert!(engine.render_html_with(backend, HTML).is_err());
        }
    }
}

const CAPTION_HTML: &str = "<!doctype html><html lang=en><title>Report</title><body>
    <table><caption>Sales</caption><thead><tr><th scope=col>Year</th></tr></thead>
    <tbody><tr><td>2026</td></tr></tbody></table></body></html>";

#[test]
fn table_caption_precedes_rows_in_the_logical_tree() -> Result<(), Box<dyn std::error::Error>> {
    for (style, visible) in [
        ("caption-side:top", true),
        ("caption-side:bottom", true),
        ("display:none", false),
        ("visibility:hidden", false),
    ] {
        let html = CAPTION_HTML.replace("<caption>", &format!("<caption style='{style}'>"));
        let engine = Engine::builder()
            .tagged(true)
            .template("caption", &html)
            .build();
        for &backend in BACKENDS {
            let check = |bytes: Vec<u8>| -> Result<(), Box<dyn std::error::Error>> {
                let mut pdf = flpdf::Pdf::open_with_options(
                    io::Cursor::new(bytes),
                    flpdf::PdfOpenOptions {
                        repair: false,
                        ..Default::default()
                    },
                )?;
                let document = pdf
                    .root_handle()?
                    .try_get_key(b"/StructTreeRoot")?
                    .try_get_key(b"/K")?;
                let table = child(&document, 0, b"/Table")?;
                let offset = i64::from(visible);
                assert_eq!(
                    table.try_get_key(b"/K")?.try_get_array_n_items()?,
                    usize::from(visible) + 2
                );
                if visible {
                    let caption = child(&table, 0, b"/Caption")?;
                    let mark = caption.try_get_key(b"/K")?.try_get_array_item(0)?;
                    let (page, mcid) = if mark.try_is_integer()? {
                        (caption.try_get_key(b"/Pg")?, mark.try_get_int_value()?)
                    } else {
                        assert_eq!(mark.try_get_key(b"/Type")?.try_get_name()?, b"/MCR");
                        (
                            mark.try_get_key(b"/Pg")?,
                            mark.try_get_key(b"/MCID")?.try_get_int_value()?,
                        )
                    };
                    let key = page.try_get_key(b"/StructParents")?.try_get_int_value()?;
                    let parents = pdf
                        .root_handle()?
                        .try_get_key(b"/StructTreeRoot")?
                        .try_get_key(b"/ParentTree")?;
                    let owners = flpdf::NumberTree::new(parents, false)
                        .find_object(&mut pdf, key)?
                        .expect("page parent array");
                    assert!(owners.try_get_array_item(mcid)?.is_same_object_as(&caption));
                }
                child(&table, offset, b"/THead")?;
                child(&table, offset + 1, b"/TBody")?;
                assert!(!pdf.any_warnings(), "{backend:?}");
                Ok(())
            };
            check(engine.render_html_with(backend, &html)?)?;
            #[cfg(feature = "raikiri")]
            if matches!(backend, Backend::Raikiri) {
                check(engine.render_template_streaming_with(backend)?)?;
            }
        }
    }
    Ok(())
}

const TABLE_HTML: &str = "<!doctype html><html lang=en><title>Report</title><body><table>
      <tr><th scope='COLGROUP' colspan='2' id='group'>Group</th></tr>
      <tr><th scope='rowgroup' rowspan='2' id='r'>Row</th>
      <td headers='later group later unknown'>Value</td></tr>
      <tr><th scope='col' id='later'>Foot</th></tr></table></body></html>";

#[test]
fn table_semantics_preserve_spans_scope_and_header_order() {
    let html = TABLE_HTML;
    for &backend in BACKENDS {
        for version in [PdfVersion::V1_5, PdfVersion::V1_7] {
            let engine = Engine::builder()
                .tagged(true)
                .pdf_settings(PdfSettings {
                    version,
                    ..Default::default()
                })
                .build();
            let bytes = engine.render_html_with(backend, html).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(text.contains("/ColSpan 2"), "{backend:?} {version:?}");
            assert!(text.contains("/RowSpan 2"), "{backend:?} {version:?}");
            assert_eq!(text.matches("/Scope /Column").count(), 2, "{backend:?}");
            assert_eq!(text.matches("/Scope /Row").count(), 1, "{backend:?}");
            if version == PdfVersion::V1_5 {
                assert!(!text.contains("/Headers ["));
                continue;
            }
            let pdf = lopdf::Document::load_mem(&bytes).unwrap();
            let mut ids = Vec::new();
            let mut refs = Vec::new();
            for obj in pdf.objects.values() {
                let Ok(dict) = obj.as_dict() else { continue };
                let Ok(role) = dict.get(b"S").and_then(lopdf::Object::as_name) else {
                    continue;
                };
                if role == b"TH"
                    && let Ok(id) = dict.get(b"ID")
                {
                    ids.push(id.as_str().unwrap());
                }
                if role == b"TD" {
                    let attrs = dict.get(b"A").unwrap();
                    let attr = if let Ok(arr) = attrs.as_array() {
                        &arr[0]
                    } else {
                        attrs
                    };
                    refs = attr
                        .as_dict()
                        .unwrap()
                        .get(b"Headers")
                        .unwrap()
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|id| id.as_str().unwrap())
                        .collect();
                }
            }
            assert_eq!(ids.len(), 2, "{backend:?}");
            assert_eq!(refs, [ids[1], ids[0]], "{backend:?}");
        }
    }
}

#[cfg(feature = "blitz-verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn checked_ua_table_captions_spans_and_forward_headers() {
    let engine = Engine::builder()
        .pdf_ua(true)
        .verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            None,
        )
        .build();
    for &backend in BACKENDS {
        let mut bytes = Vec::new();
        engine
            .render_html_to_with(backend, TABLE_HTML, &mut bytes)
            .unwrap();
        engine
            .render_html_to_with(backend, CAPTION_HTML, &mut io::sink())
            .unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("pdfuaid:part"));
        assert!(text.contains("/Headers ["));
    }
}

const ROW_GROUPS: &str = "<!doctype html><html lang=en><title>Rows</title><body><table>
    <thead><tr><th scope=col>A</th><th scope=col>B</th></tr></thead>
    <tbody><tr><td>1</td><td>2</td></tr><tr><th scope=rowgroup rowspan=0>Group</th><td>3</td></tr>
    <tr><td>4</td></tr><tr><td>5</td></tr></tbody>
    <tbody><tr><td rowspan='+00'>6</td><td>7</td></tr><tr><td>8</td></tr></tbody>
    <tfoot><tr><td rowspan=0>9</td><td>10</td></tr></tfoot>
    </table></body></html>";

#[test]
fn zero_rowspan_stops_at_each_row_group() {
    let engine = Engine::builder().tagged(true).build();
    for &backend in BACKENDS {
        let mut bytes = Vec::new();
        engine
            .render_html_to_with(backend, ROW_GROUPS, &mut bytes)
            .unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(text.matches("/RowSpan 3").count(), 1, "{backend:?}");
        assert_eq!(text.matches("/RowSpan 2").count(), 1, "{backend:?}");
        assert_eq!(text.matches("/RowSpan ").count(), 2, "{backend:?}");
    }
}

#[cfg(feature = "blitz-verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn checked_zero_rowspan_groups() {
    let engine = Engine::builder()
        .pdf_ua(true)
        .verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            None,
        )
        .build();
    for &backend in BACKENDS {
        let bytes = engine.render_html_with(backend, ROW_GROUPS).unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains("pdfuaid:part"));
    }
}

const NOTES_HTML: &str = "<!doctype html><html lang=en><title>Notes</title><body>
  <p id=ref>Text <a role=doc-noteref href='#fn'>1</a></p>
  <aside id=fn role='doc-footnote note'><p>Footnote <a role=doc-backlink href='#ref'>Back</a></p></aside>
  <section role=doc-endnotes><ol><li role=doc-endnote>Endnote</li><li>Ordinary</li></ol></section>
  <p role='note'>Advisory</p><aside role=doc-footnote></aside></body></html>";

#[test]
fn native_note_ids_and_reference_links() {
    let engine = Engine::builder().tagged(true).build();
    for &backend in BACKENDS {
        let bytes = engine.render_html_with(backend, NOTES_HTML).unwrap();
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        let mut ids = std::collections::HashSet::new();
        let mut links = 0;
        let mut list_note = false;
        for obj in pdf.objects.values() {
            let Ok(dict) = obj.as_dict() else { continue };
            match dict.get(b"S").and_then(lopdf::Object::as_name) {
                Ok(b"Note") => {
                    let id = dict.get(b"ID").unwrap().as_str().unwrap();
                    assert!(!id.is_empty() && ids.insert(id));
                    assert!(dict.has(b"K"));
                    let parent = dict.get(b"P").unwrap().as_reference().unwrap();
                    list_note |= pdf
                        .get_dictionary(parent)
                        .unwrap()
                        .get(b"S")
                        .unwrap()
                        .as_name()
                        .unwrap()
                        == b"LBody";
                }
                Ok(b"Link") => {
                    let kids = dict.get(b"K").unwrap().as_array().unwrap();
                    let objs: Vec<_> = kids
                        .iter()
                        .filter_map(|kid| {
                            let id = kid.as_dict().ok()?.get(b"Obj").ok()?.as_reference().ok()?;
                            Some(pdf.get_dictionary(id).unwrap())
                        })
                        .collect();
                    assert_eq!(objs.len(), 1, "{backend:?} {kids:?}");
                    let annotation = objs[0];
                    assert!(annotation.has(b"StructParent"));
                    assert!(annotation.has(b"Dest") || annotation.has(b"A"));
                    links += 1;
                }
                _ => {}
            }
        }
        assert_eq!(ids.len(), 2, "{backend:?}");
        assert!(list_note, "{backend:?}");
        assert_eq!(links, 2, "{backend:?}");
    }
}

#[cfg(feature = "blitz-verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn checked_ua_grouping_notes_and_reference_links() {
    let engine = Engine::builder()
        .pdf_ua(true)
        .verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            None,
        )
        .build();
    for &backend in BACKENDS {
        engine
            .render_html_to_with(backend, GROUPING_HTML, &mut io::sink())
            .unwrap();
        engine
            .render_html_to_with(backend, INLINE_HTML, &mut io::sink())
            .unwrap();
        let mut bytes = Vec::new();
        engine
            .render_html_to_with(backend, NOTES_HTML, &mut bytes)
            .unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("pdfuaid:part"));
        assert_eq!(text.matches("/S /Note").count(), 2, "{backend:?}");
    }
}

#[test]
fn native_language_overrides_follow_structure() {
    let html = "<!doctype html><html lang=en><title>Report</title><body>
        <section lang=fr><p>Bonjour</p><p lang=es-419>Hola</p></section>
        <aside role=doc-footnote lang=de>Hallo</aside><p lang=''>Hello</p></body></html>";
    let engine = Engine::builder().tagged(true).build();
    for &backend in BACKENDS {
        let bytes = engine.render_html_with(backend, html).unwrap();
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        let mut overrides: Vec<_> = pdf
            .objects
            .values()
            .filter_map(|obj| {
                let dict = obj.as_dict().ok()?;
                let role = dict.get(b"S").ok()?.as_name().ok()?;
                let lang = dict.get(b"Lang").ok()?.as_str().ok()?;
                Some((role, lang))
            })
            .collect();
        overrides.sort_unstable();
        assert_eq!(
            overrides,
            [
                (b"Note".as_slice(), b"de".as_slice()),
                (b"P", b"es-419"),
                (b"Sect", b"fr")
            ],
            "{backend:?}"
        );
    }
}

#[cfg(feature = "blitz-verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn invalid_structure_language_prevents_ua_publication() {
    let engine = Engine::builder()
        .pdf_ua(true)
        .verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            None,
        )
        .build();
    let html = "<html lang=en><title>Report</title><body><p>First</p><p style='break-before:page' lang='fr_FR'>Bonjour</p></body></html>";
    for &backend in BACKENDS {
        let mut bytes = Vec::new();
        let result = engine.render_html_to_with(backend, html, &mut bytes);
        let Err(fulgur::Error::Io(error)) = result else {
            panic!("{backend:?}: {result:?}");
        };
        let rejected = error
            .get_ref()
            .unwrap()
            .downcast_ref::<fulgur::validation::Rejected>()
            .unwrap();
        for rule in ["7.2-29", "yuba.tag-language"] {
            assert!(
                rejected.0.iter().any(|d| d.rule == rule),
                "{backend:?} {rejected:?}"
            );
        }
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("endstream"));
        assert!(!text.contains("pdfuaid:part") && !text.contains("startxref"));
    }
}

#[test]
fn native_profile_cannot_fall_back_to_unchecked_output() {
    let profile = Profile::Archive(PdfA::A2a);
    let settings = PdfSettings::default();
    let engine = Engine::builder()
        .tagged(true)
        .profiled_pdf_settings(settings, profile)
        .build();
    assert_eq!(engine.pdf_settings(), Some(settings));
    assert_eq!(engine.native_pdf_settings(), None);
    assert_eq!(
        engine.pdf_settings_for_validation().unwrap(),
        (settings, Some(profile))
    );
    for &backend in BACKENDS {
        let mut out = Vec::new();
        assert!(engine.render_html_with(backend, HTML).is_err());
        assert!(engine.render_html_to_with(backend, HTML, &mut out).is_err());
        assert!(out.is_empty());
    }
    let engine = Engine::builder()
        .pdf_ua(true)
        .profiled_pdf_settings(settings, profile)
        .build();
    let check = || fulgur::Validation {
        archive: None,
        verifier: Reject::default(),
        mode: fulgur::validation::Mode::Report,
        attachments: Vec::new(),
    };
    for &backend in BACKENDS {
        let mut out = Vec::new();
        let diagnostics = match backend {
            Backend::Blitz => engine.render_html_checked_to(HTML, &mut out, check()),
            #[cfg(feature = "raikiri")]
            Backend::Raikiri => fulgur::raikiri_renderer(&engine)
                .unwrap()
                .render_html_checked_to(HTML, None, engine.config(), &mut out, check()),
            _ => unreachable!(),
        }
        .unwrap();
        assert!(diagnostics.iter().any(|d| d.rule == "test"));
        let text = String::from_utf8_lossy(&out);
        assert!(!text.contains("pdfaid:part") && !text.contains("pdfuaid:part"));
        lopdf::Document::load_mem(&out).unwrap();
    }
    let engine = Engine::builder()
        .profiled_pdf_settings(settings, profile)
        .pdf_settings(settings)
        .build();
    assert_eq!(engine.native_pdf_settings(), Some(settings));
    assert_eq!(
        engine.pdf_settings_for_validation().unwrap(),
        (settings, None)
    );
}

#[test]
fn ua_without_verification_never_emits_a_claim() {
    let engine = Engine::builder().pdf_ua(true).template("ua", HTML).build();
    for &backend in BACKENDS {
        for result in [
            engine.render_html_with(backend, HTML),
            engine.render_template_with(backend),
        ] {
            let error = result.unwrap_err();
            assert!(
                error.to_string().contains("verifier"),
                "{backend:?} {error}"
            );
        }
        let mut out = Vec::new();
        assert!(engine.render_html_to_with(backend, HTML, &mut out).is_err());
        assert!(out.is_empty());
    }
}

const GROUPING_HTML: &str = "<!doctype html><html lang=en><title>Essay</title><body>
  <article><section><blockquote><p>Quotation</p><p style='break-before:page'>Continuation</p></blockquote>
  <div><p>Comment</p></div></section><section role=doc-footnote><p>Footnote</p></section></article></body></html>";

#[test]
fn native_grouping_preserves_html_hierarchy() -> Result<(), Box<dyn std::error::Error>> {
    let engine = Engine::builder().tagged(true).build();
    for &backend in BACKENDS {
        let bytes = engine.render_html_with(backend, GROUPING_HTML)?;
        let mut pdf = flpdf::Pdf::open_with_options(
            io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let document = pdf
            .root_handle()?
            .try_get_key(b"/StructTreeRoot")?
            .try_get_key(b"/K")?;
        let article = child(&document, 0, b"/Art")?;
        let section = child(&article, 0, b"/Sect")?;
        let quote = child(&section, 0, b"/BlockQuote")?;
        child(&quote, 0, b"/P")?;
        child(&quote, 1, b"/P")?;
        child(&section, 1, b"/Div")?;
        child(&article, 1, b"/Note")?;
        assert!(!pdf.any_warnings(), "{backend:?}");
    }
    Ok(())
}

fn child(
    parent: &flpdf::ObjectHandle,
    index: i64,
    role: &[u8],
) -> Result<flpdf::ObjectHandle, Box<dyn std::error::Error>> {
    let node = parent.try_get_key(b"/K")?.try_get_array_item(index)?;
    assert_eq!(node.try_get_key(b"/S")?.try_get_name()?, role);
    assert!(node.try_get_key(b"/P")?.is_same_object_as(parent));
    Ok(node)
}

const INLINE_HTML: &str = "<!doctype html><html lang=en><title>Text</title><style>code{font-family:inherit}q::before,q::after{content:none}</style><body>
  <p>Start <q lang=fr>voir <code lang=en>main</code></q> end</p>
  <p style='break-before:page'><em lang=es>Hola</em> <a href='#end'><code>go</code></a></p>
  <p id=end><span lang=it>Fine</span></p></body></html>";

#[test]
fn native_inline_roles_keep_their_content() -> Result<(), Box<dyn std::error::Error>> {
    let engine = Engine::builder().tagged(true).build();
    for &backend in BACKENDS {
        let bytes = engine.render_html_with(backend, INLINE_HTML)?;
        let mut pdf = flpdf::Pdf::open_with_options(
            io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let doc = pdf
            .root_handle()?
            .try_get_key(b"/StructTreeRoot")?
            .try_get_key(b"/K")?;
        let first = child(&doc, 0, b"/P")?;
        let quote = child(&first, 1, b"/Quote")?;
        let code = child(&quote, 1, b"/Code")?;
        let second = child(&doc, 1, b"/P")?;
        let span = child(&second, 0, b"/Span")?;
        let link = child(&second, 2, b"/Link")?;
        let go = child(&link, 0, b"/Code")?;
        assert_eq!(
            link.try_get_key(b"/K")?
                .try_get_array_item(1)?
                .try_get_key(b"/Type")?
                .try_get_name()?,
            b"/OBJR"
        );
        let third = child(&doc, 2, b"/P")?;
        assert_eq!(third.try_get_key(b"/K")?.try_get_array_n_items()?, 1);
        let italian = child(&third, 0, b"/Span")?;
        for node in [&quote, &code, &span, &go, &italian] {
            assert!(!node.try_get_key(b"/K")?.try_get_array_item(0)?.is_null());
        }
        for (node, lang) in [(quote, "fr"), (code, "en"), (span, "es"), (italian, "it")] {
            assert_eq!(
                node.try_get_key(b"/Lang")?.try_get_utf8_value()?,
                lang.as_bytes()
            );
        }
        assert!(!pdf.any_warnings(), "{backend:?}");
    }
    Ok(())
}
