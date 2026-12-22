//! The Krilla surface of a page, with the pushes it holds open counted.
//!
//! Krilla asserts that a surface has no push open when it is dropped. A paint
//! that fails between a push and its pop, and returns its error with `?`,
//! would turn the error into a panic. This surface counts what is open, so
//! that [`Surface::unwind`] can close it for the caller that returns the error.
//!
//! Only the pushes wrapped here are counted. One made through the dereferenced
//! Krilla surface is left open by `unwind`, so a new kind of push goes here.

use std::ops::{Deref, DerefMut};

use krilla::geom::{Path, Transform};
use krilla::mask::Mask;
use krilla::num::NormalizedF32;
use krilla::paint::FillRule;

/// A Krilla surface that knows how many pushes are open.
pub(crate) struct Surface<'a> {
    inner: krilla::surface::Surface<'a>,
    open: usize,
    capture: Option<&'a mut Option<Vec<Op>>>,
}

impl<'a> Surface<'a> {
    pub(crate) fn new(inner: krilla::surface::Surface<'a>) -> Self {
        Self {
            inner,
            open: 0,
            capture: None,
        }
    }

    pub(super) fn record(
        inner: krilla::surface::Surface<'a>,
        capture: &'a mut Option<Vec<Op>>,
    ) -> Self {
        Self {
            inner,
            open: 0,
            capture: Some(capture),
        }
    }
    fn push(&mut self, op: Op) {
        if let Some(Some(ops)) = &mut self.capture {
            ops.push(op);
        }
    }
    fn complex(&mut self) {
        if let Some(ops) = self.capture.as_deref_mut() {
            *ops = None;
        }
    }
    pub(super) fn page_clip(&mut self, path: &Path, bounds: raikiri_html::PaintRect) {
        self.push(Op::Clip(bounds));
        self.inner.push_clip_path(path, &FillRule::NonZero);
        self.open += 1;
    }
    pub(super) fn capture_text(
        &mut self,
        run: &raikiri_html::PositionedGlyphRun<'_>,
        start: (f32, f32),
        text: &str,
        glyphs: &[krilla::text::KrillaGlyph],
    ) -> &mut krilla::surface::Surface<'a> {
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
                    color: [run.color.r, run.color.g, run.color.b],
                    size: run.font_size,
                    text: text.into(),
                    glyphs: glyphs.to_vec(),
                });
            }
        }
        &mut self.inner
    }
    pub(crate) fn push_transform(&mut self, transform: &Transform) {
        self.push(Op::Transform([
            transform.sx(),
            transform.ky(),
            transform.kx(),
            transform.sy(),
            transform.tx(),
            transform.ty(),
        ]));
        self.inner.push_transform(transform);
        self.open += 1;
    }

    pub(crate) fn push_clip_path(&mut self, path: &Path, rule: &FillRule) {
        self.complex();
        self.inner.push_clip_path(path, rule);
        self.open += 1;
    }

    pub(crate) fn push_opacity(&mut self, opacity: NormalizedF32) {
        self.complex();
        self.inner.push_opacity(opacity);
        self.open += 1;
    }

    pub(crate) fn push_mask(&mut self, mask: Mask) {
        self.complex();
        self.inner.push_mask(mask);
        self.open += 1;
    }

    /// Close the last push.
    pub(crate) fn pop(&mut self) {
        self.push(Op::Pop);
        self.inner.pop();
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
        self.inner.finish();
    }
}

impl<'a> Deref for Surface<'a> {
    type Target = krilla::surface::Surface<'a>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for Surface<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.complex();
        &mut self.inner
    }
}

/// Replayable native commands for a single page. Any unhandled operation
/// invalidates the whole recording, preserving the full painter output.
pub(crate) enum Op {
    Transform([f32; 6]),
    Clip(raikiri_html::PaintRect),
    Pop,
    Text {
        data: yuba::FontData,
        index: u32,
        axes: Vec<([u8; 4], f32)>,
        start: (f32, f32),
        color: [u8; 3],
        size: f32,
        text: String,
        glyphs: Vec<krilla::text::KrillaGlyph>,
    },
}

#[cfg(test)]
mod tests;
