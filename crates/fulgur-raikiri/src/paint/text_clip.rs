//! Glyph outlines of text runs, for `background-clip: text` (CSS
//! Backgrounds 4 §2.6): the background is painted only inside the glyphs
//! of the element's text.

use krilla::geom::PathBuilder;
use raikiri_html::{DomView, GeneratedBox, NodeId, PaintTransform, PositionedGlyphRun, RunSource};
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use yuba::geom::Path;

/// The element a run's text belongs to: the parent of its text node, or
/// the originating element of generated content.
pub(super) fn run_element(dom: DomView<'_>, run: &PositionedGlyphRun<'_>) -> Option<NodeId> {
    match run.source {
        RunSource::Text(node) => dom.parent(node),
        RunSource::Generated(node, _) => Some(node),
        _ => None,
    }
}

/// The outlines of every glyph in `runs` whose element is `element` or one
/// of its descendants, or `None` when there are none.
///
/// The outlines are in `space`, where the element's box is drawn.
pub(super) fn outlines<'r, 'p: 'r>(
    dom: DomView<'_>,
    element: NodeId,
    runs: impl IntoIterator<Item = &'r PositionedGlyphRun<'p>>,
    space: PaintTransform,
) -> Option<Path> {
    let mut pen = Pen::new(yuba::geom::PathBuilder::new());
    for run in runs {
        let mut node = run_element(dom, run);
        let inside = loop {
            match node {
                Some(current) if current == element => break true,
                Some(current) => node = dom.parent(current),
                None => break false,
            }
        };
        if inside {
            pen.transform = super::transform::relative(space, run.transform);
            append_run(&mut pen, run, true);
        }
    }
    pen.builder.finish()
}

/// Outlines of this pseudo-element on this piece's line, excluding its owner text.
pub(super) fn generated_outlines(
    piece: &GeneratedBox<'_>,
    runs: &[PositionedGlyphRun<'_>],
) -> Option<Path> {
    let mut pen = Pen::new(yuba::geom::PathBuilder::new());
    for run in runs {
        if run.line == piece.line && run.source == RunSource::Generated(piece.owner, piece.kind) {
            append_run(&mut pen, run, true);
        }
    }
    pen.builder.finish()
}

/// Append the outlines of one run, placed as `paint_text_run` draws it.
/// Synthetic oblique is applied when `oblique` is set; synthetic bold is not.
pub(super) fn append_run<B: PathSink>(
    pen: &mut Pen<B>,
    run: &PositionedGlyphRun<'_>,
    oblique: bool,
) {
    let Ok(font) = FontRef::from_index(run.font.data.as_bytes(), run.font.index) else {
        return;
    };
    let glyphs = font.outline_glyphs();
    let coords: Vec<NormalizedCoord> = run
        .normalized_coords
        .iter()
        .map(|bits| NormalizedCoord::from_bits(*bits))
        .collect();
    let location = LocationRef::new(&coords);
    pen.skew = run
        .synthesis
        .skew
        .filter(|_| oblique)
        .map_or(0.0, |degrees| degrees.to_radians().tan());
    // A vertical run's pen moves down the page, and its sideways glyphs
    // are turned about their own origins.
    pen.glyph = run.glyph_transform.filter(|_| run.vertical);
    let mut advance = 0.0;
    for glyph in &run.glyphs {
        if let Some(outline) = glyphs.get(GlyphId::new(glyph.id)) {
            let (dx, dy) = if run.vertical {
                (0.0, advance)
            } else {
                (advance, 0.0)
            };
            pen.x = run.origin.0 + dx + glyph.x_offset;
            pen.y = run.origin.1 + dy + glyph.y_offset;
            // An outline that fails to draw leaves at most a partial glyph.
            let _ = outline.draw(
                DrawSettings::unhinted(Size::new(run.font_size), location),
                pen,
            );
        }
        advance += glyph.advance;
    }
    pen.glyph = None;
}

/// A path builder the outlines are collected into.
pub(super) trait PathSink {
    fn move_to(&mut self, x: f32, y: f32);
    fn line_to(&mut self, x: f32, y: f32);
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32);
    fn cubic_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32);
    fn close(&mut self);
}

macro_rules! path_sink {
    ($builder:ty) => {
        impl PathSink for $builder {
            fn move_to(&mut self, x: f32, y: f32) {
                self.move_to(x, y);
            }
            fn line_to(&mut self, x: f32, y: f32) {
                self.line_to(x, y);
            }
            fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
                self.quad_to(x1, y1, x, y);
            }
            fn cubic_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
                self.cubic_to(x1, y1, x2, y2, x, y);
            }
            fn close(&mut self) {
                self.close();
            }
        }
    };
}
path_sink!(PathBuilder);
path_sink!(yuba::geom::PathBuilder);

/// Collects outlines in px: the font's y-up coordinates are flipped and
/// offset to the glyph origin `(x, y)`, slanted by `skew` and turned by
/// `glyph` about that origin.
pub(super) struct Pen<B> {
    pub(super) builder: B,
    x: f32,
    y: f32,
    skew: f32,
    /// Turns each outline about its glyph origin, for glyphs set sideways
    /// in vertical text.
    glyph: Option<PaintTransform>,
    /// Moves the outlines from the run's coordinates, if they differ.
    transform: Option<PaintTransform>,
}

impl<B> Pen<B> {
    pub(super) fn new(builder: B) -> Self {
        Self {
            builder,
            x: 0.0,
            y: 0.0,
            skew: 0.0,
            glyph: None,
            transform: None,
        }
    }

    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        let local = (x + y * self.skew, -y);
        let (dx, dy) = self.glyph.map_or(local, |glyph| {
            (
                glyph.a * local.0 + glyph.c * local.1,
                glyph.b * local.0 + glyph.d * local.1,
            )
        });
        let point = (self.x + dx, self.y + dy);
        self.transform
            .map_or(point, |transform| transform.apply(point))
    }
}

impl<B: PathSink> OutlinePen for Pen<B> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.builder.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.builder.line_to(x, y);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (cx0, cy0) = self.point(cx0, cy0);
        let (x, y) = self.point(x, y);
        self.builder.quad_to(cx0, cy0, x, y);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (cx0, cy0) = self.point(cx0, cy0);
        let (cx1, cy1) = self.point(cx1, cy1);
        let (x, y) = self.point(x, y);
        self.builder.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }

    fn close(&mut self) {
        self.builder.close();
    }
}
