use fulgur_blitz::{AssetBundle, Engine};
use std::{
    io::{self, Write},
    process::Command,
};

struct Pipe {
    bytes: Vec<u8>,
    flushes: Vec<usize>,
    fail_after_page: bool,
}
impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.fail_after_page && !self.flushes.is_empty() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.bytes.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.flushes.push(self.bytes.len());
        Ok(())
    }
}

#[test]
fn pipe_receives_each_page_and_preserves_io_errors() {
    let engine = Engine::builder().build();
    let html = "<!doctype html><style>div{width:60px;height:50px;background:#f00;border:2px dotted blue;opacity:.7;transform:translateX(2px)}div+div{break-before:page}</style><div></div><div></div>";
    let mut pipe = Pipe {
        bytes: vec![],
        flushes: vec![],
        fail_after_page: false,
    };
    engine.render_to(html, &mut pipe).unwrap();
    assert!(
        engine.render(html).unwrap() == pipe.bytes,
        "Vec and Write must use the same document writer"
    );
    let first = String::from_utf8_lossy(&pipe.bytes[..pipe.flushes[0]]);
    assert!(
        first.contains("endstream") && first.contains("/Type /Page") && !first.contains("%%EOF"),
        "{first}"
    );
    assert!(pipe.flushes.len() >= 2);
    assert_eq!(
        String::from_utf8_lossy(&pipe.bytes)
            .matches("/Type /Page\n")
            .count(),
        2
    );
    let mut broken = Pipe {
        bytes: vec![],
        flushes: vec![],
        fail_after_page: true,
    };
    assert!(
        matches!(engine.render_to(html,&mut broken),Err(fulgur_blitz::Error::Io(e)) if e.kind()==io::ErrorKind::BrokenPipe)
    );
}

#[test]
#[ignore = "requires Noto Sans CJK JP, qpdf and pdftotext"]
fn native_japanese_links_outline_and_late_glyphs() {
    let mut assets = AssetBundle::new();
    assets
        .add_font_file(
            std::env::var_os("YUBA_TEST_FONT")
                .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )
        .unwrap();
    let engine = Engine::builder()
        .assets(assets)
        .system_fonts(false)
        .bookmarks(true)
        .build();
    let mut bytes = Vec::new();
    engine.render_to("<!doctype html><html lang='ja'><title>試験</title><style>body{font-family:'Noto Sans CJK JP'}h2{break-before:page}a{color:red}</style><h1>日本語</h1><a href='#next'>次へ</a><h2 id='next'>後続頁</h2><a href='https://example.org/'>外部</a></html>",&mut bytes).unwrap();
    let raw = String::from_utf8_lossy(&bytes);
    for marker in [
        "/Outlines ",
        "/Dests ",
        "/QuadPoints ",
        "/URI ",
        "/Metadata ",
        "/Lang ",
    ] {
        assert!(raw.contains(marker), "{marker}");
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("out.pdf");
    std::fs::write(&file, bytes).unwrap();
    assert!(
        Command::new("qpdf")
            .args(["--suppress-recovery", "--check"])
            .arg(&file)
            .status()
            .unwrap()
            .success()
    );
    let result = Command::new("pdftotext")
        .arg(&file)
        .arg("-")
        .output()
        .unwrap();
    assert!(result.status.success());
    let text = String::from_utf8(result.stdout).unwrap();
    assert_eq!(
        text.split_whitespace().collect::<String>(),
        "日本語次へ後続頁外部"
    );
}

#[test]
fn native_background_patterns_and_transparency() {
    let engine = Engine::builder().build();
    let mut pdf = Vec::new();
    engine.render_to(r#"<!doctype html><style>@page{margin:0;size:300px 300px}body{margin:0}div{width:240px;height:60px}
    .a{background:linear-gradient(to right,red,blue) 0 0/40px 60px repeat-x}
    .b{background:radial-gradient(ellipse at center,green,transparent)}
    .c{background:conic-gradient(red,green,blue);box-shadow:2px 3px 4px black}
    </style><div class=a></div><div class=b></div><div class=c></div>"#,&mut pdf).unwrap();
    let raw = String::from_utf8_lossy(&pdf);
    for marker in [
        "/PatternType 1",
        "/ShadingType 2",
        "/ShadingType 3",
        "/SMask",
    ] {
        assert!(raw.contains(marker), "missing {marker}");
    }
}

#[test]
#[ignore = "requires Ghostscript and Poppler"]
fn native_pixels_cover_groups_tiles_rasters_and_svg() {
    let mut assets = AssetBundle::new();
    let mut png = io::Cursor::new(Vec::new());
    let img = image::RgbImage::from_fn(2, 2, |_, y| {
        if y == 0 {
            image::Rgb([0, 255, 0])
        } else {
            image::Rgb([0, 0, 255])
        }
    });
    img.write_to(&mut png, image::ImageFormat::Png).unwrap();
    assets.add_image("duo.png", png.into_inner());
    let engine = Engine::builder().assets(assets).build();
    let pdf=engine.render(r#"<!doctype html><style>@page{margin:0;size:240px 240px}body{margin:0}div{width:200px;height:40px}
        .a{background:linear-gradient(to right,red,blue) 0 0/40px 40px repeat-x}
        .b{background:red;opacity:.5;transform:translateX(20px)}
        .c{background:radial-gradient(ellipse at center,lime,rgba(0,255,0,0))}
        .d{background:conic-gradient(red 0deg 90deg,blue 90deg 360deg)}
        img,svg{display:block;position:absolute;left:0;top:160px;width:40px;height:40px}svg{left:40px}
    </style><div class=a></div><div class=b></div><div class=c></div><div class=d></div><img src="duo.png"><svg width="40" height="40" viewBox="0 0 40 40"><rect width="40" height="20" fill="red"/><rect y="20" width="40" height="20" fill="blue"/></svg>"#).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("out.pdf");
    std::fs::write(&file, pdf).unwrap();
    for tool in ["gs", "pdftoppm"] {
        let mut cmd = Command::new(tool);
        if tool == "gs" {
            cmd.args([
                "-q",
                "-dBATCH",
                "-dNOPAUSE",
                "-sDEVICE=png16m",
                "-r96",
                "-sOutputFile=-",
            ]);
        } else {
            cmd.args(["-r", "96", "-singlefile", "-png"]);
        }
        let output = cmd.arg(&file).output().unwrap();
        assert!(
            output.status.success(),
            "{tool}: {:?}",
            String::from_utf8_lossy(&output.stderr)
        );
        let rendered = image::load_from_memory(&output.stdout).unwrap().to_rgb8();
        for (x, y, expected) in [
            (4, 15, [230, 0, 25]),
            (76, 15, [25, 0, 230]),
            (10, 60, [255, 255, 255]),
            (50, 60, [255, 127, 127]),
            (100, 100, [0, 255, 0]),
            (120, 130, [255, 0, 0]),
            (80, 150, [0, 0, 255]),
            (15, 165, [0, 255, 0]),
            (15, 195, [0, 0, 255]),
            (55, 165, [255, 0, 0]),
            (55, 195, [0, 0, 255]),
        ] {
            let pixel = rendered.get_pixel(x, y).0;
            assert!(
                pixel
                    .into_iter()
                    .zip(expected)
                    .all(|(a, b)| a.abs_diff(b) < 35),
                "{tool} ({x},{y}) {pixel:?} expected {expected:?}"
            );
        }
    }
}
