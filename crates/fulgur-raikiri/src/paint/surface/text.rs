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

pub(in crate::paint) struct TextStroke {
    pub(in crate::paint) line: super::Line,
    pub(in crate::paint) fill: bool,
    pub(in crate::paint) first: bool,
}

pub(crate) struct Text {
    pub(in crate::paint) stroke: Option<Box<TextStroke>>,
    pub(in crate::paint) data: yuba::FontData,
    pub(in crate::paint) index: u32,
    pub(in crate::paint) axes: Vec<([u8; 4], f32)>,
    pub(in crate::paint) start: (f32, f32),
    pub(in crate::paint) size: f32,
    pub(in crate::paint) color: CssColor,
    pub(in crate::paint) text: String,
    pub(in crate::paint) outlined: bool,
    pub(in crate::paint) glyphs: Vec<PlacedGlyph>,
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
        if !self.recording() {
            return Some((text, glyphs));
        }
        self.capture_placed(Text {
            stroke: None,
            data: run.font.data.to_arc(),
            index: run.font.index,
            axes: run.variations.iter().map(|v| (v.tag.0, v.value)).collect(),
            start,
            color: run.color,
            size: run.font_size,
            text: text.into_owned(),
            outlined: !run.owns_text,
            glyphs,
        })
        .map(|run| (Cow::Owned(run.text), run.glyphs))
    }

    pub(in crate::paint) fn capture_placed(&mut self, run: Text) -> Option<Text> {
        let Some(Some(ops)) = &mut self.capture else {
            return Some(run);
        };
        use skrifa::raw::TableProvider;
        let color_font = skrifa::FontRef::from_index(run.data.as_ref().as_ref(), run.index)
            .is_ok_and(|face| {
                face.colr().is_ok()
                    || face.cbdt().is_ok()
                    || face.sbix().is_ok()
                    || face.svg().is_ok()
            });
        if color_font
            || run
                .glyphs
                .iter()
                .any(|g| !matches!(g.id, 1..=65535) || run.text.get(g.text_range.clone()).is_none())
        {
            self.complex();
            return Some(run);
        }
        ops.push(Op::Text(run));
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
        let origin = krilla::geom::Point::from_xy(self.start.0, self.start.1);
        let mut fill = Some(crate::paint::fill(self.color));
        if let Some(stroke) = self.stroke {
            let c = crate::paint::fill(stroke.line.color);
            surface.set_stroke(Some(stroke.line.compatibility(c.paint, c.opacity)));
            if !stroke.fill {
                fill = None;
            }
            if stroke.first {
                surface.set_fill(None);
                surface.draw_glyphs(
                    origin,
                    &self.glyphs,
                    font.clone(),
                    &self.text,
                    self.size,
                    true,
                );
                surface.set_stroke(None);
            }
        }
        surface.set_fill(fill);
        surface.draw_glyphs(
            origin,
            &self.glyphs,
            font,
            &self.text,
            self.size,
            self.outlined,
        );
        surface.set_stroke(None);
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
        let alpha = self.color.a;
        let line_alpha = self
            .stroke
            .as_ref()
            .map_or(255, |stroke| stroke.line.color.a);
        if alpha == 255 && line_alpha == 255 {
            self.draw(page, font)
        } else {
            page.with_transparency(
                yuba::Transparency {
                    fill: Some(f32::from(alpha) / 255.),
                    stroke: Some(f32::from(line_alpha) / 255.),
                    ..Default::default()
                },
                |p| self.draw(p, font),
            )
        }
    }

    fn draw<W: Write>(self, page: &mut yuba::Page<'_, W>, font: yuba::FontId) -> Result<()> {
        let [r, g, b] = [self.color.r, self.color.g, self.color.b].map(|v| f32::from(v) / 255.);
        page.content()
            .save_state()
            .set_fill_rgb(r, g, b)
            .transform([1., 0., 0., -1., 0., 0.]);
        let glyphs = self.glyphs.iter().scan(self.start.0, |pen, g| {
            let glyph = yuba::Glyph {
                id: g.id as u16,
                x: *pen + g.x_offset * self.size,
                y: -self.start.1 + g.y_offset * self.size,
                text: &self.text[g.text_range.clone()],
            };
            *pen += g.x_advance * self.size;
            Some((g.text_range.start, glyph))
        });
        if let Some(stroke) = self.stroke {
            let style = stroke.line.style();
            if stroke.first {
                page.stroke_glyph_outlines(
                    font,
                    self.size,
                    glyphs.clone().map(|(_, g)| g),
                    &style,
                )?;
                page.draw_clustered_glyphs(font, self.size, glyphs)?;
            } else {
                page.stroke_clustered_glyphs(font, self.size, glyphs, &style, stroke.fill)?;
            }
        } else if self.outlined {
            page.draw_glyph_outlines(font, self.size, glyphs.map(|(_, g)| g))?;
        } else {
            page.draw_clustered_glyphs(font, self.size, glyphs)?;
        }
        page.content().restore_state();
        Ok(())
    }
}
