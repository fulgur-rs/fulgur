use super::*;
use crate::image::ImageFormat;

/// Minimal 1x1 red PNG for test images.
pub(super) const TEST_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0xC9, 0xFE, 0x92, 0xEF, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

fn make_inline_image(width: f32, height: f32, va: VerticalAlign) -> InlineImage {
    InlineImage {
        data: Arc::new(TEST_PNG.to_vec()),
        format: ImageFormat::Png,
        width: width.as_pt(),
        height: height.as_pt(),
        x_offset: crate::units::Pt::ZERO,
        vertical_align: va,
        opacity: 1.0,
        visible: true,
        computed_y: crate::units::Pt::ZERO,
        link: None,
    }
}

fn default_metrics() -> LineFontMetrics {
    LineFontMetrics {
        ascent: 12.0,
        descent: 4.0,
        x_height: 8.0,
        subscript_offset: 4.0,
        superscript_offset: 6.0,
    }
}

/// A text-only line: height=16, baseline=12.
fn text_line(height: f32, baseline: f32) -> ShapedLine {
    ShapedLine {
        height: height.as_pt(),
        baseline: baseline.as_pt(),
        items: Vec::new(),
    }
}

fn approx(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

// ---------- inline-image link rect ----------

/// Covers the inline-image link-rect arm of `draw_shaped_lines` (the
/// `if let Some(link_span) = img.link` block): a visible `InlineImage`
/// carrying an `<a>` link must push a `LinkCollector` rect whose
/// coordinates equal the image's drawn box
/// `(x + x_offset, y + computed_y, width, height)`. This path is not
/// reachable through `render_html` today — linked inline `<img>`
/// materialisation into a `LineItem::Image` with `link` set is still
/// pending (see `tests/link_integration.rs`) — so we drive
/// `draw_shaped_lines` directly with a `LinkCollector`-backed canvas.
#[test]
fn draw_shaped_lines_image_link_rect_matches_drawn_coords() {
    let link = Arc::new(LinkSpan {
        target: LinkTarget::External(Arc::new("https://example.com".into())),
        alt_text: None,
    });
    let mut img = make_inline_image(20.0, 10.0, VerticalAlign::Baseline);
    img.x_offset = 2.0_f32.as_pt();
    img.computed_y = 3.0_f32.as_pt();
    img.link = Some(Arc::clone(&link));

    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Image(img));

    let mut lc = crate::draw_primitives::LinkCollector::new();
    {
        let mut doc = krilla::Document::new();
        let settings = krilla::page::PageSettings::from_wh(200.0, 200.0).expect("valid page size");
        let mut page = doc.start_page_with(settings);
        let mut surface = page.surface();
        let mut canvas = Canvas {
            surface: &mut surface,
            bookmark_collector: None,
            link_collector: Some(&mut lc),
            tag_collector: None,
            link_run_node_id: None,
            in_marked_content: false,
        };
        // Draw origin (5, 7) pt; rect must land at (5+2, 7+3, 20, 10).
        draw_shaped_lines(&mut canvas, &[line], 5.0_f32.as_pt(), 7.0_f32.as_pt(), None);
    }

    let occ = lc.take_page(0);
    assert_eq!(occ.len(), 1, "exactly one link occurrence expected");
    assert_eq!(occ[0].quads.len(), 1, "one rect for the linked image");
    // Identity transform stack ⇒ the quad vertices are exactly the rect
    // corners in `transform_rect`'s bl, br, tr, tl order. rect =
    // (x + x_offset, y + computed_y, width, height) = (7, 10, 20, 10).
    let pts = occ[0].quads[0].points;
    assert_eq!(pts, [[7.0, 20.0], [27.0, 20.0], [27.0, 10.0], [7.0, 10.0]]);
}

/// Compare a migrated `Pt` coordinate against a raw `f32` expectation.
fn approx_pt(a: crate::units::Pt, b: f32) -> bool {
    (a.to_f32() - b).abs() < 0.01
}

// ---------- Baseline ----------

#[test]
fn baseline_image_within_line_no_expansion() {
    // 8px image at baseline: img_top = 12 - 8 = 4, img_bottom = 12.
    // Line is [0, 16) so no expansion needed.
    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Image(make_inline_image(
        10.0,
        8.0,
        VerticalAlign::Baseline,
    )));
    let m = default_metrics();
    recalculate_line_box(&mut line, &m);
    assert!(approx_pt(line.height, 16.0), "height={:?}", line.height);
    assert!(
        approx_pt(line.baseline, 12.0),
        "baseline={:?}",
        line.baseline
    );
    if let LineItem::Image(img) = &line.items[0] {
        assert!(
            approx_pt(img.computed_y, 4.0),
            "computed_y={:?}",
            img.computed_y
        );
    }
}

#[test]
fn baseline_image_taller_expands_line() {
    // 20px image at baseline: img_top = 12 - 20 = -8, img_bottom = 12.
    // line_top shifts to -8 → new height = 24, baseline = 20.
    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Image(make_inline_image(
        10.0,
        20.0,
        VerticalAlign::Baseline,
    )));
    let m = default_metrics();
    recalculate_line_box(&mut line, &m);
    assert!(approx_pt(line.height, 24.0), "height={:?}", line.height);
    assert!(
        approx_pt(line.baseline, 20.0),
        "baseline={:?}",
        line.baseline
    );
    if let LineItem::Image(img) = &line.items[0] {
        assert!(
            approx_pt(img.computed_y, 0.0),
            "computed_y={:?}",
            img.computed_y
        );
    }
}

// ---------- Middle ----------

#[test]
fn middle_alignment() {
    // img_top = baseline - x_height/2 - img.height/2 = 12 - 4 - 5 = 3
    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Image(make_inline_image(
        10.0,
        10.0,
        VerticalAlign::Middle,
    )));
    let m = default_metrics();
    recalculate_line_box(&mut line, &m);
    assert!(approx_pt(line.height, 16.0), "height={:?}", line.height);
    if let LineItem::Image(img) = &line.items[0] {
        assert!(
            approx_pt(img.computed_y, 3.0),
            "computed_y={:?}",
            img.computed_y
        );
    }
}

// ---------- Sub ----------

#[test]
fn sub_alignment() {
    // img_top = baseline + subscript_offset - img.height = 12 + 4 - 6 = 10
    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Image(make_inline_image(
        10.0,
        6.0,
        VerticalAlign::Sub,
    )));
    let m = default_metrics();
    recalculate_line_box(&mut line, &m);
    if let LineItem::Image(img) = &line.items[0] {
        assert!(
            approx_pt(img.computed_y, 10.0),
            "computed_y={:?}",
            img.computed_y
        );
    }
}

// ---------- Super ----------

#[test]
fn super_alignment() {
    // img_top = baseline - superscript_offset - img.height = 12 - 6 - 6 = 0
    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Image(make_inline_image(
        10.0,
        6.0,
        VerticalAlign::Super,
    )));
    let m = default_metrics();
    recalculate_line_box(&mut line, &m);
    if let LineItem::Image(img) = &line.items[0] {
        assert!(
            approx_pt(img.computed_y, 0.0),
            "computed_y={:?}",
            img.computed_y
        );
    }
}

// ---------- TextTop ----------

#[test]
fn text_top_alignment() {
    // img_top = baseline - ascent = 12 - 12 = 0
    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Image(make_inline_image(
        10.0,
        8.0,
        VerticalAlign::TextTop,
    )));
    let m = default_metrics();
    recalculate_line_box(&mut line, &m);
    if let LineItem::Image(img) = &line.items[0] {
        assert!(
            approx_pt(img.computed_y, 0.0),
            "computed_y={:?}",
            img.computed_y
        );
    }
}

// ---------- TextBottom ----------

#[test]
fn text_bottom_alignment() {
    // img_top = baseline + descent - img.height = 12 + 4 - 8 = 8
    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Image(make_inline_image(
        10.0,
        8.0,
        VerticalAlign::TextBottom,
    )));
    let m = default_metrics();
    recalculate_line_box(&mut line, &m);
    if let LineItem::Image(img) = &line.items[0] {
        assert!(
            approx_pt(img.computed_y, 8.0),
            "computed_y={:?}",
            img.computed_y
        );
    }
}

// ---------- Top ----------

#[test]
fn top_alignment_uses_line_top() {
    // Top image aligns to the top of the line box.
    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Image(make_inline_image(
        10.0,
        8.0,
        VerticalAlign::Top,
    )));
    let m = default_metrics();
    recalculate_line_box(&mut line, &m);
    if let LineItem::Image(img) = &line.items[0] {
        assert!(
            approx_pt(img.computed_y, 0.0),
            "computed_y={:?}",
            img.computed_y
        );
    }
}

// ---------- Bottom ----------

#[test]
fn bottom_alignment_uses_line_bottom() {
    // Bottom image aligns to the bottom of the line box.
    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Image(make_inline_image(
        10.0,
        8.0,
        VerticalAlign::Bottom,
    )));
    let m = default_metrics();
    recalculate_line_box(&mut line, &m);
    if let LineItem::Image(img) = &line.items[0] {
        assert!(
            approx_pt(img.computed_y, line.height.to_f32() - 8.0),
            "computed_y={:?}",
            img.computed_y,
        );
    }
}

// ---------- Length ----------

#[test]
fn length_offset() {
    // img_top = baseline - v - img.height = 12 - 3.0 - 6 = 3
    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Image(make_inline_image(
        10.0,
        6.0,
        VerticalAlign::Length(3.0_f32.as_pt()),
    )));
    let m = default_metrics();
    recalculate_line_box(&mut line, &m);
    if let LineItem::Image(img) = &line.items[0] {
        assert!(
            approx_pt(img.computed_y, 3.0),
            "computed_y={:?}",
            img.computed_y
        );
    }
}

// ---------- Percent ----------

#[test]
fn percent_offset() {
    // img_top = baseline - (height * p) - img.height = 12 - (16 * 0.25) - 6 = 2
    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Image(make_inline_image(
        10.0,
        6.0,
        VerticalAlign::Percent(0.25),
    )));
    let m = default_metrics();
    recalculate_line_box(&mut line, &m);
    if let LineItem::Image(img) = &line.items[0] {
        assert!(
            approx_pt(img.computed_y, 2.0),
            "computed_y={:?}",
            img.computed_y
        );
    }
}

// ---------- Top image expands downward ----------

#[test]
fn top_image_taller_than_line_expands() {
    // 20px Top image on a 16px line → line grows to 20.
    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Image(make_inline_image(
        10.0,
        20.0,
        VerticalAlign::Top,
    )));
    let m = default_metrics();
    recalculate_line_box(&mut line, &m);
    assert!(approx_pt(line.height, 20.0), "height={:?}", line.height);
    if let LineItem::Image(img) = &line.items[0] {
        assert!(
            approx_pt(img.computed_y, 0.0),
            "computed_y={:?}",
            img.computed_y
        );
    }
}

// ---------- Multi-line regression: coordinate system ----------

#[test]
fn multiline_second_line_image_no_inflation() {
    // Regression: recalculate_line_box assumes baseline is line-local.
    // For a second line with paragraph-absolute baseline=28, calling
    // recalculate_line_box directly would compute img_top = 28 - 8 = 20,
    // which is way outside [0, 16) and would incorrectly inflate height.
    //
    // The correct approach (used by recalculate_paragraph_line_boxes in
    // convert.rs) is to convert baseline to line-local first.
    let mut line2 = text_line(16.0, 28.0); // paragraph-absolute baseline
    line2.items.push(LineItem::Image(make_inline_image(
        10.0,
        8.0,
        VerticalAlign::Baseline,
    )));

    // Simulate the caller's coordinate conversion:
    let y_acc = 16.0_f32.as_pt(); // first line height
    line2.baseline -= y_acc; // now line-local: 12.0
    let m = default_metrics();
    recalculate_line_box(&mut line2, &m);
    // Image fits within [0, 16): no expansion
    assert!(
        approx_pt(line2.height, 16.0),
        "height should stay 16, got {:?}",
        line2.height
    );
    // Convert computed_y to paragraph-absolute
    if let LineItem::Image(img) = &mut line2.items[0] {
        img.computed_y += y_acc;
        // paragraph-absolute computed_y = line-local (4.0) + y_acc (16.0) = 20.0
        assert!(
            approx_pt(img.computed_y, 20.0),
            "paragraph-absolute computed_y should be 20, got {:?}",
            img.computed_y
        );
    }
    line2.baseline += y_acc; // restore to paragraph-absolute: 28.0
    assert!(
        approx_pt(line2.baseline, 28.0),
        "baseline should be 28, got {:?}",
        line2.baseline
    );
}

// ---------- Id propagation ----------

#[test]
fn paragraph_default_has_no_id() {
    let p = ParagraphRender::new(Vec::new());
    assert!(p.id.is_none());
}

#[test]
fn paragraph_with_id_stores_value() {
    let p = ParagraphRender::new(Vec::new()).with_id(Some(Arc::new("section-1".to_string())));
    assert_eq!(p.id.as_deref().map(String::as_str), Some("section-1"));
}

#[test]
fn paragraph_with_node_id_stores_value() {
    let p = ParagraphRender::new(Vec::new()).with_node_id(Some(42));
    assert_eq!(p.node_id, Some(42));
}

#[test]
fn paragraph_with_node_id_none_stores_none() {
    let p = ParagraphRender::new(Vec::new()).with_node_id(None);
    assert_eq!(p.node_id, None);
}

#[test]
fn line_item_inline_box_variant_can_be_constructed() {
    let item = LineItem::InlineBox(InlineBoxItem {
        node_id: Some(42),
        width: 50.0_f32.as_pt(),
        height: 20.0_f32.as_pt(),
        x_offset: 10.0_f32.as_pt(),
        computed_y: crate::units::Pt::ZERO,
        link: None,
        opacity: 1.0,
        visible: true,
    });
    match item {
        LineItem::InlineBox(ib) => {
            assert_eq!(ib.width.to_f32(), 50.0);
            assert_eq!(ib.node_id, Some(42));
        }
        _ => panic!("expected InlineBox variant"),
    }
}

// ---------- Debug impl coverage ----------

/// Covers the `Debug` impl for every `LineItem` variant.
#[test]
fn line_item_debug_impl_covers_all_variants() {
    // Text variant — delegates to the ShapedGlyphRun derive.
    let glyph_run = ShapedGlyphRun {
        font_data: Arc::new(Vec::new()),
        font_index: 0,
        font_size: 10.0_f32.as_pt(),
        color: [0, 0, 0, 255],
        decoration: TextDecoration::default(),
        glyphs: Vec::new(),
        text: Arc::from("hi"),
        x_offset: crate::units::Pt::ZERO,
        link: None,
    };
    let text = LineItem::Text(glyph_run);
    assert!(format!("{:?}", text).contains("Text"));

    // Image variant
    let img = LineItem::Image(make_inline_image(10.0, 10.0, VerticalAlign::Baseline));
    assert!(format!("{:?}", img).contains("Image"));

    // InlineBox variant — node_id: Some(1).
    let ib = LineItem::InlineBox(InlineBoxItem {
        node_id: Some(1),
        width: 10.0_f32.as_pt(),
        height: 5.0_f32.as_pt(),
        x_offset: 1.0_f32.as_pt(),
        computed_y: 2.0_f32.as_pt(),
        link: None,
        opacity: 1.0,
        visible: true,
    });
    let s = format!("{:?}", ib);
    assert!(s.contains("InlineBox"), "{}", s);
    assert!(s.contains("width: Pt(10.0)"), "{}", s);
}

// ---------- recalculate_line_box: Text item `continue` arms ----------

/// Exercises the `LineItem::Text(_) => continue` branches in both Phase 1
/// and Phase 2 of `recalculate_line_box`. The image-only tests never
/// include Text items, so those arms are otherwise uncovered.
#[test]
fn recalculate_line_box_text_items_are_skipped() {
    let run = ShapedGlyphRun {
        font_data: Arc::new(Vec::new()),
        font_index: 0,
        font_size: 12.0_f32.as_pt(),
        color: [0, 0, 0, 255],
        decoration: TextDecoration::default(),
        glyphs: Vec::new(),
        text: Arc::from(""),
        x_offset: crate::units::Pt::ZERO,
        link: None,
    };
    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Text(run));
    let m = default_metrics();
    recalculate_line_box(&mut line, &m);
    // Text items are skipped: height and baseline must be unchanged.
    assert!(approx_pt(line.height, 16.0), "height={:?}", line.height);
    assert!(
        approx_pt(line.baseline, 12.0),
        "baseline={:?}",
        line.baseline
    );
}

// ---------- recalculate_line_box: Phase-1 line_bottom expansion ----------

/// When a non-Top/Bottom image's bottom edge (img_top + img.height) exceeds
/// the initial line_bottom, Phase 1 must expand line_bottom. This is
/// distinct from the top-expansion cases already tested; it exercises the
/// `if img_top + img.height > line_bottom { line_bottom = … }` branch.
#[test]
fn phase1_image_overflows_bottom_expands_line_bottom() {
    // Use a large descent so that TextBottom places the image below the
    // original line_bottom (16).
    //
    // img_top = baseline + descent - img.height = 12 + 8 - 5 = 15
    // img_bottom = 15 + 5 = 20 > 16 → line_bottom = 20
    let metrics = LineFontMetrics {
        ascent: 12.0,
        descent: 8.0,
        x_height: 8.0,
        subscript_offset: 4.0,
        superscript_offset: 6.0,
    };
    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Image(make_inline_image(
        10.0,
        5.0,
        VerticalAlign::TextBottom,
    )));
    recalculate_line_box(&mut line, &metrics);
    // line_top stays 0 (img_top=15 > 0), shift=0
    // height = 20 - 0 = 20
    assert!(approx_pt(line.height, 20.0), "height={:?}", line.height);
    assert!(
        approx_pt(line.baseline, 12.0),
        "baseline={:?}",
        line.baseline
    );
    if let LineItem::Image(img) = &line.items[0] {
        assert!(
            approx_pt(img.computed_y, 15.0),
            "computed_y={:?}",
            img.computed_y
        );
    }
}

// ---------- recalculate_line_box: Phase-2 line_top expansion ----------

/// A Bottom-aligned image whose height exceeds line_bottom causes Phase 2
/// to expand line_top upward. This exercises the
/// `if img_top < line_top { line_top = img_top }` branch inside Phase 2.
#[test]
fn bottom_image_taller_than_line_expands_line_top() {
    // img_top = line_bottom - img.height = 16 - 20 = -4  (<  line_top 0)
    // → line_top = -4, height = 16 - (-4) = 20, shift = 4
    let mut line = text_line(16.0, 12.0);
    line.items.push(LineItem::Image(make_inline_image(
        10.0,
        20.0,
        VerticalAlign::Bottom,
    )));
    let m = default_metrics();
    recalculate_line_box(&mut line, &m);
    assert!(approx_pt(line.height, 20.0), "height={:?}", line.height);
    // baseline = 12 + shift(4) = 16
    assert!(
        approx_pt(line.baseline, 16.0),
        "baseline={:?}",
        line.baseline
    );
    if let LineItem::Image(img) = &line.items[0] {
        // computed_y = img_top + shift = -4 + 4 = 0
        assert!(
            approx_pt(img.computed_y, 0.0),
            "computed_y={:?}",
            img.computed_y
        );
    }
}

// ---------- get_decoration_metrics fallback ----------

/// Passing empty font bytes causes `skrifa::FontRef::from_index` to fail,
/// triggering the `else` fallback branch in `get_decoration_metrics`.
/// All returned values are simple multiples of `font_size`.
#[test]
fn get_decoration_metrics_fallback_with_empty_font_data() {
    let m = get_decoration_metrics(&[], 0, 12.0);
    // fallback_thickness = 12.0 * 0.05 = 0.6
    assert!(
        approx(m.underline_offset, 12.0 * 0.075),
        "underline_offset={}",
        m.underline_offset
    );
    assert!(
        approx(m.underline_thickness, 12.0 * 0.05),
        "underline_thickness={}",
        m.underline_thickness
    );
    assert!(
        approx(m.strikethrough_offset, 12.0 * 0.3),
        "strikethrough_offset={}",
        m.strikethrough_offset
    );
    assert!(
        approx(m.strikethrough_thickness, 12.0 * 0.05),
        "strikethrough_thickness={}",
        m.strikethrough_thickness
    );
    assert!(
        approx(m.overline_pos, 12.0 * 0.7),
        "overline_pos={}",
        m.overline_pos
    );
}

/// Varying the font_size scales all fallback values proportionally.
#[test]
fn get_decoration_metrics_fallback_scales_with_font_size() {
    let m8 = get_decoration_metrics(&[], 0, 8.0);
    let m16 = get_decoration_metrics(&[], 0, 16.0);
    // Every field should double when font_size doubles.
    assert!(approx(m16.underline_offset, m8.underline_offset * 2.0));
    assert!(approx(
        m16.underline_thickness,
        m8.underline_thickness * 2.0
    ));
    assert!(approx(
        m16.strikethrough_offset,
        m8.strikethrough_offset * 2.0
    ));
    assert!(approx(m16.overline_pos, m8.overline_pos * 2.0));
}

// ---------- recalculate_line_box InlineBox `continue` arms (L815, L847) ----------

/// Exercises the `LineItem::InlineBox(_) => continue` arms inside both
/// phases of `recalculate_line_box`. The existing image-only tests never
/// reach these branches; this mixed-item test does.
#[test]
fn recalculate_line_box_skips_inline_box_items() {
    let mut line = ShapedLine {
        height: 16.0_f32.as_pt(),
        baseline: 12.0_f32.as_pt(),
        items: vec![
            LineItem::Image(make_inline_image(10.0, 6.0, VerticalAlign::Top)),
            LineItem::InlineBox(InlineBoxItem {
                node_id: None,
                width: 30.0_f32.as_pt(),
                height: 20.0_f32.as_pt(),
                x_offset: crate::units::Pt::ZERO,
                computed_y: 3.0_f32.as_pt(),
                link: None,
                opacity: 1.0,
                visible: true,
            }),
        ],
    };
    let m = default_metrics();
    recalculate_line_box(&mut line, &m);
    assert_eq!(line.items.len(), 2);
    match &line.items[1] {
        LineItem::InlineBox(ib) => {
            assert_eq!(ib.width.to_f32(), 30.0);
            assert!(
                approx_pt(ib.computed_y, 3.0),
                "computed_y={:?}",
                ib.computed_y
            );
        }
        _ => panic!("expected InlineBox at index 1"),
    }
}

#[test]
fn run_fonts_share_the_parsed_font_only_for_matching_data_and_face() {
    // Use a private allocation so other tests cannot change the reference count.
    let data = Arc::new(crate::test_fonts::noto_sans_regular_ttf().as_ref().clone());
    let alias = Arc::clone(&data);
    let invalid = Arc::new(Vec::new());
    let mut fonts = RunFonts::default();
    let first = fonts.resolve(&data, 0).unwrap();
    let owners = Arc::strong_count(&data);
    let repeated = fonts.resolve(&alias, 0).unwrap();
    assert_eq!(first, repeated);
    assert_eq!(Arc::strong_count(&data), owners);

    assert!(fonts.resolve(&invalid, 0).is_none());
    assert_eq!(fonts.resolve(&data, 0).unwrap(), first);
    assert_eq!(Arc::strong_count(&data), owners);
}

#[test]
fn run_fonts_distinguish_faces_in_a_collection() {
    // Wrap the fixture in a TTC with two face indices sharing one table directory.
    let ttf = crate::test_fonts::noto_sans_regular_ttf();
    let mut bytes = b"ttcf".to_vec();
    bytes.extend_from_slice(&0x0001_0000_u32.to_be_bytes());
    bytes.extend_from_slice(&2_u32.to_be_bytes());
    for _ in 0..2 {
        bytes.extend_from_slice(&20_u32.to_be_bytes());
    }
    let header = bytes.len();
    bytes.extend_from_slice(&ttf);
    let tables = u16::from_be_bytes([ttf[4], ttf[5]]) as usize;
    for i in 0..tables {
        let offset = header + 12 + i * 16 + 8;
        let field = &mut bytes[offset..offset + 4];
        let absolute = u32::from_be_bytes(field.try_into().unwrap()) + header as u32;
        field.copy_from_slice(&absolute.to_be_bytes());
    }
    let data = Arc::new(bytes);
    let mut fonts = RunFonts::default();
    let first = fonts.resolve(&data, 0).unwrap();
    let second = fonts.resolve(&data, 1).unwrap();
    assert_ne!(first, second);
    assert!(fonts.resolve(&data, 2).is_none());
    assert_eq!(fonts.resolve(&data, 0).unwrap(), first);
}
