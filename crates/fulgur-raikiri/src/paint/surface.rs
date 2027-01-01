//! The document selects its drawing target once. A recording surface can
//! only append native operations, including nested mask contents.

use yuba::geom::{NormalizedF32, Transform};

mod line;
mod raster;
mod text;
pub(super) use line::{Area, Line, SolidPath, clipped_style};
pub(crate) use raster::RasterPlacement;
pub(super) use text::{PlacedGlyph, Text, TextGradient, TextStroke};

pub(crate) struct Surface<'a> {
    ops: &'a mut Vec<Op>,
    open: usize,
    last_face: Option<text::FaceInfo>,
    pub(super) image_urls: Option<Box<super::raster::ImageUrls>>,
    pub(super) paint_error: Option<fulgur_core::Error>,
}

impl<'a> Surface<'a> {
    pub(super) fn record(capture: &'a mut Vec<Op>) -> Self {
        Self {
            ops: capture,
            open: 0,
            last_face: None,
            image_urls: None,
            paint_error: None,
        }
    }

    pub(crate) fn mark_op(&mut self, op: Op) {
        self.ops.push(op);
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
        self.ops.push(Op::Solid(shape));
    }
    pub(super) fn push_box_clip(&mut self, clip: &super::clip::Clip) {
        self.ops.push(Op::BoxClip(*clip));
        self.open += 1;
    }

    /// Record one cell inline so its resources are registered in drawing order.
    pub(super) fn tile(
        &mut self,
        pattern: super::tiling::TilePattern,
        draw: impl FnOnce(&mut Surface<'_>) -> fulgur_core::Result<()>,
    ) -> fulgur_core::Result<()> {
        self.mark_op(Op::BeginTile(pattern));
        self.open += 1;
        let result = draw(self);
        self.pop();
        result
    }

    pub(super) fn capture_border(&mut self, border: super::border_image::Border) {
        self.mark_op(Op::Border(Box::new(border)));
    }

    pub(super) fn capture_gradient(&mut self, layer: Box<super::gradient::Layer>) {
        self.ops.push(Op::Gradient(layer));
    }

    pub(crate) fn push_transform(&mut self, transform: &Transform) {
        self.ops.push(Op::Transform(*transform));
        self.open += 1;
    }

    pub(crate) fn push_opacity(&mut self, opacity: NormalizedF32) {
        self.ops.push(Op::Opacity(opacity));
        self.open += 1;
    }

    /// Record an opaque clip union in a separate alpha group. Only
    /// transforms, nested clips and solid fills occur inside the mask.
    pub(super) fn push_clip_mask(&mut self, draw: impl FnOnce(&mut Surface<'_>)) {
        self.ops.push(Op::BeginMask);
        draw(self);
        self.mark_op(Op::ApplyMask);
        self.open += 1;
    }

    /// Close the last push.
    pub(crate) fn pop(&mut self) {
        self.ops.push(Op::Pop);
        self.open -= 1;
    }

    /// Close every push still open, innermost first, so that a paint that
    /// failed halfway leaves a surface that can be finished.
    pub(crate) fn unwind(&mut self) {
        while self.open > 0 {
            self.pop();
        }
    }

    pub(crate) fn finish(self) {}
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
    pub(crate) fn emit(self, content: &mut pdf_writer::Content) -> std::io::Result<()> {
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
            fill_path(content, &path, fill)?;
        }
        Ok(())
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
    Text(text::CheckedText<'static>),
}

#[cfg(test)]
mod tests;
