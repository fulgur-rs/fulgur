use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Output};

const HTML: &str = "<!doctype html><html><body><p>Hello</p></body></html>";

fn command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_fulgur-dev"))
}

fn run(input: &Path, output: &Path, engine: Option<&str>, cwd: &Path) -> Output {
    run_with_args(input, output, engine, cwd, &[])
}

fn run_with_args(
    input: &Path,
    output: &Path,
    engine: Option<&str>,
    cwd: &Path,
    args: &[&OsStr],
) -> Output {
    let mut cmd = command();
    cmd.current_dir(cwd)
        .arg("render")
        .arg(input)
        .arg("-o")
        .arg(output);
    if let Some(engine) = engine {
        cmd.arg("--engine").arg(engine);
    }
    cmd.args(args).output().unwrap()
}

fn load_pdf(path: &Path) -> lopdf::Document {
    let bytes = std::fs::read(path).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    lopdf::Document::load_mem(&bytes).unwrap()
}

#[test]
fn blitz_selection_writes_pdf() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(&input, HTML).unwrap();
    let result = run(&input, &output, Some("blitz"), dir.path());
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(load_pdf(&output).get_pages().len(), 1);
}

#[test]
fn default_engine_is_blitz() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(&input, HTML).unwrap();
    let result = run(&input, &output, None, dir.path());
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(load_pdf(&output).get_pages().len(), 1);
}

#[test]
fn blitz_resolves_stylesheet_relative_to_input() {
    let dir = tempfile::tempdir().unwrap();
    let child = dir.path().join("child");
    std::fs::create_dir(&child).unwrap();
    std::fs::write(child.join("input.html"), "<!doctype html><html><head><link rel=stylesheet href=page.css></head><body><p>Hello</p></body></html>").unwrap();
    std::fs::write(
        child.join("page.css"),
        "@page { size: 200pt 300pt; margin:0 }",
    )
    .unwrap();
    let output = dir.path().join("output.pdf");
    let result = run(
        Path::new("child/input.html"),
        &output,
        Some("blitz"),
        dir.path(),
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let pdf = load_pdf(&output);
    let page_id = *pdf.get_pages().values().next().unwrap();
    let rect = pdf
        .get_dictionary(page_id)
        .unwrap()
        .get(b"MediaBox")
        .unwrap()
        .as_array()
        .unwrap();
    let number = |value: &lopdf::Object| match value {
        lopdf::Object::Integer(n) => *n as f64,
        lopdf::Object::Real(n) => f64::from(*n),
        other => panic!("expected PDF number, got {other:?}"),
    };
    assert!((number(&rect[2]) - number(&rect[0]) - 200.0).abs() < 0.1);
    assert!((number(&rect[3]) - number(&rect[1]) - 300.0).abs() < 0.1);
}

#[test]
fn raikiri_selection_writes_pdf() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(&input, HTML).unwrap();
    let result = run(&input, &output, Some("raikiri"), dir.path());
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(load_pdf(&output).get_pages().len(), 1);
}

#[test]
fn backend_failure_preserves_existing_output() {
    let dir = tempfile::tempdir().unwrap();
    // A directory cannot be read as an HTML file, so both backends fail.
    let input = dir.path().join("input-dir");
    std::fs::create_dir(&input).unwrap();
    let output = dir.path().join("output.pdf");
    std::fs::write(&output, b"keep me").unwrap();
    for engine in ["blitz", "raikiri"] {
        let result = run(&input, &output, Some(engine), dir.path());
        assert!(!result.status.success(), "{engine}");
        assert_eq!(std::fs::read(&output).unwrap(), b"keep me", "{engine}");
    }
}

#[test]
fn missing_input_does_not_create_or_overwrite_output() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("missing.html");
    for engine in ["blitz", "raikiri"] {
        let new_output = dir.path().join(format!("new-{engine}.pdf"));
        let result = run(&input, &new_output, Some(engine), dir.path());
        assert!(!result.status.success());
        assert!(!new_output.exists());
        let existing_output = dir.path().join(format!("existing-{engine}.pdf"));
        std::fs::write(&existing_output, b"keep me").unwrap();
        let result = run(&input, &existing_output, Some(engine), dir.path());
        assert!(!result.status.success());
        assert_eq!(std::fs::read(&existing_output).unwrap(), b"keep me");
    }
}

#[test]
fn unknown_engine_is_argument_error() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(&input, HTML).unwrap();
    std::fs::write(&output, b"keep me").unwrap();
    let result = run(&input, &output, Some("unknown"), dir.path());
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("blitz") && stderr.contains("raikiri"));
    assert_eq!(std::fs::read(&output).unwrap(), b"keep me");
}

#[test]
fn required_arguments_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(&input, HTML).unwrap();
    let missing_input = command()
        .arg("render")
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(!missing_input.status.success());
    assert!(!output.exists());
    let missing_output = command().arg("render").arg(&input).output().unwrap();
    assert!(!missing_output.status.success());
}

// macOS file systems (APFS) only accept UTF-8 file names, so a path with a
// non-UTF-8 byte cannot be created there; other Unix systems store raw bytes.
#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn non_utf8_paths_work() {
    use std::os::unix::ffi::OsStringExt;
    let dir = tempfile::tempdir().unwrap();
    let input = dir
        .path()
        .join(std::ffi::OsString::from_vec(b"input-\xff.html".to_vec()));
    let output = dir
        .path()
        .join(std::ffi::OsString::from_vec(b"output-\xff.pdf".to_vec()));
    std::fs::write(&input, HTML).unwrap();
    let result = run(&input, &output, Some("blitz"), dir.path());
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(load_pdf(&output).get_pages().len(), 1);
}

fn media_box(pdf: &lopdf::Document, page: u32) -> [f32; 4] {
    let id = pdf.get_pages()[&page];
    let rect = pdf
        .get_dictionary(id)
        .unwrap()
        .get(b"MediaBox")
        .unwrap()
        .as_array()
        .unwrap();
    std::array::from_fn(|i| rect[i].as_float().unwrap())
}

const PAGE_HTML: &str =
    "<!doctype html><style>@page { size:100pt 100pt; margin:0 }</style><p>Hello</p>";

#[test]
fn dev_config_explicit_size_beats_author_page() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(&input, PAGE_HTML).unwrap();
    for engine in ["blitz", "raikiri"] {
        let result = run_with_args(
            &input,
            &output,
            Some(engine),
            dir.path(),
            &[
                OsStr::new("--size"),
                OsStr::new("200x300pt"),
                OsStr::new("--margin"),
                OsStr::new("0"),
            ],
        );
        assert!(
            result.status.success(),
            "{engine}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(media_box(&load_pdf(&output), 1), [0.0, 0.0, 200.0, 300.0]);
    }
}

#[test]
fn dev_config_omitted_size_preserves_author_page() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(&input, PAGE_HTML).unwrap();
    for engine in ["blitz", "raikiri"] {
        let result = run(&input, &output, Some(engine), dir.path());
        assert!(
            result.status.success(),
            "{engine}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(media_box(&load_pdf(&output), 1), [0.0, 0.0, 100.0, 100.0]);
    }
}

#[test]
fn dev_config_invalid_geometry_preserves_output() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(&input, HTML).unwrap();
    for engine in ["blitz", "raikiri"] {
        for (flag, value) in [
            ("--size", "bogus"),
            ("--size", "nanx100pt"),
            ("--size", "-20x100pt"),
            ("--size", "0x100pt"),
            ("--margin", "nan"),
            ("--margin", "-5"),
            ("--margin", "1 2 3 4 5"),
            ("--landscape", ""),
        ] {
            std::fs::write(&output, b"keep me").unwrap();
            let option = format!("{flag}={value}");
            let result = run_with_args(
                &input,
                &output,
                Some(engine),
                dir.path(),
                &[OsStr::new(&option)],
            );
            assert!(!result.status.success(), "{engine}: {option}");
            assert_eq!(std::fs::read(&output).unwrap(), b"keep me");
        }
    }
}

#[test]
fn landscape_without_size_rotates_the_default_page() {
    let dir = tempfile::tempdir().unwrap();
    for engine in ["blitz", "raikiri"] {
        let result = pipe_render(dir.path(), engine, &["--stdin", "-l"], HTML);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let pdf = lopdf::Document::load_mem(&result.stdout).unwrap();
        let [_, _, w, h] = media_box(&pdf, 1);
        assert!(w > h, "{engine}: {w} x {h}");
    }
}

#[test]
fn dev_config_landscape_rotates_explicit_size() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(&input, PAGE_HTML).unwrap();
    for engine in ["blitz", "raikiri"] {
        let result = run_with_args(
            &input,
            &output,
            Some(engine),
            dir.path(),
            &[
                OsStr::new("--size"),
                OsStr::new("200x300pt"),
                OsStr::new("--margin"),
                OsStr::new("0"),
                OsStr::new("--landscape"),
            ],
        );
        assert!(
            result.status.success(),
            "{engine}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(media_box(&load_pdf(&output), 1), [0.0, 0.0, 300.0, 200.0]);
    }
}

#[test]
fn dev_assets_css_and_fonts() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    let css = dir.path().join("page.css");
    std::fs::write(&input, "<p>Hello bundled font</p>").unwrap();
    std::fs::write(
        &css,
        "@page {size:250pt 350pt; margin:0} body {font-family:'Noto Sans'}",
    )
    .unwrap();
    for engine in ["blitz", "raikiri"] {
        for font in [
            "../fulgur-ruby/spec/fixtures/noto_sans.ttf",
            "../fulgur-blitz/tests/fixtures/fonts/NotoSans-Regular.woff2",
        ] {
            let font = Path::new(env!("CARGO_MANIFEST_DIR")).join(font);
            let family = if font.extension() == Some(OsStr::new("ttf")) {
                "Noto Sans Mono"
            } else {
                "Noto Sans"
            };
            std::fs::write(
                &css,
                format!("@page {{size:250pt 350pt; margin:0}} body {{font-family:'{family}'}}"),
            )
            .unwrap();
            let cwd = tempfile::tempdir().unwrap();
            let result = run_with_args(
                &input,
                &output,
                Some(engine),
                cwd.path(),
                &[
                    OsStr::new("--css"),
                    css.as_os_str(),
                    OsStr::new("--font"),
                    font.as_os_str(),
                    OsStr::new("--no-system-fonts"),
                ],
            );
            assert!(
                result.status.success(),
                "{engine}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            let pdf = load_pdf(&output);
            assert_eq!(media_box(&pdf, 1), [0.0, 0.0, 250.0, 350.0]);
            // lopdf's extract_text inserts a space after every TJ array.
            // Decode the actual strings with the bundled font's ToUnicode map
            // so an extra or missing space in the PDF still fails this test.
            let page = pdf.get_pages()[&1];
            let fonts = pdf.get_page_fonts(page).unwrap();
            assert_eq!(fonts.len(), 1);
            let encoding = fonts
                .values()
                .next()
                .unwrap()
                .get_font_encoding(&pdf)
                .unwrap();
            let mut text = String::new();
            for op in pdf.get_and_decode_page_content(page).unwrap().operations {
                let operands = match op.operator.as_str() {
                    "Tj" => op.operands.as_slice(),
                    "TJ" => op.operands[0].as_array().unwrap().as_slice(),
                    _ => continue,
                };
                for item in operands {
                    if let Ok(bytes) = item.as_str() {
                        encoding.write_to_string(bytes, &mut text).unwrap();
                    }
                }
            }
            assert_eq!(text, "Hello bundled font", "{engine}, {font:?}");
        }
    }
}

#[test]
fn dev_assets_images() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(
        &input,
        "<style>@page{size:200px 200px;margin:0}body{margin:0}</style>\
         <img src='img/dot.png'>\
         <div style='width:16px;height:8px;background-image:url(img/dot.png)'></div>",
    )
    .unwrap();
    let image =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/list-style-image/bullet.png");
    let spec = format!("img/dot.png={}", image.display());
    for engine in ["blitz", "raikiri"] {
        let result = run_with_args(
            &input,
            &output,
            Some(engine),
            dir.path(),
            &[OsStr::new("--image"), OsStr::new(&spec)],
        );
        assert!(
            result.status.success(),
            "{engine}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let pdf = load_pdf(&output);
        let images = pdf
            .objects
            .values()
            .filter_map(|object| object.as_stream().ok())
            .filter(|stream| {
                stream
                    .dict
                    .get(b"Subtype")
                    .is_ok_and(|subtype| subtype.as_name().is_ok_and(|name| name == b"Image"))
            })
            .count();
        assert!(images > 0, "{engine}: no image XObject");
    }
    let result = run_with_args(
        &input,
        &output,
        Some("raikiri"),
        dir.path(),
        &[OsStr::new("--image"), OsStr::new("=bad")],
    );
    assert!(!result.status.success());
}

#[test]
fn dev_assets_invalid_font_does_not_write_output() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    let font = dir.path().join("bad.ttf");
    std::fs::write(&input, HTML).unwrap();
    std::fs::write(&font, b"not a font").unwrap();
    for engine in ["blitz", "raikiri"] {
        for flag in ["--font", "--css"] {
            std::fs::write(&output, b"keep me").unwrap();
            let asset = if flag == "--css" {
                dir.path().join("missing.css")
            } else {
                font.clone()
            };
            let result = run_with_args(
                &input,
                &output,
                Some(engine),
                dir.path(),
                &[OsStr::new(flag), asset.as_os_str()],
            );
            assert!(!result.status.success());
            assert_eq!(std::fs::read(&output).unwrap(), b"keep me");
        }
    }
}

#[test]
fn dev_metadata_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(&input, HTML).unwrap();
    let args: Vec<&OsStr> = [
        "--title",
        "Report",
        "--author",
        "Alice",
        "--author",
        "Bob",
        "--description",
        "Quarterly",
        "--keyword",
        "one",
        "--keywords",
        "two",
        "--language",
        "ja",
        "--creator",
        "tool",
        "--producer",
        "fulgur-dev",
        "--creation-date",
        "2026-10-07T01:02:03Z",
    ]
    .into_iter()
    .map(OsStr::new)
    .collect();
    for engine in ["blitz", "raikiri"] {
        let result = run_with_args(&input, &output, Some(engine), dir.path(), &args);
        assert!(
            result.status.success(),
            "{engine}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let pdf = load_pdf(&output);
        let info = pdf
            .get_dictionary(pdf.trailer.get(b"Info").unwrap().as_reference().unwrap())
            .unwrap();
        for (key, expected) in [
            ("Title", "Report"),
            ("Author", "Alice, Bob"),
            ("Subject", "Quarterly"),
            ("Keywords", "one, two"),
            ("Creator", "tool"),
            ("Producer", "fulgur-dev"),
        ] {
            assert_eq!(
                lopdf::decode_text_string(info.get(key.as_bytes()).unwrap()).unwrap(),
                expected,
                "{engine}: {key}"
            );
        }
        let date = lopdf::decode_text_string(info.get(b"CreationDate").unwrap()).unwrap();
        assert!(date.starts_with("D:20261007010203"), "{engine}: {date}");
        assert_eq!(
            lopdf::decode_text_string(pdf.catalog().unwrap().get(b"Lang").unwrap()).unwrap(),
            "ja"
        );
    }
}

#[test]
fn dev_bookmark_opt_in_creates_outline() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(&input, "<h1>Heading</h1>").unwrap();
    for engine in ["blitz", "raikiri"] {
        let result = run_with_args(
            &input,
            &output,
            Some(engine),
            dir.path(),
            &[OsStr::new("--bookmarks")],
        );
        assert!(
            result.status.success(),
            "{engine}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(
            load_pdf(&output).catalog().unwrap().has(b"Outlines"),
            "{engine}"
        );
    }
}

#[test]
fn raikiri_stream_writes_pdf() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(&input, HTML).unwrap();
    let result = run_with_args(
        &input,
        &output,
        Some("raikiri"),
        dir.path(),
        &[OsStr::new("--stream")],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(load_pdf(&output).get_pages().len(), 1);
}

#[test]
fn stream_requires_raikiri() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(&input, HTML).unwrap();
    let result = run_with_args(
        &input,
        &output,
        Some("blitz"),
        dir.path(),
        &[OsStr::new("--stream")],
    );
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("--stream"));
    assert!(!output.exists());
}

#[test]
fn dev_tagged_creates_structure_tree() {
    check_structure_tree(&[OsStr::new("--tagged")]);
}

fn check_structure_tree(args: &[&OsStr]) {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(&input, "<h1>Heading</h1><p>Body</p>").unwrap();
    for engine in ["blitz", "raikiri"] {
        let result = run_with_args(&input, &output, Some(engine), dir.path(), args);
        assert!(
            result.status.success(),
            "{engine} {args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(
            load_pdf(&output).catalog().unwrap().has(b"StructTreeRoot"),
            "{engine} {args:?}"
        );
    }
}

fn pipe_render(dir: &Path, engine: &str, args: &[&str], input: &str) -> Output {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = command()
        .current_dir(dir)
        .args([
            "render",
            "--engine",
            engine,
            "-o",
            "-",
            "--creation-date",
            "2020",
        ])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if !input.is_empty() {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    child.wait_with_output().unwrap()
}

#[test]
fn template_file_and_stdin_match_expanded_html_on_stdout() {
    let dir = tempfile::tempdir().unwrap();
    let template = "<h1>{{ title }}</h1>";
    let json = r#"{"title":"Invoice"}"#;
    std::fs::write(dir.path().join("invoice.html"), template).unwrap();
    std::fs::write(dir.path().join("data.json"), json).unwrap();
    for engine in ["blitz", "raikiri"] {
        let expected = pipe_render(dir.path(), engine, &["--stdin"], "<h1>Invoice</h1>");
        assert!(
            expected.status.success(),
            "{}",
            String::from_utf8_lossy(&expected.stderr)
        );
        assert!(expected.stdout.starts_with(b"%PDF-"));
        for (args, input) in [
            (["invoice.html", "-d", "-"], json),
            (["--stdin", "--data", "data.json"], template),
        ] {
            let result = pipe_render(dir.path(), engine, &args, input);
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(result.stdout == expected.stdout, "{engine} {args:?}");
        }
    }
    assert!(!dir.path().join("-").exists());
}

#[test]
fn invalid_render_inputs_never_write_a_pdf() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("doc.html"), HTML).unwrap();
    for (args, input) in [
        (&["--stdin", "--data", "-"][..], ""),
        (&["doc.html", "--data", "-"], "invalid"),
        (&["--stdin", "--stream", "--data", "-"], ""),
        (&["doc.html", "--stream", "-d", "-"], "invalid"),
        (&["doc.html", "--template-fuel", "20"], ""),
        (&["--stdin", "doc.html"], ""),
    ] {
        let result = pipe_render(dir.path(), "raikiri", args, input);
        assert!(!result.status.success(), "{args:?}");
        assert!(result.stdout.is_empty());
    }
}

#[test]
fn short_asset_options_resolve_a_bare_image_by_filename() {
    let dir = tempfile::tempdir().unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let image = root.join("list-style-image/bullet.png");
    let font = root.join(".fonts/NotoSans-Regular.ttf");
    for engine in ["blitz", "raikiri"] {
        let output = pipe_render(
            dir.path(),
            engine,
            &[
                "--stdin",
                "-s",
                "A4",
                "-i",
                image.to_str().unwrap(),
                "-f",
                font.to_str().unwrap(),
            ],
            "<img src='bullet.png' width='30' height='30'>",
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let pdf = lopdf::Document::load_mem(&output.stdout).unwrap();
        assert!(has_image(&pdf), "{engine}");
    }
}

#[cfg(unix)]
#[test]
fn template_assets_resolve_beside_the_input_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let job = dir.path().join("job");
    std::fs::create_dir(&job).unwrap();
    let source = dir.path().join("source.html");
    std::fs::write(&source, "<link rel=stylesheet href=page.css><p>Report</p>").unwrap();
    std::os::unix::fs::symlink(source, job.join("doc.html")).unwrap();
    std::fs::write(job.join("page.css"), "@page {size:200pt 300pt; margin:0}").unwrap();
    for engine in ["blitz", "raikiri"] {
        let mut cases = vec![&["job/doc.html"][..], &["job/doc.html", "--data", "-"]];
        if engine == "raikiri" {
            cases.push(&["job/doc.html", "--data", "-", "--stream"]);
        }
        for args in cases {
            let out = pipe_render(
                dir.path(),
                engine,
                args,
                if args.len() == 1 { "" } else { "{}" },
            );
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let pdf = lopdf::Document::load_mem(&out.stdout).unwrap();
            assert_eq!(
                media_box(&pdf, 1),
                [0., 0., 200., 300.],
                "{engine} {args:?}"
            );
        }
    }
}

#[test]
fn landscape_without_size_orients_css_paper_without_display_rotation() {
    let dir = tempfile::tempdir().unwrap();
    for engine in ["blitz", "raikiri"] {
        for (size, expected) in [
            ("A5 portrait", [595.276, 419.528]),
            ("200pt 300pt", [300., 200.]),
            ("300pt 200pt", [300., 200.]),
            ("240pt 240pt", [240., 240.]),
        ] {
            let html = format!("<style>@page {{size:{size}}}</style>Report");
            let out = pipe_render(dir.path(), engine, &["--stdin", "-l"], &html);
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let pdf = lopdf::Document::load_mem(&out.stdout).unwrap();
            let [_, _, w, h] = media_box(&pdf, 1);
            assert!(
                (w - expected[0]).abs() < 0.01 && (h - expected[1]).abs() < 0.01,
                "{engine} {size}: {w} x {h}"
            );
            let page = pdf.get_dictionary(pdf.get_pages()[&1]).unwrap();
            assert_eq!(
                page.get(b"Rotate")
                    .and_then(lopdf::Object::as_i64)
                    .unwrap_or(0),
                0
            );
        }
    }
}

fn has_image(pdf: &lopdf::Document) -> bool {
    pdf.objects.values().any(|o| {
        o.as_stream().is_ok_and(|s| {
            s.dict
                .get(b"Subtype")
                .is_ok_and(|sub| sub.as_name().is_ok_and(|n| n == b"Image"))
        })
    })
}

#[test]
fn no_system_fonts_allows_graphics_without_a_font_argument() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("doc.html");
    std::fs::write(
        dir.path().join("dot.png"),
        include_bytes!("../../../examples/list-style-image/bullet.png"),
    )
    .unwrap();
    std::fs::write(
        &input,
        "<body style='background:red'><img src='dot.png'></body>",
    )
    .unwrap();
    for args in [
        &["doc.html", "--no-system-fonts"][..],
        &["doc.html", "--no-system-fonts", "--stream"],
    ] {
        let out = pipe_render(dir.path(), "raikiri", args, "");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let pdf = lopdf::Document::load_mem(&out.stdout).unwrap();
        assert!(has_image(&pdf));
    }

    std::fs::write(&input, "<p>Hello</p>").unwrap();
    let out = pipe_render(
        dir.path(),
        "raikiri",
        &["doc.html", "--no-system-fonts"],
        "",
    );
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("bundle a matching font"));
}

#[test]
#[ignore = "requires veraPDF"]
fn verified_output_for_both_layout_engines() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(
        &input,
        "<html lang=en><title>Report</title><h1>Heading</h1><p>Body</p>",
    )
    .unwrap();
    let verifier = std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into());
    for engine in ["blitz", "raikiri"] {
        let result = run_with_args(
            &input,
            &output,
            Some(engine),
            dir.path(),
            &[OsStr::new("--pdf-ua"), OsStr::new("--verapdf"), &verifier],
        );
        assert!(
            result.status.success(),
            "{engine}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(load_pdf(&output).catalog().unwrap().has(b"StructTreeRoot"));
        assert!(
            std::fs::read(&output)
                .unwrap()
                .windows(12)
                .any(|w| w == b"pdfuaid:part")
        );
    }
}

#[test]
fn verification_failure_preserves_destination() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.html");
    let output = dir.path().join("output.pdf");
    std::fs::write(
        &input,
        "<html lang=en><title>Report</title><h1>Heading</h1>",
    )
    .unwrap();
    std::fs::write(&output, "keep").unwrap();
    for (engine, stream) in [("blitz", false), ("raikiri", false), ("raikiri", true)] {
        let mut args = vec![
            OsStr::new("--pdf-ua"),
            OsStr::new("--verapdf"),
            dir.path().as_os_str(),
        ];
        if stream {
            args.push(OsStr::new("--stream"));
        }
        let result = run_with_args(&input, &output, Some(engine), dir.path(), &args);
        assert!(!result.status.success());
        assert!(!String::from_utf8_lossy(&result.stderr).contains("unexpected argument"));
        assert_eq!(std::fs::read(&output).unwrap(), b"keep");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}

#[test]
fn streaming_ua_requires_an_explicit_verifier_before_opening_input() {
    for engine in ["blitz", "raikiri"] {
        for stream in [true, false] {
            if stream && engine == "blitz" {
                continue;
            }
            let result = command()
                .args([
                    "render",
                    "absent.html",
                    "--pdf-ua",
                    "--engine",
                    engine,
                    "-o",
                    "-",
                ])
                .args(stream.then_some("--stream"))
                .output()
                .unwrap();
            assert!(!result.status.success());
            assert!(result.stdout.is_empty());
            assert!(String::from_utf8_lossy(&result.stderr).contains("--verapdf"));
        }
    }
}

#[path = "../../fulgur-cli/tests/support/ua_verifier.rs"]
mod ua_verifier;

#[test]
fn ordinary_output_does_not_validate() {
    ua_verifier::ordinary_output(env!("CARGO_BIN_EXE_fulgur-dev"), &["blitz", "raikiri"]);
}

#[test]
fn streaming_template_delivers_page_content_before_late_expansion_failure()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("live.html"),
        r#"<style>@page{size:300px 240px;margin:32px;@bottom-center{content:counter(pages)}}
        p{break-after:page}</style>
        {% for i in range(8) %}<p><a href="live.html#end">Live {{ i }}</a></p>{% endfor %}
        <!--{% for i in range(70000) %}x{% endfor %}-->
        {% if fail %}{{ missing() }}{% endif %}<p id=end>Tail</p>"#,
    )
    .unwrap();
    let args = ["live.html", "--stream", "--data", "-", "--tagged"];
    let early = pipe_render(dir.path(), "raikiri", &args, r#"{"fail":true}"#);
    assert!(!early.status.success());
    assert!(!early.stdout.windows(5).any(|s| s == b"%%EOF"));
    let result = pipe_render(dir.path(), "raikiri", &args, r#"{"fail":false}"#);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(result.stdout.starts_with(&early.stdout));
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(result.stdout),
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
    let xref = pdf.get_xref_table();
    let streams = pages[0].get_page_contents()?;
    assert!(!streams.is_empty());
    for stream in streams {
        let flpdf::XrefEntry::Uncompressed { offset } = xref[&stream.object_ref().unwrap()] else {
            panic!("missing page content offset");
        };
        let body = stream.get_raw_stream_data()?;
        assert!(!body.is_empty());
        let prefix = &early.stdout[usize::try_from(offset)?..];
        let start = prefix.windows(7).position(|s| s == b"stream\n").unwrap() + 7;
        assert_eq!(prefix.get(start..start + body.len()), Some(body.as_slice()));
    }
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn template_fuel_preserves_existing_file_on_both_engines() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("live.html");
    let dest = dir.path().join("result.pdf");
    std::fs::write(&dest, b"previous").unwrap();
    std::fs::write(&input, "{% for i in range(100) %}{{ i }}{% endfor %}").unwrap();
    std::fs::write(dir.path().join("data.json"), "{}").unwrap();
    for (engine, stream) in [("blitz", false), ("raikiri", false), ("raikiri", true)] {
        let mut args = vec![
            OsStr::new("-d"),
            OsStr::new("data.json"),
            OsStr::new("--template-fuel"),
            OsStr::new("20"),
        ];
        if stream {
            args.push(OsStr::new("--stream"));
        }
        let result = run_with_args(&input, &dest, Some(engine), dir.path(), &args);
        assert!(!result.status.success());
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains("ran out of fuel"), "{error}");
        assert_eq!(std::fs::read(&dest).unwrap(), b"previous");
    }
}
