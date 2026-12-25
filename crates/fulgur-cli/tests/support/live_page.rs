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
    run(binary, tagged, checked, archive, version, icc, None);
}

pub fn live_stdin(binary: &str, checked: bool) {
    run(binary, true, checked, None, None, None, Some(0));
    if !checked {
        run(binary, true, false, None, None, None, Some(32 * 1024));
        run(binary, true, false, None, None, None, Some(256 * 1024));
    }
}

fn run(
    binary: &str,
    tagged: bool,
    checked: bool,
    archive: Option<&str>,
    version: Option<&str>,
    icc: Option<&str>,
    stdin_padding: Option<usize>,
) {
    const INKS: &[u8] = include_bytes!("../../../fulgur/tests/data/inks.jpg");
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("live.html");
    let mut cmd = Command::new(binary);
    cmd.arg("render");
    let (lang, font, first, last) = if stdin_padding.is_some() {
        cmd.arg("--stdin").stdin(Stdio::piped());
        cmd.arg("--font").arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/.fonts/NotoSansJP-Regular.otf"
        ));
        ("ja", "font-family:'Noto Sans JP';", "日本", "語末")
    } else {
        assert!(
            Command::new("mkfifo")
                .arg(&input)
                .status()
                .unwrap()
                .success()
        );
        cmd.arg(&input);
        ("en", "", "live", "tail")
    };
    let image = if let Some(profile) = icc {
        cmd.args(["--cmyk-profile", profile, "--max-cmyk-profile-bytes"])
            .arg(fs::metadata(profile).unwrap().len().to_string());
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
            cmd.arg("--attach")
                .arg(data)
                .args(["--max-attachment-bytes", "8"]);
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
    let pipe = child.stdin.take();
    let producer = thread::spawn(move || {
        let mut file: Box<dyn Write> = match pipe {
            Some(stdin) => Box::new(stdin),
            None => Box::new(fs::OpenOptions::new().write(true).open(input).unwrap()),
        };
        let head = format!(
            "<html lang={lang}><meta charset=utf-8><title>Report</title><style>@page{{margin:40px;@bottom-center{{content:counter(pages)}}}}p{{{font}break-after:page;border:2px dotted blue;background:linear-gradient(red,blue);box-shadow:1px 2px 3px gray}}</style><body>{image}{}<!--",
            format!("<p>{first}</p>").repeat(8),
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
        // A long comment can fill multiple pipe reads before any text.
        if let Some(padding) = stdin_padding.filter(|&n| n > 0) {
            write!(file, "<!--{}-->", "x".repeat(padding)).unwrap();
        }
        assert!(head.len() < 1024);
        // Pause inside the first UTF-8 character of the final paragraph on
        // stdin. The previous pages must not wait for the remaining bytes.
        let ending = format!("--><p>{last}</p></body>");
        let split = if stdin_padding.is_some() {
            "--><p>".len() + 1
        } else {
            0
        };
        let (lead, tail) = ending.as_bytes().split_at(split);
        let mut prefix = head.into_bytes();
        prefix.extend_from_slice(lead);
        file.write_all(&prefix).unwrap();
        wait.recv_timeout(Duration::from_secs(30)).unwrap();
        file.write_all(tail).unwrap();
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
    // Keep the independent text extraction check. Use the original xref
    // without recovery to locate the exact encoded streams in the prefix.
    let text = lopdf::Document::load_mem(&pdf).unwrap();
    assert!(text.extract_text(&[1]).unwrap().contains(first));
    assert!(text.extract_text(&[9]).unwrap().contains(last));
    let mut document = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(pdf),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )
    .unwrap();
    let pages = flpdf::PageDocumentHelper::new(&mut document)
        .get_all_pages()
        .unwrap();
    assert_eq!(pages.len(), 9);
    assert_eq!(
        document
            .root_handle()
            .unwrap()
            .try_has_key(b"/StructTreeRoot")
            .unwrap(),
        tagged
    );
    document.get_all_objects().unwrap();
    let xref = document.get_xref_table();
    let streams = pages[0].get_page_contents().unwrap();
    assert!(!streams.is_empty());
    let mut marked = false;
    for stream in streams {
        let id = stream.object_ref().unwrap();
        let flpdf::XrefEntry::Uncompressed { offset } = xref[&id] else {
            panic!("missing stream offset")
        };
        let raw = stream.get_raw_stream_data().unwrap();
        assert!(!raw.is_empty());
        let prefix = &early[usize::try_from(offset).unwrap()..];
        assert!(prefix.starts_with(format!("{} {} obj", id.number, id.generation).as_bytes()));
        let start = prefix.windows(7).position(|w| w == b"stream\n").unwrap() + 7;
        assert_eq!(
            prefix.get(start..start + raw.len()),
            Some(raw.as_slice()),
            "incomplete first page content"
        );
        if tagged {
            let content = stream
                .get_stream_data(flpdf::DecodeLevel::Generalized)
                .unwrap();
            marked |= String::from_utf8_lossy(&content).contains("/MCID 0");
        }
    }
    assert!(!tagged || marked);
    assert!(!document.any_warnings());
}

pub fn stdin_template(binary: &str) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("data.json"), br#"{"name":"Report"}"#).unwrap();
    fs::write(
        dir.path().join("inks.jpg"),
        include_bytes!("../../../fulgur/tests/data/inks.jpg"),
    )
    .unwrap();
    let mut child = Command::new(binary)
        .current_dir(dir.path())
        .args([
            "render",
            "--stdin",
            "--engine",
            "raikiri",
            "--stream",
            "--data",
            "data.json",
            "-o",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"<p>{{ name }}</p><img src='inks.jpg' width='30' height='30'>")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let pdf = lopdf::Document::load_mem(&output.stdout).unwrap();
    assert!(pdf.extract_text(&[1]).unwrap().contains("Report"));
    assert!(
        pdf.objects
            .values()
            .any(|obj| obj.as_stream().is_ok_and(|s| s
                .dict
                .get(b"Subtype")
                .and_then(lopdf::Object::as_name)
                .ok()
                == Some(b"Image")))
    );
}
