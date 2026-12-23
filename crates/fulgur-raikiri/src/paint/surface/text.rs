//! Page-local text runs. A positioned glyph uses em units and indexes the
//! original UTF-8 string, which stays alive until the page is emitted.
use super::{Op, Surface};
use crate::paint::{
    CssColor,
    gradient::{GradientIds, Resolved},
};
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

pub(in crate::paint) struct TextGradient {
    pub(in crate::paint) paint: Resolved,
    pub(in crate::paint) bounds: yuba::geom::Rect,
}

pub(in crate::paint) struct TextStroke {
    pub(in crate::paint) clipped: bool,
    pub(in crate::paint) gradient: Option<Box<TextGradient>>,
    pub(in crate::paint) line: super::Line,
    pub(in crate::paint) fill: bool,
    pub(in crate::paint) first: bool,
}

pub(crate) struct Text {
    pub(in crate::paint) gradient: Option<Box<TextGradient>>,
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

// Keep just the most recent immutable font source on this surface.
// Retain its Arc so another allocation cannot reuse the same address.
pub(super) struct FaceInfo {
    data: yuba::FontData,
    index: u32,
    count: u32,
    colr: Option<u16>,
    bitmap_only: bool,
}

impl FaceInfo {
    fn inspect(data: &yuba::FontData, index: u32) -> std::result::Result<Self, &'static str> {
        use skrifa::raw::{ReadError, TableProvider};
        let Ok(face) = skrifa::FontRef::from_index(data.as_ref().as_ref(), index) else {
            return Err("invalid font face");
        };
        let Ok(maxp) = face.maxp() else {
            return Err("missing or invalid font maximum profile");
        };
        let count = u32::from(maxp.num_glyphs());
        let colr = match face.colr() {
            Ok(_) if face.cpal().is_err() => return Err("missing or invalid CPAL table"),
            Ok(table) if table.version() > 1 => return Err("unsupported COLR version"),
            Ok(table) => Some(table.version()),
            Err(ReadError::TableIsMissing(_)) => None,
            Err(_) => return Err("invalid COLR table"),
        };
        let bitmap_only = match face.cbdt() {
            Ok(_) if face.cblc().is_err() => return Err("missing or invalid CBLC table"),
            Ok(_) => face.glyf().is_err() && face.cff().is_err() && face.cff2().is_err(),
            Err(ReadError::TableIsMissing(_)) => false,
            Err(_) => return Err("invalid CBDT table"),
        };
        Ok(Self {
            data: data.clone(),
            index,
            count,
            colr,
            bitmap_only,
        })
    }
}

impl Surface<'_> {
    // Validate before either recording or drawing.
    fn check_placement(
        &mut self,
        data: &yuba::FontData,
        index: u32,
        start: (f32, f32),
        size: f32,
        text: &str,
        glyphs: &[PlacedGlyph],
    ) -> Option<&FaceInfo> {
        let mut reject = |message: &str| {
            self.paint_error
                .get_or_insert_with(|| fulgur_core::Error::PdfGeneration(message.into()));
            None
        };
        if self
            .last_face
            .as_ref()
            .is_none_or(|face| face.index != index || !std::sync::Arc::ptr_eq(&face.data, data))
        {
            match FaceInfo::inspect(data, index) {
                Ok(info) => self.last_face = Some(info),
                Err(message) => return reject(message),
            }
        }
        let info = self.last_face.as_ref()?;
        let count = info.count;
        let mut pen = start.0;
        if !size.is_finite()
            || size <= 0.
            || glyphs.iter().any(|g| {
                let x = pen + g.x_offset * size;
                let y = -start.1 + g.y_offset * size;
                pen += g.x_advance * size;
                g.id >= count
                    || text.get(g.text_range.clone()).is_none()
                    || !x.is_finite()
                    || !y.is_finite()
                    || !pen.is_finite()
            })
        {
            return reject("invalid positioned glyph or text range");
        }
        Some(info)
    }

    /// Move the glyphs into the recording, or return them to the caller
    /// for immediate rendering when this page requires compatibility.
    pub(in crate::paint) fn capture_text<'t>(
        &mut self,
        run: &PositionedGlyphRun<'_>,
        start: (f32, f32),
        fonts: &crate::paint::PdfFonts,
        text: Cow<'t, str>,
        glyphs: Vec<PlacedGlyph>,
    ) -> Option<(Cow<'t, str>, Vec<PlacedGlyph>)> {
        if !self.recording() {
            self.check_placement(
                &run.font.data.to_arc(),
                run.font.index,
                start,
                run.font_size,
                &text,
                &glyphs,
            )?;
            return Some((text, glyphs));
        }
        self.capture_placed(
            Text {
                stroke: None,
                gradient: None,
                data: run.font.data.to_arc(),
                index: run.font.index,
                axes: run.variations.iter().map(|v| (v.tag.0, v.value)).collect(),
                start,
                color: run.color,
                size: run.font_size,
                text: text.into_owned(),
                outlined: !run.owns_text,
                glyphs,
            },
            fonts,
        )
        .map(|run| (Cow::Owned(run.text), run.glyphs))
    }

    pub(in crate::paint) fn placed_text(&mut self, run: Text, fonts: &crate::paint::PdfFonts) {
        let Some(run) = self.capture_placed(run, fonts) else {
            return;
        };
        if let Err(err) = fonts.check_replay_clips(&run.data, run.index, &run.glyphs) {
            self.paint_error
                .get_or_insert_with(|| fulgur_core::Error::PdfGeneration(err.to_string()));
            return;
        }
        let drawn = run.replay(self.compatibility(), fonts);
        self.missing_font |= !drawn;
    }

    pub(super) fn capture_placed(
        &mut self,
        mut run: Text,
        fonts: &crate::paint::PdfFonts,
    ) -> Option<Text> {
        let info = self.check_placement(
            &run.data,
            run.index,
            run.start,
            run.size,
            &run.text,
            &run.glyphs,
        )?;
        if info.colr == Some(1)
            && let Err(error) = fonts.check_colr(
                &run.data,
                run.index,
                &run.axes,
                &run.glyphs,
                run.foreground(),
            )
        {
            // Only an explicitly selected legacy document can use
            // the legacy font renderer for an unsupported color paint.
            if !self.recording() && error.kind() == std::io::ErrorKind::Unsupported {
                return Some(run);
            }
            self.paint_error
                .get_or_insert_with(|| fulgur_core::Error::PdfGeneration(error.to_string()));
            return None;
        }
        // A bitmap has no contour to stroke. Render its intrinsic colors
        // once, using the visible paint's opacity or mask.
        if info.bitmap_only {
            let stroke = run.stroke.take();
            if let Some(stroke) = stroke.filter(|s| !s.fill) {
                run.color = stroke.line.color;
                run.gradient = stroke.gradient;
            }
        }
        let Some(ops) = &mut self.capture else {
            return Some(run);
        };
        ops.push(Op::Text(run));
        None
    }
}

impl Text {
    fn foreground(&self) -> CssColor {
        if let Some(stroke) = &self.stroke
            && (!stroke.fill || self.gradient.is_some())
        {
            return stroke.line.color;
        }
        self.color
    }

    pub(super) fn replay(
        self,
        surface: &mut krilla::surface::Surface<'_>,
        fonts: &crate::paint::PdfFonts,
    ) -> bool {
        let Some(font) = fonts.resolve(self.data, self.index, self.axes.into_iter()) else {
            return false;
        };
        let origin = krilla::geom::Point::from_xy(self.start.0, self.start.1);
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
        surface.set_fill(None);
        true
    }

    pub(crate) fn register<W: Write>(
        &self,
        doc: &mut yuba::Document<W>,
        gradients: &mut Vec<GradientIds>,
    ) -> Result<yuba::FontId> {
        for g in self
            .gradient
            .iter()
            .chain(self.stroke.iter().filter_map(|s| s.gradient.as_ref()))
        {
            gradients.push(g.paint.register(doc, || Ok(g.bounds))?);
        }
        doc.register_font(self.data.clone(), self.index, &self.axes)
    }

    pub(crate) fn emit<W: Write>(
        self,
        page: &mut yuba::Page<'_, W>,
        font: yuba::FontId,
        gradients: &mut impl Iterator<Item = GradientIds>,
        ctm: yuba::geom::Transform,
    ) -> Result<()> {
        let fg = self.foreground();
        page.set_glyph_foreground([fg.r, fg.g, fg.b]);
        if self.gradient.is_some()
            || self
                .stroke
                .as_ref()
                .is_some_and(|s| s.gradient.is_some() || s.clipped)
        {
            return self.draw_separate_passes(page, font, gradients, ctm);
        }
        let alpha = fg.a;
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

    fn glyphs(&self) -> impl Iterator<Item = (usize, yuba::Glyph<'_>)> + Clone {
        self.glyphs.iter().scan(self.start.0, |pen, g| {
            let glyph = yuba::Glyph {
                id: g.id as u16,
                x: *pen + g.x_offset * self.size,
                y: -self.start.1 + g.y_offset * self.size,
                text: &self.text[g.text_range.clone()],
            };
            *pen += g.x_advance * self.size;
            Some((g.text_range.start, glyph))
        })
    }

    fn draw_separate_passes<W: Write>(
        mut self,
        page: &mut yuba::Page<'_, W>,
        font: yuba::FontId,
        gradients: &mut impl Iterator<Item = GradientIds>,
        ctm: yuba::geom::Transform,
    ) -> Result<()> {
        let fill = self
            .gradient
            .take()
            .map(|g| (g, gradients.next().expect("registered text fill")));
        let mut stroke = self.stroke.take();
        let edge = stroke
            .as_mut()
            .and_then(|s| s.gradient.take())
            .map(|g| (g, gradients.next().expect("registered text stroke")));
        let first = stroke.as_ref().is_some_and(|s| s.first);
        let has_fill = stroke.as_ref().is_none_or(|s| s.fill);
        let paint_fill = |page: &mut yuba::Page<'_, W>| {
            if !has_fill {
                return Ok(());
            }
            let draw = |page: &mut yuba::Page<'_, W>, pattern: Option<&yuba::Pattern>| {
                page.content().save_state();
                if let Some(pattern) = pattern {
                    page.set_fill_pattern(pattern)?;
                } else {
                    let [r, g, b] =
                        [self.color.r, self.color.g, self.color.b].map(|v| f32::from(v) / 255.);
                    page.content().set_fill_rgb(r, g, b);
                }
                page.content().transform([1., 0., 0., -1., 0., 0.]);
                page.draw_clustered_glyphs(font, self.size, self.glyphs())?;
                page.content().restore_state();
                Ok(())
            };
            match fill {
                Some((g, ids)) => g.paint.with_pattern(
                    page,
                    ids,
                    ctm,
                    || Ok(g.bounds),
                    |p, pat| draw(p, Some(pat)),
                ),
                None => with_opacity(page, self.color.a, |p| draw(p, None)),
            }
        };
        // Pattern strokes on PDF text are rendered as black by some readers.
        // Paint the outline separately and emit one text run for extraction.
        let paint_stroke = |page: &mut yuba::Page<'_, W>| {
            let Some(s) = stroke else {
                return Ok(());
            };
            let color = s.line.color;
            let alpha = color.a;
            let mut style = s.line.style();
            let expanded = s
                .clipped
                .then(|| super::clipped_style(&mut style))
                .transpose()?;
            let draw = |page: &mut yuba::Page<'_, W>, ink: yuba::GlyphStroke<'_>| {
                page.content().save_state();
                // COLR foreground layers inherit the nonstroking paint.
                if !has_fill || expanded.is_some() {
                    match ink {
                        yuba::GlyphStroke::Pattern(_, pattern) => page.set_fill_pattern(pattern)?,
                        yuba::GlyphStroke::Solid(_) => {
                            let [r, g, b] =
                                [color.r, color.g, color.b].map(|v| f32::from(v) / 255.);
                            page.content().set_fill_rgb(r, g, b);
                        }
                    }
                }
                page.content().transform([1., 0., 0., -1., 0., 0.]);
                let glyphs = self.glyphs().map(|(_, g)| g);
                if let Some(style) = &expanded {
                    page.fill_expanded_glyph_strokes(
                        font, self.size, glyphs, style, ctm, !has_fill,
                    )?;
                } else {
                    page.stroke_mixed_glyph_outlines(font, self.size, glyphs, ink, !has_fill)?;
                }
                if !has_fill {
                    page.draw_invisible_clustered_glyphs(font, self.size, self.glyphs())?;
                }
                page.content().restore_state();
                Ok(())
            };
            match edge {
                Some((g, ids)) => g.paint.with_pattern(
                    page,
                    ids,
                    ctm,
                    || Ok(g.bounds),
                    |p, pat| draw(p, yuba::GlyphStroke::Pattern(&style, pat)),
                ),
                None => with_opacity(page, alpha, |p| draw(p, (&style).into())),
            }
        };
        if first {
            paint_stroke(page)?;
            paint_fill(page)
        } else {
            paint_fill(page)?;
            paint_stroke(page)
        }
    }

    fn draw<W: Write>(mut self, page: &mut yuba::Page<'_, W>, font: yuba::FontId) -> Result<()> {
        let fg = self.foreground();
        let [r, g, b] = [fg.r, fg.g, fg.b].map(|v| f32::from(v) / 255.);
        page.content()
            .save_state()
            .set_fill_rgb(r, g, b)
            .transform([1., 0., 0., -1., 0., 0.]);
        let stroke = self.stroke.take();
        let glyphs = self.glyphs();
        if let Some(stroke) = stroke {
            let style = stroke.line.style();
            if stroke.first {
                page.stroke_mixed_glyph_outlines(
                    font,
                    self.size,
                    glyphs.clone().map(|(_, g)| g),
                    &style,
                    false,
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

fn with_opacity<W: Write>(
    page: &mut yuba::Page<'_, W>,
    alpha: u8,
    draw: impl FnOnce(&mut yuba::Page<'_, W>) -> Result<()>,
) -> Result<()> {
    if alpha == 255 {
        draw(page)
    } else {
        page.with_transparency(yuba::Transparency::opacity(f32::from(alpha) / 255.), draw)
    }
}
