//! Check page delivery during expansion, after MiniJinja has parsed the source.
use std::io::Write;
use std::process::{Command, Output, Stdio};

const TEMPLATE: &str = r#"<style>@page{size:300px 240px;margin:32px;@bottom-center{content:counter(pages)}}
        p{break-after:page}</style>
        {% for i in range(8) %}<p><a href="template.html#end">Live {{ i }}</a></p>{% endfor %}
        <!--{% for i in range(70000) %}x{% endfor %}-->
        {% if fail %}{{ missing() }}{% endif %}<p id=end>Tail</p>"#;

pub fn check(binary: &str) -> Result<(), Box<dyn std::error::Error>> {
    for stdin_template in [false, true] {
        let dir = tempfile::tempdir()?;
        if !stdin_template {
            // Use a distinct filename to catch accidental fallback to the stdin name.
            std::fs::write(
                dir.path().join("live.html"),
                TEMPLATE.replace("template.html#end", "live.html#end"),
            )?;
        }
        let render = |data: &str, stream: bool| -> std::io::Result<Output> {
            let mut command = Command::new(binary);
            command.current_dir(dir.path()).args([
                "render",
                "--engine",
                "raikiri",
                "--tagged",
                "-o",
                "-",
                "--creation-date",
                "2020",
            ]);
            if stream {
                command.arg("--stream");
            }
            let input = if stdin_template {
                std::fs::write(dir.path().join("data.json"), data)?;
                command.args(["--stdin", "--data", "data.json"]);
                TEMPLATE
            } else {
                command.args(["live.html", "--data", "-"]);
                data
            };
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            child.stdin.take().unwrap().write_all(input.as_bytes())?;
            child.wait_with_output()
        };
        let early = render(r#"{"fail":true}"#, true)?;
        let error = String::from_utf8_lossy(&early.stderr);
        assert!(
            !early.status.success() && error.contains("missing"),
            "{error}"
        );
        assert!(early.stdout.starts_with(b"%PDF-"), "{error}");
        assert!(!early.stdout.windows(5).any(|s| s == b"%%EOF"));
        for stream in [true, false] {
            let result = render(r#"{"fail":false}"#, stream)?;
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            verify_document(stream.then_some(early.stdout.as_slice()), result.stdout)?;
        }
    }
    Ok(())
}

fn verify_document(
    early: Option<&[u8]>,
    complete: Vec<u8>,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(prefix) = early {
        assert!(complete.starts_with(prefix));
    }
    assert!(
        lopdf::Document::load_mem(&complete)?
            .extract_text(&[1])?
            .contains("Live 0")
    );
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(complete),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let pages = flpdf::PageDocumentHelper::new(&mut pdf).get_all_pages()?;
    assert_eq!(pages.len(), 9);
    let links = pages[0]
        .try_get_key(b"/Annots")?
        .try_get_array_as_vector()?;
    let action = links[0].try_get_key(b"/A")?;
    assert_eq!(action.try_get_key(b"/S")?.try_get_name()?, b"/GoTo");
    let dest = action.try_get_key(b"/D")?.try_get_array_as_vector()?;
    assert_eq!(
        dest[0].object_ref().unwrap(),
        pages[8].object_ref().unwrap()
    );

    // Match the encoded first page at its xref offset, excluding headers
    // or a matching stream elsewhere in the partial document.
    pdf.get_all_objects()?;
    let Some(early) = early else {
        assert!(!pdf.any_warnings());
        return Ok(());
    };
    let xref = pdf.get_xref_table();
    let streams = pages[0].get_page_contents()?;
    assert!(!streams.is_empty());
    for stream in streams {
        let flpdf::XrefEntry::Uncompressed { offset } = xref[&stream.object_ref().unwrap()] else {
            panic!("missing page content offset");
        };
        let body = stream.get_raw_stream_data()?;
        assert!(!body.is_empty());
        let prefix = &early[usize::try_from(offset)?..];
        let start = prefix.windows(7).position(|s| s == b"stream\n").unwrap() + 7;
        assert_eq!(prefix.get(start..start + body.len()), Some(body.as_slice()));
    }
    assert!(!pdf.any_warnings());
    Ok(())
}
