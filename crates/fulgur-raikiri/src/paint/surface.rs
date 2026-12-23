//! Record operations supported by Yuba. Materialize a compatibility page
//! on the first other operation. Track pushes so errors can unwind safely.

use krilla::geom::Path;
use krilla::mask::Mask;
use krilla::paint::FillRule;
use raikiri_html::image_geometry::BackgroundTiles;
use yuba::geom::{NormalizedF32, Transform};

mod line;
mod text;
pub(super) use line::{Area, Line, clipped_style};
pub(super) use text::{PlacedGlyph, Text, TextGradient, TextStroke};

fn compat_size(size: yuba::geom::Size) -> krilla::geom::Size {
    krilla::geom::Size::from_wh(size.width(), size.height())
        .expect("finite positive image dimensions")
}
pub(in crate::paint) fn compat_unit(value: NormalizedF32) -> krilla::num::NormalizedF32 {
    krilla::num::NormalizedF32::new(value.get()).expect("normalized value")
}
pub(in crate::paint) fn compat_transform(t: Transform) -> krilla::geom::Transform {
    krilla::geom::Transform::from_row(t.sx, t.ky, t.kx, t.sy, t.tx, t.ty)
}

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

    pub(crate) fn mark_op(&mut self, op: Op) {
        if let Some(Some(ops)) = &mut self.capture {
            ops.push(op);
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
        self.replay(&mut surface, &mut ops.into_iter(), &fonts);
        self.inner = Some(surface);
    }

    fn replay(
        &mut self,
        surface: &mut krilla::surface::Surface<'_>,
        ops: &mut std::vec::IntoIter<Op>,
        fonts: &super::PdfFonts,
    ) {
        while let Some(op) = ops.next() {
            match op {
                Op::Mark(..) | Op::Artifact(_) | Op::EndMark => {}
                Op::BeginMask => {
                    let mut builder = surface.stream_builder();
                    {
                        let mut inner = builder.surface();
                        self.replay(&mut inner, ops, fonts);
                        inner.finish();
                    }
                    let stream = builder.finish();
                    surface.push_mask(Mask::new(stream, krilla::mask::MaskType::Alpha));
                }
                Op::ApplyMask => return,
                Op::Border(border) => {
                    if let Err(error) = border.replay(surface) {
                        self.replay_error = Some(error);
                    }
                }
                Op::Stroke(path, line) => line.replay(surface, path.as_ref()),
                Op::PathClip(path, rule) => line::replay_clip(surface, path.as_ref(), rule),
                Op::Gradient(layer) => layer.replay(surface),
                Op::Opacity(alpha) => surface.push_opacity(compat_unit(alpha)),
                Op::BoxClip(clip) => surface.push_clip_path(&clip.path(), &FillRule::NonZero),
                Op::FilledPath(path, rule, color) => {
                    line::replay_fill(surface, path.as_ref(), rule, color)
                }
                Op::Raster {
                    pixels,
                    size,
                    grid,
                    interpolate,
                } => match super::raster::krilla_image(&pixels, interpolate) {
                    Ok(image) => {
                        for (x, y) in raster_positions(grid.as_deref()) {
                            surface.push_transform(&krilla::geom::Transform::from_translate(x, y));
                            surface.draw_image(image.clone(), compat_size(size));
                            surface.pop();
                        }
                    }
                    Err(e) => self.replay_error = Some(e),
                },
                Op::Transform(t) => surface.push_transform(&compat_transform(t)),
                Op::Pop => surface.pop(),
                Op::Solid(shape) => shape.replay(surface),
                Op::Text(run) => {
                    if let Err(err) = fonts.check_replay_clips(&run.data, run.index, &run.glyphs) {
                        self.replay_error.get_or_insert_with(|| {
                            fulgur_core::Error::PdfGeneration(err.to_string())
                        });
                    } else {
                        self.missing_font |= !run.replay(surface, fonts);
                    }
                }
            }
        }
    }

    pub(super) fn solid_box(
        &mut self,
        outer: super::RoundedRect,
        inner: Option<super::RoundedRect>,
        color: super::CssColor,
    ) {
        if outer.is_empty() {
            return;
        }
        let shape = SolidBox {
            outer,
            inner,
            color,
        };
        if let Some(Some(ops)) = &mut self.capture {
            ops.push(Op::Solid(shape));
        } else {
            shape.replay(self.compatibility());
        }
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

    pub(super) fn capture_border(&mut self, border: super::border_image::Border) {
        if let Some(Some(ops)) = &mut self.capture {
            ops.push(Op::Border(Box::new(border)));
        } else if let Err(error) = border.replay(self.compatibility()) {
            self.replay_error = Some(error);
        }
    }

    pub(super) fn capture_gradient(&mut self, layer: Box<super::gradient::Layer>) {
        if let Some(Some(ops)) = &mut self.capture {
            ops.push(Op::Gradient(layer));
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
        size: yuba::geom::Size,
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

    pub(crate) fn push_transform(&mut self, transform: &Transform) {
        if let Some(Some(ops)) = &mut self.capture {
            ops.push(Op::Transform(*transform));
        } else {
            self.compatibility()
                .push_transform(&compat_transform(*transform));
        }
        self.open += 1;
    }

    pub(crate) fn push_opacity(&mut self, opacity: NormalizedF32) {
        if let Some(Some(ops)) = &mut self.capture {
            ops.push(Op::Opacity(opacity));
        } else {
            self.compatibility().push_opacity(compat_unit(opacity));
        }
        self.open += 1;
    }

    /// Record an opaque clip union in a separate alpha group. Only
    /// transforms, nested clips and solid fills occur inside the mask.
    pub(super) fn push_clip_mask(&mut self, draw: impl FnOnce(&mut Surface<'_>)) {
        if let Some(Some(ops)) = &mut self.capture {
            ops.push(Op::BeginMask);
            draw(self);
            self.capture
                .as_mut()
                .and_then(|ops| ops.as_mut())
                .expect("native clip commands")
                .push(Op::ApplyMask);
            self.open += 1;
        } else {
            let mut builder = self.stream_builder();
            let mut inner = Surface::new(builder.surface());
            draw(&mut inner);
            inner.finish();
            let stream = builder.finish();
            self.push_mask(Mask::new(stream, krilla::mask::MaskType::Alpha));
        }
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
    pub(crate) fn draw_image(&mut self, image: krilla::image::Image, size: yuba::geom::Size) {
        self.compatibility().draw_image(image, compat_size(size))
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
        use yuba::paint::{Color, Fill, FillRule, fill_path, fill_rects};
        let c = self.color;
        let fill = Fill {
            color: Color::Rgb(c.r, c.g, c.b),
            rule: if self.inner.is_some() {
                FillRule::EvenOdd
            } else {
                FillRule::NonZero
            },
        };
        // A square-cornered border is two rectangles in one even-odd fill.
        // No control points or heap-backed paths are needed.
        let rect = |r: super::RoundedRect| {
            if r.radii != [[0.; 2]; 4] {
                return None;
            }
            yuba::geom::Rect::from_xywh(r.x, r.y, r.width, r.height)
        };
        if let Some(outer) = rect(self.outer) {
            match self.inner {
                None => return fill_rects(content, &[outer], fill),
                Some(inner) if inner.is_empty() => return fill_rects(content, &[outer], fill),
                Some(inner) => {
                    if let Some(hole) = rect(inner) {
                        return fill_rects(content, &[outer, hole], fill);
                    }
                }
            }
        }
        let mut builder = yuba::geom::PathBuilder::new();
        self.append(&mut builder);
        if let Some(path) = builder.finish() {
            fill_path(content, &path, fill);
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
    Mark(usize, crate::tagging::native::Order),
    Artifact(crate::tagging::ArtifactType),
    EndMark,
    Border(Box<super::border_image::Border>),
    BeginMask,
    ApplyMask,
    Stroke(line::RecordedPath, Line),
    PathClip(line::RecordedPath, yuba::paint::FillRule),
    Gradient(Box<super::gradient::Layer>),
    Opacity(NormalizedF32),
    BoxClip(super::clip::Clip),
    FilledPath(line::RecordedPath, yuba::paint::FillRule, super::CssColor),
    Raster {
        pixels: std::sync::Arc<raikiri_traits::DecodedImage>,
        size: yuba::geom::Size,
        grid: Option<Box<BackgroundTiles>>,
        interpolate: bool,
    },
    Solid(SolidBox),
    Transform(Transform),
    Pop,
    Text(text::Text),
}

#[cfg(test)]
mod tests;
