use std::{
    fs,
    io::{Read, Write},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

pub fn live_page_with_profile(
    binary: &str,
    tagged: bool,
    checked: bool,
    archive: Option<&str>,
    version: Option<&str>,
    icc: Option<&str>,
) {
    const INKS: &[u8] = include_bytes!("../../../fulgur/tests/data/inks.jpg");
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("live.html");
    assert!(
        Command::new("mkfifo")
            .arg(&input)
            .status()
            .unwrap()
            .success()
    );
    let mut cmd = Command::new(binary);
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
