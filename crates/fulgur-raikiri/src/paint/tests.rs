use super::*;
use raikiri_html::{LayoutConfig, LayoutOptions, LayoutStatus, PageDefaults, RenderResources};

#[test]
fn legacy_pages_keep_inline_svg_root_opacity() {
    // The legacy painter has no opacity groups, so the SVG must keep its root
    // opacity instead of leaving it to a PushOpacity event.
    let resources = RenderResources::new();
    let document = raikiri_html::parse_html_with_resources(
        &b"<style>@page{size:100px 100px;margin:0}body{margin:0}svg{display:block;opacity:.5}</style><svg width='20' height='10'><rect width='20' height='10' fill='red'/></svg>"[..],
        &resources,
    ).unwrap();
    let LayoutStatus::Completed(layout) = raikiri_html::layout(
        &document,
        PageDefaults::default(),
        LayoutConfig::default(),
        LayoutOptions::new(),
    )
    .unwrap() else {
        panic!("expected completed layout")
    };
    let page = layout.page(0).unwrap();
    let mut ops = Vec::new();
    let size = (100.0, 100.0);
    let mut surface = Surface::record(&mut ops);
    let mut fonts = FontCache::default();
    let mut svg = svg::SvgCache::default();
    let mut raster = raster::RasterCache::for_tests(resources.image_pixel_source_ref());
    paint_legacy(
        &mut surface,
        &page,
        &page.paint_order(),
        &page.text_runs(),
        &mut fonts,
        &mut svg,
        &mut raster,
        &mut crate::tagging::Tags::disabled(),
        None,
    )
    .unwrap();
    surface.finish();
    let parsed = lopdf::Document::load_mem(&crate::stream::output::test_page(size, ops)).unwrap();
    assert!(
        parsed
            .objects
            .values()
            .filter_map(|object| object.as_dict().ok())
            .any(|dict| dict.get(b"ca").ok().and_then(|value| value.as_float().ok()) == Some(0.5))
    );
}

#[test]
fn legacy_pages_keep_inline_svg_vectors() {
    let resources = RenderResources::new();
    let document = raikiri_html::parse_html_with_resources(
        &b"<style>@page{size:100px 100px;margin:0}body{margin:0}svg{display:block}</style><svg width='20' height='10'><rect width='20' height='10' fill='red'/></svg>"[..],
        &resources,
    ).unwrap();
    let LayoutStatus::Completed(layout) = raikiri_html::layout(
        &document,
        PageDefaults::default(),
        LayoutConfig::default(),
        LayoutOptions::new(),
    )
    .unwrap() else {
        panic!("expected completed layout")
    };
    let page = layout.page(0).unwrap();
    let mut ops = Vec::new();
    let size = (100.0, 100.0);
    let mut surface = Surface::record(&mut ops);
    let mut fonts = FontCache::default();
    let mut svg = svg::SvgCache::default();
    let mut raster = raster::RasterCache::for_tests(resources.image_pixel_source_ref());
    paint_legacy(
        &mut surface,
        &page,
        &page.paint_order(),
        &page.text_runs(),
        &mut fonts,
        &mut svg,
        &mut raster,
        &mut crate::tagging::Tags::disabled(),
        None,
    )
    .unwrap();
    surface.finish();
    let bytes = crate::stream::output::test_page(size, ops);
    let parsed = lopdf::Document::load_mem(&bytes).unwrap();
    let page_id = *parsed.get_pages().values().next().unwrap();
    let content = lopdf::content::Content::decode(&parsed.get_page_content(page_id)).unwrap();
    assert!(
        content
            .operations
            .iter()
            .any(|operation| operation.operator == "rg"
                && operation.operands == vec![1.into(), 0.into(), 0.into()])
    );
    assert!(
        content
            .operations
            .iter()
            .any(|operation| matches!(operation.operator.as_str(), "f" | "f*"))
    );
    assert!(!parsed.objects.values().any(|value| {
        value
            .as_stream()
            .ok()
            .and_then(|stream| stream.dict.get(b"Subtype").ok())
            .and_then(|value| value.as_name().ok())
            == Some(b"Image".as_slice())
    }));
}

mod raster_tests;

#[test]
fn producer_fragmentainer_clip_is_applied_before_its_opacity_group() {
    let resources = RenderResources::new();
    let document = raikiri_html::parse_html_with_resources(
        &b"<style>@page{size:100px 100px;margin:0}body{margin:0}div{width:60px;height:60px;background:red}</style><div></div>"[..],
        &resources,
    ).unwrap();
    let LayoutStatus::Completed(layout) = raikiri_html::layout(
        &document,
        PageDefaults::default(),
        LayoutConfig::default(),
        LayoutOptions::new(),
    )
    .unwrap() else {
        panic!("completed layout")
    };
    let page = layout.page(0).unwrap();
    let dom = page.dom();
    let fragment = page
        .fragments()
        .find(|fragment| dom.local_name(fragment.node()) == Some("div"))
        .unwrap();
    let events = [
        PaintEvent::PushClip(
            raikiri_html::PaintClip::new(PaintRect::new(20.0, 20.0, 10.0, 10.0)),
            raikiri_html::ClipKind::Fragmentainer,
        ),
        PaintEvent::PushOpacity(0.5),
        PaintEvent::Box(fragment),
        PaintEvent::PopOpacity,
        PaintEvent::PopClip,
    ];
    let draw = |surface: &mut Surface<'_>| {
        paint_ordered(
            surface,
            &page,
            &events,
            &[],
            order::plan(&events, &[], |run| page.text_run_opacity_group(run)).unwrap(),
            &mut FontCache::default(),
            &mut svg::SvgCache::default(),
            &mut raster::RasterCache::for_tests(resources.image_pixel_source_ref()),
            &mut crate::tagging::Tags::disabled(),
            None,
        )
        .unwrap();
    };
    let mut recorded = Vec::new();
    let mut native = Surface::record(&mut recorded);
    draw(&mut native);
    native.finish();
    let ops = recorded;
    let [
        surface::Op::BoxClip(clip),
        surface::Op::Opacity(alpha),
        surface::Op::Solid(_),
        surface::Op::Pop,
        surface::Op::Pop,
    ] = ops.as_slice()
    else {
        panic!("expected one clipped opacity group");
    };
    assert_eq!(alpha.get(), 0.5);
    let mut content = pdf_writer::Content::new();
    clip.emit(&mut content);
    assert_eq!(
        String::from_utf8_lossy(&content.finish()).trim(),
        "q\n20 20 10 10 re\nW\nn"
    );
    let mut ops = Vec::new();
    let size = (100.0, 100.0);
    let mut surface = Surface::record(&mut ops);
    draw(&mut surface);
    surface.finish();
    let parsed = lopdf::Document::load_mem(&crate::stream::output::test_page(size, ops)).unwrap();
    let page_id = *parsed.get_pages().values().next().unwrap();
    let content = lopdf::content::Content::decode(&parsed.get_page_content(page_id)).unwrap();
    let before_clip: Vec<_> = content
        .operations
        .iter()
        .take_while(|operation| operation.operator != "W")
        .collect();
    let rect = before_clip.last().unwrap();
    assert_eq!(rect.operator, "re");
    assert_eq!(
        rect.operands
            .iter()
            .map(|v| v.as_float().unwrap())
            .collect::<Vec<_>>(),
        [20., 20., 10., 10.]
    );
    let matrix = matrix_before(&content.operations, "W");
    assert_eq!(
        [matrix.sx, matrix.sy, matrix.tx, matrix.ty],
        [1., -1., 0., 100.]
    );
    assert_eq!(
        content
            .operations
            .iter()
            .filter(|operation| operation.operator == "W")
            .count(),
        1
    );
    assert!(
        parsed
            .objects
            .values()
            .filter_map(|object| object.as_dict().ok())
            .any(|dict| dict.get(b"ca").ok().and_then(|value| value.as_float().ok()) == Some(0.5))
    );
    let clip_step = content
        .operations
        .iter()
        .position(|operation| operation.operator == "W")
        .unwrap();
    let group_step = content
        .operations
        .iter()
        .position(|operation| operation.operator == "Do")
        .unwrap();
    assert!(
        clip_step < group_step,
        "the opacity group's form inherits its column clip"
    );

    assert_eq!(
        content
            .operations
            .iter()
            .filter(|operation| operation.operator == "q")
            .count(),
        content
            .operations
            .iter()
            .filter(|operation| operation.operator == "Q")
            .count()
    );
}

#[test]
fn legacy_pages_skip_the_background_given_to_the_canvas() {
    let resources = RenderResources::new();
    let document = raikiri_html::parse_html_with_resources(
        &b"<style>@page{size:100px 100px;margin:0}body{margin:0;height:50px;background:rgb(0,128,0)}</style>"[..],
        &resources,
    )
    .unwrap();
    let LayoutStatus::Completed(layout) = raikiri_html::layout(
        &document,
        PageDefaults::default(),
        LayoutConfig::default(),
        LayoutOptions::new(),
    )
    .unwrap() else {
        panic!("expected completed layout")
    };
    let page = layout.page(0).unwrap();
    let owner = canvas::owner(&page).map(|(owner, _)| owner);
    assert!(owner.is_some());
    // The body paints its own box only when it did not give its background
    // to the canvas.
    let fill_count = |canvas_owner: Option<NodeId>| {
        let mut ops = Vec::new();
        let size = (100.0, 100.0);
        let mut surface = Surface::record(&mut ops);
        let mut fonts = FontCache::default();
        let mut svg = svg::SvgCache::default();
        let mut raster = raster::RasterCache::for_tests(resources.image_pixel_source_ref());
        paint_legacy(
            &mut surface,
            &page,
            &page.paint_order(),
            &page.text_runs(),
            &mut fonts,
            &mut svg,
            &mut raster,
            &mut crate::tagging::Tags::disabled(),
            canvas_owner,
        )
        .unwrap();
        surface.finish();
        let parsed =
            lopdf::Document::load_mem(&crate::stream::output::test_page(size, ops)).unwrap();
        let id = *parsed.get_pages().get(&1).unwrap();
        lopdf::content::Content::decode(&parsed.get_page_content(id))
            .unwrap()
            .operations
            .iter()
            .filter(|op| op.operator == "f")
            .count()
    };
    assert_eq!(fill_count(None), 1);
    assert_eq!(fill_count(owner), 0);
}

#[test]
fn a_root_without_a_box_gives_no_canvas() {
    // CSS Backgrounds 3 §2.11: a `display: none` root leaves the canvas
    // transparent, and its body does not take over.
    let resources = RenderResources::new();
    let document = raikiri_html::parse_html_with_resources(
        &b"<html style='display:none'><body style='background:rgb(0,128,0)'>x</body></html>"[..],
        &resources,
    )
    .unwrap();
    let LayoutStatus::Completed(layout) = raikiri_html::layout(
        &document,
        PageDefaults::default(),
        LayoutConfig::default(),
        LayoutOptions::new(),
    )
    .unwrap() else {
        panic!("expected completed layout")
    };
    let page = layout.page(0).expect("a page");
    assert!(canvas::owner(&page).is_none());
}

/// Whether `got` is the same stretch of events as `want`.
fn same_events(got: &[PaintEvent<'_>], want: &[PaintEvent<'_>]) -> bool {
    got.len() == want.len() && std::ptr::eq(got.as_ptr(), want.as_ptr())
}

#[test]
fn the_root_transform_wrapper_of_a_paint_order_is_left_to_the_caller() {
    let root = PaintTransform::translate(40.0, 30.0);
    let own = PaintTransform::translate(5.0, 5.0);
    let events = [
        PaintEvent::PushTransform(root),
        PaintEvent::PushTransform(own),
        PaintEvent::PopTransform,
        PaintEvent::PopTransform,
    ];
    // The wrapper is dropped, and the transforms nested in it stay.
    assert!(same_events(
        inside_root_transform(&events, RootSpace::Moved(root)),
        &events[1..3]
    ));
    // Without a root transform to open, nothing is dropped.
    assert!(same_events(
        inside_root_transform(&events, RootSpace::Plain),
        &events
    ));
    // A wrapper that is another transform is an element's own.
    assert!(same_events(
        inside_root_transform(&events, RootSpace::Moved(own)),
        &events
    ));
    // The first transform closes before the end: siblings, not a wrapper.
    let siblings = [
        PaintEvent::PushTransform(root),
        PaintEvent::PopTransform,
        PaintEvent::PushTransform(root),
        PaintEvent::PopTransform,
    ];
    assert!(same_events(
        inside_root_transform(&siblings, RootSpace::Moved(root)),
        &siblings
    ));
    // A paint order that does not wrap the document is used as it is.
    let bare = [PaintEvent::PushOpacity(0.5), PaintEvent::PopOpacity];
    assert!(same_events(
        inside_root_transform(&bare, RootSpace::Moved(root)),
        &bare
    ));
}

#[test]
fn measured_cell_lines_paint_their_original_text_and_wrap_positions() {
    use raikiri_dom::{Document, StandaloneAlign, StandaloneStyle};
    let fonts = raikiri_html::FontCollectionBuilder::new()
        .font_bytes(
            "Probe",
            include_bytes!("../../../../examples/.fonts/NotoSans-Regular.ttf").as_slice(),
        )
        .build()
        .unwrap();
    let mut doc = Document::new();
    doc.set_font_collection(fonts.collection().clone());
    let style = StandaloneStyle {
        font_size: 10.0,
        ..Default::default()
    };
    let mut ops = Vec::new();
    let size = (100.0, 100.0);
    let mut fonts = FontCache::default();
    let mut top = 0.0;
    draw_page(Surface::record(&mut ops), |surface| {
        for (i, (value, lines)) in [("ii ii", 1), ("WW WW", 2)].into_iter().enumerate() {
            let text = doc
                .shape_standalone_text(value, &style, Some(29.0), StandaloneAlign::Start)
                .unwrap();
            assert_eq!(text.lines().len(), lines);
            let mut runs = Vec::new();
            let cell = NodeId::new(2 * i as u64 + 1);
            let node = NodeId::new(2 * i as u64 + 2);
            assert!(text.append_cell_runs((0.0, top), CssColor::BLACK, cell, node, &mut runs));
            for run in runs {
                assert_eq!(run.source, RunSource::Text(node));
                assert_eq!(run.line.root, cell);
                paint_glyph_run(surface, &run, &mut fonts);
            }
            top += text.height();
        }
        Ok(())
    })
    .unwrap();
    let bytes = crate::stream::output::test_page(size, ops);
    let parsed = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(
        parsed
            .extract_text(&[1])
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>(),
        ["ii", "ii", "WW", "WW"]
    );
}

#[test]
fn replacement_cell_runs_keep_the_sample_page_borders_and_header() {
    use raikiri_dom::{Document, StandaloneAlign, StandaloneStyle};
    let fonts = raikiri_html::FontCollectionBuilder::new()
        .font_bytes(
            "Probe",
            include_bytes!("../../../../examples/.fonts/NotoSans-Regular.ttf").as_slice(),
        )
        .build()
        .unwrap();
    let mut doc = Document::new();
    doc.set_font_collection(fonts.collection().clone());
    let resources = RenderResources::new().fonts(fonts);
    let layout_of = |value: &str| {
        let html = format!(
            "<!doctype html><style>@page{{size:180px 120px;margin:8px}}body{{font:10px Probe;margin:0}}table{{border-collapse:collapse;table-layout:fixed;width:140px}}td,th{{border:1px solid;padding:2px}}</style><table><thead><tr><th>Header</th></tr></thead><tbody>{}</tbody></table>",
            format!("<tr><td>{value}</td></tr>").repeat(24)
        );
        let parsed = raikiri_html::parse_html_with_resources(html.as_bytes(), &resources).unwrap();
        let LayoutStatus::Completed(layout) = raikiri_html::layout(
            &parsed,
            Default::default(),
            Default::default(),
            LayoutOptions::new().resources(&resources),
        )
        .unwrap() else {
            panic!("expected layout")
        };
        layout
    };
    let sample = layout_of("iii");
    let actual = layout_of("Wide text");
    let url = url::Url::parse("file:///table.html").unwrap();
    let targets = LinkTargets {
        base_url: None,
        document_url: &url,
        #[cfg(feature = "legacy")]
        anchors: None,
    };
    let style = StandaloneStyle {
        font_size: 10.0,
        ..Default::default()
    };
    let shaped = doc
        .shape_standalone_text("Wide text", &style, Some(130.0), StandaloneAlign::Start)
        .unwrap();
    let mut painted = 0;
    let mut sample_paths = None;
    for (name, layout) in [("sample", &sample), ("normal", &actual)] {
        let mut recorded = Vec::new();
        let mut pdf = Painter::native(&resources, url.clone(), &Default::default());
        for page in layout.pages() {
            let mut runs = Vec::new();
            for original in page.text_runs() {
                if name == "sample" && original.text == "iii" {
                    let RunSource::Text(node) = original.source else {
                        panic!("expected text")
                    };
                    let begin = runs.len();
                    assert!(shaped.append_cell_runs(
                        (0.0, 0.0),
                        original.color,
                        original.line.root,
                        node,
                        &mut runs
                    ));
                    assert_eq!(runs.len(), begin + 1);
                    runs[begin].origin = original.origin;
                    runs[begin].line = original.line;
                    painted += 1;
                } else {
                    runs.push(original);
                }
            }
            pdf.page_with_runs(&page, &[], &targets, &runs).unwrap();
            recorded.push((page_size(&page), std::mem::take(&mut pdf.ops)));
        }
        let bytes = crate::stream::output::test_pages(recorded);
        let parsed = lopdf::Document::load_mem(&bytes).unwrap();
        let pages = parsed.get_pages().keys().copied().collect::<Vec<_>>();
        assert!(pages.len() > 2);
        // Compare the painted paths on every page independently of text encoding.
        let paths: Vec<_> = parsed
            .get_pages()
            .into_values()
            .map(|id| {
                let bytes = parsed.get_page_content(id);
                let content = lopdf::content::Content::decode(&bytes).unwrap();
                let paths: Vec<_> = content
                    .operations
                    .into_iter()
                    .filter(|op| {
                        matches!(
                            op.operator.as_str(),
                            "m" | "l" | "re" | "h" | "S" | "f" | "f*"
                        )
                    })
                    .map(|op| (op.operator, op.operands))
                    .collect();
                assert!(
                    paths
                        .iter()
                        .any(|(op, _)| matches!(op.as_str(), "S" | "f" | "f*"))
                );
                paths
            })
            .collect();
        if name == "sample" {
            sample_paths = Some(paths);
        } else {
            assert_eq!(sample_paths.as_ref(), Some(&paths));
        }
        let text = parsed.extract_text(&pages).unwrap();
        assert_eq!(text.matches("Wide text").count(), 24);
        assert_eq!(text.matches("Header").count(), pages.len());
    }
    assert_eq!(painted, 24);
}

#[test]
fn html_and_svg_use_one_pdf_font_instance() {
    let fonts = raikiri_html::FontCollectionBuilder::new()
        .font_bytes(
            "Probe",
            include_bytes!("../../../../examples/.fonts/NotoSans-Regular.ttf").as_slice(),
        )
        .build()
        .unwrap();
    let resources = RenderResources::new().fonts(fonts);
    let html = concat!(
        "<p style='font-family:Probe'>ABC</p>",
        "<svg width='80' height='30'><text y='20' font-family='Probe'>XYZ</text></svg>"
    );
    let parsed = raikiri_html::parse_html_with_resources(html.as_bytes(), &resources).unwrap();
    let LayoutStatus::Completed(layout) = raikiri_html::layout(
        &parsed,
        Default::default(),
        Default::default(),
        LayoutOptions::new().resources(&resources),
    )
    .unwrap() else {
        panic!("expected layout")
    };
    let url = url::Url::parse("file:///test.html").unwrap();
    let targets = LinkTargets {
        base_url: None,
        document_url: &url,
        #[cfg(feature = "legacy")]
        anchors: None,
    };
    let mut painter = Painter::native(&resources, url.clone(), &Default::default());
    painter
        .page(&layout.page(0).unwrap(), &[], &targets)
        .unwrap();

    assert!(std::sync::Arc::ptr_eq(
        &painter.state.fonts.instances.0,
        &painter.state.svg.fonts.0
    ));
    assert!(std::sync::Arc::ptr_eq(
        &painter.state.fonts.instances.0,
        &painter.state.raster.fonts.0
    ));
    let pdf = lopdf::Document::load_mem(&crate::stream::output::test_page(
        page_size(&layout.page(0).unwrap()),
        painter.into_ops().unwrap(),
    ))
    .unwrap();
    let text = pdf.extract_text(&[1]).unwrap();
    assert_eq!(
        pdf.objects
            .values()
            .filter(|v| v
                .as_dict()
                .and_then(|d| d.get(b"Subtype"))
                .and_then(|v| v.as_name())
                .is_ok_and(|v| v == b"Type0"))
            .count(),
        1
    );
    assert!(text.contains("ABC") && text.contains("XYZ"), "{text}");
}

#[test]
fn joined_script_slices_preserve_source_ranges_and_pen_positions() {
    let fonts = raikiri_html::FontCollectionBuilder::new()
        .font_bytes(
            "Probe",
            include_bytes!("../../../../examples/.fonts/NotoSansJP-Regular.otf").as_slice(),
        )
        .build()
        .unwrap();
    let resources = RenderResources::new().fonts(fonts);
    let text = "商品を発送してください";
    let html =
        format!("<!doctype html><meta charset=utf-8><style>body{{font:10px Probe}}</style>{text}");
    let doc = raikiri_html::parse_html_with_resources(html.as_bytes(), &resources).unwrap();
    let LayoutStatus::Completed(layout) = raikiri_html::layout(
        &doc,
        Default::default(),
        Default::default(),
        LayoutOptions::new().resources(&resources),
    )
    .unwrap() else {
        panic!("expected layout")
    };
    let page = layout.page(0).unwrap();
    let url = url::Url::parse("file:///line.html").unwrap();
    let targets = LinkTargets {
        base_url: None,
        document_url: &url,
        #[cfg(feature = "legacy")]
        anchors: None,
    };
    let mut pdf = Painter::native(&resources, url.clone(), &Default::default());
    pdf.page(&page, &[], &targets).unwrap();
    let parsed = lopdf::Document::load_mem(&crate::stream::output::test_page(
        page_size(&page),
        pdf.into_ops().unwrap(),
    ))
    .unwrap();
    let content = parsed.get_page_content(parsed.get_pages()[&1]);
    let ops = lopdf::content::Content::decode(&content)
        .unwrap()
        .operations;
    assert_eq!(ops.iter().filter(|op| op.operator == "BT").count(), 1);
    assert_eq!(parsed.extract_text(&[1]).unwrap().trim(), text);

    let mut original = page.text_runs();
    assert!(original.len() > 1);
    // Force a fractional gap between the first two slices.
    for run in &mut original[1..] {
        run.origin.0 += 0.375;
    }
    let runs: Vec<_> = original.iter().collect();
    assert!(can_join_line(&runs));
    let (joined, glyphs) = joined_line(&runs);
    assert_eq!(joined, text);
    let mut pen = runs[0].origin.0;
    let mut glyphs = glyphs.iter();
    for run in &runs {
        assert!((pen - run.origin.0).abs() < 0.001);
        for glyph in &run.glyphs {
            let drawn = glyphs.next().unwrap();
            assert_eq!(
                &joined[drawn.text_range.clone()],
                &run.text[glyph.text_range.clone()]
            );
            pen += drawn.x_advance * run.font_size;
        }
    }
    assert!(glyphs.next().is_none());
    let first = runs[0];
    let second = runs[1];
    assert!(can_join_line(&[first, second]));
    assert!(!can_join_line(&[second, first]));
    let mut changed = second.clone();
    changed.owns_text = false;
    assert!(!can_join_line(&[first, &changed]));
    changed = second.clone();
    changed.vertical = true;
    assert!(!can_join_line(&[first, &changed]));
    changed = second.clone();
    changed.color.a = 0;
    assert!(!can_join_line(&[first, &changed]));
    changed = second.clone();
    changed.text_offset += 1;
    assert!(!can_join_line(&[first, &changed]));
}

#[test]
fn unmapped_text_run_still_paints_via_legacy_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.html");
    std::fs::write(&path, "<p>Hello</p>").unwrap();
    let LayoutStatus::Completed(document) = crate::layout_file(
        &path,
        &fulgur_core::Config::default(),
        LayoutConfig::default(),
    )
    .unwrap() else {
        panic!("expected completed layout")
    };
    let page = document.page(0).unwrap();
    let mut runs = page.text_runs();
    let RunSource::Text(node) = runs[0].source else {
        panic!("expected text")
    };
    // A text leaf has no paragraph box to emit a matching line event.
    runs[0].line.root = node;
    assert!(
        order::plan(&page.paint_order_for_text_runs(&runs), &runs, |run| page
            .text_run_opacity_group(run))
        .is_none()
    );

    let mut ops = Vec::new();
    let size = (100.0, 100.0);
    let mut surface = Surface::record(&mut ops);
    paint_body(
        &mut surface,
        &page,
        RootSpace::Plain,
        &mut FontCache::default(),
        &mut svg::SvgCache::default(),
        &mut raster::RasterCache::for_tests(None),
        &mut Tags::disabled(),
        None,
        &runs,
    )
    .unwrap();
    surface.finish();
    let parsed = lopdf::Document::load_mem(&crate::stream::output::test_page(size, ops)).unwrap();
    assert_eq!(parsed.extract_text(&[1]).unwrap().trim(), "Hello");
}

/// Lay out `body` in vertical-rl text set in Noto Sans JP at 20px.
fn vertical_layout(body: &str) -> (RenderResources<'static>, raikiri_html::DocumentLayout) {
    let fonts = raikiri_html::FontCollectionBuilder::new()
        .font_bytes(
            "Probe",
            include_bytes!("../../../../examples/.fonts/NotoSansJP-Regular.otf").as_slice(),
        )
        .build()
        .unwrap();
    let resources = RenderResources::new().fonts(fonts);
    let html = format!(
        "<!doctype html><meta charset=utf-8><style>@page{{size:300px 300px;margin:0}}\
         body{{margin:0;font:20px/30px Probe}}.v{{writing-mode:vertical-rl;height:280px}}\
         </style><div class=v>{body}</div>"
    );
    let doc = raikiri_html::parse_html_with_resources(html.as_bytes(), &resources).unwrap();
    let LayoutStatus::Completed(layout) = raikiri_html::layout(
        &doc,
        Default::default(),
        Default::default(),
        LayoutOptions::new().resources(&resources),
    )
    .unwrap() else {
        panic!("expected layout")
    };
    (resources, layout)
}

#[test]
fn vertical_glyphs_land_where_the_run_places_them() {
    let (_, layout) = vertical_layout("吾輩は猫 ABC");
    let page = layout.page(0).unwrap();
    let runs = page.text_runs();
    assert!(runs.iter().all(|run| run.vertical));
    // Both upright and sideways glyphs are exercised.
    assert!(runs.iter().any(|run| run.glyph_transform.is_none()));
    assert!(runs.iter().any(|run| run.glyph_transform.is_some()));
    for run in runs.iter().filter(|run| has_glyphs(run)) {
        let (placement, glyphs) = vertical_pdf_glyphs(run).unwrap();
        let turn = run.glyph_transform.unwrap_or(PaintTransform::IDENTITY);
        assert_eq!(
            (placement.a, placement.b, placement.c, placement.d),
            (turn.a, turn.b, turn.c, turn.d)
        );
        let mut pen = run.origin.1;
        let checked = fulgur_pdf::GlyphRun::new(
            run.text,
            &glyphs[..],
            (0., 0.),
            run.font_size,
            u16::MAX.into(),
        )
        .unwrap();
        for ((glyph, drawn), (_, positioned)) in
            run.glyphs.iter().zip(&glyphs).zip(checked.glyphs())
        {
            assert_eq!(drawn.x_advance, 0.0);
            assert_eq!(drawn.text_range, glyph.text_range);
            assert_eq!(positioned.text, &run.text[glyph.text_range.clone()]);
            let (x, y) = placement.apply((positioned.x, -positioned.y));
            assert!((x - (run.origin.0 + glyph.x_offset)).abs() < 1e-3, "{x}");
            assert!((y - (pen + glyph.y_offset)).abs() < 1e-3, "{y}");
            pen += glyph.advance;
        }
    }
}

#[test]
fn vertical_glyphs_under_a_singular_turn_are_not_drawn() {
    let (_, layout) = vertical_layout("ABC");
    let page = layout.page(0).unwrap();
    let mut run = page.text_runs().remove(0);
    run.glyph_transform = Some(PaintTransform::new(0.0, 0.0, 0.0, 0.0, 0.0, 0.0));
    assert!(vertical_pdf_glyphs(&run).is_none());
    // Painting such a run draws nothing and does not fail.
    let mut ops = Vec::new();
    let size = (100.0, 100.0);
    let mut surface = Surface::record(&mut ops);
    paint_glyph_run(&mut surface, &run, &mut FontCache::default());
    surface.finish();
    crate::stream::output::test_page(size, ops);
}

#[test]
fn vertical_outlines_follow_the_downward_pen() {
    let (_, layout) = vertical_layout("吾輩は猫 ABC");
    let page = layout.page(0).unwrap();
    let runs = page.text_runs();
    let inked: Vec<_> = runs
        .iter()
        .filter(|run| !run.text.trim().is_empty())
        .collect();
    assert!(inked.iter().any(|run| run.glyph_transform.is_some()));
    for run in inked {
        let mut pen = text_clip::Pen::new();
        text_clip::append_run(&mut pen, run, false);
        let bounds = pen.builder.finish().unwrap().bounds();
        // Each outline lies within one em of its glyph origin, and those
        // origins step down the page rather than across it.
        let em = run.font_size;
        let mut pen = 0.0;
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for glyph in &run.glyphs {
            let (x, y) = (
                run.origin.0 + glyph.x_offset,
                run.origin.1 + pen + glyph.y_offset,
            );
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            pen += glyph.advance;
        }
        assert!(x1 - x0 < em, "{x0} {x1}");
        assert!(
            bounds.left() >= x0 - em && bounds.right() <= x1 + em,
            "{bounds:?}"
        );
        assert!(
            bounds.top() >= y0 - em && bounds.bottom() <= y1 + em,
            "{bounds:?}"
        );
    }
}

#[test]
fn sideways_outlines_turn_about_their_origin() {
    let (_, layout) = vertical_layout("ABC");
    let page = layout.page(0).unwrap();
    let mut run = page
        .text_runs()
        .into_iter()
        .find(|run| run.glyph_transform.is_some() && run.text.starts_with('A'))
        .unwrap();
    // One glyph, `A`: its outline lies above its origin and to the right
    // of it in font space, so turned clockwise it lies to the right of the
    // origin and below it on the page. Unturned, it would lie above.
    run.glyphs.truncate(1);
    let glyph = &run.glyphs[0];
    let origin = (run.origin.0 + glyph.x_offset, run.origin.1 + glyph.y_offset);
    let mut pen = text_clip::Pen::new();
    text_clip::append_run(&mut pen, &run, false);
    let bounds = pen.builder.finish().unwrap().bounds();
    assert!(bounds.left() >= origin.0 - 0.5, "{bounds:?} {origin:?}");
    assert!(bounds.top() >= origin.1 - 0.5, "{bounds:?} {origin:?}");
    // The cap height lies across the column and the glyph's width down it.
    assert!(
        bounds.right() - origin.0 > run.font_size * 0.5,
        "{bounds:?}"
    );
    assert!(
        bounds.bottom() - origin.1 > run.font_size * 0.4,
        "{bounds:?}"
    );
}

#[test]
fn vertical_text_paints_its_text_and_shadow() {
    let (resources, layout) = vertical_layout(
        "<p style='text-shadow:2px 2px #f00'>吾輩は猫 ABC</p>\
         <p style='text-shadow:2px 2px 3px #00f'>名前</p>",
    );
    let url = url::Url::parse("file:///vertical.html").unwrap();
    let targets = LinkTargets {
        base_url: None,
        document_url: &url,
        #[cfg(feature = "legacy")]
        anchors: None,
    };
    let mut painter = Painter::native(&resources, url.clone(), &Default::default());
    painter
        .page(&layout.page(0).unwrap(), &[], &targets)
        .unwrap();
    let pdf = lopdf::Document::load_mem(&crate::stream::output::test_page(
        page_size(&layout.page(0).unwrap()),
        painter.into_ops().unwrap(),
    ))
    .unwrap();
    let text: String = pdf
        .extract_text(&[1])
        .unwrap()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(text.contains("吾輩は猫"), "{text}");
    assert!(text.contains("ABC"), "{text}");
    assert!(text.contains("名前"), "{text}");
}

#[test]
fn a_vertical_run_area_stands_on_its_baseline() {
    let (_, layout) = vertical_layout("吾輩 ABC");
    let page = layout.page(0).unwrap();
    let runs = page.text_runs();
    let upright = runs
        .iter()
        .find(|run| run.glyph_transform.is_none())
        .unwrap();
    let extent = upright.ascent + upright.descent;
    let area = run_area(upright);
    assert_eq!(area.x, upright.origin.0 - extent / 2.0);
    assert_eq!(area.y, upright.origin.1);
    assert_eq!((area.width, area.height), (extent, upright.advance));
    // Sideways Latin in vertical-rl turns clockwise on its alphabetic
    // baseline: its ascent lies to the right of the origin.
    let sideways = runs
        .iter()
        .find(|run| run.glyph_transform.is_some() && !run.text.trim().is_empty())
        .unwrap();
    let area = run_area(sideways);
    assert!(
        (area.x - (sideways.origin.0 - sideways.descent)).abs() < 1e-3,
        "{area:?}"
    );
    assert!((area.width - (sideways.ascent + sideways.descent)).abs() < 1e-3);
    assert!((area.y - sideways.origin.1).abs() < 1e-3, "{area:?}");
    assert!((area.height - sideways.advance).abs() < 1e-3);
}

#[test]
fn colr_cached_foreground_survives_a_mixed_run() {
    let mut checked = CheckedGlyphs::default();
    let red = [255, 0, 0];
    let blue = [0, 0, 255];
    checked.record(1, red, true);
    // In a red run with two glyphs only the second was checked again.
    checked.record(1, red, false);
    checked.record(2, red, false);
    assert!(checked.needs_check(1, blue));
    assert!(!checked.needs_check(2, blue));
    checked.record(1, blue, true);
    assert!(!checked.needs_check(1, blue));
    assert!(checked.needs_check(1, red));
}

fn page_size(page: &Page<'_>) -> (f32, f32) {
    let b = page.geometry().page_box;
    (b.width * PX_TO_PT, b.height * PX_TO_PT)
}

pub(super) fn matrix_before(
    operations: &[lopdf::content::Operation],
    operator: &str,
) -> yuba::geom::Transform {
    use yuba::geom::Transform;
    let mut matrix = Transform::identity();
    let mut stack = Vec::new();
    for op in operations {
        match op.operator.as_str() {
            name if name == operator => return matrix,
            "q" => stack.push(matrix),
            "Q" => matrix = stack.pop().unwrap(),
            "cm" => {
                let [a, b, c, d, e, f]: [f32; 6] =
                    std::array::from_fn(|i| op.operands[i].as_float().unwrap());
                matrix = matrix.pre_concat(Transform::from_row(a, b, c, d, e, f));
            }
            _ => {}
        }
    }
    panic!("missing {operator}")
}
