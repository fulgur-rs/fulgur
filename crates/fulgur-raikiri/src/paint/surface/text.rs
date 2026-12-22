//! Page-local text runs. A positioned glyph uses em units and indexes the
//! original UTF-8 string, which stays alive until the page is emitted.
use super::{Op, Surface};
use crate::paint::CssColor;
use raikiri_html::PositionedGlyphRun;
use std::{
    borrow::Cow,
    io::{Result, Write},
    ops::Range,
};

pub(in crate::paint) struct PlacedGlyph {
    pub(in crate::paint) id: u32,
    pub(in crate::paint) text_range: Range<usize>,
    pub(in crate::paint) x_advance: f32,
    pub(in crate::paint) x_offset: f32,
    pub(in crate::paint) y_offset: f32,
}

impl krilla::text::Glyph for PlacedGlyph {
    fn glyph_id(&self) -> krilla::text::GlyphId {
        krilla::text::GlyphId::new(self.id)
    }
    fn text_range(&self) -> Range<usize> {
        self.text_range.clone()
    }
    fn x_advance(&self, size: f32) -> f32 {
        self.x_advance * size
    }
    fn x_offset(&self, size: f32) -> f32 {
        self.x_offset * size
    }
    fn y_offset(&self, size: f32) -> f32 {
        self.y_offset * size
    }
    fn y_advance(&self, _: f32) -> f32 {
        0.
    }
    fn location(&self) -> Option<krilla::surface::Location> {
        None
    }
}

pub(crate) struct Text {
    data: yuba::FontData,
    index: u32,
    axes: Vec<([u8; 4], f32)>,
    start: (f32, f32),
    size: f32,
    color: CssColor,
    text: String,
    glyphs: Vec<PlacedGlyph>,
}

impl Surface<'_> {
    /// Move the glyphs into the recording, or return them to the caller
    /// for immediate rendering when this page requires compatibility.
    pub(in crate::paint) fn capture_text<'t>(
        &mut self,
        run: &PositionedGlyphRun<'_>,
        start: (f32, f32),
        text: Cow<'t, str>,
        glyphs: Vec<PlacedGlyph>,
    ) -> Option<(Cow<'t, str>, Vec<PlacedGlyph>)> {
        let Some(Some(ops)) = &mut self.capture else {
            return Some((text, glyphs));
        };
        use skrifa::raw::TableProvider;
        let color_font = skrifa::FontRef::from_index(run.font.data.as_bytes(), run.font.index)
            .is_ok_and(|face| {
                face.colr().is_ok()
                    || face.cbdt().is_ok()
                    || face.sbix().is_ok()
                    || face.svg().is_ok()
            });
        if color_font
            || !run.owns_text
            || glyphs
                .iter()
                .any(|g| !matches!(g.id, 1..=65535) || text.get(g.text_range.clone()).is_none())
        {
            self.complex();
            return Some((text, glyphs));
        }
        ops.push(Op::Text(Text {
            data: run.font.data.to_arc(),
            index: run.font.index,
            axes: run.variations.iter().map(|v| (v.tag.0, v.value)).collect(),
            start,
            color: run.color,
            size: run.font_size,
            text: text.into_owned(),
            glyphs,
        }));
        None
    }
}

impl Text {
    pub(super) fn replay(
        self,
        surface: &mut krilla::surface::Surface<'_>,
        fonts: &crate::paint::PdfFonts,
    ) -> bool {
        let Some(font) = fonts.resolve(self.data, self.index, self.axes.into_iter()) else {
            return false;
        };
        surface.set_fill(Some(crate::paint::fill(self.color)));
        surface.draw_glyphs(
            krilla::geom::Point::from_xy(self.start.0, self.start.1),
            &self.glyphs,
            font,
            &self.text,
            self.size,
            false,
        );
        true
    }

    pub(crate) fn register<W: Write>(&self, doc: &mut yuba::Document<W>) -> Result<yuba::FontId> {
        doc.register_font(self.data.clone(), self.index, &self.axes)
    }

    pub(crate) fn emit<W: Write>(
        self,
        page: &mut yuba::Page<'_, W>,
        font: yuba::FontId,
    ) -> Result<()> {
        let c = self.color;
        if c.a == 255 {
            self.draw(page, font)
        } else {
            page.with_transparency(yuba::Transparency::opacity(f32::from(c.a) / 255.), |p| {
                self.draw(p, font)
            })
        }
    }

    fn draw<W: Write>(&self, page: &mut yuba::Page<'_, W>, font: yuba::FontId) -> Result<()> {
        let [r, g, b] = [self.color.r, self.color.g, self.color.b].map(|v| f32::from(v) / 255.);
        page.content()
            .save_state()
            .set_fill_rgb(r, g, b)
            .transform([1., 0., 0., -1., 0., 0.]);
        let mut pen = self.start.0;
        let reordered = self
            .glyphs
            .windows(2)
            .any(|p| p[0].text_range.end > p[1].text_range.start);
        let glyphs = self.glyphs.iter().map(|g| {
            let glyph = yuba::Glyph {
                id: g.id as u16,
                x: pen + g.x_offset * self.size,
                y: -self.start.1 + g.y_offset * self.size,
                text: &self.text[g.text_range.clone()],
            };
            pen += g.x_advance * self.size;
            glyph
        });
        if reordered {
            page.draw_glyphs_with_actual_text(font, self.size, glyphs, &self.text)?;
        } else {
            page.draw_glyphs_iter(font, self.size, glyphs)?;
        }
        page.content().restore_state();
        Ok(())
    }
}
