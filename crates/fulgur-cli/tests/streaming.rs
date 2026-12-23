#![cfg(all(feature = "raikiri", unix))]
use std::{
    fs,
    io::{Read, Write},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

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
#[ignore = "requires Ghostscript CMYK profile and veraPDF"]
fn cmyk_page_before_input_eof() {
    live_page_with_profile(
        false,
        false,
        Some("2b"),
        Some("1.7"),
        Some("/usr/share/ghostscript/iccprofiles/default_cmyk.icc"),
    );
}

fn live_page(tagged: bool, checked: bool, archive: Option<&str>, version: Option<&str>) {
    live_page_with_profile(tagged, checked, archive, version, None);
}

fn live_page_with_profile(
    tagged: bool,
    checked: bool,
    archive: Option<&str>,
    version: Option<&str>,
    icc: Option<&str>,
) {
    const INKS: &[u8] = include_bytes!("../../fulgur/tests/data/inks.jpg");
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("live.html");
    assert!(
        Command::new("mkfifo")
            .arg(&input)
            .status()
            .unwrap()
            .success()
    );
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fulgur"));
    cmd.arg("render").arg(&input);
    let image = if let Some(profile) = icc {
        cmd.args(["--cmyk-profile", profile]);
        fs::write(dir.path().join("inks.jpg"), INKS).unwrap();
        "<img src='inks.jpg' alt='Swatches'>"
    } else {
        ""
    };
    if let Some(v) = version {
        cmd.args(["--pdf-version", v]);
    }
    if checked {
        cmd.arg("--pdf-ua");
    }
    if let Some(profile) = archive {
        cmd.args(["--pdf-a", profile]);
        if profile == "4f" {
            let data = dir.path().join("data.txt");
            fs::write(&data, "Evidence").unwrap();
            cmd.arg("--attach").arg(data);
        }
    }
    if checked || archive.is_some() {
        cmd.arg("--verapdf")
            .arg(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()));
    }
    let mut child = cmd
        .args((tagged && !checked && archive.is_none()).then_some("--tagged"))
        .args(["--engine", "raikiri", "--stream", "-o", "-"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (tx, rx) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let opaque_only = matches!(archive, Some("1a" | "1b"));
    let producer = thread::spawn(move || {
        let mut file = fs::OpenOptions::new().write(true).open(input).unwrap();
        let head = format!(
            "<html lang=en><title>Report</title><style>@page{{margin:40px;@bottom-center{{content:counter(pages)}}}}p{{break-after:page;border:2px dotted blue;background:linear-gradient(red,blue);box-shadow:1px 2px 3px gray}}</style><body>{image}{}<!--{}",
            "<p>live</p>".repeat(8),
            "x".repeat(70000)
        );
        // The shadow uses transparency, which is forbidden in PDF/A-1.
        let head = if opaque_only {
            head.replace(
                "background:linear-gradient(red,blue);box-shadow:1px 2px 3px gray",
                "background:white",
            )
        } else {
            head
        };
        // Stop exactly at the first layout checkpoint, with no next read.
        file.write_all(&head.as_bytes()[..64 * 1024]).unwrap();
        wait.recv_timeout(Duration::from_secs(30)).unwrap();
        file.write_all(b"--><p>tail</p></body>").unwrap();
    });
    let mut reader = child.stdout.take().unwrap();
    let consumer = thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut buf = [0; 8192];
        let mut ready = false;
        loop {
            let n = reader.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
            if !ready
                && bytes.windows(9).any(|w| w == b"endstream")
                && bytes.windows(11).any(|w| w == b"/Type /Page")
            {
                ready = true;
                let _ = tx.send(bytes.clone());
            }
        }
        bytes
    });
    let early = rx.recv_timeout(Duration::from_secs(15));
    let _ = release.send(());
    if early.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().unwrap();
    let early = early.expect("no complete page reached the pipe while input was open");
    assert!(early.starts_with(format!("%PDF-{}", version.unwrap_or("1.7")).as_bytes()));
    assert!(early.windows(11).any(|w| w == b"/Type /Page"));
    assert!(!early.windows(5).any(|w| w == b"%%EOF"));
    if icc.is_some() {
        assert!(early.windows(INKS.len()).any(|w| w == INKS));
        assert!(String::from_utf8_lossy(&early).contains("/DefaultCMYK [/ICCBased"));
    }
    producer.join().unwrap();
    let pdf = consumer.join().unwrap();
    assert!(status.success(), "archive {archive:?}, UA {checked}");
    assert_eq!(pdf.windows(12).any(|w| w == b"pdfuaid:part"), checked);
    assert_eq!(
        pdf.windows(11).any(|w| w == b"pdfaid:part"),
        archive.is_some()
    );
    assert!(pdf.ends_with(b"%%EOF\n"));
    let document = lopdf::Document::load_mem(&pdf).unwrap();
    assert_eq!(document.get_pages().len(), 9);
    assert_eq!(document.catalog().unwrap().has(b"StructTreeRoot"), tagged);
    if tagged {
        let content = document.get_page_content(document.get_pages()[&1]);
        assert!(String::from_utf8_lossy(&content).contains("/MCID 0"));
    }
    assert!(document.extract_text(&[1]).unwrap().contains("live"));
    // Image and shading streams can precede the first page. Only the
    // contents referenced by the finished page prove its body arrived.
    let ids = document.get_page_contents(document.get_pages()[&1]);
    assert!(!ids.is_empty());
    for id in ids {
        let Some(lopdf::xref::XrefEntry::Normal { offset, .. }) =
            document.reference_table.get(id.0)
        else {
            panic!("missing stream offset")
        };
        let stream = document.get_object(id).unwrap().as_stream().unwrap();
        assert!(!stream.content.is_empty());
        let prefix = early
            .get(*offset as usize..)
            .expect("content starts before EOF");
        assert!(
            prefix
                .windows(stream.content.len())
                .any(|bytes| bytes == stream.content),
            "incomplete first page content"
        );
    }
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
            cmd.arg("--attach").arg(&data).arg("--attach").arg(&input);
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
