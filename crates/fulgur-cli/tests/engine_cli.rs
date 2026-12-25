#[path = "../../../tests/fixtures/ghostscript.rs"]
mod ghostscript;

use std::process::Command;

use tempfile::TempDir;

const ENGINES: &[&str] = &[
    "blitz",
    #[cfg(feature = "raikiri")]
    "raikiri",
];
const RENDER_MODES: &[&[&str]] = &[
    &["--engine", "blitz"],
    #[cfg(feature = "raikiri")]
    &["--engine", "raikiri"],
    #[cfg(feature = "raikiri")]
    &["--engine", "raikiri", "--stream"],
];

const HTML: &str = "<html><body><h1>Engine</h1><p>Hello</p></body></html>";

fn run_cli(args: &[&str]) -> std::process::Output {
    let bin = env!("CARGO_BIN_EXE_fulgur");
    Command::new(bin).args(args).output().expect("spawn fulgur")
}

#[cfg(feature = "raikiri")]
#[path = "support/template_output.rs"]
mod template_output;

#[cfg(feature = "raikiri")]
#[test]
fn streaming_template_delivers_page_content_before_late_expansion_failure()
-> Result<(), Box<dyn std::error::Error>> {
    template_output::check(env!("CARGO_BIN_EXE_fulgur"))
}

#[test]
fn template_fuel_requires_data() {
    let out = run_cli(&["render", "--stdin", "-o", "-", "--template-fuel", "10"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--data"));
}

#[test]
fn exhausted_template_fuel_prevents_pdf_output() {
    let dir = TempDir::new().unwrap();
    let html = dir.path().join("doc.html");
    let data = dir.path().join("data.json");
    let pdf = dir.path().join("doc.pdf");
    std::fs::write(&html, "{% for i in range(100) %}{{ i }}{% endfor %}").unwrap();
    std::fs::write(&data, "{}").unwrap();
    let check = |extra: &[&str]| {
        let mut args = vec![
            "render",
            html.to_str().unwrap(),
            "-o",
            pdf.to_str().unwrap(),
            "--data",
            data.to_str().unwrap(),
            "--template-fuel",
            "20",
        ];
        args.extend_from_slice(extra);
        let out = run_cli(&args);
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("ran out of fuel"), "{stderr}");
        assert!(!pdf.exists());
    };
    check(&[]);
    check(&["--pdf-ua", "--verapdf", "missing-verifier"]);
    #[cfg(feature = "raikiri")]
    check(&["--engine", "raikiri", "--stream"]);
}

#[test]
fn engine_blitz_is_the_default() {
    let dir = TempDir::new().expect("create temp dir");
    let html = dir.path().join("doc.html");
    let default_pdf = dir.path().join("default.pdf");
    let blitz_pdf = dir.path().join("blitz.pdf");
    std::fs::write(&html, HTML).unwrap();

    for (pdf, extra) in [(&default_pdf, None), (&blitz_pdf, Some("blitz"))] {
        let mut args = vec![
            "render",
            html.to_str().unwrap(),
            "-o",
            pdf.to_str().unwrap(),
        ];
        // Pin metadata that would otherwise vary between runs.
        args.extend(["--creation-date", "2020-01-01T00:00:00Z"]);
        if let Some(e) = extra {
            args.extend(["--engine", e]);
        }
        let out = run_cli(&args);
        assert!(
            out.status.success(),
            "CLI failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert_eq!(
        std::fs::read(&default_pdf).unwrap(),
        std::fs::read(&blitz_pdf).unwrap()
    );
}

#[cfg(not(feature = "raikiri"))]
#[test]
fn engine_raikiri_without_feature_fails() {
    let dir = TempDir::new().expect("create temp dir");
    let html = dir.path().join("doc.html");
    let pdf = dir.path().join("doc.pdf");
    std::fs::write(&html, HTML).unwrap();

    let out = run_cli(&[
        "render",
        html.to_str().unwrap(),
        "-o",
        pdf.to_str().unwrap(),
        "--engine",
        "raikiri",
    ]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("--engine raikiri is not available in this build"),
        "stderr: {stderr}"
    );
    assert!(!pdf.exists());
}

#[test]
fn streaming_requires_raikiri() {
    for extra in [&[][..], &["--engine", "blitz"][..]] {
        let mut args = vec!["render", "missing.html", "--stream", "-o", "-"];
        args.extend_from_slice(extra);
        let out = run_cli(&args);
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("--stream requires --engine raikiri")
        );
    }
}

#[test]
fn streaming_rejects_incompatible_options_before_io() {
    for extra in ["--stdin", "--pdf-ua"] {
        let out = run_cli(&[
            "render",
            "missing.html",
            "--engine",
            "raikiri",
            "--stream",
            extra,
            "-o",
            "-",
        ]);
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("--stream") && stderr.contains(extra.split('=').next().unwrap()),
            "{stderr}"
        );
    }
    let out = run_cli(&["render", "--engine", "raikiri", "--stream", "-o", "-"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("<INPUT>"));
}

#[cfg(not(feature = "raikiri"))]
#[test]
fn streaming_requires_the_raikiri_feature() {
    let out = run_cli(&[
        "render",
        "missing.html",
        "--engine",
        "raikiri",
        "--stream",
        "-o",
        "-",
    ]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--engine raikiri is not available"));
}

#[cfg(feature = "raikiri")]
mod raikiri {
    use super::*;

    #[test]
    fn engine_raikiri_renders() {
        let dir = TempDir::new().expect("create temp dir");
        let html = dir.path().join("doc.html");
        let pdf = dir.path().join("doc.pdf");
        std::fs::write(&html, HTML).unwrap();

        let out = run_cli(&[
            "render",
            html.to_str().unwrap(),
            "-o",
            pdf.to_str().unwrap(),
            "--engine",
            "raikiri",
            "--title",
            "Raikiri CLI",
        ]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "CLI failed: {stderr}");
        let bytes = std::fs::read(&pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        let s = String::from_utf8_lossy(&bytes);
        assert!(s.contains("Raikiri CLI"), "title missing from PDF");
    }

    #[test]
    fn engine_raikiri_with_data_renders_the_expanded_template() {
        let dir = TempDir::new().expect("create temp dir");
        let template = dir.path().join("doc.html");
        let expanded = dir.path().join("expanded.html");
        let data = dir.path().join("data.json");
        let from_template = dir.path().join("template.pdf");
        let from_expanded = dir.path().join("expanded.pdf");
        std::fs::write(&template, "<h1>{{ title }}</h1><p>{{ body }}</p>").unwrap();
        std::fs::write(&expanded, "<h1>Engine</h1><p>Hello</p>").unwrap();
        std::fs::write(&data, r#"{"title": "Engine", "body": "Hello"}"#).unwrap();

        for (input, pdf, data) in [
            (&template, &from_template, Some(&data)),
            (&expanded, &from_expanded, None),
        ] {
            let mut args = vec![
                "render",
                input.to_str().unwrap(),
                "-o",
                pdf.to_str().unwrap(),
                "--engine",
                "raikiri",
                "--creation-date",
                "2020-01-01T00:00:00Z",
            ];
            if let Some(data) = data {
                args.extend(["--data", data.to_str().unwrap()]);
            }
            let out = run_cli(&args);
            assert!(
                out.status.success(),
                "CLI failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        assert_eq!(
            std::fs::read(&from_template).unwrap(),
            std::fs::read(&from_expanded).unwrap()
        );
    }

    #[test]
    fn engine_raikiri_to_stdout() {
        let dir = TempDir::new().expect("create temp dir");
        let html = dir.path().join("doc.html");
        std::fs::write(&html, HTML).unwrap();

        let out = run_cli(&[
            "render",
            html.to_str().unwrap(),
            "-o",
            "-",
            "--engine",
            "raikiri",
        ]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "CLI failed: {stderr}");
        assert!(out.stdout.starts_with(b"%PDF-"));
    }

    /// Smallest valid 1x1 RGBA PNG.
    const DOT_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8,
        0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn streaming_expands_template_and_resolves_relative_images() {
        let dir = TempDir::new().unwrap();
        let html = dir.path().join("doc.html");
        let data = dir.path().join("data.json");
        std::fs::write(dir.path().join("dot.png"), DOT_PNG).unwrap();
        std::fs::write(&data, r#"{"image":"dot.png"}"#).unwrap();
        std::fs::write(&html, r#"<!doctype html><body><style>img { display: none }</style><!--{% for i in range(18000) %}あx{% endfor %}--><img src="{{ image }}" width="20" height="20">"#).unwrap();
        let out = run_cli(&[
            "render",
            html.to_str().unwrap(),
            "--engine",
            "raikiri",
            "--stream",
            "--data",
            data.to_str().unwrap(),
            "-o",
            "-",
        ]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("/Subtype /Image"));
    }

    #[test]
    fn streaming_uses_the_input_directory_and_ignores_body_styles() {
        let dir = TempDir::new().unwrap();
        let html = dir.path().join("doc.html");
        std::fs::write(dir.path().join("dot.png"), DOT_PNG).unwrap();
        // Only batch layout applies the style inside the body. Put the
        // image beyond the first chunk to exercise incremental input.
        std::fs::write(&html, format!(
            r#"<!doctype html><body><style>img {{ display: none }}</style><!--{}--><img src="dot.png" width="20" height="20">"#,
            "x".repeat(70_000)
        )).unwrap();
        for streaming in [false, true] {
            let mut args = vec![
                "render",
                html.to_str().unwrap(),
                "--engine",
                "raikiri",
                "--title",
                "Input test",
                "-o",
                "-",
            ];
            if streaming {
                args.push("--stream");
            }
            let out = run_cli(&args);
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(out.stdout.starts_with(b"%PDF-"));
            let pdf = String::from_utf8_lossy(&out.stdout);
            assert!(pdf.contains("Input test"));
            assert_eq!(pdf.contains("/Subtype /Image"), streaming);
        }
    }

    #[test]
    fn engine_raikiri_stdin_resolves_relative_image() {
        use std::io::Write;
        use std::process::Stdio;

        let dir = TempDir::new().expect("create temp dir");
        std::fs::write(dir.path().join("dot.png"), DOT_PNG).unwrap();
        let pdf = dir.path().join("out.pdf");

        let mut child = Command::new(env!("CARGO_BIN_EXE_fulgur"))
            .current_dir(dir.path())
            .args([
                "render",
                "--stdin",
                "-o",
                pdf.to_str().unwrap(),
                "--engine",
                "raikiri",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn fulgur");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(
                b"<html><body><img src=\"dot.png\" width=\"20\" height=\"20\"></body></html>",
            )
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "CLI failed: {stderr}");
        let bytes = std::fs::read(&pdf).unwrap();
        assert!(
            String::from_utf8_lossy(&bytes).contains("/Subtype /Image"),
            "no image XObject in PDF"
        );
    }

    #[test]
    fn engine_raikiri_bookmarks_produce_outline() {
        use std::io::Write;
        use std::process::Stdio;

        let dir = TempDir::new().expect("create temp dir");
        let pdf = dir.path().join("out.pdf");
        let mut child = Command::new(env!("CARGO_BIN_EXE_fulgur"))
            .current_dir(dir.path())
            .args([
                "render",
                "--stdin",
                "-o",
                pdf.to_str().unwrap(),
                "--engine",
                "raikiri",
                "--bookmarks",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn fulgur");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"<html><body><h1>Title</h1><p>a</p><h2>Sub</h2><p>b</p></body></html>")
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "CLI failed: {stderr}");
        let bytes = std::fs::read(&pdf).unwrap();
        assert!(
            String::from_utf8_lossy(&bytes).contains("/Outlines"),
            "no outline in PDF"
        );
    }
}

#[test]
fn pdf_version_controls_header_and_multiline_link_geometry()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new().unwrap();
    let input = dir.path().join("doc.html");
    std::fs::write(
        &input,
        r#"<!doctype html><p><a href="https://example.org/lines">First line<br>X</a></p>"#,
    )?;
    for version in ["1.4", "1.5", "1.6", "1.7", "2.0"] {
        for &extra in RENDER_MODES {
            for tagged in [false, true] {
                let mut args = vec![
                    "render",
                    input.to_str().unwrap(),
                    "--pdf-version",
                    version,
                    "-o",
                    "-",
                ];
                args.extend_from_slice(extra);
                if tagged {
                    args.push("--tagged");
                }
                let out = run_cli(&args);
                assert!(
                    out.status.success(),
                    "{args:?}: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
                assert!(
                    out.stdout.starts_with(format!("%PDF-{version}").as_bytes()),
                    "{args:?}: unexpected prefix {:?}",
                    String::from_utf8_lossy(&out.stdout[..out.stdout.len().min(80)])
                );
                check_link_geometry(out.stdout, version, tagged)?;
            }
        }
    }
    Ok(())
}

fn check_link_geometry(
    bytes: Vec<u8>,
    version: &str,
    tagged: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let pages = flpdf::PageDocumentHelper::new(&mut pdf).get_all_pages()?;
    assert_eq!(pages.len(), 1);
    let links = pages[0]
        .try_get_key(b"/Annots")?
        .try_get_array_as_vector()?;
    let split = matches!(version, "1.4" | "1.5");
    assert_eq!(
        links.len(),
        if split { 2 } else { 1 },
        "PDF {version}, tagged={tagged}"
    );
    let mut parents = std::collections::HashSet::new();
    for link in &links {
        assert_eq!(link.try_get_key(b"/Subtype")?.try_get_name()?, b"/Link");
        let action = link.try_get_key(b"/A")?;
        assert_eq!(
            action.try_get_key(b"/URI")?.try_get_utf8_value()?,
            b"https://example.org/lines"
        );
        let parent = link.try_get_key(b"/StructParent")?;
        if tagged {
            assert!(parents.insert(parent.try_get_int_value()?));
        } else {
            assert!(parent.is_null());
        }
        let points = link.try_get_key(b"/QuadPoints")?;
        if split {
            assert!(points.is_null());
        } else {
            assert_eq!(points.try_get_array_as_vector()?.len(), 16);
        }
    }
    if split {
        let first = links[0]
            .try_get_key(b"/Rect")?
            .try_get_array_as_rectangle()?;
        let second = links[1]
            .try_get_key(b"/Rect")?
            .try_get_array_as_rectangle()?;
        assert!(
            first.lly > second.lly && first.urx > second.urx,
            "PDF {version}, tagged={tagged}"
        );
    }
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn pdf_version_rejects_invalid_values_before_input() {
    for version in ["1.3", "2.1", "1.70"] {
        let out = run_cli(&[
            "render",
            "missing.html",
            "--pdf-version",
            version,
            "-o",
            "-",
        ]);
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("invalid value"));
    }
}

#[cfg(feature = "raikiri")]
#[test]
fn pdf_version_rejects_conflicting_profiles_before_input() {
    for profile in [&["--pdf-ua"][..], &["--pdf-a", "1b"]] {
        let mut args = vec![
            "render",
            "missing.html",
            "--engine",
            "raikiri",
            "--stream",
            "--verapdf",
            "missing-verifier",
            "--pdf-version",
            "1.6",
            "-o",
            "-",
        ];
        args.extend_from_slice(profile);
        let out = run_cli(&args);
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(error.contains("requires PDF"), "{error}");
    }
}

#[test]
fn full_layout_stdout_template_and_existing_file_agree() {
    let dir = TempDir::new().unwrap();
    let input = dir.path().join("doc.html");
    let data = dir.path().join("data.json");
    let output = dir.path().join("doc.pdf");
    let alias = dir.path().join("alias.pdf");
    std::fs::write(&data, r#"{"name":"Second"}"#).unwrap();
    std::fs::write(&input,"<!doctype html><body><p>First</p><p>{{name}}</p><style>p+p{break-before:page}</style></body>").unwrap();
    std::fs::write(&output, "previous").unwrap();
    std::fs::hard_link(&output, &alias).unwrap();
    for &engine in ENGINES {
        let render = |dest: &str| {
            run_cli(&[
                "render",
                input.to_str().unwrap(),
                "--engine",
                engine,
                "--creation-date",
                "2020-01-01T00:00:00Z",
                "--data",
                data.to_str().unwrap(),
                "-o",
                dest,
            ])
        };
        let pipe = render("-");
        assert!(
            pipe.status.success(),
            "{}",
            String::from_utf8_lossy(&pipe.stderr)
        );
        assert!(pipe.stdout.starts_with(b"%PDF-"));
        let pdf = lopdf::Document::load_mem(&pipe.stdout).unwrap();
        assert_eq!(pdf.get_pages().len(), 2);
        assert!(pdf.extract_text(&[2]).unwrap().contains("Second"));
        let file = render(output.to_str().unwrap());
        assert!(
            file.status.success(),
            "{}",
            String::from_utf8_lossy(&file.stderr)
        );
        assert!(file.stdout.is_empty());
        assert!(std::fs::read(&alias).unwrap() == pipe.stdout);
    }
}

fn check_cmyk_rejection(bytes: &[u8], html: Option<&str>, cases: &[(&str, &str)]) {
    let dir = TempDir::new().unwrap();
    let profile = dir.path().join("print.icc");
    let input = dir.path().join("input.html");
    let output = dir.path().join("doc.pdf");
    std::fs::write(&output, b"previous").unwrap();
    std::fs::write(&profile, bytes).unwrap();
    if let Some(html) = html {
        std::fs::write(&input, html).unwrap();
    }
    for mode in RENDER_MODES {
        for &(cap, message) in cases {
            let out = Command::new(env!("CARGO_BIN_EXE_fulgur"))
                .arg("render")
                .arg(&input)
                .args(*mode)
                .arg("--cmyk-profile")
                .arg(&profile)
                .args(["--max-cmyk-profile-bytes", cap, "-o"])
                .arg(&output)
                .output()
                .unwrap();
            let error = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(1), "{mode:?} {error}");
            assert!(error.contains(message), "{mode:?} {error}");
            assert!(out.stdout.is_empty());
            assert_eq!(std::fs::read(&output).unwrap(), b"previous");
        }
    }
}

#[test]
fn cmyk_budget_is_checked_before_reading_html_or_replacing_output() {
    check_cmyk_rejection(
        &[0; 132],
        None,
        &[
            ("0", "exceeds --max-cmyk-profile-bytes"),
            ("131", "exceeds --max-cmyk-profile-bytes"),
            ("132", "invalid CMYK ICC header"),
        ],
    );
}

#[test]
fn exact_cmyk_budget_still_checks_the_icc_tag_bounds() {
    // A complete directory, but its only tag starts at EOF.
    let mut bytes = [0u8; 144];
    bytes[..4].copy_from_slice(&144u32.to_be_bytes());
    bytes[8] = 2;
    bytes[12..24].copy_from_slice(b"prtrCMYKLab ");
    bytes[36..40].copy_from_slice(b"acsp");
    bytes[128..132].copy_from_slice(&1u32.to_be_bytes());
    bytes[132..136].copy_from_slice(b"desc");
    bytes[136..140].copy_from_slice(&144u32.to_be_bytes());
    bytes[140..144].copy_from_slice(&8u32.to_be_bytes());
    check_cmyk_rejection(&bytes, Some(HTML), &[("144", "invalid ICC tag bounds")]);
}

#[test]
fn invalid_cmyk_profile_preserves_destination() {
    let dir = TempDir::new().unwrap();
    let html = dir.path().join("doc.html");
    let dest = dir.path().join("doc.pdf");
    std::fs::write(&html, HTML).unwrap();
    std::fs::write(&dest, b"previous").unwrap();
    let out = run_cli(&[
        "render",
        html.to_str().unwrap(),
        "--cmyk-profile",
        html.to_str().unwrap(),
        "-o",
        dest.to_str().unwrap(),
    ]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("CMYK ICC"));
    assert_eq!(std::fs::read(dest).unwrap(), b"previous");
}

#[test]
#[ignore = "requires Ghostscript CMYK profile and veraPDF"]
fn checked_cmyk_jpeg_keeps_the_compressed_samples() {
    let dir = TempDir::new().unwrap();
    let html = dir.path().join("doc.html");
    let jpeg = include_bytes!("../../fulgur/tests/data/inks.jpg");
    std::fs::write(dir.path().join("inks.jpg"), jpeg).unwrap();
    std::fs::write(
        &html,
        r#"<html lang="en"><title>Proof</title><img src="inks.jpg" alt="Ink patches"></html>"#,
    )
    .unwrap();
    for &args in RENDER_MODES {
        let out = Command::new(env!("CARGO_BIN_EXE_fulgur"))
            .arg("render")
            .arg(&html)
            .arg("--image")
            .arg(dir.path().join("inks.jpg"))
            .args(args)
            .args([
                "--cmyk-profile",
                &ghostscript::profile("default_cmyk"),
                "--pdf-a",
                "2b",
                "--verapdf",
            ])
            .arg(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))
            .args(["-o", "-"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.stdout.windows(jpeg.len()).any(|s| s == jpeg),
            "{args:?}"
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("/DefaultCMYK [/ICCBased"));
    }
}

#[test]
fn font_compression_is_opt_in_for_both_engines_and_streaming()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new().unwrap();
    let input = dir.path().join("fonts.html");
    std::fs::write(
        &input,
        r#"<!doctype html><meta charset="utf-8">
        <style>body {font-family: 'Noto Sans JP'} p+p {break-before: page}</style>
        <p>日本語</p><p>後続頁</p>"#,
    )
    .unwrap();
    let font = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/.fonts/NotoSansJP-Regular.otf"
    );
    for mode in RENDER_MODES {
        let mut baseline = None;
        for compressed in [false, true] {
            let mut args = vec!["render", input.to_str().unwrap(), "-o", "-", "--font", font];
            args.extend_from_slice(mode);
            if compressed {
                args.push("--pdf-compress-fonts");
            }
            let output = run_cli(&args);
            assert!(
                output.status.success(),
                "{args:?} {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let mut pdf = flpdf::Pdf::open_with_options(
                std::io::Cursor::new(output.stdout),
                flpdf::PdfOpenOptions {
                    repair: false,
                    ..Default::default()
                },
            )?;
            assert_eq!(
                flpdf::PageDocumentHelper::new(&mut pdf)
                    .get_all_pages()?
                    .len(),
                2
            );
            let mut decoded = [Vec::new(), Vec::new()];
            for (id, entry) in pdf.get_xref_table() {
                if !matches!(entry, flpdf::XrefEntry::Uncompressed { .. }) {
                    continue;
                }
                let object = pdf.get_object_handle(id);
                if object.type_name()? != "dictionary" {
                    continue;
                }
                for (key, streams) in [b"/FontFile3".as_slice(), b"/ToUnicode"]
                    .into_iter()
                    .zip(&mut decoded)
                {
                    let stream = object.try_get_key(key)?;
                    if stream.try_is_null()? {
                        continue;
                    }
                    let dict = stream.try_get_stream_dict()?;
                    if compressed {
                        assert_eq!(
                            dict.try_get_key(b"/Filter")?.try_get_name()?,
                            b"/FlateDecode",
                            "{args:?}"
                        );
                    } else {
                        assert!(!dict.try_has_key(b"/Filter")?, "{args:?}");
                    }
                    let data = stream.get_stream_data(flpdf::DecodeLevel::Generalized)?;
                    assert!(!data.is_empty());
                    streams.push(data);
                }
            }
            assert!(decoded.iter().all(|s| !s.is_empty()), "{args:?}");
            assert!(!pdf.any_warnings());
            if let Some(plain) = &baseline {
                assert!(plain == &decoded, "font streams changed with {args:?}");
            } else {
                baseline = Some(decoded);
            }
        }
    }
    Ok(())
}

#[test]
#[cfg(feature = "raikiri")]
fn raikiri_creation_date_keeps_the_offset_in_info_and_xmp() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = TempDir::new()?;
    let html = dir.path().join("report.html");
    std::fs::write(&html, HTML)?;
    for (date, expected) in [
        ("2026-10-07T01:02:03+09:00", "D:20261007010203+09'00"),
        ("2026-10-07T01:02:03-03:30", "D:20261007010203-03'30"),
    ] {
        for stream in [false, true] {
            let mut args = vec![
                "render",
                html.to_str().unwrap(),
                "--engine",
                "raikiri",
                "--creation-date",
                date,
                "-o",
                "-",
            ];
            if stream {
                args.push("--stream");
            }
            let output = run_cli(&args);
            assert!(
                output.status.success(),
                "{args:?} {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let mut pdf = flpdf::Pdf::open_with_options(
                std::io::Cursor::new(output.stdout),
                flpdf::PdfOpenOptions {
                    repair: false,
                    ..Default::default()
                },
            )?;
            let info = pdf.trailer().try_get_key(b"/Info")?;
            assert_eq!(
                info.try_get_key(b"/CreationDate")?.try_get_utf8_value()?,
                expected.as_bytes()
            );
            let xmp = pdf
                .root_handle()?
                .try_get_key(b"/Metadata")?
                .get_stream_data(flpdf::DecodeLevel::Generalized)?;
            assert!(
                std::str::from_utf8(&xmp)?
                    .contains(&format!("<xmp:CreateDate>{date}</xmp:CreateDate>"))
            );
            assert!(!pdf.any_warnings());
        }
    }
    Ok(())
}

#[test]
fn layout_limits_require_raikiri_before_io() {
    for flag in ["--max-dom-nodes", "--max-cascade-output-bytes"] {
        let result = run_cli(&["render", "missing.html", flag, "100", "-o", "-"]);
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stdout.is_empty());
        let err = String::from_utf8_lossy(&result.stderr);
        assert!(err.contains("require --engine raikiri"), "{err}");
    }
}

#[cfg(feature = "raikiri")]
#[test]
fn layout_limits_reach_files_and_templates() {
    let dir = TempDir::new().unwrap();
    let input = dir.path().join("index.html");
    let data = dir.path().join("data.json");
    let output = dir.path().join("index.pdf");
    std::fs::write(&data, "{}").unwrap();
    for stream in [false, true] {
        for template in [false, true] {
            let html = if template {
                "{% for i in range(30) %}<p>{{ i }}</p>{% endfor %}"
            } else {
                HTML
            };
            std::fs::write(&input, html).unwrap();
            let mut args = vec![
                "render",
                input.to_str().unwrap(),
                "--engine",
                "raikiri",
                "-o",
                output.to_str().unwrap(),
                "--creation-date",
                "2020",
            ];
            if stream {
                args.push("--stream");
            }
            if template {
                args.extend(["--data", data.to_str().unwrap()]);
            }
            let result = run_cli(&args);
            assert!(result.status.success(), "{:?}", result.stderr);
            let baseline = std::fs::read(&output).unwrap();
            for (flag, error) in [
                ("--max-dom-nodes", "DomNodes"),
                ("--max-cascade-output-bytes", "CascadeOutputBytes"),
            ] {
                for checked in [false, true] {
                    let mut reject = args.clone();
                    // Only the expanded loop exceeds twelve nodes.
                    let limit = if template && flag == "--max-dom-nodes" {
                        "12"
                    } else {
                        "1"
                    };
                    reject.extend([flag, limit]);
                    if checked {
                        reject.extend(["--pdf-ua", "--verapdf", "missing-verifier"]);
                    }
                    let result = run_cli(&reject);
                    let err = String::from_utf8_lossy(&result.stderr);
                    assert!(
                        !result.status.success() && err.contains(error),
                        "{reject:?} {err}"
                    );
                    assert_eq!(std::fs::read(&output).unwrap(), baseline);
                }
            }
            args.extend([
                "--max-dom-nodes",
                "200000",
                "--max-cascade-output-bytes",
                "536870912",
            ]);
            let result = run_cli(&args);
            assert!(result.status.success(), "{:?}", result.stderr);
            assert_eq!(std::fs::read(&output).unwrap(), baseline);
        }
    }
}

#[test]
fn schema_infers_boolean_from_stdin_data() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = TempDir::new().unwrap();
    let path = dir.path().join("template.html");
    std::fs::write(&path, "<p>{{ active }}</p>").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_fulgur"))
        .args(["template", "schema"])
        .arg(path)
        .args(["--data", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"active":true}"#)
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let schema: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(schema["properties"]["active"]["type"], "boolean");
}

#[cfg(feature = "raikiri")]
#[test]
fn layout_limits_reach_stdin_before_validation_or_output() {
    use std::io::Write;
    use std::process::Stdio;

    for (flag, reason) in [
        ("--max-dom-nodes", "DomNodes"),
        ("--max-cascade-output-bytes", "CascadeOutputBytes"),
    ] {
        for checked in [false, true] {
            let mut command = Command::new(env!("CARGO_BIN_EXE_fulgur"));
            command.args([
                "render", "--stdin", "--engine", "raikiri", flag, "1", "-o", "-",
            ]);
            if checked {
                command.args(["--pdf-ua", "--verapdf", "missing-verifier"]);
            }
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(HTML.as_bytes())
                .unwrap();
            let result = child.wait_with_output().unwrap();
            let err = String::from_utf8_lossy(&result.stderr);
            assert!(!result.status.success() && err.contains(reason), "{err}");
            assert!(result.stdout.is_empty());
        }
    }
}
