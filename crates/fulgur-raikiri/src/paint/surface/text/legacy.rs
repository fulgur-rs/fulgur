//! Compatibility font state is allocated only for documents using the
//! legacy renderer. Native HTML and SVG runs register directly with Yuba.
use super::{CheckedText, PlacedGlyph};
use crate::paint::{InstanceKey, PdfFonts};
use bytemuck::TransparentWrapper;
use std::{collections::HashMap, ops::Range};
use yuba::FontData;

#[derive(Default)]
pub(in crate::paint) struct LegacyFonts {
    replay_clips: HashMap<(usize, u32), (FontData, std::collections::HashSet<u32>)>,
    faces: HashMap<InstanceKey, (FontData, Option<krilla::text::Font>)>,
}

// Only the legacy API needs its own trait. Borrow the existing slice.
#[repr(transparent)]
#[derive(TransparentWrapper)]
struct LegacyGlyph(PlacedGlyph);

impl krilla::text::Glyph for LegacyGlyph {
    fn glyph_id(&self) -> krilla::text::GlyphId {
        krilla::text::GlyphId::new(self.0.id)
    }
    fn text_range(&self) -> Range<usize> {
        self.0.text_range.clone()
    }
    fn x_advance(&self, size: f32) -> f32 {
        self.0.x_advance * size
    }
    fn x_offset(&self, size: f32) -> f32 {
        self.0.x_offset * size
    }
    fn y_offset(&self, size: f32) -> f32 {
        self.0.y_offset * size
    }
    fn y_advance(&self, _: f32) -> f32 {
        0.
    }
    fn location(&self) -> Option<krilla::surface::Location> {
        None
    }
}

impl PdfFonts {
    // The legacy surface requires a concrete clip path for every fill.
    // A composite can instead bound a brush by its other operand. Keep such
    // glyphs on the native path and fail before opening any legacy layers.
    pub(super) fn check_replay_clips(
        &self,
        data: &FontData,
        index: u32,
        glyphs: &[PlacedGlyph],
    ) -> std::io::Result<()> {
        use skrifa::{
            GlyphId, MetadataProvider,
            color::{Brush, ColorPainter, CompositeMode, Transform},
            raw::{TableProvider, types::BoundingBox},
        };
        #[derive(Default)]
        struct Clips {
            depth: usize,
            missing: bool,
        }
        impl ColorPainter for Clips {
            fn push_transform(&mut self, _: Transform) {}
            fn pop_transform(&mut self) {}
            fn push_clip_glyph(&mut self, _: GlyphId) {
                self.depth += 1;
            }
            fn push_clip_box(&mut self, _: BoundingBox<f32>) {
                self.depth += 1;
            }
            fn pop_clip(&mut self) {
                self.depth = self.depth.saturating_sub(1);
            }
            fn fill(&mut self, _: Brush<'_>) {
                self.missing |= self.depth == 0;
            }
            fn push_layer(&mut self, _: CompositeMode) {}
        }
        let face = skrifa::FontRef::from_index(data.as_ref().as_ref(), index)
            .map_err(std::io::Error::other)?;
        if !face.colr().is_ok_and(|colr| colr.version() == 1) {
            return Ok(());
        }
        let colors = face.color_glyphs();
        let key = (std::sync::Arc::as_ptr(data).cast::<()>() as usize, index);
        let mut instances = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (_, checked) = instances
            .legacy
            .get_or_insert_with(Default::default)
            .replay_clips
            .entry(key)
            .or_insert_with(|| (data.clone(), Default::default()));
        for glyph in glyphs {
            if checked.contains(&glyph.id) {
                continue;
            }
            if let Some(color) = colors.get(GlyphId::new(glyph.id)) {
                let mut clips = Clips::default();
                // Variation coordinates change geometry, not the clip stack.
                color
                    .paint(skrifa::instance::LocationRef::default(), &mut clips)
                    .map_err(|_| std::io::Error::other("invalid COLR paint"))?;
                if clips.missing {
                    return Err(std::io::Error::other(
                        "legacy rendering requires an explicit COLR clip",
                    ));
                }
            }
            checked.insert(glyph.id);
        }
        Ok(())
    }
}

impl PdfFonts {
    pub(in crate::paint) fn resolve(
        &self,
        bytes: FontData,
        index: u32,
        coords: impl Iterator<Item = ([u8; 4], f32)>,
    ) -> Option<krilla::text::Font> {
        let key = (
            std::sync::Arc::as_ptr(&bytes).cast::<()>() as usize,
            index,
            coords.map(|(tag, v)| (tag, v.to_bits())).collect(),
        );
        // Retain the owner even for a failed parse so this address cannot be recycled.
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .legacy
            .get_or_insert_with(Default::default)
            .faces
            .entry(key)
            .or_insert_with_key(|key| {
                let coords: Vec<_> = key
                    .2
                    .iter()
                    .map(|(tag, v)| (krilla::text::Tag::new(tag), f32::from_bits(*v)))
                    .collect();
                let font = krilla::text::Font::new_variable(bytes.clone().into(), index, &coords);
                (bytes, font)
            })
            .1
            .clone()
    }

    #[cfg(test)]
    pub(in crate::paint) fn len(&self) -> usize {
        self.0
            .lock()
            .unwrap()
            .legacy
            .as_ref()
            .map_or(0, |cache| cache.faces.len())
    }
}

impl CheckedText<'_> {
    pub(super) fn replay(
        self,
        surface: &mut krilla::surface::Surface<'_>,
        fonts: &PdfFonts,
    ) -> bool {
        let Some(font) = fonts.resolve(self.data, self.index, self.axes.into_iter()) else {
            return false;
        };
        let (x, y) = self.run.start();
        let origin = krilla::geom::Point::from_xy(x, -y);
        let glyphs = LegacyGlyph::wrap_slice(self.run.source());
        let mut color = crate::paint::fill(self.color);
        if let Some(gradient) = self.gradient {
            color.paint = gradient.paint.compatibility();
        }
        let mut fill = Some(color);
        if let Some(stroke) = self.stroke {
            let mut c = crate::paint::fill(stroke.line.color);
            if let Some(gradient) = stroke.gradient {
                c.paint = gradient.paint.compatibility();
            }
            surface.set_stroke(Some(stroke.line.compatibility(c.paint, c.opacity)));
            if !stroke.fill {
                fill = None;
            }
            if stroke.first {
                surface.set_fill(None);
                surface.draw_glyphs(
                    origin,
                    glyphs,
                    font.clone(),
                    self.run.text(),
                    self.run.size(),
                    true,
                );
                surface.set_stroke(None);
            }
        }
        surface.set_fill(fill);
        surface.draw_glyphs(
            origin,
            glyphs,
            font,
            self.run.text(),
            self.run.size(),
            self.outlined,
        );
        surface.set_stroke(None);
        surface.set_fill(None);
        true
    }
}

#[test]
fn legacy_glyphs_borrow_the_checked_storage_and_do_not_advance_vertically() {
    use krilla::text::Glyph;
    let source = [PlacedGlyph {
        id: 2,
        text_range: 0..3,
        x_advance: 0.,
        x_offset: 0.5,
        y_offset: -0.25,
    }];
    let glyph = &LegacyGlyph::wrap_slice(&source)[0];
    assert!(std::ptr::eq(&glyph.0, &source[0]));
    assert_eq!(glyph.y_advance(16.), 0.);
    assert_eq!(glyph.x_offset(16.), 8.);
    assert_eq!(glyph.y_offset(16.), -4.);
}
