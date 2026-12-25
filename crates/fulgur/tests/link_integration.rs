//! Integration tests: `<a href>` is emitted as PDF `/Link` annotation.

mod support;
use fulgur::{Engine, asset::AssetBundle};
use support::links::{Target, read};

fn check_uri(bytes: Vec<u8>, uri: &str) {
    let links = read(bytes);
    assert_eq!(links.len(), 1, "{links:?}");
    assert_eq!(links[0].target, Target::Uri(uri.into()));
}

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
    check_uri(bytes, "https://example.com");
}

#[test]
fn internal_anchor_produces_destination() {
    let html = r##"<html><body>
        <p><a href="#section">jump</a></p>
        <div style="height:1500px"></div>
        <h2 id="section">Target</h2>
    </body></html>"##;
    let bytes = engine().render(html).expect("render");
    let links = read(bytes);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].page, 1);
    assert!(matches!(links[0].target, Target::Page(n) if n > 1));
}

#[test]
fn unresolved_internal_anchor_is_ignored_not_error() {
    let html = r##"<html><body><p><a href="#nope">dangling</a></p></body></html>"##;
    let bytes = engine().render(html).expect("render should not fail");
    assert!(read(bytes).is_empty());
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
    let links = read(bytes);
    assert!(!links.is_empty());
    let mut pages = std::collections::HashSet::new();
    for link in links {
        assert_eq!(link.target, Target::Uri("https://multiline.test".into()));
        assert!(pages.insert(link.page));
        assert!(link.quads > 1);
    }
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
    let links = read(bytes);
    assert!(links.len() >= 2);
    for link in &links {
        assert_eq!(link.target, Target::Uri("https://cross.test".into()));
    }
    for pair in links.windows(2) {
        assert_eq!(pair[0].page + 1, pair[1].page);
        assert_ne!(pair[0].id, pair[1].id);
    }
}

#[test]
fn link_works_through_gcpm_render_path() {
    // @page rule forces render_to_pdf_with_gcpm rather than render_to_pdf.
    let html = r##"<html>
        <head><style>@page { margin: 2cm; @top-center { content: "Header"; } }</style></head>
        <body><p><a href="https://gcpm.test">click</a></p></body>
    </html>"##;
    let bytes = engine().render(html).unwrap();
    check_uri(bytes, "https://gcpm.test");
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
    let links = read(bytes);
    assert!(links.len() >= 2);
    for link in links {
        assert_eq!(
            link.target,
            Target::Uri("https://margin-box-link.test".into())
        );
    }
}

#[test]
fn anchor_wrapping_inline_image_is_clickable() {
    let html = r##"<html><body><p><a href="https://img.test"><img src="pixel.png" width="100" height="50"/></a></p></body></html>"##;
    let bytes = engine_with_png("pixel.png").render(html).unwrap();
    check_uri(bytes, "https://img.test");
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
    let links = read(bytes);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].figures, ["Shop"]);
    assert_eq!(links[0].contents.as_deref(), Some("Shop"));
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
    let links = read(bytes);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].figures, ["A", "B"]);
}

#[cfg(feature = "raikiri")]
#[test]
fn reused_images_keep_each_link_destination_and_figure_name() {
    use fulgur::{Backend, EngineExt};
    let html = r##"<!doctype html>
        <p style="writing-mode:vertical-rl;height:200px"><a href="#end">See<img
          src="https://example.org/pixel.png" alt="Map" width="24" height="24"></a></p>
        <p style="transform:rotate(10deg)"><a href="https://example.org/key"><img
          src="https://example.org/pixel.png" alt="Legend" width="24" height="24">Key</a></p>
        <p id="end" style="break-before:page">End</p>"##;
    let mut assets = AssetBundle::new();
    assets.add_image("https://example.org/pixel.png", MINIMAL_PNG.to_vec());
    let engine = Engine::builder()
        .assets(assets)
        .tagged(true)
        .template("links", html)
        .build();
    for bytes in [
        engine.render_html_with(Backend::Raikiri, html).unwrap(),
        engine
            .render_template_streaming_with(Backend::Raikiri)
            .unwrap(),
    ] {
        let mut pdf = support::open_pdf(bytes);
        let ops = support::content_stream::inspect_pdf(&mut pdf);
        assert_eq!(ops.images.len(), 1);
        assert_eq!(ops.images.values().next(), Some(&2));
        let links = support::links::collect(&mut pdf).unwrap();
        assert!(!pdf.any_warnings());
        assert_eq!(links.len(), 2, "{links:?}");
        assert_eq!(links[0].target, Target::Page(2));
        assert_eq!(links[0].figures, ["Map"]);
        assert_eq!(
            links[1].target,
            Target::Uri("https://example.org/key".into())
        );
        assert_eq!(links[1].figures, ["Legend"]);
        assert!(links.iter().all(|l| l.tag.is_some() && l.page == 1));
        assert_ne!(links[0].tag, links[1].tag);
    }
}

#[test]
fn metadata_cannot_supply_a_second_clickable_page() {
    let bytes = Engine::builder()
        .title("https://cross.test")
        .build()
        .render(r#"<p><a href="https://cross.test">One</a></p>"#)
        .unwrap();
    check_uri(bytes, "https://cross.test");
}

#[test]
fn escaped_uri_has_one_action() {
    let bytes = engine()
        .render(r#"<p><a href="https://example.com/a(b)c">go</a></p>"#)
        .unwrap();
    check_uri(bytes, "https://example.com/a(b)c");
}

#[cfg(feature = "raikiri")]
#[test]
fn wrapped_links_preserve_areas_order_and_destinations_across_pdf_versions() {
    use Target::{Page, Uri};
    use fulgur::{Backend, EngineExt, PdfSettings, PdfVersion::*};
    use std::collections::HashSet;
    let html = r##"<!doctype html><html><body>
        <p><a href="#absent">Missing<br>X</a></p>
        <p>See <a href="#last">Long internal link<br>I</a> now</p>
        <p>See <a href="https://example.org/path">Long external link<br>E</a> now</p>
        <p style="break-before:page">Middle</p>
        <p style="break-before:page" id="last">Target</p>
    </body></html>"##;
    for version in [V1_4, V1_5, V1_6, V1_7, V2_0] {
        let engine = Engine::builder()
            .tagged(true)
            .template("links.html", html)
            .pdf_settings(PdfSettings {
                version,
                ..Default::default()
            })
            .build();
        let check = |bytes| {
            let links = read(bytes);
            let split = matches!(version, V1_4 | V1_5);
            assert_eq!(
                links.len(),
                if split { 4 } else { 2 },
                "{version:?}: {links:?}"
            );
            let mut parents = HashSet::new();
            for (i, link) in links.iter().enumerate() {
                assert_eq!(link.page, 1);
                assert!(parents.insert(link.parent.expect("tagged link")));
                assert_eq!(
                    link.target,
                    if i < links.len() / 2 {
                        Page(3)
                    } else {
                        Uri("https://example.org/path".into())
                    }
                );
                assert_eq!(link.quads, if split { 0 } else { 2 });
            }
            if split {
                for pair in links.as_chunks::<2>().0 {
                    assert_eq!(pair[0].tag, pair[1].tag);
                    assert!(pair[0].rect.lly > pair[1].rect.lly);
                    assert!(pair[0].rect.urx > pair[1].rect.urx + 10., "{pair:?}");
                }
            }
        };
        check(engine.render_html_with(Backend::Raikiri, html).unwrap());
        check(
            engine
                .render_template_streaming_with(Backend::Raikiri)
                .unwrap(),
        );
        let mut out = Vec::new();
        engine
            .render_template_streaming_to_with(Backend::Raikiri, &mut out)
            .unwrap();
        check(out);
    }
}

#[cfg(feature = "raikiri")]
#[test]
fn adjacent_links_do_not_cover_each_other_or_the_intervening_text() {
    use fulgur::{Backend, EngineExt};
    let html = r##"<!doctype html><p><a href="#last">Here</a> plain text <a href="https://example.org/next">There</a></p>
        <p id="last" style="break-before:page">Last</p>"##;
    let links = read(engine().render_html_with(Backend::Raikiri, html).unwrap());
    assert_eq!(links.len(), 2);
    assert_eq!(links[0].target, Target::Page(2));
    assert_eq!(
        links[1].target,
        Target::Uri("https://example.org/next".into())
    );
    assert!(links[0].rect.urx + 10. < links[1].rect.llx, "{links:?}");
}

#[cfg(feature = "raikiri")]
#[test]
fn generated_inline_icons_stay_inside_the_link() {
    use fulgur::{Backend, EngineExt};
    let html = r##"<!doctype html><style>
    p{margin:0} .start::before,.end::after{content:'';display:inline-block;width:40px;height:16px;background:red}
    .image::after{content:url('https://example.org/pixel.png')}
    </style>
    <p><a href="#end">Click</a>Next</p>
    <p><a href="#end" class="start">Click</a>Next</p>
    <p><a href="#end" class="end">Click</a>Next</p>
    <p><a href="#end" class="start end">Click</a>Next</p>
    <p><a href="#end" class="image">Click</a>Next</p>
    <p id="end" style="break-before:page">End</p>"##;
    let mut assets = AssetBundle::new();
    assets.add_image("https://example.org/pixel.png", MINIMAL_PNG.to_vec());
    let e = Engine::builder()
        .assets(assets)
        .tagged(true)
        .template("links", html)
        .build();
    for bytes in [
        e.render_html_with(Backend::Raikiri, html).unwrap(),
        e.render_template_streaming_with(Backend::Raikiri).unwrap(),
    ] {
        let links = read(bytes);
        assert_eq!(links.len(), 5, "{links:?}");
        let plain = &links[0].rect;
        for (link, extra) in links[1..].iter().zip([30., 30., 60., 0.75]) {
            assert!(link.tag.is_some() && link.target == Target::Page(2));
            assert!((link.rect.llx - plain.llx).abs() < 0.02, "{links:?}");
            assert!(
                (link.rect.urx - plain.urx - extra).abs() < 0.02,
                "{links:?}"
            );
        }
    }
}

#[cfg(feature = "raikiri")]
#[test]
fn inline_link_includes_padding_and_border_but_not_adjacent_text() {
    use fulgur::{Backend, EngineExt};
    let html = r#"<!doctype html>
        <p><a href="https://example.org/plain">Click</a></p>
        <p><a href="https://example.org/padded" style="padding:0 24px;background:yellow">Click</a>Next</p>
        <p><a href="https://example.org/border" style="padding-left:8px;border-right:4px solid">Click</a>Next</p>"#;
    let links = read(engine().render_html_with(Backend::Raikiri, html).unwrap());
    assert_eq!(links.len(), 3);
    let plain = &links[0].rect;
    for (link, extra) in links[1..].iter().zip([36., 9.]) {
        assert!((link.rect.llx - plain.llx).abs() < 0.01, "{link:?}");
        assert!((link.rect.urx - plain.urx - extra).abs() < 0.01, "{link:?}");
    }
}

#[cfg(feature = "raikiri")]
#[test]
fn decorated_link_fragments() {
    use fulgur::{Backend, EngineExt, PdfSettings, PdfVersion};
    let html = r##"<!doctype html><style>p{width:320px;margin:0}a{background:yellow}</style>
    <p><a href="#end">Alpha</a> text</p>
    <p><a href="#end" style="padding:0 10%">Alpha</a> text</p>
    <p><a href="#end" style="padding:0 32px">Alpha</a> text</p>
    <p>See <a href="#end">Alpha<br>I</a> text</p>
    <p>See <a href="#end" style="padding:0 16px">Alpha<br>I</a> text</p>
    <p>See <a href="#end" style="padding:0 16px">Alpha<br>I<br>Last</a> text</p>
    <p>See <a href="https://example.org/percent" style="padding:0 5%">Alpha<br>I</a> text</p>
    <p><a href="https://example.org/mixed">word אבג end</a> here</p>
    <p><a href="#absent">Not found</a> <a href="#end">Jump</a></p>
    <p id="end" style="break-before:page">End</p>"##;
    use PdfVersion::*;
    for version in [V1_4, V1_5, V1_6, V1_7, V2_0] {
        let split = matches!(version, V1_4 | V1_5);
        let e = Engine::builder()
            .template("links", html)
            .pdf_settings(PdfSettings {
                version,
                ..Default::default()
            })
            .build();
        for bytes in [
            e.render_html_with(Backend::Raikiri, html).unwrap(),
            e.render_template_streaming_with(Backend::Raikiri).unwrap(),
        ] {
            let links = read(bytes);
            assert_eq!(links.len(), if split { 14 } else { 9 }, "{links:?}");
            let width = |i: usize| links[i].rect.urx - links[i].rect.llx;
            let close = |a: f64, b: f64| assert!((a - b).abs() < 0.02, "{a} vs {b}: {links:?}");
            close(width(1), width(0) + 48.);
            close(width(2), width(1));
            if !split {
                for (link, count) in links[3..7].iter().zip([2, 2, 3, 2]) {
                    assert_eq!(link.quads, count);
                }
                close(width(4), width(6));
                assert!(width(4) < 240.);
                assert_eq!(links[8].target, Target::Page(2));
                continue;
            }
            for first in [5, 7, 10] {
                close(width(first), width(3) + 12.);
            }
            for last in [6, 11] {
                close(width(last), width(4) + 12.);
            }
            close(width(8), width(4));
            assert!(width(9) < 240.);
            assert!(width(12) > 0. && width(12) < 240.);
            assert!(
                links[..10]
                    .iter()
                    .all(|link| link.target == Target::Page(2))
            );
            assert_eq!(
                links[10].target,
                Target::Uri("https://example.org/percent".into())
            );
            assert_eq!(links[11].target, links[10].target);
            assert_eq!(
                links[12].target,
                Target::Uri("https://example.org/mixed".into())
            );
            assert_eq!(links[13].target, Target::Page(2));
        }
    }
}

#[cfg(feature = "raikiri")]
#[test]
fn inline_links_preserve_layout_when_the_text_axis_changes() {
    use fulgur::{Backend, EngineExt};
    let html = r##"<!doctype html><style>p{width:320px;margin:0}</style>
    <p><a href="#end">Alpha</a> text</p>
    <p><span><a href="#end" style="padding:0 10%">Alpha</a> text</span></p>
    <p style="transform:rotate(15deg)"><a href="#end">Alpha</a> text</p>
    <p style="writing-mode:vertical-rl;height:200px"><a href="#end">Alpha</a> text</p>
    <p id="end" style="break-before:page">End</p>"##;
    let e = Engine::builder()
        .tagged(true)
        .template("links", html)
        .build();
    for bytes in [
        e.render_html_with(Backend::Raikiri, html).unwrap(),
        e.render_template_streaming_with(Backend::Raikiri).unwrap(),
    ] {
        let links = read(bytes);
        assert_eq!(links.len(), 4, "{links:?}");
        assert!(
            links
                .iter()
                .all(|l| l.tag.is_some() && l.target == Target::Page(2)),
            "{links:?}"
        );
        let width = |i: usize| links[i].rect.urx - links[i].rect.llx;
        assert!((width(1) - width(0) - 48.).abs() < 0.02, "{links:?}");
        assert_eq!(links[2].quads, 1, "{links:?}");
        assert!(
            links[3].rect.ury - links[3].rect.lly > width(3),
            "{links:?}"
        );
    }
}

#[test]
fn linked_images_keep_language_and_order() -> Result<(), Box<dyn std::error::Error>> {
    let html = r#"<!doctype html><html lang="en"><p>
      <a href="https://example.org/map"><span lang="fr"><img
        src="https://example.org/pixel.png" alt="Carte" width="20" height="20"><img
        src="https://example.org/pixel.png" alt="Nord" width="20" height="20"></span></a>
      <a href="https://example.org/key"><span lang="de"><img
        src="https://example.org/pixel.png" alt="Legende" width="20" height="20"></span></a>
    </p></html>"#;
    let mut assets = AssetBundle::new();
    assets.add_image("https://example.org/pixel.png", MINIMAL_PNG.to_vec());
    let engine = Engine::builder()
        .assets(assets)
        .tagged(true)
        .template("links", html)
        .build();
    let check = |bytes| -> Result<(), Box<dyn std::error::Error>> {
        let mut pdf = support::open_pdf(bytes);
        let links = support::links::collect(&mut pdf)?;
        assert_eq!(links.len(), 2, "{links:?}");
        assert_ne!(links[0].tag, links[1].tag);
        for (link, uri, lang, names) in [
            (
                &links[0],
                "https://example.org/map",
                "fr",
                &["Carte", "Nord"][..],
            ),
            (&links[1], "https://example.org/key", "de", &["Legende"][..]),
        ] {
            assert_eq!(link.target, Target::Uri(uri.into()));
            let owner = pdf.get_object_handle(link.tag.expect("tagged link"));
            let mut span = None;
            for kid in owner.try_get_key(b"/K")?.try_get_array_as_vector()? {
                let role = kid.try_get_key(b"/S")?;
                if role.try_is_name()? && role.try_get_name()? == b"/Span" {
                    assert!(span.replace(kid).is_none());
                }
            }
            let span = &span.expect("language span");
            assert!(span.try_get_key(b"/P")?.is_same_object_as(&owner));
            assert_eq!(
                span.try_get_key(b"/Lang")?.try_get_utf8_value()?,
                lang.as_bytes()
            );
            let figures = span.try_get_key(b"/K")?.try_get_array_as_vector()?;
            assert_eq!(figures.len(), names.len());
            for (figure, name) in figures.iter().zip(names) {
                assert!(figure.try_get_key(b"/P")?.is_same_object_as(span));
                assert_eq!(figure.try_get_key(b"/S")?.try_get_name()?, b"/Figure");
                assert_eq!(
                    figure.try_get_key(b"/Alt")?.try_get_utf8_value()?,
                    name.as_bytes()
                );
                assert!(!figure.try_get_key(b"/K")?.is_null());
            }
        }
        assert!(!pdf.any_warnings());
        Ok(())
    };
    check(engine.render(html)?)?;
    check(engine.render_template()?)?;
    #[cfg(feature = "raikiri")]
    {
        use fulgur::{Backend, EngineExt};
        check(engine.render_html_with(Backend::Raikiri, html)?)?;
        check(engine.render_template_streaming_with(Backend::Raikiri)?)?;
    }
    Ok(())
}

#[cfg(feature = "raikiri")]
#[test]
fn zero_width_link_does_not_cover_adjacent_text() {
    use fulgur::{Backend, EngineExt};
    let html = r#"<!doctype html><p>Before <a href="https://example.org/hidden">&#8203;</a>After <a href="https://example.org/visible">Next</a></p>"#;
    let engine = Engine::builder().template("links", html).build();
    for bytes in [
        engine.render_html_with(Backend::Raikiri, html).unwrap(),
        engine
            .render_template_streaming_with(Backend::Raikiri)
            .unwrap(),
    ] {
        check_uri(bytes, "https://example.org/visible");
    }
}
