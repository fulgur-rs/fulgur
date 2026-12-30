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
fn periodic_sweep_preserves_subdegree_stops_and_alpha() {
    let engine = Engine::builder().build();
    for period in ["90deg", "0.0625deg"] {
        let html = format!(
            "<!doctype html><div style='width:120px;height:120px;background:repeating-conic-gradient(red 0deg,rgba(0,0,255,0.5) {period})'></div>"
        );
        let pdf = engine.render(&html).unwrap();
        let raw = String::from_utf8_lossy(&pdf);
        assert_eq!(raw.matches("/ShadingType 1").count(), 2, "{period}");
        assert_eq!(raw.matches("/FunctionType 4").count(), 2);
        assert!(raw.contains("/SMask"));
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
    .e{position:absolute;top:160px;left:100px;width:120px;height:80px;background:repeating-conic-gradient(from 90deg,red -45deg,red 45deg,rgba(0,0,255,0.5) 45deg,rgba(0,0,255,0.5) 135deg)}
    </style><div class=a></div><div class=b></div><div class=c></div><div class=d></div><div class=e></div><img src="duo.png"><svg width="40" height="40" viewBox="0 0 40 40"><rect width="40" height="20" fill="red"/><rect y="20" width="40" height="20" fill="blue"/></svg>"#).unwrap();
    check_pixels(
        pdf,
        // Ghostscript 10.06 skips both horizontal sectors of the repeating
        // sweep at 96–384 dpi. Sample at 480 dpi and return a 96 dpi grid.
        5,
        &[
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
            (115, 200, [255, 0, 0]),
            (205, 200, [255, 0, 0]),
            (160, 170, [127, 127, 255]),
            (160, 230, [127, 127, 255]),
        ],
    );
}

#[test]
#[ignore = "requires Ghostscript and Poppler"]
fn repeated_axes_preserve_phase_beyond_256_cycles_and_outside_the_ellipse() {
    let pdf = Engine::builder().build().render(r#"<!doctype html><style>
        @page {margin:0;size:6000px 80px} body{margin:0}div{height:40px}
        .a{background:repeating-linear-gradient(to right,red -5px,red 5px,blue 5px,blue 15px)}
        .b{background:repeating-radial-gradient(ellipse 40px 20px at 100px 20px,red 0%,red 25%,rgba(0,0,255,0.5) 25%,rgba(0,0,255,0.5) 50%)}
    </style><div class=a></div><div class=b></div>"#).unwrap();
    check_pixels(
        pdf,
        1,
        &[
            (20, 20, [255, 0, 0]),
            (30, 20, [0, 0, 255]),
            (5980, 20, [255, 0, 0]),
            (5990, 20, [0, 0, 255]),
            (105, 60, [255, 0, 0]),
            (115, 60, [127, 127, 255]),
            (185, 60, [255, 0, 0]),
            (195, 60, [127, 127, 255]),
            (5985, 60, [255, 0, 0]),
            (5995, 60, [127, 127, 255]),
        ],
    );
}

fn check_pixels(pdf: Vec<u8>, gs_scale: u32, samples: &[(u32, u32, [u8; 3])]) {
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
                &format!("-r{}", 96 * gs_scale),
                &format!("-dDownScaleFactor={gs_scale}"),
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
        for &(x, y, expected) in samples {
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

#[test]
fn tagged_writer_joins_marks_and_annotations_in_reading_order() {
    let engine = Engine::builder().tagged(true).lang("en").build();
    let html = r##"<!doctype html><h1>Title</h1><p>before <a href="#next">next</a> after</p><ol><li>one</li></ol><p id="next" style="break-before:page">second</p>"##;
    let mut sink = Pipe {
        bytes: vec![],
        flushes: vec![],
        fail_after_page: false,
    };
    engine.render_to(html, &mut sink).unwrap();
    let prefix = String::from_utf8_lossy(&sink.bytes[..sink.flushes[0]]);
    assert!(prefix.contains("/StructParents") && !prefix.contains("%%EOF"));
    let pdf = String::from_utf8_lossy(&sink.bytes);
    for token in [
        "/StructTreeRoot",
        "/ParentTree",
        "/S /H1",
        "/S /Link",
        "/S /LBody",
        "/S /Lbl",
        "/Type /OBJR",
        "/StructParent ",
    ] {
        assert!(pdf.contains(token), "{token}");
    }
    assert_eq!(pdf.matches("/Type /Page\n").count(), 2);
    assert!(engine.render(html).unwrap() == sink.bytes);
}

fn figure_assets() -> AssetBundle {
    let mut assets = AssetBundle::new();
    let mut png = io::Cursor::new(Vec::new());
    image::RgbImage::new(2, 2)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    assets.add_image("figure.png", png.into_inner());
    assets
}

#[test]
fn tagged_figure_owns_its_painted_image() {
    let engine = Engine::builder()
        .tagged(true)
        .assets(figure_assets())
        .build();
    let pdf = engine.render(r#"<!doctype html><img style="display:block;width:40px;height:40px" src="figure.png" alt="sample">"#).unwrap();
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/S /Figure"));
    assert!(text.contains("/Alt (sample)"));
    check_page_roles(pdf, &[b"/Figure"], false).unwrap();
}

fn inline_figure_engine() -> Engine {
    // Keep line breaks and MCIDs independent of system font fallback,
    // particularly the default monospace face for code on macOS.
    let mut assets = figure_assets();
    assets
        .add_font_file(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/.fonts/NotoSans-Regular.ttf"
        ))
        .unwrap();
    assets.add_css("body, code { font-family: 'Noto Sans'; }");
    Engine::builder()
        .tagged(true)
        .assets(assets)
        .system_fonts(false)
        .build()
}

fn open_structure(
    bytes: Vec<u8>,
) -> flpdf::Result<(flpdf::Pdf<io::Cursor<Vec<u8>>>, flpdf::ObjectHandle)> {
    let mut pdf = flpdf::Pdf::open_with_options(
        io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let document = pdf
        .root_handle()?
        .try_get_key(b"/StructTreeRoot")?
        .try_get_key(b"/K")?;
    Ok((pdf, document))
}

#[test]
fn inline_image_owns_its_mark_between_text_runs() -> Result<(), Box<dyn std::error::Error>> {
    let engine = inline_figure_engine();
    let bytes = engine.render(r#"<!doctype html><p>Before<img style="width:40px;height:40px" src="figure.png" alt="図">After</p>"#)?;
    check_page_roles(bytes.clone(), &[b"/P", b"/Figure", b"/P"], false)?;
    let (pdf, doc) = open_structure(bytes)?;
    let p = doc.try_get_key(b"/K")?.try_get_array_item(0)?;
    let kids = p.try_get_key(b"/K")?.try_get_array_as_vector()?;
    assert_eq!(kids.len(), 3);
    let figure = &kids[1];
    assert!(figure.try_get_key(b"/P")?.is_same_object_as(&p));
    assert_eq!(figure.try_get_key(b"/S")?.try_get_name()?, b"/Figure");
    assert_eq!(
        figure.try_get_key(b"/Alt")?.try_get_utf8_value()?,
        "図".as_bytes()
    );
    assert_eq!(page_mark(&p, &kids[0])?.1, 0);
    assert_eq!(first_page_mark(figure)?.1, 1);
    assert_eq!(page_mark(&p, &kids[2])?.1, 2);
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn inline_figure_inherits_its_surrounding_role_and_language()
-> Result<(), Box<dyn std::error::Error>> {
    let engine = inline_figure_engine();
    for (wrapper, role) in [
        ("code", "/Code"),
        ("span", "/Span"),
        ("a href='https://example.org/'", "/Link"),
    ] {
        let end = wrapper.split_whitespace().next().unwrap();
        let html = format!(
            r#"<!doctype html><html lang=en><body><p><{wrapper} lang=fr>Avant<img width=20 height=20 src="figure.png" alt="図" lang=ja>Après</{end}></p></body></html>"#
        );
        let bytes = engine.render(&html)?;
        let (pdf, doc) = open_structure(bytes)?;
        let p = doc.try_get_key(b"/K")?.try_get_array_item(0)?;
        let children = p.try_get_key(b"/K")?.try_get_array_as_vector()?;
        assert_eq!(children.len(), 1, "{wrapper} was split around the image");
        let scope = &children[0];
        assert_eq!(scope.try_get_key(b"/S")?.try_get_name()?, role.as_bytes());
        assert_eq!(scope.try_get_key(b"/Lang")?.try_get_utf8_value()?, b"fr");
        let kids = scope.try_get_key(b"/K")?.try_get_array_as_vector()?;
        assert_eq!(kids.len(), if role == "/Link" { 4 } else { 3 });
        let figure = &kids[1];
        assert_eq!(figure.try_get_key(b"/S")?.try_get_name()?, b"/Figure");
        assert!(figure.try_get_key(b"/P")?.is_same_object_as(scope));
        assert_eq!(figure.try_get_key(b"/Lang")?.try_get_utf8_value()?, b"ja");
        assert_eq!(page_mark(scope, &kids[0])?.1, 0);
        assert_eq!(first_page_mark(figure)?.1, 1);
        assert_eq!(page_mark(scope, &kids[2])?.1, 2);
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn linked_images_preserve_nested_language_scopes() -> Result<(), Box<dyn std::error::Error>> {
    let engine = inline_figure_engine();
    let bytes = engine.render(r#"<!doctype html><p><span lang=fr><span lang=de><a href="https://example.org/" lang=it>Uno<img width=16 height=16 src="figure.png" alt="A">Due<img width=16 height=16 src="figure.png" alt="B">Tre</a></span></span></p>"#)?;
    let (pdf, mut owner) = open_structure(bytes)?;
    for (role, lang) in [
        ("/P", None),
        ("/Span", Some("fr")),
        ("/Span", Some("de")),
        ("/Link", Some("it")),
    ] {
        let kids = owner.try_get_key(b"/K")?.try_get_array_as_vector()?;
        assert_eq!(kids.len(), 1, "expected only {role}");
        let child = &kids[0];
        assert!(child.try_get_key(b"/P")?.is_same_object_as(&owner));
        assert_eq!(child.try_get_key(b"/S")?.try_get_name()?, role.as_bytes());
        if let Some(lang) = lang {
            assert_eq!(
                child.try_get_key(b"/Lang")?.try_get_utf8_value()?,
                lang.as_bytes()
            );
        }
        owner = child.clone();
    }
    let kids = owner.try_get_key(b"/K")?.try_get_array_as_vector()?;
    assert_eq!(kids.len(), 6);
    for (index, alt) in [(1, b"A"), (3, b"B")] {
        let figure = &kids[index];
        assert_eq!(figure.try_get_key(b"/Alt")?.try_get_utf8_value()?, alt);
        assert!(figure.try_get_key(b"/P")?.is_same_object_as(&owner));
        assert_eq!(first_page_mark(figure)?.1, index as i64);
    }
    assert_eq!(kids[5].try_get_key(b"/Type")?.try_get_name()?, b"/OBJR");
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn multi_page_link_owns_the_annotation_on_each_page() {
    use lopdf::Object;
    let engine = Engine::builder().tagged(true).lang("en").build();
    let html = format!(
        "<!doctype html><style>@page{{size:240px 160px;margin:12px}}body,p{{margin:0;font:16px/20px sans-serif}}</style><p><a href='https://example.org/'>{}</a></p>",
        "link text ".repeat(100)
    );
    let bytes = engine.render(&html).unwrap();
    let doc = lopdf::Document::load_mem(&bytes).unwrap();
    let pages = doc.get_pages();
    assert!(pages.len() >= 2);
    let links = doc
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter(|d| d.get(b"S").and_then(Object::as_name).ok() == Some(b"Link"))
        .collect::<Vec<_>>();
    assert_eq!(links.len(), 1);
    let children = links[0].get(b"K").unwrap().as_array().unwrap();
    for page_id in pages.values() {
        let page = doc.get_dictionary(*page_id).unwrap();
        let annotations = page.get(b"Annots").unwrap().as_array().unwrap();
        assert_eq!(annotations.len(), 1);
        let annotation = annotations[0].as_reference().unwrap();
        doc.get_dictionary(annotation)
            .unwrap()
            .get(b"StructParent")
            .unwrap()
            .as_i64()
            .unwrap();
        assert!(
            children
                .iter()
                .filter_map(|item| item.as_dict().ok())
                .any(|entry| {
                    entry.get(b"Obj").and_then(Object::as_reference).ok() == Some(annotation)
                        && entry.get(b"Pg").and_then(Object::as_reference).ok() == Some(*page_id)
                })
        );
    }
}

#[test]
fn table_text_has_cell_owners_and_pagination_is_an_artifact()
-> Result<(), Box<dyn std::error::Error>> {
    let bytes = Engine::builder().tagged(true).build().render(
        "<!doctype html><html lang=en><title>Report</title><style>@page { size: A4; margin: 20mm; @bottom-center { content: 'Page ' counter(page); } }body{background:#eee}</style><body><table><tr><th scope=col>Header</th></tr><tr><td>Value</td></tr></table></html>"
    )?;
    check_page_roles(bytes, &[b"/TH", b"/TD", b"/Pagination"], true)
}

#[test]
fn inline_body_owns_a_paragraph_without_wrapping_block_children()
-> Result<(), Box<dyn std::error::Error>> {
    let engine = Engine::builder().tagged(true).build();
    check_page_roles(engine.render("<body>Direct text</body>")?, &[b"/P"], false)?;
    check_page_roles(
        engine.render("<body><h1>Title</h1><p>Text</p></body>")?,
        &[b"/H1", b"/P"],
        false,
    )
}

#[test]
fn anonymous_paragraphs_keep_source_order_around_blocks() -> Result<(), Box<dyn std::error::Error>>
{
    let engine = Engine::builder().tagged(true).build();
    for container in ["body", "section"] {
        let html =
            format!("<{container}>Intro<h1>Title</h1>Between<div>Block</div>After</{container}>");
        let mut pdf = flpdf::Pdf::open_with_options(
            io::Cursor::new(engine.render(&html)?),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let tree = pdf.root_handle()?.try_get_key(b"/StructTreeRoot")?;
        let mut children = tree.try_get_key(b"/K")?.try_get_key(b"/K")?;
        if container == "section" {
            let section = children.try_get_array_item(0)?;
            assert_eq!(section.try_get_key(b"/S")?.try_get_name()?, b"/Sect");
            children = section.try_get_key(b"/K")?;
        }
        // Read structure order, independent of the order text was painted.
        let owners = tree
            .try_get_key(b"/ParentTree")?
            .try_get_key(b"/Nums")?
            .try_get_array_item(1)?;
        let expected: &[&[u8]] = &[b"/P", b"/H1", b"/P", b"/Div", b"/P"];
        assert_eq!(children.try_get_array_n_items()?, expected.len());
        assert_eq!(owners.try_get_array_n_items()?, expected.len());
        for (child, role) in children.try_get_array_as_vector()?.iter().zip(expected) {
            assert_eq!(child.try_get_key(b"/S")?.try_get_name()?, *role);
            let (_, mcid) = first_page_mark(child)?;
            assert!(owners.try_get_array_item(mcid)?.is_same_object_as(child));
        }
    }
    Ok(())
}

// A page MCID inherits /Pg from the structure element when stored as
// an integer. An explicit marked-content reference carries its own /Pg.
fn first_page_mark(owner: &flpdf::ObjectHandle) -> flpdf::Result<(flpdf::ObjectHandle, i64)> {
    let mark = owner.try_get_key(b"/K")?.try_get_array_item(0)?;
    page_mark(owner, &mark)
}

fn page_mark(
    owner: &flpdf::ObjectHandle,
    mark: &flpdf::ObjectHandle,
) -> flpdf::Result<(flpdf::ObjectHandle, i64)> {
    if mark.try_is_integer()? {
        Ok((owner.try_get_key(b"/Pg")?, mark.try_get_int_value()?))
    } else {
        assert_eq!(mark.try_get_key(b"/Type")?.try_get_name()?, b"/MCR");
        Ok((
            mark.try_get_key(b"/Pg")?,
            mark.try_get_key(b"/MCID")?.try_get_int_value()?,
        ))
    }
}

fn check_page_roles(
    bytes: Vec<u8>,
    expected: &[&[u8]],
    layout_fill: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use flpdf::{
        content_stream::{ParseControl, parse_content_operations},
        writer::DecodeLevel,
    };
    let mut pdf = flpdf::Pdf::open_with_options(
        io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let root = pdf.root_handle()?;
    let page = root
        .try_get_key(b"/Pages")?
        .try_get_key(b"/Kids")?
        .try_get_array_item(0)?;
    let tree = root.try_get_key(b"/StructTreeRoot")?;
    let mut role = None;
    let mut roles = Vec::new();
    let mut fills = Vec::new();
    for stream in page.get_page_contents()? {
        let data = stream.get_stream_data(DecodeLevel::Generalized)?;
        parse_content_operations(&data, |args, op| {
            match op {
                b"BDC" => {
                    assert!(role.is_none());
                    let props = &args[1];
                    role = Some(if args[0].try_get_name()? == b"/Artifact" {
                        props.try_get_key(b"/Type")?.try_get_name()?
                    } else {
                        let key = page.try_get_key(b"/StructParents")?.try_get_int_value()?;
                        let nums = tree.try_get_key(b"/ParentTree")?.try_get_key(b"/Nums")?;
                        assert_eq!(nums.try_get_array_item(0)?.try_get_int_value()?, key);
                        let mcid = props.try_get_key(b"/MCID")?.try_get_int_value()?;
                        let owner = nums.try_get_array_item(1)?.try_get_array_item(mcid)?;
                        let mut matches = 0;
                        for kid in owner.try_get_key(b"/K")?.try_get_array_as_vector()? {
                            if kid.try_is_integer()?
                                || kid.try_get_key(b"/Type")?.try_get_name()? == b"/MCR"
                            {
                                let (target, mark) = page_mark(&owner, &kid)?;
                                if mark == mcid && target.is_same_object_as(&page) {
                                    matches += 1;
                                }
                            }
                        }
                        assert_eq!(matches, 1, "owner must reference MCID {mcid} exactly once");
                        owner.try_get_key(b"/S")?.try_get_name()?
                    });
                }
                b"EMC" => {
                    assert!(role.take().is_some());
                }
                b"Tj" | b"TJ" | b"'" => {
                    roles.push(role.clone().expect("text without structure or artifact"))
                }
                b"Do" => roles.push(role.clone().expect("image without structure or artifact")),
                b"f" | b"f*" => fills.push(role.clone().expect("untagged fill")),
                _ => {}
            }
            Ok(ParseControl::Continue)
        })?;
    }
    assert!(role.is_none());
    assert!(!pdf.any_warnings());
    assert_eq!(fills.iter().any(|r| r == b"/Layout"), layout_fill);
    roles.dedup();
    assert_eq!(roles, expected);
    Ok(())
}

#[test]
fn rejected_candidate_never_publishes_a_claim() {
    use fulgur_blitz::{
        Validation,
        validation::{Diagnostic, Mode, Profile, Rejected, Targets, Verifier},
    };
    struct Reject(Vec<u8>);
    impl Write for Reject {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Verifier for Reject {
        fn verify(self, t: Targets) -> io::Result<Vec<Diagnostic>> {
            assert!(t.ua1);
            assert!(String::from_utf8_lossy(&self.0).contains("pdfuaid:part"));
            flpdf::Pdf::open_with_options(
                io::Cursor::new(self.0),
                flpdf::PdfOpenOptions {
                    repair: false,
                    ..Default::default()
                },
            )
            .unwrap();
            Ok(vec![Diagnostic {
                profile: Profile::Ua1,
                rule: "test".into(),
                message: "rejected".into(),
            }])
        }
    }
    let engine = Engine::builder().pdf_ua(true).build();
    for mode in [Mode::Strict, Mode::Report] {
        let mut bytes = Vec::new();
        let result = engine.render_html_checked_to(
            "<!doctype html><html lang=en><title>Report</title><p>Hello</p></html>",
            &mut bytes,
            Validation {
                archive: None,
                mode,
                verifier: Reject(Vec::new()),
                attachments: vec![],
            },
        );
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("endstream"), "{result:?}");
        assert!(!text.contains("pdfuaid:part"));
        assert_eq!(text.contains("startxref"), mode == Mode::Report);
        match mode {
            Mode::Strict => {
                let fulgur_blitz::Error::Io(e) = result.unwrap_err() else {
                    panic!("expected I/O error")
                };
                assert_eq!(
                    e.get_ref().unwrap().downcast_ref::<Rejected>().unwrap().0[0].rule,
                    "test"
                );
            }
            Mode::Report => {
                assert_eq!(result.unwrap()[0].rule, "test");
                flpdf::Pdf::open_with_options(
                    io::Cursor::new(bytes),
                    flpdf::PdfOpenOptions {
                        repair: false,
                        ..Default::default()
                    },
                )
                .unwrap();
            }
        }
    }
}

#[test]
fn ordinary_serializer_options_use_the_same_writer_and_vec_path() {
    use fulgur_blitz::{PdfSettings, PdfVersion};
    let settings = PdfSettings {
        version: PdfVersion::V1_6,
        ascii_compatible: true,
        xmp_metadata: false,
        compress_content_streams: false,
        ..Default::default()
    };
    let engine = Engine::builder()
        .tagged(true)
        .pdf_settings(settings)
        .build();
    let html = "<p>Report</p>";
    let mut pipe = Vec::new();
    engine.render_to(html, &mut pipe).unwrap();
    assert!(pipe.starts_with(b"%PDF-1.6"));
    assert!(pipe.is_ascii());
    assert_eq!(pipe, engine.render(html).unwrap());
}

#[test]
fn unsupported_serializer_options_fail_before_starting_the_writer() {
    use fulgur_blitz::{
        PdfSettings,
        validation::{PdfA, Profile},
    };
    for engine in [
        Engine::builder()
            .profiled_pdf_settings(PdfSettings::default(), Profile::Archive(PdfA::A2b))
            .build(),
        Engine::builder()
            .tagged(true)
            .pdf_settings(PdfSettings {
                enable_tagging: false,
                ..Default::default()
            })
            .build(),
    ] {
        let mut output = Vec::new();
        assert!(engine.render_to("<p>Title</p>", &mut output).is_err());
        assert!(output.is_empty());
    }
}

#[test]
fn plain_text_shares_the_color_and_baseline_graphics_state() {
    let bytes = Engine::builder()
        .build()
        .render("<p style='color:blue'>Text</p>")
        .unwrap();
    let doc = lopdf::Document::load_mem(&bytes).unwrap();
    let page = doc.get_pages()[&1];
    let content = doc.get_and_decode_page_content(page).unwrap();
    let mut depth = 0;
    let mut text_depth = None;
    for op in content.operations {
        match op.operator.as_str() {
            "q" => depth += 1,
            "Q" => depth -= 1,
            "BT" => text_depth = Some(depth),
            _ => {}
        }
    }
    assert_eq!(depth, 0);
    // One page transform and one run-local state.
    assert_eq!(text_depth, Some(2));
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn checked_mixed_content_includes_links_and_lists() -> Result<(), Box<dyn std::error::Error>> {
    use fulgur_blitz::{Validation, validation};
    let engine = Engine::builder()
        .assets(figure_assets())
        .pdf_ua(true)
        .tagged(true)
        .build();
    let verifier =
        validation::VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let html = "<!doctype html><html lang=en><title>Mixed</title><body>Intro<h1>Title</h1>Before <a href='https://example.org/'>link</a> after<p>Before<img width=20 height=20 alt=Chart src='figure.png'>After</p><section>Start<p>Paragraph</p>End</section><ul><li>One<p>Two</p>Three</li></ul>End</body></html>";
    let mut out = Vec::new();
    let diagnostics = engine.render_html_checked_to(
        html,
        &mut out,
        Validation {
            archive: Some(validation::PdfA::A2a),
            mode: validation::Mode::Strict,
            verifier,
            attachments: vec![],
        },
    )?;
    assert!(diagnostics.is_empty());
    assert!(String::from_utf8_lossy(&out).contains("/Type /OBJR"));
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn checked_periodic_gradients() -> Result<(), Box<dyn std::error::Error>> {
    use fulgur_blitz::{Validation, validation};
    let engine = Engine::builder().build();
    for (profile, end) in [
        (validation::PdfA::A1b, "blue"),
        (validation::PdfA::A2b, "rgba(0,0,255,0.5)"),
    ] {
        let verifier = validation::VeraPdf::new(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
        )?;
        let html = format!(
            "<!doctype html><html lang=en><title>Spokes</title><div style='width:120px;height:120px;background:repeating-conic-gradient(red -10deg,{end} 35deg)'></div><div style='height:50px;background:repeating-linear-gradient(red 0%,{end} 0.1%)'></div><div style='height:50px;background:repeating-radial-gradient(red 0%,{end} 0.1%)'></div></html>"
        );
        let mut out = Vec::new();
        let diagnostics = engine.render_html_checked_to(
            &html,
            &mut out,
            Validation {
                archive: Some(profile),
                mode: validation::Mode::Strict,
                verifier,
                attachments: vec![],
            },
        )?;
        assert!(diagnostics.is_empty());
        for kind in 1..=3 {
            assert!(String::from_utf8_lossy(&out).contains(&format!("/ShadingType {kind}")));
        }
    }
    Ok(())
}

#[test]
fn repeated_axes_store_only_one_period_including_the_alpha_mask() {
    let engine = Engine::builder().build();
    for (kind, shading) in [("linear", 2), ("radial", 3)] {
        for period in ["25%", "0.01%"] {
            let html = format!(
                "<!doctype html><div style='width:200px;height:120px;background:repeating-{kind}-gradient(red 0%,rgba(0,0,255,0.5) {period})'></div>"
            );
            let pdf = engine.render(&html).unwrap();
            let raw = String::from_utf8_lossy(&pdf);
            assert_eq!(
                raw.matches(&format!("/ShadingType {shading}")).count(),
                2,
                "{kind} {period}"
            );
            assert_eq!(raw.matches("/FunctionType 4").count(), 2, "{kind} {period}");
            assert!(raw.contains("/SMask"));
        }
    }
}

#[test]
fn ua_without_verifier_never_falls_back_to_an_unchecked_document() {
    let engine = Engine::builder().pdf_ua(true).build();
    let html = "<!doctype html><html lang=en><title>Report</title><p>Report</p></html>";
    for err in [
        engine.render(html).unwrap_err(),
        engine.render_to(html, &mut Vec::new()).unwrap_err(),
    ] {
        assert!(err.to_string().contains("verifier"), "{err}");
    }
}

#[test]
fn inline_block_before_figure_keeps_its_reading_position() -> Result<(), Box<dyn std::error::Error>>
{
    let engine = inline_figure_engine();
    for tag in ["label", "span"] {
        let bytes = engine.render(&format!(r#"<!doctype html><p>A<{tag} style="display:inline-block">B</{tag}><img width=20 height=20 src="figure.png" alt="図">C</p>"#))?;
        let (pdf, doc) = open_structure(bytes)?;
        let p = doc.try_get_key(b"/K")?.try_get_array_item(0)?;
        let kids = p.try_get_key(b"/K")?.try_get_array_as_vector()?;
        assert_eq!(kids.len(), 4, "{tag}");
        assert_eq!(page_mark(&p, &kids[0])?.1, 0);
        if tag == "span" {
            assert_eq!(kids[1].try_get_key(b"/S")?.try_get_name()?, b"/Span");
            assert_eq!(first_page_mark(&kids[1])?.1, 1);
        } else {
            assert_eq!(page_mark(&p, &kids[1])?.1, 1);
        }
        assert_eq!(kids[2].try_get_key(b"/S")?.try_get_name()?, b"/Figure");
        assert_eq!(first_page_mark(&kids[2])?.1, 2);
        assert_eq!(page_mark(&p, &kids[3])?.1, 3);
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn inline_block_before_figure_preserves_notes() -> Result<(), Box<dyn std::error::Error>> {
    let engine = inline_figure_engine();
    for role in ["doc-footnote", "doc-endnote"] {
        let bytes = engine.render(&format!(r#"<!doctype html><p>A<span role="{role}" lang="fr" style="display:inline-block">Note</span><img width=20 height=20 src="figure.png" alt="図">C</p>"#))?;
        let (pdf, doc) = open_structure(bytes)?;
        let p = doc.try_get_key(b"/K")?.try_get_array_item(0)?;
        let kids = p.try_get_key(b"/K")?.try_get_array_as_vector()?;
        let note = &kids[1];
        assert_eq!(note.try_get_key(b"/S")?.try_get_name()?, b"/Note");
        assert_eq!(note.try_get_key(b"/Lang")?.try_get_utf8_value()?, b"fr");
        assert_eq!(first_page_mark(note)?.1, 1);
        assert!(note.try_get_key(b"/P")?.is_same_object_as(&p));
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn anonymous_inline_block_keeps_text_and_figure_marks_separate()
-> Result<(), Box<dyn std::error::Error>> {
    let engine = inline_figure_engine();
    let bytes = engine.render(r#"<!doctype html><p>A<img width=16 height=16 src="figure.png" alt="First"><label style="display:inline-block">B<img width=16 height=16 src="figure.png" alt="Chart">C</label>D</p>"#)?;
    check_page_roles(
        bytes.clone(),
        &[b"/P", b"/Figure", b"/P", b"/Figure", b"/P"],
        false,
    )?;
    let (pdf, doc) = open_structure(bytes)?;
    let p = doc.try_get_key(b"/K")?.try_get_array_item(0)?;
    let kids = p.try_get_key(b"/K")?.try_get_array_as_vector()?;
    assert_eq!(kids.len(), 6);
    assert_eq!(
        kids[3].try_get_key(b"/Alt")?.try_get_utf8_value()?,
        b"Chart"
    );
    assert_eq!(first_page_mark(&kids[3])?.1, 3);
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn anonymous_inline_block_image_without_other_runs() -> Result<(), Box<dyn std::error::Error>> {
    let engine = inline_figure_engine();
    for prefix in ["", r#"<a href="https://example.org/">link</a>"#] {
        let bytes = engine.render(&format!(r#"<!doctype html><p>{prefix}<label style="display:inline-block"><img width=16 height=16 src="figure.png" alt="Chart"></label></p>"#))?;
        let (pdf, doc) = open_structure(bytes)?;
        let p = doc.try_get_key(b"/K")?.try_get_array_item(0)?;
        let kids = p.try_get_key(b"/K")?.try_get_array_as_vector()?;
        let figure = kids.last().unwrap();
        assert_eq!(figure.try_get_key(b"/S")?.try_get_name()?, b"/Figure");
        assert_eq!(figure.try_get_key(b"/Alt")?.try_get_utf8_value()?, b"Chart");
        assert_eq!(first_page_mark(figure)?.1, i64::from(!prefix.is_empty()));
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn anonymous_inline_block_inherits_link_and_uses_local_offsets()
-> Result<(), Box<dyn std::error::Error>> {
    let engine = inline_figure_engine();
    let bytes = engine.render(r#"<!doctype html><p><code>A</code><a href="https://example.org/"><label style="display:inline-block">B<img width=16 height=16 src="figure.png" alt="Chart">C</label></a>D</p>"#)?;
    let (pdf, doc) = open_structure(bytes)?;
    let p = doc.try_get_key(b"/K")?.try_get_array_item(0)?;
    let kids = p.try_get_key(b"/K")?.try_get_array_as_vector()?;
    assert_eq!(kids.len(), 3);
    assert_eq!(kids[0].try_get_key(b"/S")?.try_get_name()?, b"/Code");
    assert_eq!(kids[1].try_get_key(b"/S")?.try_get_name()?, b"/Link");
    let linked = kids[1].try_get_key(b"/K")?.try_get_array_as_vector()?;
    assert_eq!(linked.len(), 4);
    assert_eq!(page_mark(&kids[1], &linked[0])?.1, 1);
    assert_eq!(first_page_mark(&linked[1])?.1, 2);
    assert_eq!(page_mark(&kids[1], &linked[2])?.1, 3);
    assert_eq!(linked[3].try_get_key(b"/Type")?.try_get_name()?, b"/OBJR");
    assert_eq!(page_mark(&p, &kids[2])?.1, 4);
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn inline_note_scope_owns_figures_and_surrounding_runs() -> Result<(), Box<dyn std::error::Error>> {
    let engine = inline_figure_engine();
    for (role, text, lang) in [
        ("doc-footnote", "", ""),
        ("doc-endnote", "Caption", "lang=fr"),
    ] {
        let bytes = engine.render(&format!(r#"<!doctype html><p>Before<span role="{role}" {lang}>{text}<img width=16 height=16 src="figure.png" alt="Note diagram">{text}</span>After</p>"#))?;
        let (pdf, doc) = open_structure(bytes)?;
        let p = doc.try_get_key(b"/K")?.try_get_array_item(0)?;
        let kids = p.try_get_key(b"/K")?.try_get_array_as_vector()?;
        assert_eq!(kids.len(), 3);
        let note = &kids[1];
        assert_eq!(note.try_get_key(b"/S")?.try_get_name()?, b"/Note");
        if !lang.is_empty() {
            assert_eq!(note.try_get_key(b"/Lang")?.try_get_utf8_value()?, b"fr");
        }
        let note_kids = note.try_get_key(b"/K")?.try_get_array_as_vector()?;
        let index = usize::from(!text.is_empty());
        assert_eq!(note_kids.len(), 1 + 2 * index);
        let figure = &note_kids[index];
        assert_eq!(figure.try_get_key(b"/S")?.try_get_name()?, b"/Figure");
        assert!(figure.try_get_key(b"/P")?.is_same_object_as(note));
        assert_eq!(first_page_mark(figure)?.1, 1 + index as i64);
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn anonymous_inline_block_retains_enclosing_language() -> Result<(), Box<dyn std::error::Error>> {
    let engine = inline_figure_engine();
    for (lang, markup, nested) in [
        (
            "fr",
            r#"<span lang="fr"><label style="display:inline-block"><img width=16 height=16 src="figure.png" alt="Diagramme"></label></span>"#,
            false,
        ),
        (
            "de",
            r#"<span lang="fr"><label lang="de" style="display:inline-block"><img width=16 height=16 src="figure.png" alt="Diagramme"></label></span>"#,
            false,
        ),
        (
            "fr",
            r#"<span lang="fr"><label style="display:inline-block"><label style="display:inline-block">Avant<code><img width=16 height=16 src="figure.png" alt="Diagramme"></code>Après</label></label></span>"#,
            true,
        ),
    ] {
        let bytes = engine.render(&format!(r#"<!doctype html><p>{markup}</p>"#))?;
        let (pdf, doc) = open_structure(bytes)?;
        let p = doc.try_get_key(b"/K")?.try_get_array_item(0)?;
        let kids = p.try_get_key(b"/K")?.try_get_array_as_vector()?;
        assert_eq!(kids.len(), 1);
        let scope = &kids[0];
        assert_eq!(scope.try_get_key(b"/S")?.try_get_name()?, b"/Span");
        assert_eq!(scope.try_get_key(b"/Lang")?.try_get_utf8_value()?, b"fr");
        let mut content = scope.try_get_key(b"/K")?.try_get_array_as_vector()?;
        if lang != "fr" {
            assert_eq!(
                content[0].try_get_key(b"/Lang")?.try_get_utf8_value()?,
                lang.as_bytes()
            );
            content = content[0].try_get_key(b"/K")?.try_get_array_as_vector()?;
        }
        let figure = if nested {
            assert_eq!(content.len(), 3);
            assert_eq!(content[1].try_get_key(b"/S")?.try_get_name()?, b"/Code");
            content[1].try_get_key(b"/K")?.try_get_array_item(0)?
        } else {
            content[0].clone()
        };
        assert_eq!(
            figure.try_get_key(b"/Alt")?.try_get_utf8_value()?,
            b"Diagramme"
        );
        assert_eq!(first_page_mark(&figure)?.1, i64::from(nested));
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn inline_note_keeps_scoped_block_and_image_together() -> Result<(), Box<dyn std::error::Error>> {
    let engine = inline_figure_engine();
    for (role, markup, scope) in [
        ("doc-footnote", "<code>ABC</code>", b"/Code"),
        (
            "doc-endnote",
            "<a href='https://example.org/'>ABC</a>",
            b"/Link",
        ),
    ] {
        let bytes = engine.render(&format!(r#"<!doctype html><p>A<span role="{role}" lang="fr"><img width=16 height=16 src="figure.png" alt="Diagramme"><span style="display:inline-block">{markup}</span></span>B</p>"#))?;
        let (pdf, doc) = open_structure(bytes)?;
        let p = doc.try_get_key(b"/K")?.try_get_array_item(0)?;
        let kids = p.try_get_key(b"/K")?.try_get_array_as_vector()?;
        assert_eq!(kids.len(), 3);
        let note = &kids[1];
        assert_eq!(note.try_get_key(b"/S")?.try_get_name()?, b"/Note");
        assert_eq!(note.try_get_key(b"/Lang")?.try_get_utf8_value()?, b"fr");
        let body = note.try_get_key(b"/K")?.try_get_array_as_vector()?;
        assert_eq!(body.len(), 2);
        assert_eq!(body[0].try_get_key(b"/S")?.try_get_name()?, b"/Figure");
        assert_eq!(first_page_mark(&body[0])?.1, 1);
        assert_eq!(body[1].try_get_key(b"/S")?.try_get_name()?, b"/Span");
        let inner = body[1].try_get_key(b"/K")?.try_get_array_item(0)?;
        assert_eq!(inner.try_get_key(b"/S")?.try_get_name()?, scope);
        assert!(inner.try_get_key(b"/P")?.is_same_object_as(&body[1]));
        if scope == b"/Link" {
            let obj = inner.try_get_key(b"/K")?.try_get_array_item(1)?;
            assert_eq!(obj.try_get_key(b"/Type")?.try_get_name()?, b"/OBJR");
            let annotation = obj.try_get_key(b"/Obj")?;
            assert!(annotation.try_get_key(b"/StructParent")?.try_is_integer()?);
            assert_eq!(
                annotation
                    .try_get_key(b"/A")?
                    .try_get_key(b"/URI")?
                    .try_get_utf8_value()?,
                b"https://example.org/"
            );
        }
        assert_eq!(first_page_mark(&inner)?.1, 2);
        assert_eq!(page_mark(&p, &kids[2])?.1, 3);
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn inline_block_owns_its_nested_figure_and_text() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = inline_figure_engine().render(r#"<!doctype html><p>A<img width=16 height=16 src="figure.png" alt="First"><span style="display:inline-block" lang="fr">B<img width=16 height=16 src="figure.png" alt="Seconde">C</span></p>"#)?;
    let (pdf, doc) = open_structure(bytes)?;
    let p = doc.try_get_key(b"/K")?.try_get_array_item(0)?;
    let kids = p.try_get_key(b"/K")?.try_get_array_as_vector()?;
    assert_eq!(kids.len(), 3);
    assert_eq!(
        kids[1].try_get_key(b"/Alt")?.try_get_utf8_value()?,
        b"First"
    );
    let block = &kids[2];
    assert_eq!(block.try_get_key(b"/S")?.try_get_name()?, b"/Span");
    assert_eq!(block.try_get_key(b"/Lang")?.try_get_utf8_value()?, b"fr");
    let nested = block.try_get_key(b"/K")?.try_get_array_as_vector()?;
    assert_eq!(nested.len(), 3);
    assert_eq!(page_mark(block, &nested[0])?.1, 2);
    assert!(nested[1].try_get_key(b"/P")?.is_same_object_as(block));
    assert_eq!(
        nested[1].try_get_key(b"/Alt")?.try_get_utf8_value()?,
        b"Seconde"
    );
    assert_eq!(first_page_mark(&nested[1])?.1, 3);
    assert_eq!(page_mark(block, &nested[2])?.1, 4);
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn linked_inline_block_keeps_its_code_under_one_link() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = inline_figure_engine().render(r#"<!doctype html><p><a href="https://example.org/">A<span style="display:inline-block"><code>ABC</code></span>B</a></p>"#)?;
    let (pdf, doc) = open_structure(bytes)?;
    let p = doc.try_get_key(b"/K")?.try_get_array_item(0)?;
    let kids = p.try_get_key(b"/K")?.try_get_array_as_vector()?;
    assert_eq!(kids.len(), 1);
    let link = &kids[0];
    assert_eq!(link.try_get_key(b"/S")?.try_get_name()?, b"/Link");
    let content = link.try_get_key(b"/K")?.try_get_array_as_vector()?;
    assert_eq!(content.len(), 4);
    let code = content[1].try_get_key(b"/K")?.try_get_array_item(0)?;
    assert_eq!(code.try_get_key(b"/S")?.try_get_name()?, b"/Code");
    assert_eq!(first_page_mark(&code)?.1, 1);
    assert_eq!(content[3].try_get_key(b"/Type")?.try_get_name()?, b"/OBJR");
    assert!(!pdf.any_warnings());
    Ok(())
}
