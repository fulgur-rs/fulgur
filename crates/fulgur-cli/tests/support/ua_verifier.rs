//! The test suite uses VERAPDF to locate an external validator. Ordinary
//! CLI output must never use the test environment to start a subprocess.
use std::{fs, process::Command};

pub fn ordinary_output(binary: &str, engines: &[&str]) {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("report.html");
    fs::write(
        &input,
        "<html lang=en><title>Report</title><body><h1>Report</h1></body></html>",
    )
    .unwrap();
    for engine in engines {
        for stream in [false, true] {
            if stream && *engine != "raikiri" {
                continue;
            }
            for tagged in [false, true] {
                let result = Command::new(binary)
                    .env("VERAPDF", dir.path().join("missing-verifier"))
                    .arg("render")
                    .args(stream.then_some("--stream"))
                    .arg(&input)
                    .args(["--engine", engine, "-o", "-"])
                    .args(tagged.then_some("--tagged"))
                    .output()
                    .unwrap();
                assert!(result.status.success(), "{engine}: {:?}", result.stderr);
                let doc = lopdf::Document::load_mem(&result.stdout).unwrap();
                assert_eq!(doc.catalog().unwrap().has(b"StructTreeRoot"), tagged);
                let pdf = String::from_utf8_lossy(&result.stdout);
                assert!(!pdf.contains("pdfuaid:part") && !pdf.contains("pdfaid:part"));
            }
        }
    }
}
