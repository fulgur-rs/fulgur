//! The document selects its drawing target once. A recording surface can
//! only append native operations, including nested mask contents.

use krilla::mask::Mask;
use yuba::geom::{NormalizedF32, Transform};

mod line;
mod raster;
mod text;
#[cfg(test)]
pub(super) use line::compat_path;
pub(super) use line::{Area, Line, SolidPath, clipped_style, compat_box};
pub(crate) use raster::RasterPlacement;
pub(super) use text::legacy::LegacyFonts;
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

pub(crate) struct Surface<'a> {
    inner: Option<krilla::surface::Surface<'a>>,
    open: usize,
    last_face: Option<text::FaceInfo>,
    pictures: Option<Box<raster::Pictures>>,
    capture: Option<&'a mut Vec<Op>>,
    pub(super) missing_font: bool,
    pub(super) paint_error: Option<fulgur_core::Error>,
}

impl<'a> Surface<'a> {
    pub(crate) fn new(inner: krilla::surface::Surface<'a>) -> Self {
        Self {
            inner: Some(inner),
            open: 0,
            last_face: None,
            pictures: None,
            capture: None,
            missing_font: false,
            paint_error: None,
        }
    }

    pub(super) fn record(capture: &'a mut Vec<Op>) -> Self {
        Self {
            inner: None,
            open: 0,
            last_face: None,
            pictures: None,
            capture: Some(capture),
            missing_font: false,
            paint_error: None,
        }
    }

    pub(crate) fn mark_op(&mut self, op: Op) {
        if let Some(ops) = &mut self.capture {
            ops.push(op);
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
        if let Some(ops) = &mut self.capture {
            ops.push(Op::Solid(shape));
        } else {
            shape.replay(self.compatibility());
        }
    }
    pub(super) fn push_box_clip(&mut self, clip: &super::clip::Clip) {
        if let Some(ops) = &mut self.capture {
            ops.push(Op::BoxClip(*clip));
        } else {
            line::replay_box_clip(self.compatibility(), *clip);
        }
        self.open += 1;
    }

    /// Record one cell inline so its resources are registered in drawing order.
    pub(super) fn tile(
        &mut self,
        pattern: super::tiling::TilePattern,
        draw: impl FnOnce(&mut Surface<'_>) -> fulgur_core::Result<()>,
    ) -> fulgur_core::Result<()> {
        if let Some(ops) = &mut self.capture {
            ops.push(Op::BeginTile(pattern));
            self.open += 1;
            let result = draw(self);
            self.pop();
            return result;
        }
        let mut result = Ok(());
        pattern.replay_cell(self.compatibility(), |cell| {
            let mut tile = Surface::new(cell);
            let drawn = draw(&mut tile);
            if drawn.is_err() {
                tile.unwind();
            }
            result = super::finish_surface(tile, drawn);
        });
        result
    }

    pub(super) fn capture_border(&mut self, border: super::border_image::Border) {
        self.mark_op(Op::Border(Box::new(border)));
    }

    pub(super) fn capture_gradient(&mut self, layer: Box<super::gradient::Layer>) {
        if let Some(ops) = &mut self.capture {
            ops.push(Op::Gradient(layer));
        } else {
            layer.replay(self.compatibility());
        }
    }

    pub(super) fn recording(&self) -> bool {
        self.capture.is_some()
    }

    pub(super) fn capture_raster(
        &mut self,
        pixels: &std::sync::Arc<raikiri_traits::DecodedImage>,
        size: yuba::geom::Size,
        grid: Option<RasterPlacement>,
        interpolate: bool,
    ) -> bool {
        let Some(ops) = &mut self.capture else {
            return false;
        };
        ops.push(Op::Raster {
            pixels: pixels.clone(),
            size,
            grid: grid.unwrap_or_default(),
            interpolate,
        });
        true
    }

    pub(crate) fn push_transform(&mut self, transform: &Transform) {
        if let Some(ops) = &mut self.capture {
            ops.push(Op::Transform(*transform));
        } else {
            self.compatibility()
                .push_transform(&compat_transform(*transform));
        }
        self.open += 1;
    }

    pub(crate) fn push_opacity(&mut self, opacity: NormalizedF32) {
        if let Some(ops) = &mut self.capture {
            ops.push(Op::Opacity(opacity));
        } else {
            self.compatibility().push_opacity(compat_unit(opacity));
        }
        self.open += 1;
    }

    /// Record an opaque clip union in a separate alpha group. Only
    /// transforms, nested clips and solid fills occur inside the mask.
    pub(super) fn push_clip_mask(&mut self, draw: impl FnOnce(&mut Surface<'_>)) {
        if let Some(ops) = &mut self.capture {
            ops.push(Op::BeginMask);
            draw(self);
            self.capture
                .as_mut()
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
        if let Some(ops) = &mut self.capture {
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
        self.inner.as_mut().expect("materialized surface")
    }
    pub(crate) fn draw_image(&mut self, image: krilla::image::Image, size: yuba::geom::Size) {
        self.compatibility().draw_image(image, compat_size(size))
    }
    pub(crate) fn stream_builder(&mut self) -> krilla::stream::StreamBuilder<'_> {
        self.compatibility().stream_builder()
    }
}

/// Keep box parameters in the page recording. Build curves only at paint time.
pub(crate) struct SolidBox {
    outer: super::RoundedRect,
    inner: Option<super::RoundedRect>,
    color: super::CssColor,
}
impl SolidBox {
    fn path(&self) -> Option<yuba::geom::Path> {
        match &self.inner {
            Some(inner) => super::shape::ring(&self.outer, inner),
            None => self.outer.path(),
        }
    }

    fn replay(self, surface: &mut krilla::surface::Surface<'_>) {
        if let Some(path) = self.path() {
            line::replay_fill(surface, &path, self.rule(), self.color);
        }
    }

    fn rule(&self) -> yuba::paint::FillRule {
        if self.inner.is_some() {
            yuba::paint::FillRule::EvenOdd
        } else {
            yuba::paint::FillRule::NonZero
        }
    }

    pub(crate) fn alpha(&self) -> u8 {
        self.color.a
    }
    pub(crate) fn emit(self, content: &mut pdf_writer::Content) {
        use yuba::paint::{Color, Fill, fill_path, fill_rects};
        let c = self.color;
        let fill = Fill {
            color: Color::Rgb(c.r, c.g, c.b),
            rule: self.rule(),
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
        if let Some(path) = self.path() {
            fill_path(content, &path, fill);
        }
    }
}

/// Native commands for a single page or deferred margin form.
pub(crate) enum Op {
    Mark(usize, crate::tagging::native::Order),
    Artifact(crate::tagging::ArtifactType),
    EndMark,
    Border(Box<super::border_image::Border>),
    BeginMask,
    BeginTile(super::tiling::TilePattern),
    ApplyMask,
    Stroke(line::RecordedPath, Line),
    FillStroke(yuba::geom::Path, SolidPath),
    PathClip(line::RecordedPath, yuba::paint::FillRule),
    Gradient(Box<super::gradient::Layer>),
    Opacity(NormalizedF32),
    BoxClip(super::clip::Clip),
    FilledPath(line::RecordedPath, yuba::paint::FillRule, super::CssColor),
    Raster {
        pixels: std::sync::Arc<raikiri_traits::DecodedImage>,
        size: yuba::geom::Size,
        grid: RasterPlacement,
        interpolate: bool,
    },
    Solid(SolidBox),
    Transform(Transform),
    Pop,
    Text(text::Text<'static>),
}

#[cfg(test)]
mod tests;
