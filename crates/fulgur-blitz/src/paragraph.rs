//! `ParagraphRender` — renders text via the Parley→Krilla glyph bridge.

use std::sync::Arc;

use skrifa::MetadataProvider;

use crate::draw_primitives::Canvas;
use crate::image::ImageFormat;
use crate::units::F32Units;

/// Which decoration lines to draw (bitflags).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextDecorationLine(u8);

impl TextDecorationLine {
    pub const NONE: Self = Self(0);
    pub const UNDERLINE: Self = Self(1 << 0);
    pub const OVERLINE: Self = Self(1 << 1);
    pub const LINE_THROUGH: Self = Self(1 << 2);

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn is_none(self) -> bool {
        self.0 == 0
    }
}

impl std::ops::BitOr for TextDecorationLine {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

/// Visual style of the decoration line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextDecorationStyle {
    #[default]
    Solid,
    Dashed,
    Dotted,
    Double,
    Wavy,
}

/// All text-decoration info for a glyph run.
#[derive(Clone, Copy, Debug, Default)]
pub struct TextDecoration {
    pub line: TextDecorationLine,
    pub style: TextDecorationStyle,
    pub color: [u8; 4],
}

impl TextDecoration {
    /// Check if two decorations have the same visual appearance.
    fn same_appearance(&self, other: &TextDecoration) -> bool {
        self.line == other.line && self.style == other.style && self.color == other.color
    }
}

/// The byte range of text that a cluster's glyphs stand for.
///
/// Parley gives all the glyphs of a multi-letter cluster (a ligature, or a
/// base letter with its marks) to one cluster and marks the clusters of the
/// other letters as its continuations, with no glyphs. The glyph-carrying
/// cluster is the first letter in logical order in left-to-right text and
/// the last one in right-to-left text, and its own range covers only that
/// letter: `office` would extract as `ofce`, and the Arabic `مُ` as its
/// mark alone. The range is widened over the continuations of the same run,
/// which follow the cluster in left-to-right text and precede it in
/// right-to-left text.
pub(crate) fn cluster_glyph_text_range<B: parley::Brush>(
    cluster: &parley::Cluster<'_, B>,
) -> std::ops::Range<usize> {
    let mut range = cluster.text_range();
    if !cluster.is_ligature_start() {
        return range;
    }
    let path = cluster.path();
    let rtl = cluster.is_rtl();
    let mut next = next_ligature_component(cluster, rtl);
    while let Some(continuation) = next.filter(|c| {
        c.is_ligature_continuation()
            && c.path().line_index() == path.line_index()
            && c.path().run_index() == path.run_index()
    }) {
        let continuation_range = continuation.text_range();
        range.start = range.start.min(continuation_range.start);
        range.end = range.end.max(continuation_range.end);
        next = next_ligature_component(&continuation, rtl);
    }
    range
}

fn next_ligature_component<'a, B: parley::Brush>(
    cluster: &parley::Cluster<'a, B>,
    rtl: bool,
) -> Option<parley::Cluster<'a, B>> {
    if rtl {
        cluster.previous_logical()
    } else {
        cluster.next_logical()
    }
}

/// A pre-extracted glyph for rendering via Krilla.
///
/// `text_range` is the byte range in the original text that this glyph's
/// cluster represents. All glyphs belonging to the same cluster (e.g. a
/// ligature) share the same range — this is the correct PDF convention and
/// avoids splitting UTF-8 character boundaries.
#[derive(Clone, Debug)]
pub struct ShapedGlyph {
    pub id: u32,
    pub x_advance: f32,
    pub x_offset: f32,
    pub y_offset: f32,
    pub text_range: std::ops::Range<usize>,
}

impl ShapedGlyph {
    /// Normalize a raw glyph advance/offset by `font_size` to the unit-less
    /// ratio stored in `x_advance`/`x_offset`/`y_offset` (see the fulgur
    /// convention documented at the four glyph-construction sites in
    /// `crates/fulgur/src/convert/`).
    ///
    /// Returns `0.0` in every case that would otherwise leak a non-finite
    /// value into the PDF `Tm`/`TJ` operators (issue #639):
    /// - `font_size == 0.0` (the reported repro — `font-size: 0` is a
    ///   valid CSS state used e.g. to suppress whitespace between inline
    ///   children) → the bare division would produce `NaN`.
    /// - `font_size < 0.0` or `NaN` — stray inputs from upstream bugs.
    /// - Subnormal / very small `font_size` where `v / font_size`
    ///   overflows to `±Infinity`.
    /// - Non-finite `v` (also propagated to `0.0` via the trailing
    ///   `is_finite` gate).
    #[inline]
    pub(crate) fn normalize_by_font_size(v: f32, font_size: f32) -> f32 {
        if font_size > 0.0 {
            let ratio = v / font_size;
            if ratio.is_finite() {
                return ratio;
            }
        }
        0.0
    }
}

#[cfg(test)]
mod normalize_by_font_size_tests;

/// Target for a clickable link in PDF output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    External(Arc<String>),
    Internal(Arc<String>),
}

/// Link association attached to a glyph run or inline image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkSpan {
    pub target: LinkTarget,
    pub alt_text: Option<String>,
}

/// A pre-extracted glyph run (single font + style).
///
/// `text` is the paragraph's full source text (identical across every
/// `ShapedGlyphRun` produced from one paragraph). It is stored as `Arc<str>`
/// so `extract_paragraph` can bump-clone the same buffer per run rather than
/// pay a String allocation each time; it is passed by reference to krilla's
/// `draw_glyphs` and read via `as_str` in `render` — no mutation callers.
#[derive(Clone, Debug)]
pub struct ShapedGlyphRun {
    pub font_data: Arc<Vec<u8>>,
    pub font_index: u32,
    pub font_size: crate::units::Pt,
    pub color: [u8; 4], // RGBA
    pub decoration: TextDecoration,
    pub glyphs: Vec<ShapedGlyph>,
    pub text: Arc<str>,
    pub x_offset: crate::units::Pt,
    pub link: Option<Arc<LinkSpan>>,
}

/// Vertical alignment for inline replaced elements (images).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum VerticalAlign {
    #[default]
    Baseline,
    Middle,
    Top,
    Bottom,
    Sub,
    Super,
    TextTop,
    TextBottom,
    Length(crate::units::Pt),
    Percent(f32),
}

/// An inline image run within a shaped line.
#[derive(Clone, Debug)]
pub struct InlineImage {
    pub data: Arc<Vec<u8>>,
    pub format: ImageFormat,
    pub width: crate::units::Pt,
    pub height: crate::units::Pt,
    pub x_offset: crate::units::Pt,
    pub vertical_align: VerticalAlign,
    pub opacity: f32,
    pub visible: bool,
    /// Y position of this image's top edge. On initial construction this
    /// value is temporarily line-relative, but `recalculate_line_box`
    /// promotes it to paragraph-absolute by adding the line's top offset.
    /// During pagination, `split_paragraph` rebases it by subtracting the
    /// consumed height so the next fragment starts at its own paragraph
    /// origin. Contrast with `InlineBoxItem::computed_y`, which stays
    /// line-relative for its entire lifetime.
    pub computed_y: crate::units::Pt,
    pub link: Option<Arc<LinkSpan>>,
}

/// An atomic inline box (display: inline-block / inline-flex / inline-grid /
/// inline-table) within a shaped line.
#[derive(Clone, Debug)]
pub struct InlineBoxItem {
    pub node_id: Option<usize>,
    pub width: crate::units::Pt,
    pub height: crate::units::Pt,
    pub x_offset: crate::units::Pt,
    /// Y offset from the line top in pt. `extract_paragraph` converts
    /// Parley's paragraph-relative `y` to line-relative by subtracting the
    /// accumulated line_top. Unlike `InlineImage::computed_y`, this value
    /// stays line-relative for the lifetime of the item —
    /// `recalculate_line_box` does not promote it, and `split_paragraph`
    /// does not rebase it (each fragment's own `line_top` accumulator
    /// handles vertical positioning naturally).
    pub computed_y: crate::units::Pt,
    pub link: Option<Arc<LinkSpan>>,
    pub opacity: f32,
    pub visible: bool,
}

/// A single item in a shaped line: text glyph run, inline image, or an
/// atomic inline box (display: inline-block / inline-flex / inline-grid /
/// inline-table).
#[derive(Clone, Debug)]
pub enum LineItem {
    Text(ShapedGlyphRun),
    Image(InlineImage),
    InlineBox(InlineBoxItem),
}

/// A shaped line of text.
#[derive(Clone)]
pub struct ShapedLine {
    pub height: crate::units::Pt,
    /// Absolute offset from the paragraph's top edge to this line's baseline (from Parley).
    pub baseline: crate::units::Pt,
    pub items: Vec<LineItem>,
}

/// Paragraph element that renders shaped text.
#[derive(Clone)]
pub struct ParagraphRender {
    pub lines: Vec<ShapedLine>,
    pub cached_height: f32,
    pub opacity: f32,
    pub visible: bool,
    /// HTML `id` attribute of the inline-root element this paragraph was
    /// extracted from. Used by `DestinationRegistry` to resolve `#anchor`
    /// links targeting headings (`<h1 id=..>`) and similar inline-root
    /// elements that do not carry a `BlockEntry`.
    pub id: Option<Arc<String>>,
    /// fulgur-r6we (Phase 3.2.a): DOM NodeId for `slice_for_page`
    /// geometry lookup.
    pub node_id: Option<usize>,
}

impl ParagraphRender {
    pub fn new(lines: Vec<ShapedLine>) -> Self {
        let cached_height: f32 = lines.iter().map(|l| l.height.to_f32()).sum();
        Self {
            lines,
            cached_height,
            opacity: 1.0,
            visible: true,
            id: None,
            node_id: None,
        }
    }

    /// Attach an `id` anchor to this paragraph. Chain after `new()`.
    pub fn with_id(mut self, id: Option<Arc<String>>) -> Self {
        self.id = id;
        self
    }

    pub fn with_node_id(mut self, node_id: Option<usize>) -> Self {
        self.node_id = node_id;
        self
    }
}

/// Font metrics for decoration line positioning.
struct DecorationMetrics {
    underline_offset: f32,
    underline_thickness: f32,
    strikethrough_offset: f32,
    strikethrough_thickness: f32,
    /// Position for overline (cap_height or approximation)
    overline_pos: f32,
}

fn get_decoration_metrics(font_data: &[u8], font_index: u32, font_size: f32) -> DecorationMetrics {
    let fallback_thickness = font_size * 0.05;

    if let Ok(font_ref) = skrifa::FontRef::from_index(font_data, font_index) {
        let metrics = font_ref.metrics(
            skrifa::instance::Size::new(font_size),
            skrifa::instance::LocationRef::default(),
        );
        let underline = metrics.underline.unwrap_or(skrifa::metrics::Decoration {
            offset: -font_size * 0.1,
            thickness: fallback_thickness,
        });
        let strikeout = metrics.strikeout.unwrap_or(skrifa::metrics::Decoration {
            offset: font_size * 0.3,
            thickness: fallback_thickness,
        });
        // skrifa underline.offset is very small for some fonts (e.g. -0.23 for 12pt).
        // Use a minimum offset based on font size to ensure underline is visually distinct
        // but not too far from the baseline.
        let min_underline_offset = font_size * 0.075;
        let underline_offset = (-underline.offset).max(min_underline_offset);

        // strikethrough should be at ~40% of ascent (x-height center area).
        // Some fonts report it too low; clamp to reasonable range.
        let strikethrough_offset = strikeout.offset.max(metrics.ascent * 0.35);

        // overline: use cap_height if available, otherwise 90% of ascent
        let overline_pos = metrics.cap_height.unwrap_or(metrics.ascent * 0.9);

        // Guard against zero thickness (some fonts report 0 in OS/2 table)
        let min_thickness = font_size * 0.02;

        DecorationMetrics {
            underline_offset,
            underline_thickness: underline.thickness.max(min_thickness),
            strikethrough_offset,
            strikethrough_thickness: strikeout.thickness.max(min_thickness),
            overline_pos,
        }
    } else {
        DecorationMetrics {
            underline_offset: font_size * 0.075,
            underline_thickness: fallback_thickness,
            strikethrough_offset: font_size * 0.3,
            strikethrough_thickness: fallback_thickness,
            overline_pos: font_size * 0.7,
        }
    }
}

/// Draw a straight line with the given stroke (shared by Solid, Dashed, Dotted).
fn draw_straight_line(
    canvas: &mut Canvas<'_, '_>,
    x: f32,
    y: f32,
    width: f32,
    stroke: krilla::paint::Stroke,
) {
    canvas.surface.set_fill(None);
    canvas.surface.set_stroke(Some(stroke));
    let mut pb = krilla::geom::PathBuilder::new();
    pb.move_to(x, y);
    pb.line_to(x + width, y);
    if let Some(path) = pb.finish() {
        canvas.surface.draw_path(&path);
    }
}

fn draw_decoration_line(
    canvas: &mut Canvas<'_, '_>,
    x: f32,
    y: f32,
    width: f32,
    thickness: f32,
    color: [u8; 4],
    style: TextDecorationStyle,
) {
    let paint: krilla::paint::Paint =
        krilla::color::rgb::Color::new(color[0], color[1], color[2]).into();
    let opacity = krilla::num::NormalizedF32::new(color[3] as f32 / 255.0)
        .unwrap_or(krilla::num::NormalizedF32::ONE);

    match style {
        TextDecorationStyle::Solid => {
            draw_straight_line(
                canvas,
                x,
                y,
                width,
                krilla::paint::Stroke {
                    paint,
                    width: thickness,
                    opacity,
                    ..Default::default()
                },
            );
        }
        TextDecorationStyle::Dashed => {
            let dash_len = thickness * 3.0;
            draw_straight_line(
                canvas,
                x,
                y,
                width,
                krilla::paint::Stroke {
                    paint,
                    width: thickness,
                    opacity,
                    dash: Some(krilla::paint::StrokeDash {
                        array: vec![dash_len, dash_len],
                        offset: 0.0,
                    }),
                    ..Default::default()
                },
            );
        }
        TextDecorationStyle::Dotted => {
            let dot_spacing = thickness * 2.0;
            draw_straight_line(
                canvas,
                x,
                y,
                width,
                krilla::paint::Stroke {
                    paint,
                    width: thickness,
                    opacity,
                    line_cap: krilla::paint::LineCap::Round,
                    dash: Some(krilla::paint::StrokeDash {
                        array: vec![0.0, dot_spacing],
                        offset: 0.0,
                    }),
                    ..Default::default()
                },
            );
        }
        TextDecorationStyle::Double => {
            let gap = thickness * 1.5;
            let stroke = krilla::paint::Stroke {
                paint,
                width: thickness,
                opacity,
                ..Default::default()
            };
            draw_straight_line(canvas, x, y - gap / 2.0, width, stroke.clone());
            draw_straight_line(canvas, x, y + gap / 2.0, width, stroke);
        }
        TextDecorationStyle::Wavy => {
            let amplitude = thickness * 1.5;
            let wavelength = thickness * 4.0;
            let half = wavelength / 2.0;

            // Guard against zero/tiny wavelength to prevent infinite loop
            if half < 0.01 {
                draw_straight_line(
                    canvas,
                    x,
                    y,
                    width,
                    krilla::paint::Stroke {
                        paint,
                        width: thickness,
                        opacity,
                        ..Default::default()
                    },
                );
            } else {
                let stroke = krilla::paint::Stroke {
                    paint,
                    width: thickness,
                    opacity,
                    ..Default::default()
                };
                canvas.surface.set_fill(None);
                canvas.surface.set_stroke(Some(stroke));
                let mut pb = krilla::geom::PathBuilder::new();
                pb.move_to(x, y);
                let mut cx = x;
                let mut up = true;
                while cx < x + width {
                    let end_x = (cx + half).min(x + width);
                    let segment = end_x - cx;
                    let dy = if up { -amplitude } else { amplitude };
                    pb.cubic_to(
                        cx + segment * 0.33,
                        y + dy,
                        cx + segment * 0.67,
                        y + dy,
                        end_x,
                        y,
                    );
                    cx = end_x;
                    up = !up;
                }
                if let Some(path) = pb.finish() {
                    canvas.surface.draw_path(&path);
                }
            }
        }
    }
    canvas.surface.set_stroke(None);
}

/// A contiguous span of runs sharing the same decoration attributes.
struct DecorationSpan {
    x: crate::units::Pt,
    width: crate::units::Pt,
    decoration: TextDecoration,
    /// Use metrics from the first run in the span
    font_data: Arc<Vec<u8>>,
    font_index: u32,
    font_size: crate::units::Pt,
}

/// Collect contiguous runs with the same decoration into spans, then draw each span once.
fn draw_line_decorations(
    canvas: &mut Canvas<'_, '_>,
    items: &[LineItem],
    x: crate::units::Pt,
    baseline_y: crate::units::Pt,
) {
    let mut spans: Vec<DecorationSpan> = Vec::new();

    for item in items {
        let run = match item {
            LineItem::Text(run) => run,
            LineItem::Image(_) => continue,
            LineItem::InlineBox(_) => continue,
        };
        if run.decoration.line.is_none() {
            continue;
        }

        let run_x = x + run.x_offset;
        let run_width: crate::units::Pt =
            run.glyphs.iter().map(|g| g.x_advance * run.font_size).sum();

        // Try to extend the previous span if decoration matches
        if let Some(last) = spans.last_mut() {
            let last_end = last.x + last.width;
            let gap = (run_x - last_end).abs();
            if last.decoration.same_appearance(&run.decoration) && gap < 0.5_f32.as_pt() {
                last.width = (run_x + run_width) - last.x;
                continue;
            }
        }

        spans.push(DecorationSpan {
            x: run_x,
            width: run_width,
            decoration: run.decoration,
            font_data: Arc::clone(&run.font_data),
            font_index: run.font_index,
            font_size: run.font_size,
        });
    }

    for span in &spans {
        let metrics =
            get_decoration_metrics(&span.font_data, span.font_index, span.font_size.to_f32());

        if span.decoration.line.contains(TextDecorationLine::UNDERLINE) {
            let line_y = baseline_y + metrics.underline_offset.as_pt();
            draw_decoration_line(
                canvas,
                span.x.to_f32(),
                line_y.to_f32(),
                span.width.to_f32(),
                metrics.underline_thickness,
                span.decoration.color,
                span.decoration.style,
            );
        }
        if span.decoration.line.contains(TextDecorationLine::OVERLINE) {
            let line_y = baseline_y - metrics.overline_pos.as_pt();
            draw_decoration_line(
                canvas,
                span.x.to_f32(),
                line_y.to_f32(),
                span.width.to_f32(),
                metrics.underline_thickness,
                span.decoration.color,
                span.decoration.style,
            );
        }
        if span
            .decoration
            .line
            .contains(TextDecorationLine::LINE_THROUGH)
        {
            let line_y = baseline_y - metrics.strikethrough_offset.as_pt();
            draw_decoration_line(
                canvas,
                span.x.to_f32(),
                line_y.to_f32(),
                span.width.to_f32(),
                metrics.strikethrough_thickness,
                span.decoration.color,
                span.decoration.style,
            );
        }
    }
}

/// PR 8g: render-side context that lets `draw_shaped_lines` dispatch
/// inline-box content (`LineItem::InlineBox`) through the v2 dispatcher.
///
/// `None` is passed by the list-item marker text render path
/// (`render::draw_list_item_marker`), because marker line streams only
/// contain Text / Image items — never `LineItem::InlineBox` — and
/// therefore have no inline-box children to dispatch.
///
/// When `Some`, the InlineBox arm computes the inline-flow position
/// `(ox, oy)` and dispatches the inline-box content directly at those
/// coordinates via `render::dispatch_fragment`. Descendants in
/// `Drawables.inline_box_subtree_descendants[content_id]` are dispatched
/// at `(ox, oy)` plus their body-relative offset from the content's own
/// fragment — a single coordinate space, no transform stack needed.
#[derive(Clone, Copy)]
pub struct InlineBoxRenderCtx<'a> {
    pub drawables: &'a crate::drawables::Drawables,
    pub geometry: &'a crate::pagination_layout::PaginationGeometryTable,
    pub page_index: u32,
    /// Page margin in PDF pt — needed by `draw_under_clip` /
    /// `draw_under_transform` / `draw_under_opacity` to compute
    /// descendant positions during the offset-transform dispatch.
    pub margin_left_pt: f32,
    pub margin_top_pt: f32,
}

/// Tracks the currently-open per-run tagged region while `draw_shaped_lines`
/// walks the line items. Each transition between link spans (or to/from
/// non-link content) closes the previous region and opens a new one.
struct RunRegionTracker {
    /// Paragraph NodeId under which `ParagraphRunItem`s are recorded.
    node_id: crate::drawables::NodeId,
    /// `Some(ptr)` while a region is open; `ptr` is `None` for non-link
    /// content or `Some(arc_ptr)` for content under an `<a>` span.
    /// `None` means no region is currently open.
    open_span_ptr: Option<Option<usize>>,
    /// Identifier returned by the matching `start_tagged` call.
    open_identifier: Option<krilla::tagging::Identifier>,
}

impl RunRegionTracker {
    fn new(node_id: crate::drawables::NodeId) -> Self {
        Self {
            node_id,
            open_span_ptr: None,
            open_identifier: None,
        }
    }

    /// Switch to the region identified by `new_span_ptr`, opening/closing
    /// `start_tagged` regions as needed and recording closed regions on
    /// `canvas.tag_collector`.
    ///
    /// When `canvas.in_marked_content` is already set (per-run tagging invoked
    /// under an outer marked-content sequence — e.g. an inline-box dispatched
    /// from a tagged block's paragraph), the open is skipped: Krilla's
    /// `start_tagged` is not nestable and would panic. The run's glyphs / images
    /// still paint, but this run does not get its own `ParagraphRunItem` entry,
    /// so any link on the run falls through to `emit_link_annotations`'s
    /// unwired-fallback path (`add_annotation`) — no `add_tagged_annotation`
    /// call with an OBJR that would fail the later tag-tree consistency check.
    fn transition_to(&mut self, canvas: &mut Canvas<'_, '_>, new_span_ptr: Option<usize>) {
        if self.open_span_ptr == Some(new_span_ptr) {
            return;
        }
        self.close(canvas);
        if canvas.in_marked_content {
            return;
        }
        use krilla::tagging::{ContentTag, SpanTag};
        let id = canvas
            .surface
            .start_tagged(ContentTag::Span(SpanTag::empty()));
        canvas.in_marked_content = true;
        self.open_span_ptr = Some(new_span_ptr);
        self.open_identifier = Some(id);
    }

    /// Close the currently-open region (if any) and record it as a
    /// `ParagraphRunItem` on the tag collector.
    fn close(&mut self, canvas: &mut Canvas<'_, '_>) {
        let Some(span_ptr) = self.open_span_ptr.take() else {
            return;
        };
        canvas.surface.end_tagged();
        canvas.in_marked_content = false;
        let id = self
            .open_identifier
            .take()
            .expect("open_identifier set whenever open_span_ptr is");
        let item = match span_ptr {
            Some(ptr) => crate::draw_primitives::ParagraphRunItem::LinkContent {
                span_ptr: ptr,
                identifier: id,
            },
            None => crate::draw_primitives::ParagraphRunItem::Content(id),
        };
        if let Some(tc) = canvas.tag_collector.as_mut() {
            tc.record_run(self.node_id, item);
        }
    }
}

/// Convert an `Option<&Arc<LinkSpan>>` to its identity pointer used as the
/// per-run region key.
fn link_span_ptr(link: Option<&Arc<LinkSpan>>) -> Option<usize> {
    link.map(|l| Arc::as_ptr(l) as usize)
}

// Keep just the last successful face for this draw call. Font size, color and
// glyph positions belong to each run, so they do not affect the Krilla font.
#[derive(Default)]
struct RunFonts<'a> {
    last: Option<(&'a Arc<Vec<u8>>, u32, krilla::text::Font)>,
}

impl<'a> RunFonts<'a> {
    fn resolve(&mut self, data: &'a Arc<Vec<u8>>, index: u32) -> Option<krilla::text::Font> {
        if let Some((previous, face, font)) = &self.last
            && *face == index
            && Arc::ptr_eq(previous, data)
        {
            return Some(font.clone());
        }
        let font = krilla::text::Font::new(Arc::clone(data).into(), index)?;
        self.last = Some((data, index, font.clone()));
        Some(font)
    }
}

/// Draw pre-shaped text lines at the given position.
pub fn draw_shaped_lines(
    canvas: &mut Canvas<'_, '_>,
    lines: &[ShapedLine],
    x: crate::units::Pt,
    y: crate::units::Pt,
    inline_box_ctx: Option<InlineBoxRenderCtx<'_>>,
) {
    // Track the top edge of each line within the paragraph (paragraph y=0 at
    // `y`). Lines pack tightly by `line.height`. We use the full line box for
    // link activation rects (matches WeasyPrint behavior), so tracking the
    // top via cumulative height is both simpler and more robust than trying
    // to derive it from `line.baseline` (which is an absolute baseline offset
    // and does not carry per-line ascent).
    let mut line_top = crate::units::Pt::ZERO;
    // Per-run tagging mode is active when canvas.link_run_node_id is set and
    // tagging is enabled. In this mode each glyph-run or inline-image cluster
    // bounded by `Arc<LinkSpan>` identity gets its own start_tagged/end_tagged
    // region recorded as a `ParagraphRunItem`.
    let mut run_region = match (canvas.tag_collector.is_some(), canvas.link_run_node_id) {
        (true, Some(node_id)) => Some(RunRegionTracker::new(node_id)),
        _ => None,
    };
    let mut fonts = RunFonts::default();
    for line in lines {
        let line_top_abs = y + line_top;
        let baseline_y = y + line.baseline;

        for item in &line.items {
            match item {
                LineItem::Text(run) => {
                    if let Some(tracker) = run_region.as_mut() {
                        tracker.transition_to(canvas, link_span_ptr(run.link.as_ref()));
                    }
                    let Some(font) = fonts.resolve(&run.font_data, run.font_index) else {
                        continue;
                    };

                    // Convert shaped glyphs to Krilla glyphs
                    // Values are already normalized (/ font_size) in convert.rs
                    let krilla_glyphs: Vec<krilla::text::KrillaGlyph> = run
                        .glyphs
                        .iter()
                        .map(|g| krilla::text::KrillaGlyph {
                            glyph_id: krilla::text::GlyphId::new(g.id),
                            text_range: g.text_range.clone(),
                            x_advance: g.x_advance,
                            x_offset: g.x_offset,
                            y_offset: g.y_offset,
                            y_advance: 0.0,
                            location: None,
                        })
                        .collect();

                    if krilla_glyphs.is_empty() {
                        continue;
                    }

                    // Set text color
                    let fill = krilla::paint::Fill {
                        paint: krilla::color::rgb::Color::new(
                            run.color[0],
                            run.color[1],
                            run.color[2],
                        )
                        .into(),
                        opacity: krilla::num::NormalizedF32::new(run.color[3] as f32 / 255.0)
                            .unwrap_or(krilla::num::NormalizedF32::ONE),
                        rule: Default::default(),
                    };
                    canvas.surface.set_fill(Some(fill));

                    let start = krilla::geom::Point::from_xy(
                        (x + run.x_offset).to_f32(),
                        baseline_y.to_f32(),
                    );
                    canvas.surface.draw_glyphs(
                        start,
                        &krilla_glyphs,
                        font,
                        &run.text,
                        run.font_size.to_f32(),
                        false,
                    );

                    // After the glyphs are drawn, record a link rect if this
                    // run was emitted under an <a href>. Width mirrors the
                    // decoration-span computation in `draw_line_decorations`
                    // (same glyph advance accumulator); height uses the full
                    // line box so the hit area is stable across lines.
                    if let Some(link_span) = run.link.as_ref() {
                        let run_width: crate::units::Pt =
                            run.glyphs.iter().map(|g| g.x_advance * run.font_size).sum();
                        let rect = crate::draw_primitives::Rect {
                            x: x + run.x_offset,
                            y: line_top_abs,
                            width: run_width.max(crate::units::Pt::ZERO),
                            height: line.height,
                        };
                        if let Some(collector) = canvas.link_collector.as_deref_mut() {
                            collector.push_rect(link_span, rect);
                        }
                    }
                }
                LineItem::Image(img) => {
                    if let Some(tracker) = run_region.as_mut() {
                        tracker.transition_to(canvas, link_span_ptr(img.link.as_ref()));
                    }
                    if !img.visible {
                        continue;
                    }
                    crate::draw_primitives::draw_with_opacity(canvas, img.opacity, |canvas| {
                        let data: krilla::Data = Arc::clone(&img.data).into();
                        let Ok(image) = img.format.to_krilla_image(data) else {
                            return;
                        };
                        let Some(size) =
                            krilla::geom::Size::from_wh(img.width.to_f32(), img.height.to_f32())
                        else {
                            return;
                        };
                        let img_y = y + img.computed_y;
                        let transform = krilla::geom::Transform::from_translate(
                            (x + img.x_offset).to_f32(),
                            img_y.to_f32(),
                        );
                        canvas.surface.push_transform(&transform);
                        canvas.surface.draw_image(image, size);
                        canvas.surface.pop();
                    });

                    // Record a rect for this image if it sits under an <a>.
                    // Matches the image's drawn coordinates exactly:
                    // (x + x_offset, y + computed_y, width, height).
                    if let Some(link_span) = img.link.as_ref() {
                        let rect = crate::draw_primitives::Rect {
                            x: x + img.x_offset,
                            y: y + img.computed_y,
                            width: img.width.max(crate::units::Pt::ZERO),
                            height: img.height.max(crate::units::Pt::ZERO),
                        };
                        if let Some(collector) = canvas.link_collector.as_deref_mut() {
                            collector.push_rect(link_span, rect);
                        }
                    }
                }
                LineItem::InlineBox(ib) => {
                    // Close any open per-run tag region and clear
                    // `link_run_node_id` before dispatching inline-box
                    // content. `start_tagged` is non-nestable in Krilla:
                    // leaving a region open or having `link_run_node_id` set
                    // while the sub-dispatch also calls `start_tagged` panics.
                    if let Some(tracker) = run_region.as_mut() {
                        tracker.close(canvas);
                    }
                    let saved_link_run_node_id = canvas.link_run_node_id.take();
                    if !ib.visible {
                        canvas.link_run_node_id = saved_link_run_node_id;
                        continue;
                    }
                    let ox = x + ib.x_offset;
                    let oy = line_top_abs + ib.computed_y;

                    // PR 8g: dispatch via the v2 path under an offset
                    // transform. `ib.placeholder.node_id`'s geometry-recorded
                    // position (Taffy/Parley body-relative) does not include
                    // the CSS 2.1 §10.8.1 baseline_shift that `convert/
                    // inline_root.rs:493` applies at convert time, so the
                    // standard dispatcher would render the content at the
                    // wrong y. Push a translate transform equal to the
                    // difference between the inline-flow position
                    // `(ox, oy)` and the dispatcher's `(geo_x_pt, geo_y_pt)`
                    // before invoking `render::dispatch_fragment`.
                    if let Some(ctx) = inline_box_ctx
                        && let Some(content_id) = ib.node_id
                        && let Some(content_geom) = ctx.geometry.get(&content_id)
                        && let Some(content_frag) = content_geom
                            .fragments
                            .iter()
                            .find(|f| f.page_index == ctx.page_index)
                    {
                        // Dispatch the inline-box content via the standard
                        // wrapping helpers (transform / clip / opacity) so
                        // CSS `transform`, `overflow:hidden`, and fractional
                        // opacity on the inline-block are honoured. The
                        // helpers compute descendant positions from
                        // body-relative geometry as
                        // `margin + body_offset + frag.x.in_pt()`, so we
                        // dispatch at the body-relative `geo_pt` and use
                        // `push_transform(translate(off_x, off_y))` to
                        // shift the whole subtree to the inline-flow
                        // position `(ox, oy)`.
                        let geo_x_pt = ctx.margin_left_pt
                            + ctx.drawables.body_offset_pt.0.to_f32()
                            + content_frag.x.in_pt().to_f32();
                        let geo_y_pt = ctx.margin_top_pt
                            + ctx.drawables.body_offset_pt.1.to_f32()
                            + content_frag.y.in_pt().to_f32();
                        let off_x = ox.to_f32() - geo_x_pt;
                        let off_y = oy.to_f32() - geo_y_pt;
                        let transform = krilla::geom::Transform::from_translate(off_x, off_y);
                        let link_affine = crate::draw_primitives::Affine2D::translation(
                            off_x.as_pt(),
                            off_y.as_pt(),
                        );
                        crate::draw_primitives::draw_with_opacity(canvas, ib.opacity, |canvas| {
                            if let Some(lc) = canvas.link_collector.as_deref_mut() {
                                lc.push_transform(link_affine);
                            }
                            canvas.surface.push_transform(&transform);
                            crate::render::dispatch_inline_box_content(
                                canvas,
                                content_id,
                                content_geom,
                                content_frag,
                                geo_x_pt,
                                geo_y_pt,
                                ctx.drawables,
                                ctx.geometry,
                                ctx.margin_left_pt,
                                ctx.margin_top_pt,
                                ctx.page_index,
                                &ctx.drawables.inline_box_subtree_descendants,
                            );
                            canvas.surface.pop();
                            if let Some(lc) = canvas.link_collector.as_deref_mut() {
                                lc.pop_transform();
                            }
                        });
                    }

                    // Link rect built after the opacity block ends, so link
                    // hit-areas remain intact even for opacity<1.0 boxes.
                    if let Some(link_span) = ib.link.as_ref() {
                        let rect = crate::draw_primitives::Rect {
                            x: ox,
                            y: oy,
                            width: ib.width.max(crate::units::Pt::ZERO),
                            height: ib.height.max(crate::units::Pt::ZERO),
                        };
                        if let Some(collector) = canvas.link_collector.as_deref_mut() {
                            collector.push_rect(link_span, rect);
                        }
                    }
                    canvas.link_run_node_id = saved_link_run_node_id;
                }
            }
        }

        // Draw decorations after all glyphs so lines appear on top
        draw_line_decorations(canvas, &line.items, x, baseline_y);

        line_top += line.height;
    }
    // Close any open per-run tagged region at end-of-paragraph.
    if let Some(tracker) = run_region.as_mut() {
        tracker.close(canvas);
    }
}

/// Font metrics used by `recalculate_line_box` to position inline images
/// relative to the text baseline.
#[derive(Clone, Debug)]
pub struct LineFontMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub x_height: f32,
    pub subscript_offset: f32,
    pub superscript_offset: f32,
}

/// Recalculate the line box height and baseline after inline images have been
/// injected. Each image's `computed_y` (relative to the new line top) is set
/// here; `draw_shaped_lines` uses it directly.
///
/// The algorithm:
///
/// 1. Start with the existing line box `[0, height)` from text metrics.
/// 2. For each image (except `Top`/`Bottom`), compute `img_top` relative to
///    the original coordinate system (0 = line top before expansion).
/// 3. Expand `line_top` / `line_bottom` if the image overflows.
/// 4. Handle `Top` and `Bottom` images (they align to the final edges).
/// 5. Update `line.height`, `line.baseline`, and each image's `computed_y`.
pub fn recalculate_line_box(line: &mut ShapedLine, metrics: &LineFontMetrics) {
    let original_height = line.height;
    let baseline = line.baseline;

    let mut line_top = crate::units::Pt::ZERO;
    let mut line_bottom = original_height;

    // Phase 1: compute img_top for flow-aligned images and expand line box.
    // Store (index, img_top) for later computed_y assignment.
    let mut positions: Vec<(usize, crate::units::Pt)> = Vec::new();

    for (idx, item) in line.items.iter().enumerate() {
        let img = match item {
            LineItem::Image(img) => img,
            LineItem::Text(_) => continue,
            LineItem::InlineBox(_) => continue,
        };

        let img_top = match img.vertical_align {
            VerticalAlign::Top | VerticalAlign::Bottom => {
                // Deferred to phase 2
                continue;
            }
            VerticalAlign::Baseline => baseline - img.height,
            VerticalAlign::Middle => baseline - metrics.x_height.as_pt() / 2.0 - img.height / 2.0,
            VerticalAlign::Sub => baseline + metrics.subscript_offset.as_pt() - img.height,
            VerticalAlign::Super => baseline - metrics.superscript_offset.as_pt() - img.height,
            VerticalAlign::TextTop => baseline - metrics.ascent.as_pt(),
            VerticalAlign::TextBottom => baseline + metrics.descent.as_pt() - img.height,
            VerticalAlign::Length(v) => baseline - v - img.height,
            VerticalAlign::Percent(p) => baseline - (original_height * p) - img.height,
        };

        if img_top < line_top {
            line_top = img_top;
        }
        if img_top + img.height > line_bottom {
            line_bottom = img_top + img.height;
        }
        positions.push((idx, img_top));
    }

    // Phase 2: Top / Bottom images use the (possibly expanded) line box.
    for (idx, item) in line.items.iter().enumerate() {
        let img = match item {
            LineItem::Image(img) => img,
            LineItem::Text(_) => continue,
            LineItem::InlineBox(_) => continue,
        };
        let img_top = match img.vertical_align {
            VerticalAlign::Top => line_top,
            VerticalAlign::Bottom => line_bottom - img.height,
            _ => continue,
        };
        if img_top < line_top {
            line_top = img_top;
        }
        if img_top + img.height > line_bottom {
            line_bottom = img_top + img.height;
        }
        positions.push((idx, img_top));
    }

    // Phase 3: Apply — shift everything so line_top becomes 0.
    let shift = -line_top;
    line.height = line_bottom - line_top;
    line.baseline = baseline + shift;

    for (idx, img_top) in positions {
        if let LineItem::Image(img) = &mut line.items[idx] {
            img.computed_y = img_top + shift;
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod link_span_tests;

#[cfg(test)]
mod text_decoration_tests;

#[cfg(test)]
mod decoration_metrics_real_font_tests;

// Exercises draw_straight_line, draw_decoration_line (all five style
// variants), draw_line_decorations (UNDERLINE / OVERLINE / LINE_THROUGH
// arms and span-merging logic), RunRegionTracker (tagged-PDF + link path),
// and the LineItem::Image / LineItem::InlineBox arms of draw_shaped_lines
// through Engine::render_html so the coverage gate sees them under --lib.
#[cfg(test)]
mod render_smoke_tests;

// Tests for private draw helpers that are easier to verify by calling them
// directly than by driving the full Engine pipeline.  All tests in this module
// use a minimal Krilla surface so they run fast and in-process.
#[cfg(test)]
mod draw_decoration_direct_tests;
