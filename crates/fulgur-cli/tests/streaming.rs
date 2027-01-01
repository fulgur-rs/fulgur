#![cfg(all(feature = "raikiri", unix))]
#[path = "../../../tests/fixtures/ghostscript.rs"]
mod ghostscript;

use std::{fs, process::Command};

#[path = "support/live_page.rs"]
mod live;
use live::live_page_with_profile;

/// Keep a named pipe open until an entire page has passed through stdout.
#[test]
fn page_before_input_eof() {
    live_page(false, false, None, None);
}
#[test]
fn tagged_page_before_input_eof() {
    live_page(true, false, None, None);
}

#[test]
fn pdf_versions_before_input_eof() {
    for version in ["1.4", "1.5", "1.6", "1.7", "2.0"] {
        live_page(true, false, None, Some(version));
    }
}
#[test]
#[ignore = "requires veraPDF"]
fn checked_page_before_input_eof() {
    live_page(true, true, None, Some("1.7"));
}
#[test]
#[ignore = "requires veraPDF"]
fn archive_page_before_input_eof() {
    for profile in [
        "1a", "1b", "2a", "2b", "2u", "3a", "3b", "3u", "4", "4e", "4f",
    ] {
        let version = match profile {
            "1a" | "1b" => "1.4",
            "4" | "4e" | "4f" => "2.0",
            _ => "1.7",
        };
        live_page(profile.ends_with('a'), false, Some(profile), Some(version));
        if profile.starts_with(['2', '3']) {
            live_page(true, true, Some(profile), None);
        }
    }
}
#[test]
#[ignore = "requires Ghostscript CMYK profile"]
fn ordinary_cmyk_page_before_input_eof() {
    live_page_with_profile(
        env!("CARGO_BIN_EXE_fulgur"),
        false,
        false,
        None,
        None,
        Some(&ghostscript::profile("default_cmyk")),
    );
}

#[test]
#[ignore = "requires Ghostscript CMYK profile and veraPDF"]
fn cmyk_page_before_input_eof() {
    live_page_with_profile(
        env!("CARGO_BIN_EXE_fulgur"),
        false,
        false,
        Some("2b"),
        Some("1.7"),
        Some(&ghostscript::profile("default_cmyk")),
    );
}

fn live_page(tagged: bool, checked: bool, archive: Option<&str>, version: Option<&str>) {
    live_page_with_profile(
        env!("CARGO_BIN_EXE_fulgur"),
        tagged,
        checked,
        archive,
        version,
        None,
    );
}

#[test]
fn bad_template_preserves_destination() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("bad.html");
    let data = dir.path().join("data.json");
    let output = dir.path().join("previous.pdf");
    fs::write(&input, "{% if %}").unwrap();
    fs::write(&data, "{}").unwrap();
    fs::write(&output, b"previous").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_fulgur"))
        .arg("render")
        .arg(input)
        .args(["--engine", "raikiri", "--stream", "--data"])
        .arg(data)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(fs::read(output).unwrap(), b"previous");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
}

#[test]
fn disconnected_stdout_fails() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    fs::write(&input, "<p>test</p>").unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let result = Command::new(env!("CARGO_BIN_EXE_fulgur"))
        .arg("render")
        .arg(input)
        .args(["--engine", "raikiri", "--stream", "-o", "-"])
        .stdout(writer)
        .status()
        .unwrap();
    assert!(!result.success());
}

#[test]
fn empty_verifier_report_never_publishes_a_completed_archive() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let data = dir.path().join("data.json");
    let payload = dir.path().join("payload.bin");
    let dest = dir.path().join("result.pdf");
    fs::write(
        &input,
        "<!doctype html><html lang=en><title>Report</title><p>Report {{ value }}</p>",
    )
    .unwrap();
    fs::write(&data, r#"{"value": "A"}"#).unwrap();
    // Exceed the stdout buffer before the verifier runs.
    fs::write(&payload, vec![0xa5; 192 * 1024]).unwrap();
    fs::write(&dest, b"previous").unwrap();
    for mode in [
        &["--engine", "blitz"][..],
        &["--engine", "raikiri"],
        &["--engine", "raikiri", "--stream"],
    ] {
        for (template, stdout) in [(false, true), (true, false), (true, true), (false, false)] {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_fulgur"));
            cmd.arg("render").arg(&input).args(mode);
            if template {
                cmd.arg("--data").arg(&data);
            }
            // An exit status of zero alone cannot establish conformance.
            cmd.args(["--pdf-a", "3b", "--verapdf", "true", "--attach"])
                .arg(&payload)
                .arg("-o");
            if !stdout {
                cmd.arg(&dest);
            } else {
                cmd.arg("-");
            }
            let result = cmd.output().unwrap();
            let error = String::from_utf8_lossy(&result.stderr);
            assert_eq!(result.status.code(), Some(1), "{mode:?} {error}");
            assert!(
                error.contains("inconclusive veraPDF result"),
                "{mode:?} {error}"
            );
            if !stdout {
                assert!(result.stdout.is_empty());
                assert_eq!(fs::read(&dest).unwrap(), b"previous");
            } else {
                let bytes = result.stdout;
                assert!(bytes.starts_with(b"%PDF-1.7"));
                assert!(bytes.as_chunks::<1024>().0.contains(&[0xa5; 1024]));
                for marker in ["pdfaid:part", "startxref", "%%EOF"] {
                    assert!(!bytes.windows(marker.len()).any(|w| w == marker.as_bytes()));
                }
            }
        }
    }
}

#[test]
fn checked_stdin_reports_each_failed_rule_without_replacing_output() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let dest = dir.path().join("result.pdf");
    let verifier = dir.path().join("verify");
    fs::write(&input, "<html lang=en><title>Report</title><p>Body</p>").unwrap();
    fs::write(&dest, b"previous").unwrap();
    fs::write(&verifier, r#"#!/bin/sh
cat >/dev/null
cat <<'XML'
<validationReport jobEndStatus="normal" profileName="PDF/UA-1 validation profile" isCompliant="false">
<details failedRules="2">
<rule status="failed" clause="7.1" testNumber="1"><description>First failure</description></rule>
<rule status="failed" clause="7.2" testNumber="3"><description>Second failure</description></rule>
</details></validationReport>
XML
exit 1
"#).unwrap();
    fs::set_permissions(&verifier, fs::Permissions::from_mode(0o700)).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_fulgur"))
        .args([
            "render",
            "--stdin",
            "--engine",
            "raikiri",
            "--pdf-ua",
            "--verapdf",
        ])
        .arg(verifier)
        .arg("-o")
        .arg(&dest)
        .stdin(fs::File::open(input).unwrap())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("PDF/UA-1 rule 7.1-1: First failure"),
        "{stderr}"
    );
    assert!(
        stderr.contains("PDF/UA-1 rule 7.2-3: Second failure"),
        "{stderr}"
    );
    assert!(result.stdout.is_empty());
    assert_eq!(fs::read(dest).unwrap(), b"previous");
}

#[test]
fn verifier_failure_preserves_output() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("test.html");
    let dest = dir.path().join("result.pdf");
    fs::write(&input, "<html lang=en><title>Report</title><p>Body</p>").unwrap();
    fs::write(&dest, b"previous").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_fulgur"))
        .arg("render")
        .arg(input)
        .args(["--engine", "raikiri", "--stream", "--pdf-ua", "--verapdf"])
        .arg(dir.path().join("missing"))
        .arg("-o")
        .arg(&dest)
        .output()
        .unwrap();
    assert_eq!(
        result.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(fs::read(dest).unwrap(), b"previous");
}

#[test]
#[ignore = "requires veraPDF"]
fn checked_template() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("test.html");
    let data = dir.path().join("test.json");
    fs::write(
        &input,
        "<html lang=en><title>Report</title><p>{{ value }}</p>",
    )
    .unwrap();
    fs::write(&data, r#"{"value":"Template"}"#).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_fulgur"))
        .arg("render")
        .arg(input)
        .arg("--pdf-compress-fonts")
        .arg("--data")
        .arg(data)
        .args(["--engine", "raikiri", "--stream", "--pdf-ua", "--verapdf"])
        .arg(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))
        .args(["-o", "-"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(result.stdout.windows(12).any(|w| w == b"pdfuaid:part"));
    let pdf = lopdf::Document::load_mem(&result.stdout).unwrap();
    assert!(pdf.extract_text(&[1]).unwrap().contains("Template"));
}

#[test]
#[ignore = "requires veraPDF"]
fn checked_rejection_reports_rule_and_preserves_destination() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("test.html");
    let dest = dir.path().join("test.pdf");
    fs::write(
        &input,
        "<html lang=en><body><p>Missing title</p></body></html>",
    )
    .unwrap();
    fs::write(&dest, b"previous").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_fulgur"))
        .arg("render")
        .arg(input)
        .args(["--engine", "raikiri", "--stream", "--pdf-ua", "--verapdf"])
        .arg(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))
        .arg("-o")
        .arg(&dest)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success(), "{stderr}");
    assert_eq!(fs::read(dest).unwrap(), b"previous");
    assert!(stderr.contains("PDF/UA-1 rule"), "{stderr}");
}

#[test]
#[ignore = "requires veraPDF"]
fn archive_templates() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("report.html");
    let data = dir.path().join("report.json");
    fs::write(
        &input,
        "<html lang=en><title>Report</title><p>{{ value }}</p></html>",
    )
    .unwrap();
    fs::write(&data, br#"{"value":"Archive"}"#).unwrap();
    for profile in [
        "1a", "1b", "2a", "2b", "2u", "3a", "3b", "3u", "4", "4e", "4f",
    ] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fulgur"));
        cmd.arg("render")
            .arg(&input)
            .arg("--data")
            .arg(&data)
            .args([
                "--engine",
                "raikiri",
                "--stream",
                "--pdf-a",
                profile,
                "--verapdf",
            ])
            .arg(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()));
        let attached = matches!(profile, "3b" | "4f");
        if attached {
            let total = fs::metadata(&data).unwrap().len() + fs::metadata(&input).unwrap().len();
            cmd.arg("--attach")
                .arg(&data)
                .arg("--attach")
                .arg(&input)
                .arg("--max-attachment-bytes")
                .arg(total.to_string());
        }
        let output = cmd.args(["-o", "-"]).output().unwrap();
        assert!(
            output.status.success(),
            "{profile} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let bytes = &output.stdout;
        assert!(bytes.windows(11).any(|w| w == b"pdfaid:part"));
        let doc = lopdf::Document::load_mem(bytes).unwrap();
        assert_eq!(
            doc.version,
            match profile.as_bytes()[0] {
                b'1' => "1.4",
                b'4' => "2.0",
                _ => "1.7",
            }
        );
        assert!(doc.extract_text(&[1]).unwrap().contains("Archive"));
        assert_eq!(
            doc.catalog().unwrap().has(b"StructTreeRoot"),
            profile.ends_with('a')
        );
        assert_eq!(doc.catalog().unwrap().has(b"AF"), attached);
        if attached {
            assert_eq!(
                doc.catalog()
                    .unwrap()
                    .get(b"AF")
                    .unwrap()
                    .as_array()
                    .unwrap()
                    .len(),
                2
            );
            assert!(bytes.windows(19).any(|w| w == br#"{"value":"Archive"}"#));
        }
    }
}

#[test]
fn archive_rejects_bad_options_before_input() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("kept.pdf");
    fs::write(&dest, b"keep").unwrap();
    for (args, message) in [
        (vec!["--pdf-a", "2b"], "--verapdf"),
        (vec!["--verapdf", "missing"], "--pdf-a"),
        (vec!["--pdf-a", "4f", "--verapdf", "missing"], "--attach"),
        (
            vec!["--pdf-a", "1b", "--pdf-ua", "--verapdf", "missing"],
            "incompatible",
        ),
        (
            vec![
                "--pdf-a",
                "2b",
                "--attach",
                "missing",
                "--verapdf",
                "missing",
            ],
            "--attach",
        ),
        (
            vec!["--pdf-a", "4", "--pdf-ua", "--verapdf", "missing"],
            "incompatible",
        ),
        (vec!["--pdf-a", "2z", "--verapdf", "missing"], "profile"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_fulgur"))
            .arg("render")
            .arg(dir.path().join("missing.html"))
            .args(["--engine", "raikiri", "--stream"])
            .args(&args)
            .arg("-o")
            .arg(&dest)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && err.contains(message),
            "{args:?} {err}"
        );
        assert!(output.stdout.is_empty());
        assert_eq!(fs::read(&dest).unwrap(), b"keep");
    }
}

#[test]
fn archive_rejects_duplicate_or_non_file_attachments() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("test.html");
    fs::write(&input, "<p>Report</p>").unwrap();
    for (other, reason) in [
        (&*input, "duplicate attachment"),
        (dir.path(), "regular file"),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_fulgur"))
            .arg("render")
            .arg(&input)
            .args([
                "--engine",
                "raikiri",
                "--stream",
                "--pdf-a",
                "4f",
                "--verapdf",
                "missing",
                "--attach",
            ])
            .arg(&input)
            .arg("--attach")
            .arg(other)
            .args(["-o", "-"])
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && err.contains(reason), "{err}");
        assert!(result.stdout.is_empty());
    }
}

#[test]
#[ignore = "requires veraPDF"]
fn archive_rejection_names_profile_and_preserves_destination() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("test.html");
    let output = dir.path().join("kept.pdf");
    fs::write(
        &input,
        "<html lang=en><title>Report</title><p style='opacity:0.5'>Transparent</p></html>",
    )
    .unwrap();
    fs::write(&output, "keep").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_fulgur"))
        .arg("render")
        .arg(&input)
        .args([
            "--engine",
            "raikiri",
            "--stream",
            "--pdf-a",
            "1b",
            "--verapdf",
        ])
        .arg(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&result.stderr);
    assert!(
        !result.status.success() && err.contains("PDF/A-1b rule"),
        "{err}"
    );
    assert_eq!(fs::read(output).unwrap(), b"keep");
}

#[test]
#[ignore = "requires veraPDF"]
fn checked_full_layout_keeps_late_styles_for_html_and_templates() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("report.html");
    let data = dir.path().join("data.json");
    fs::write(&data, r#"{"value":"Template"}"#).unwrap();
    for template in [true, false] {
        let content = if template { "{{ value }}" } else { "Document" };
        fs::write(&input, format!("<html lang=en><title>Report</title><body><p>Start</p><p class=end>{content}</p><style>.end{{break-before:page}}</style></body></html>")).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fulgur"));
        cmd.arg("render")
            .arg(&input)
            .args([
                "--engine",
                "raikiri",
                "--pdf-a",
                "3a",
                "--pdf-ua",
                "--verapdf",
            ])
            .arg(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))
            .arg("--attach")
            .arg(&data)
            .args(["-o", "-"]);
        if template {
            cmd.arg("--data").arg(&data);
        }
        let result = cmd.output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let pdf = lopdf::Document::load_mem(&result.stdout).unwrap();
        assert_eq!(pdf.get_pages().len(), 2);
        let text = pdf.extract_text(&[2]).unwrap();
        assert!(
            text.contains(if template { "Template" } else { "Document" }),
            "{text}"
        );
        assert!(pdf.catalog().unwrap().has(b"AF"));
        assert!(result.stdout.windows(12).any(|w| w == b"pdfuaid:part"));
        assert!(result.stdout.windows(11).any(|w| w == b"pdfaid:part"));
    }
}

#[test]
fn checked_stream_rejects_blitz_before_reading_input() {
    let out = Command::new(env!("CARGO_BIN_EXE_fulgur"))
        .args([
            "render",
            "missing.html",
            "--stream",
            "--pdf-ua",
            "--verapdf",
            "missing",
            "-o",
            "-",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--engine raikiri"));
}

#[test]
#[ignore = "requires veraPDF"]
fn checked_file_layout_resolves_its_own_name_as_an_internal_link() {
    same_file_link(true, false, false);
}

#[test]
fn file_layout_resolves_its_own_name_as_an_internal_link() {
    same_file_link(false, false, false);
}

#[test]
fn template_layout_resolves_its_own_name() {
    for stream in [false, true] {
        same_file_link(false, true, stream);
    }
}

#[test]
#[ignore = "requires veraPDF"]
fn checked_template_layout_resolves_its_own_name() {
    for stream in [false, true] {
        same_file_link(true, true, stream);
    }
}

fn same_file_link(checked: bool, template: bool, stream: bool) {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("report.html");
    fs::write(&input, "<html lang=en><title>Report</title><a href='report.html#end'>Next</a><p id=end style='break-before:page'>End</p></html>").unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fulgur"));
    cmd.arg("render").arg(&input).args(["--engine", "raikiri"]);
    if template {
        let data = dir.path().join("data.json");
        fs::write(&data, "{}").unwrap();
        cmd.arg("--data").arg(data);
    }
    if stream {
        cmd.arg("--stream");
    }
    if checked {
        cmd.args(["--pdf-a", "2b", "--verapdf"])
            .arg(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()));
    }
    let result = cmd.args(["-o", "-"]).output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let pdf = lopdf::Document::load_mem(&result.stdout).unwrap();
    let pages = pdf.get_pages();
    let first = pdf.get_dictionary(pages[&1]).unwrap();
    let annotation = first
        .get_deref(b"Annots", &pdf)
        .unwrap()
        .as_array()
        .unwrap()[0]
        .as_reference()
        .unwrap();
    let action = pdf
        .get_dictionary(annotation)
        .unwrap()
        .get_deref(b"A", &pdf)
        .unwrap()
        .as_dict()
        .unwrap();
    assert_eq!(action.get(b"S").unwrap().as_name().unwrap(), b"GoTo");
    let dest = action.get_deref(b"D", &pdf).unwrap().as_array().unwrap();
    assert_eq!(dest[0].as_reference().unwrap(), pages[&2]);
}

#[test]
fn css_image_limit_preserves_destination() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let dest = dir.path().join("result.pdf");
    fs::write(&dest, b"previous").unwrap();
    fs::write(
        dir.path().join("dot.png"),
        include_bytes!("../../../examples/list-style-image/bullet.png"),
    )
    .unwrap();
    let mut html = String::from("<style>div{width:8px;height:8px}</style>");
    for i in 0..257 {
        html.push_str(&format!(
            "<div style='background:url(dot.png?{i}) no-repeat'></div>"
        ));
    }
    fs::write(&input, html).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_fulgur"))
        .arg("render")
        .arg(input)
        .args(["--engine", "raikiri", "--stream", "-o"])
        .arg(&dest)
        .output()
        .unwrap();
    let message = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success());
    assert!(
        message.contains("image resource limit exceeded"),
        "{message}"
    );
    assert_eq!(fs::read(dest).unwrap(), b"previous");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
}

#[test]
fn pdf_cache_limits_allow_repeated_paints_without_a_validator() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("paint.html");
    let layer = r#"<div style="position:absolute;top:0;left:0;width:100px;height:50px;background-image:linear-gradient(to right,red,blue)"></div>"#;
    fs::write(&input, layer.repeat(3)).unwrap();
    for engine in [
        &["--engine", "raikiri", "--stream"][..],
        &["--engine", "blitz"],
    ] {
        for (limit, expected) in [("0", 3), ("1", 1)] {
            let result = Command::new(env!("CARGO_BIN_EXE_fulgur"))
                .arg("render")
                .arg(&input)
                .args(engine)
                .args([
                    "--pdf-version",
                    "1.6",
                    "--pdf-image-cache-limit",
                    "0",
                    "--pdf-paint-cache-limit",
                    limit,
                    "-o",
                    "-",
                ])
                .env("VERAPDF", dir.path().join("missing"))
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(result.stdout.starts_with(b"%PDF-1.6"));
            let pdf = String::from_utf8_lossy(&result.stdout);
            assert_eq!(
                pdf.matches("/ShadingType 2").count(),
                expected,
                "{engine:?}"
            );
        }
    }
}

#[test]
fn streaming_image_index_deduplicates_across_source_paths() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("images.html");
    let dot = include_bytes!("../../../examples/list-style-image/bullet.png");
    for name in ["a.png", "b.png"] {
        fs::write(dir.path().join(name), dot).unwrap();
    }
    fs::write(&input, "<img src='a.png'><img src='b.png'>").unwrap();
    let images = |limit: &str| {
        let result = Command::new(env!("CARGO_BIN_EXE_fulgur"))
            .arg("render")
            .arg(&input)
            .args([
                "--engine",
                "raikiri",
                "--stream",
                "--pdf-image-cache-limit",
                limit,
                "-o",
                "-",
            ])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8_lossy(&result.stdout)
            .matches("/Subtype /Image")
            .count()
    };
    let shared = images("1");
    assert!(shared > 0);
    assert_eq!(images("0"), 2 * shared);
}

#[test]
fn original_image_ids_respect_the_pdf_cache_limit_across_pages() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("images.html");
    fs::write(
        dir.path().join("inks.jpg"),
        include_bytes!("../../fulgur/tests/data/inks.jpg"),
    )
    .unwrap();
    fs::write(
        dir.path().join("dot.png"),
        include_bytes!("../../../examples/list-style-image/bullet.png"),
    )
    .unwrap();
    // Interleaving an ordinary PNG must not displace the direct JPEG handle.
    // Changing interpolation creates another resource for the same JPEG.
    fs::write(
        &input,
        "<style>p{break-after:page}</style>
        <p><img src='inks.jpg'></p><p><img src='dot.png'></p>
        <p><img src='inks.jpg'></p>
        <p><img style='image-rendering:pixelated' src='inks.jpg'></p>
        <p><img src='inks.jpg'></p>",
    )
    .unwrap();
    for (limit, expected) in [("0", 4), ("1", 3), ("2", 2)] {
        let out = Command::new(env!("CARGO_BIN_EXE_fulgur"))
            .arg("render")
            .arg(&input)
            .args([
                "--engine",
                "raikiri",
                "--stream",
                "--pdf-image-cache-limit",
                limit,
                "-o",
                "-",
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let pdf = String::from_utf8_lossy(&out.stdout);
        assert_eq!(pdf.matches("/DCTDecode").count(), expected, "limit {limit}");
    }
}

#[test]
fn stdin_page_before_eof() {
    live::live_stdin(env!("CARGO_BIN_EXE_fulgur"), false);
}

#[test]
#[ignore = "requires veraPDF"]
fn checked_stdin_page_before_eof() {
    live::live_stdin(env!("CARGO_BIN_EXE_fulgur"), true);
}

#[test]
fn stdin_template_resolves_local_assets() {
    live::stdin_template(env!("CARGO_BIN_EXE_fulgur"));
}

#[test]
fn invalid_template_stdin_is_an_input_error() {
    use std::io::Write;
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("input.html"), "{{ name }}").unwrap();
    fs::write(dir.path().join("data.json"), "{}").unwrap();
    for args in [
        ["--stdin", "--data", "data.json"],
        ["input.html", "--data", "-"],
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_fulgur"))
            .current_dir(dir.path())
            .arg("render")
            .args(args)
            .args(["--engine", "raikiri", "--stream", "-o", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&[0xff]).unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("stdin") && !error.contains("panicked"),
            "{error}"
        );
    }
}

#[test]
fn checked_stdin_verifier_failure_preserves_existing_file() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("report.pdf");
    fs::write(&output, b"previous").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_fulgur"))
        .args([
            "render",
            "--engine",
            "raikiri",
            "--stdin",
            "--stream",
            "--pdf-ua",
            "--verapdf",
            "false",
            "-o",
        ])
        .arg(&output)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            b"<html lang=en><title>Report</title><body><h1>Report</h1><p>Body</p></body></html>",
        )
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(1));
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(error.contains("veraPDF result"), "{error}");
    assert_eq!(fs::read(output).unwrap(), b"previous");
}

#[test]
fn attachment_budget_rejects_combined_length_before_output() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("test.html");
    let first = dir.path().join("first.bin");
    let second = dir.path().join("second.bin");
    fs::write(&input, "<p>Report</p>").unwrap();
    fs::write(&first, b"abc").unwrap();
    fs::write(&second, b"de").unwrap();
    for engine in ["blitz", "raikiri"] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fulgur"));
        cmd.arg("render").arg(&input).args(["--engine", engine]);
        if engine == "raikiri" {
            cmd.arg("--stream");
        }
        let output = cmd
            .args(["--pdf-a", "4f", "--verapdf", "missing", "--attach"])
            .arg(&first)
            .arg("--attach")
            .arg(&second)
            .args(["--max-attachment-bytes", "4", "-o", "-"])
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(error.contains("exceed --max-attachment-bytes"), "{error}");
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn contradictory_verifier_success_cannot_publish_a_ua_claim() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let verifier = dir.path().join("verifier");
    fs::write(
        &verifier,
        r#"#!/bin/sh
cat >/dev/null
cat <<'XML'
<report>
  <validationReport jobEndStatus="normal" profileName="PDF/UA-1 validation profile" isCompliant="true">
    <details failedRules="0" failedChecks="0"/>
  </validationReport>
  <batchSummary totalJobs="1" failedToParse="0" encrypted="0" outOfMemory="0" veraExceptions="1">
    <validationReports compliant="1" nonCompliant="0" failedJobs="0">1</validationReports>
  </batchSummary>
</report>
XML
"#,
    )
    .unwrap();
    fs::set_permissions(&verifier, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        dir.path().join("input.html"),
        "<html lang=en><title>Report</title><p>Body</p></html>",
    )
    .unwrap();
    let target = dir.path().join("report.pdf");
    fs::write(&target, b"previous").unwrap();
    for dest in ["report.pdf", "-"] {
        let result = Command::new(env!("CARGO_BIN_EXE_fulgur"))
            .current_dir(dir.path())
            .args([
                "render",
                "input.html",
                "--engine",
                "raikiri",
                "--stream",
                "--pdf-ua",
                "--verapdf",
            ])
            .arg(&verifier)
            .args(["-o", dest])
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains("veraPDF result"), "{error}");
        assert_eq!(fs::read(&target).unwrap(), b"previous");
        if dest == "-" {
            assert!(result.stdout.starts_with(b"%PDF-"));
            let pdf = String::from_utf8_lossy(&result.stdout);
            assert!(!pdf.contains("pdfuaid:part"));
            assert!(!pdf.contains("startxref"));
        }
    }
}
