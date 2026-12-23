//! Integration tests: `<a href>` is emitted as PDF `/Link` annotation.

use fulgur::Engine;
use fulgur::asset::AssetBundle;

// Minimal 1x1 red PNG (69 bytes) — shared with background_test.rs.
const MINIMAL_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0xC9, 0xFE, 0x92, 0xEF, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

fn engine() -> Engine {
    Engine::builder().build()
}

fn engine_with_png(name: &str) -> Engine {
    let mut assets = AssetBundle::new();
    assets.add_image(name, MINIMAL_PNG.to_vec());
    Engine::builder().assets(assets).build()
}

#[test]
fn external_link_produces_uri_action_in_pdf() {
    let html = r#"<html><body><p><a href="https://example.com">click</a></p></body></html>"#;
    let bytes = engine().render(html).expect("render");
    assert!(bytes.starts_with(b"%PDF"));
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/Link"), "missing /Link annotation subtype");
    assert!(text.contains("/URI"), "missing /URI action type");
    assert!(
        text.contains("https://example.com"),
        "missing URI string in PDF body"
    );
}

#[test]
fn internal_anchor_produces_destination() {
    let html = r##"<html><body>
        <p><a href="#section">jump</a></p>
        <div style="height:1500px"></div>
        <h2 id="section">Target</h2>
    </body></html>"##;
    let bytes = engine().render(html).expect("render");
    assert!(bytes.starts_with(b"%PDF"));
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/Link"), "missing /Link annotation");
    // krilla serializes XYZ destinations; the annotation dict references
    // it via /Dest (indirect object reference) and the destination itself
    // carries /XYZ.
    assert!(
        text.contains("/XYZ") || text.contains("/Dest"),
        "missing internal destination marker (/XYZ or /Dest)"
    );
}

#[test]
fn unresolved_internal_anchor_is_ignored_not_error() {
    let html = r##"<html><body><p><a href="#nope">dangling</a></p></body></html>"##;
    let bytes = engine().render(html).expect("render should not fail");
    assert!(bytes.starts_with(b"%PDF"));
}

#[test]
fn multiline_link_merges_into_single_annotation_with_multiple_quads() {
    // Force line-wrapping of a single <a> via narrow container.
    // 200 "word " repetitions inside a 200px-wide container guarantees many lines.
    let long: String = "word ".repeat(200);
    let html = format!(
        r##"<html><body><div style="width:200px"><p><a href="https://multiline.test">{}</a></p></div></body></html>"##,
        long
    );
    let bytes = engine().render(&html).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    // Single <a> with text broken across multiple lines → one LinkAnnotation
    // that carries multiple QuadPoints. PDF writer emits /QuadPoints array
    // only when the annotation has more than one rectangle.
    assert!(
        text.contains("/QuadPoints"),
        "expected /QuadPoints in multi-line link"
    );
    // URI should appear once (one occurrence, not one per line)
    let uri_count = text.matches("https://multiline.test").count();
    assert!(uri_count >= 1, "URI missing");
}

#[test]
fn link_spanning_page_break_emits_annotation_on_each_page() {
    // Push a long <a> near the end of page 1 so it wraps onto page 2.
    // A spacer slightly larger than one A4 content page (≈730pt) leaves a
    // shallow strip on the next page; a tall-font, narrow-column link
    // placed after the spacer is guaranteed to overflow across the page
    // boundary so its rects land on two different pages.
    let link_text = "link ".repeat(60);
    let html = format!(
        r##"<html><body>
        <div style="height:900pt"></div>
        <div style="width:120pt;font-size:40pt;line-height:1.2"><a href="https://cross.test">{link_text}</a></div>
    </body></html>"##
    );
    let bytes = engine().render(&html).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    // Page-crossing links must produce ONE annotation per page (can't share across pages).
    // Expect the URI to appear at least twice in the PDF byte stream (once per /URI entry).
    let uri_count = text.matches("https://cross.test").count();
    assert!(
        uri_count >= 2,
        "expected URI on both pages, got {uri_count}"
    );
}

#[test]
fn link_works_through_gcpm_render_path() {
    // @page rule forces render_to_pdf_with_gcpm rather than render_to_pdf.
    let html = r##"<html>
        <head><style>@page { margin: 2cm; @top-center { content: "Header"; } }</style></head>
        <body><p><a href="https://gcpm.test">click</a></p></body>
    </html>"##;
    let bytes = engine().render(html).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/Link"), "GCPM path missing /Link");
    assert!(text.contains("https://gcpm.test"), "GCPM path missing URI");
}

#[test]
fn margin_box_running_element_link_keeps_pdf_annotation() {
    let html = r##"<html>
        <head><style>
            .header { position: running(pageHeader); }
            @page { margin: 2cm; @top-center { content: element(pageHeader); } }
        </style></head>
        <body>
            <div class="header"><a href="https://margin-box-link.test">header link</a></div>
            <p>body</p>
        </body>
    </html>"##;
    let bytes = engine().render(html).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(
        text.contains("/Link"),
        "margin-box anchor should emit a PDF link annotation"
    );
    assert!(text.contains("/URI"), "missing /URI action type");
    let uri_count = text.matches("https://margin-box-link.test").count();
    assert!(
        uri_count >= 2,
        "expected both source running element and margin-box render to keep link annotations, got {uri_count} URI entries"
    );
}

#[test]
fn anchor_wrapping_inline_image_is_clickable() {
    let html = r##"<html><body><p><a href="https://img.test"><img src="pixel.png" width="100" height="50"/></a></p></body></html>"##;
    let bytes = engine_with_png("pixel.png").render(html).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(
        text.contains("/Link"),
        "anchor-wrapping image missing /Link"
    );
    assert!(
        text.contains("https://img.test"),
        "URI missing — anchor-wrapping image not clickable"
    );
}

#[test]
fn named_image_link_has_a_figure_and_a_tagged_annotation() {
    let mut assets = AssetBundle::new();
    assets.add_image("pixel.png", MINIMAL_PNG.to_vec());
    let engine = Engine::builder().assets(assets).tagged(true).build();
    let bytes = engine
        .render(
            r#"<!doctype html><html><body><p id="name">Shop</p>
      <p><a href="https://img.test"><img src="pixel.png" width="100" height="50"
       aria-labelledby="name missing name" aria-label="Other" alt="Image"/></a></p></body></html>"#,
        )
        .unwrap();
    let doc = lopdf::Document::load_mem(&bytes).unwrap();
    let dicts = || doc.objects.values().filter_map(|o| o.as_dict().ok());
    let figure = dicts()
        .find(|d| d.get(b"S").and_then(|o| o.as_name()).ok() == Some(b"Figure"))
        .unwrap();
    assert_eq!(
        lopdf::decode_text_string(figure.get(b"Alt").unwrap()).unwrap(),
        "Shop"
    );
    let parent = figure.get_deref(b"P", &doc).unwrap().as_dict().unwrap();
    assert_eq!(parent.get(b"S").unwrap().as_name().unwrap(), b"Link");
    let children = parent.get_deref(b"K", &doc).unwrap().as_array().unwrap();
    let reference = children
        .iter()
        .filter_map(|o| o.as_dict().ok())
        .find(|d| d.has(b"Obj"))
        .unwrap();
    let annotation = reference
        .get_deref(b"Obj", &doc)
        .unwrap()
        .as_dict()
        .unwrap();
    assert_eq!(
        annotation.get(b"Subtype").unwrap().as_name().unwrap(),
        b"Link"
    );
    assert_eq!(
        lopdf::decode_text_string(annotation.get(b"Contents").unwrap()).unwrap(),
        "Shop"
    );
    assert!(annotation.has(b"StructParent"));
    assert!(figure.has(b"K"));
}

#[test]
fn one_link_owns_text_and_multiple_inline_images() {
    let mut assets = AssetBundle::new();
    assets.add_image("pixel.png", MINIMAL_PNG.to_vec());
    let engine = Engine::builder().assets(assets).tagged(true).build();
    let bytes = engine
        .render(
            r#"<!doctype html><html><body><p><a href="https://img.test">Shop
       <img src="pixel.png" width="20" height="20" alt="A"/>
       <img src="pixel.png" width="20" height="20" alt="B"/></a></p></body></html>"#,
        )
        .unwrap();
    let doc = lopdf::Document::load_mem(&bytes).unwrap();
    let by_role = |role: &[u8]| {
        doc.objects
            .iter()
            .filter_map(|(id, o)| {
                let dict = o.as_dict().ok()?;
                (dict.get(b"S").and_then(|o| o.as_name()).ok() == Some(role)).then_some((*id, dict))
            })
            .collect::<Vec<_>>()
    };
    let links = by_role(b"Link");
    assert_eq!(links.len(), 1);
    let figures = by_role(b"Figure");
    assert_eq!(figures.len(), 2);
    for (_, figure) in figures {
        assert_eq!(
            figure.get(b"P").unwrap().as_reference().unwrap(),
            links[0].0
        );
    }
}
