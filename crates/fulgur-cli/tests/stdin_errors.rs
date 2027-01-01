use std::io::Write;
use std::process::{Command, Output, Stdio};

#[test]
fn invalid_utf8_on_stdin_reports_an_input_error_without_output() {
    let dir = tempfile::tempdir().unwrap();
    let template = dir.path().join("template.html");
    std::fs::write(&template, "<p>{{ name }}</p>").unwrap();
    let path = template.to_str().unwrap();
    for args in [
        &["render", "--stdin", "-o", "-"][..],
        &["render", path, "--data", "-", "-o", "-"],
        &["template", "schema", path, "--data", "-"],
    ] {
        let out = run_with_stdin(args, &[0xff]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {stderr}");
        assert!(stderr.contains("Error reading stdin"), "{args:?}: {stderr}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
}

#[test]
fn trailing_json_on_stdin_fails_before_publishing_any_pdf() {
    let dir = tempfile::tempdir().unwrap();
    let template = dir.path().join("template.html");
    let target = dir.path().join("report.pdf");
    std::fs::write(&template, "<p>{{ name }}</p>").unwrap();
    std::fs::write(&target, b"previous").unwrap();
    for output in ["-", target.to_str().unwrap()] {
        let out = run_with_stdin(
            &[
                "render",
                template.to_str().unwrap(),
                "--data",
                "-",
                "-o",
                output,
            ],
            br#"{"name":"Ada"} {}"#,
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{stderr}");
        assert!(stderr.contains("Error parsing JSON"), "{stderr}");
        assert!(out.stdout.is_empty());
        assert_eq!(std::fs::read(&target).unwrap(), b"previous");
    }
}

fn run_with_stdin(args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fulgur"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}
