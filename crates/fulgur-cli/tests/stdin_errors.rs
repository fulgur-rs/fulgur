use std::io::Write;
use std::process::{Command, Stdio};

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
        let mut child = Command::new(env!("CARGO_BIN_EXE_fulgur"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&[0xff]).unwrap();
        let out = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {stderr}");
        assert!(stderr.contains("Error reading stdin"), "{args:?}: {stderr}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
}
