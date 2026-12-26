//! Parser diagnostics must never prefix the PDF sent through a pipe.
#![cfg(any(unix, windows))]

use std::process::Command;

#[test]
fn recovered_html_keeps_pdf_stdout_clean() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("recover.html");
    // Omit the doctype and close a non-existent element to trigger recovery.
    std::fs::write(&path, "<p>visible</p></section>").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_fulgur"))
        .arg("render")
        .arg(&path)
        .args(["-o", "-"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(out.stdout.starts_with(b"%PDF-"));
    assert!(out.stdout.trim_ascii_end().ends_with(b"%%EOF"));
    assert!(stderr.contains("ERROR:"), "{stderr}");
}
