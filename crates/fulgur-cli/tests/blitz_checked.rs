use std::{fs, process::Command};

#[test]
#[ignore = "requires veraPDF"]
fn blitz_checked_template_and_combined_profiles() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("test.html");
    let data = dir.path().join("data.json");
    fs::write(&input,"<!doctype html><html lang=en><title>Report</title><style>@page { size: A4; margin: 20mm; @bottom-center { content: 'Page ' counter(page); } }body{background:#eee}</style><body><h1>Title</h1><table><tr><th scope=col>Header</th></tr><tr><td>Value</td></tr></table><p>{{ value }}</p><p style='break-before:page'>End</p></html>").unwrap();
    fs::write(&data, r#"{"value":"Template"}"#).unwrap();
    for extra in [&[][..], &["--pdf-a", "2a", "--pdf-compress-fonts"][..]] {
        let result = Command::new(env!("CARGO_BIN_EXE_fulgur"))
            .arg("render")
            .arg(&input)
            .arg("--data")
            .arg(&data)
            .args(["--engine", "blitz", "--pdf-ua", "--verapdf"])
            .arg(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))
            .args(extra)
            .args(["-o", "-"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let pdf = lopdf::Document::load_mem(&result.stdout).unwrap();
        assert_eq!(pdf.get_pages().len(), 2);
        assert!(pdf.extract_text(&[1]).unwrap().contains("Template"));
        let s = String::from_utf8_lossy(&result.stdout);
        assert!(s.contains("pdfuaid:part"));
        assert_eq!(s.contains("pdfaid:part"), !extra.is_empty());
    }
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
        .args(["--engine", "blitz", "--pdf-ua", "--verapdf"])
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
