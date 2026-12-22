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
    live_page(false);
}
#[test]
fn tagged_page_before_input_eof() {
    live_page(true);
}
fn live_page(tagged: bool) {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("live.html");
    assert!(
        Command::new("mkfifo")
            .arg(&input)
            .status()
            .unwrap()
            .success()
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_fulgur"))
        .arg("render")
        .arg(&input)
        .args(tagged.then_some("--tagged"))
        .args(["--engine", "raikiri", "--stream", "-o", "-"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (tx, rx) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let producer = thread::spawn(move || {
        let mut file = fs::OpenOptions::new().write(true).open(input).unwrap();
        let head = format!(
            "<style>@page{{margin:40px;@bottom-center{{content:counter(pages)}}}}p{{break-after:page;border:2px dotted blue;background:linear-gradient(red,blue);box-shadow:1px 2px 3px gray}}</style><body>{}<!--{}",
            "<p>live</p>".repeat(8),
            "x".repeat(70000)
        );
        file.write_all(head.as_bytes()).unwrap();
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
    assert!(early.starts_with(b"%PDF-"));
    assert!(early.windows(11).any(|w| w == b"/Type /Page"));
    assert!(!early.windows(5).any(|w| w == b"%%EOF"));
    producer.join().unwrap();
    let pdf = consumer.join().unwrap();
    assert!(status.success());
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
