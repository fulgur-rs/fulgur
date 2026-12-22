//! Record operations supported by Yuba. Materialize a compatibility page
//! on the first other operation. Track pushes so errors can unwind safely.

use krilla::geom::{Path, Transform};
use krilla::mask::Mask;
use krilla::num::NormalizedF32;
use krilla::paint::FillRule;
use raikiri_html::image_geometry::BackgroundTiles;

mod line;
pub(super) use line::Line;

type Create<'a> = Box<dyn FnOnce() -> krilla::surface::Surface<'a> + 'a>;

/// Native commands remain replayable up to the first unsupported operation.
/// Fallback materializes exactly one page and replays the prefix once.
pub(crate) struct Surface<'a> {
    inner: Option<krilla::surface::Surface<'a>>,
    open: usize,
    capture: Option<&'a mut Option<Vec<Op>>>,
    fallback: Option<(Create<'a>, super::PdfFonts)>,
    pub(super) missing_font: bool,
    pub(super) replay_error: Option<fulgur_core::Error>,
}

impl<'a> Surface<'a> {
    pub(crate) fn new(inner: krilla::surface::Surface<'a>) -> Self {
        Self {
            inner: Some(inner),
            open: 0,
            capture: None,
            fallback: None,
            missing_font: false,
            replay_error: None,
        }
    }

    pub(super) fn record(
        create: impl FnOnce() -> krilla::surface::Surface<'a> + 'a,
        capture: &'a mut Option<Vec<Op>>,
        fonts: super::PdfFonts,
    ) -> Self {
        Self {
            inner: None,
            open: 0,
            capture: Some(capture),
            fallback: Some((Box::new(create), fonts)),
            missing_font: false,
            replay_error: None,
        }
    }

    fn complex(&mut self) {
        let Some((create, fonts)) = self.fallback.take() else {
            return;
        };
        let mut surface = create();
        let ops = self
            .capture
            .take()
            .and_then(Option::take)
            .expect("recording prefix");
        for op in ops {
            match op {
                Op::Stroke(path, line) => line.replay(&mut surface, &path),
                Op::PathClip(path, rule) => line::replay_clip(&mut surface, &path, rule),
                Op::Gradient(layer) => layer.replay(&mut surface),
                Op::Opacity(alpha) => surface.push_opacity(alpha),
                Op::BoxClip(clip) => surface.push_clip_path(&clip.path(), &FillRule::NonZero),
                Op::FilledPath(path, rule, color) => {
                    line::replay_fill(&mut surface, &path, rule, color)
                }
                Op::Raster {
                    pixels,
                    size,
                    grid,
                    interpolate,
                } => match super::raster::krilla_image(&pixels, interpolate) {
                    Ok(image) => {
                        for (x, y) in raster_positions(grid.as_deref()) {
                            surface.push_transform(&Transform::from_translate(x, y));
                            surface.draw_image(image.clone(), size);
                            surface.pop();
                        }
                    }
                    Err(e) => self.replay_error = Some(e),
                },
                Op::Clip(_, path) => surface.push_clip_path(&path, &FillRule::NonZero),
                Op::Transform(t) => surface.push_transform(&t),
                Op::Pop => surface.pop(),
                Op::Solid(shape) => shape.replay(&mut surface),
                Op::Text {
                    data,
                    index,
                    axes,
                    start,
                    color,
                    size,
                    text,
                    glyphs,
                } => {
                    let Some(font) = fonts.resolve(data, index, axes.into_iter()) else {
                        self.missing_font = true;
                        continue;
                    };
                    surface.set_fill(Some(super::fill(color)));
                    surface.draw_glyphs(
                        krilla::geom::Point::from_xy(start.0, start.1),
                        &glyphs,
                        font,
                        &text,
                        size,
                        false,
                    );
                }
            }
        }
        self.inner = Some(surface);
    }

    pub(super) fn solid_box(
        &mut self,
        outer: super::RoundedRect,
        inner: Option<super::RoundedRect>,
        color: super::CssColor,
    ) {
        if !self.capture_box(outer, inner, color) {
            SolidBox {
                outer,
                inner,
                color,
            }
            .replay(self.compatibility());
        }
    }
    pub(super) fn capture_box(
        &mut self,
        outer: super::RoundedRect,
        inner: Option<super::RoundedRect>,
        color: super::CssColor,
    ) -> bool {
        let Some(Some(ops)) = &mut self.capture else {
            return false;
        };
        if !outer.is_empty() {
            ops.push(Op::Solid(SolidBox {
                outer,
                inner,
                color,
            }));
        }
        true
    }
    pub(super) fn push_box_clip(&mut self, clip: &super::clip::Clip) {
        if let Some(Some(ops)) = &mut self.capture {
            ops.push(Op::BoxClip(*clip));
        } else {
            self.compatibility()
                .push_clip_path(&clip.path(), &FillRule::NonZero);
        }
        self.open += 1;
    }

    pub(super) fn capture_gradient(&mut self, layer: super::gradient::Layer) {
        if let Some(Some(ops)) = &mut self.capture {
            ops.push(Op::Gradient(Box::new(layer)));
        } else {
            layer.replay(self.compatibility());
        }
    }

    pub(super) fn recording(&self) -> bool {
        matches!(self.capture, Some(Some(_)))
    }

    pub(super) fn capture_raster(
        &mut self,
        pixels: &std::sync::Arc<raikiri_traits::DecodedImage>,
        size: krilla::geom::Size,
        grid: Option<BackgroundTiles>,
        interpolate: bool,
    ) -> bool {
        let Some(Some(ops)) = &mut self.capture else {
            return false;
        };
        ops.push(Op::Raster {
            pixels: pixels.clone(),
            size,
            grid: grid.map(Box::new),
            interpolate,
        });
        true
    }

    pub(super) fn page_clip(&mut self, path: Path, bounds: raikiri_html::PaintRect) {
        if let Some(Some(ops)) = &mut self.capture {
            ops.push(Op::Clip(bounds, path));
        } else {
            self.compatibility()
                .push_clip_path(&path, &FillRule::NonZero);
        }
        self.open += 1;
    }
    pub(super) fn capture_text(
        &mut self,
        run: &raikiri_html::PositionedGlyphRun<'_>,
        start: (f32, f32),
        text: &str,
        glyphs: &[krilla::text::KrillaGlyph],
    ) -> bool {
        if let Some(Some(ops)) = &mut self.capture {
            // A CID outline cannot reproduce bitmap, layered or SVG glyphs.
            use skrifa::raw::TableProvider;
            let needs_color_painter =
                skrifa::FontRef::from_index(run.font.data.as_bytes(), run.font.index).is_ok_and(
                    |face| {
                        face.colr().is_ok()
                            || face.cbdt().is_ok()
                            || face.sbix().is_ok()
                            || face.svg().is_ok()
                    },
                );
            if needs_color_painter
                || !run.owns_text
                || run.color.a != 255
                || run.vertical
                || glyphs.iter().any(|g| {
                    !matches!(g.glyph_id.to_u32(), 1..=65535)
                        || text.get(g.text_range.clone()).is_none()
                })
                || glyphs
                    .windows(2)
                    .any(|g| g[0].text_range.end > g[1].text_range.start)
            {
                self.complex();
            } else {
                ops.push(Op::Text {
                    data: run.font.data.to_arc(),
                    index: run.font.index,
                    axes: run.variations.iter().map(|v| (v.tag.0, v.value)).collect(),
                    start,
                    color: run.color,
                    size: run.font_size,
                    text: text.into(),
                    glyphs: glyphs.to_vec(),
                });
                return true;
            }
        }
        false
    }
    pub(crate) fn push_transform(&mut self, transform: &Transform) {
        if let Some(Some(ops)) = &mut self.capture {
            ops.push(Op::Transform(*transform));
        } else {
            self.compatibility().push_transform(transform);
        }
        self.open += 1;
    }

    pub(crate) fn push_clip_path(&mut self, path: &Path, rule: &FillRule) {
        self.compatibility().push_clip_path(path, rule);
        self.open += 1;
    }

    pub(crate) fn push_opacity(&mut self, opacity: NormalizedF32) {
        if let Some(Some(ops)) = &mut self.capture {
            ops.push(Op::Opacity(opacity));
        } else {
            self.compatibility().push_opacity(opacity);
        }
        self.open += 1;
    }

    pub(crate) fn push_mask(&mut self, mask: Mask) {
        self.compatibility().push_mask(mask);
        self.open += 1;
    }

    /// Close the last push.
    pub(crate) fn pop(&mut self) {
        if let Some(Some(ops)) = &mut self.capture {
            ops.push(Op::Pop);
        } else {
            self.compatibility().pop();
        }
        self.open -= 1;
    }

    /// Close every push still open, innermost first, so that a paint that
    /// failed halfway leaves a surface that can be finished.
    pub(crate) fn unwind(&mut self) {
        while self.open > 0 {
            self.pop();
        }
    }

    pub(crate) fn finish(self) {
        if let Some(inner) = self.inner {
            inner.finish();
        }
    }
}

impl<'a> Surface<'a> {
    pub(crate) fn compatibility(&mut self) -> &mut krilla::surface::Surface<'a> {
        self.complex();
        self.inner.as_mut().expect("materialized surface")
    }
    pub(crate) fn set_fill(&mut self, fill: Option<krilla::paint::Fill>) {
        self.compatibility().set_fill(fill)
    }
    pub(crate) fn set_stroke(&mut self, stroke: Option<krilla::paint::Stroke>) {
        self.compatibility().set_stroke(stroke)
    }
    pub(crate) fn draw_path(&mut self, path: &Path) {
        self.compatibility().draw_path(path)
    }
    pub(crate) fn draw_image(&mut self, image: krilla::image::Image, size: krilla::geom::Size) {
        self.compatibility().draw_image(image, size)
    }
    pub(crate) fn stream_builder(&mut self) -> krilla::stream::StreamBuilder<'_> {
        self.compatibility().stream_builder()
    }
    pub(crate) fn draw_glyphs(
        &mut self,
        start: krilla::geom::Point,
        glyphs: &[impl krilla::text::Glyph],
        font: krilla::text::Font,
        text: &str,
        size: f32,
        outlined: bool,
    ) {
        self.compatibility()
            .draw_glyphs(start, glyphs, font, text, size, outlined)
    }
}

/// Keep the geometry until the final backend is known. This avoids
/// allocating two sets of Bezier paths for a rounded background or border.
pub(crate) struct SolidBox {
    outer: super::RoundedRect,
    inner: Option<super::RoundedRect>,
    color: super::CssColor,
}
impl SolidBox {
    fn append(&self, builder: &mut impl super::text_clip::PathSink) {
        self.outer.append_to(builder);
        if let Some(inner) = self.inner {
            inner.append_to(builder);
        }
    }
    fn replay(self, surface: &mut krilla::surface::Surface<'_>) {
        let mut builder = krilla::geom::PathBuilder::new();
        self.append(&mut builder);
        if let Some(path) = builder.finish() {
            let mut fill = super::fill(self.color);
            if self.inner.is_some() {
                fill.rule = FillRule::EvenOdd;
            }
            surface.set_fill(Some(fill));
            surface.draw_path(&path);
        }
    }
    pub(crate) fn alpha(&self) -> u8 {
        self.color.a
    }
    pub(crate) fn emit(self, content: &mut pdf_writer::Content) {
        use yuba::paint::{Color, Fill, FillRule, fill_path};
        let mut builder = yuba::geom::PathBuilder::new();
        self.append(&mut builder);
        if let Some(path) = builder.finish() {
            let c = self.color;
            let rule = if self.inner.is_some() {
                FillRule::EvenOdd
            } else {
                FillRule::NonZero
            };
            fill_path(
                content,
                &path,
                Fill {
                    color: Color::Rgb(c.r, c.g, c.b),
                    rule,
                },
            );
        }
    }
}

/// Keep one pair of axis lists until the backend is known. A placed
/// image already has a translation on the graphics stack.
pub(crate) fn raster_positions(
    grid: Option<&BackgroundTiles>,
) -> impl Iterator<Item = (f32, f32)> + '_ {
    let (xs, ys) = grid.map_or((&[0.][..], &[0.][..]), |grid| (&grid.x[..], &grid.y[..]));
    ys.iter()
        .flat_map(move |&y| xs.iter().map(move |&x| (x as f32, y as f32)))
}

/// Replayable native commands for a single page. Any unhandled operation
/// invalidates the whole recording, preserving the full painter output.
pub(crate) enum Op {
    Stroke(yuba::geom::Path, Line),
    PathClip(yuba::geom::Path, yuba::paint::FillRule),
    Gradient(Box<super::gradient::Layer>),
    Opacity(NormalizedF32),
    BoxClip(super::clip::Clip),
    FilledPath(yuba::geom::Path, yuba::paint::FillRule, super::CssColor),
    Raster {
        pixels: std::sync::Arc<raikiri_traits::DecodedImage>,
        size: krilla::geom::Size,
        grid: Option<Box<BackgroundTiles>>,
        interpolate: bool,
    },
    Solid(SolidBox),
    Transform(Transform),
    Clip(raikiri_html::PaintRect, Path),
    Pop,
    Text {
        data: yuba::FontData,
        index: u32,
        axes: Vec<([u8; 4], f32)>,
        start: (f32, f32),
        color: super::CssColor,
        size: f32,
        text: String,
        glyphs: Vec<krilla::text::KrillaGlyph>,
    },
}

#[cfg(test)]
mod tests;
