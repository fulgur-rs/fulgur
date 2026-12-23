//! Page-local text runs. A positioned glyph uses em units and indexes the
//! original UTF-8 string, which stays alive until the page is emitted.
use super::{Op, Surface};
use crate::paint::{CssColor, gradient::Resolved};
use std::{
    borrow::Cow,
    io::{Result, Write},
};

use fulgur_pdf::GlyphRun;
pub(in crate::paint) use fulgur_pdf::ShapedGlyph as PlacedGlyph;

#[cfg(feature = "legacy")]
pub(in crate::paint) mod legacy;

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

pub(crate) struct Text<'a> {
    pub(in crate::paint) gradient: Option<Box<TextGradient>>,
    pub(in crate::paint) stroke: Option<Box<TextStroke>>,
    pub(in crate::paint) data: yuba::FontData,
    pub(in crate::paint) index: u32,
    pub(in crate::paint) axes: Vec<([u8; 4], f32)>,
    pub(in crate::paint) start: (f32, f32),
    pub(in crate::paint) size: f32,
    pub(in crate::paint) color: CssColor,
    pub(in crate::paint) text: Cow<'a, str>,
    pub(in crate::paint) outlined: bool,
    pub(in crate::paint) glyphs: Vec<PlacedGlyph>,
}

pub(crate) struct CheckedText<'a> {
    gradient: Option<Box<TextGradient>>,
    stroke: Option<Box<TextStroke>>,
    data: yuba::FontData,
    index: u32,
    axes: Vec<([u8; 4], f32)>,
    color: CssColor,
    outlined: bool,
    run: GlyphRun<'a>,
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
    fn inspect_face(&mut self, data: &yuba::FontData, index: u32) -> Option<&FaceInfo> {
        if self
            .last_face
            .as_ref()
            .is_none_or(|face| face.index != index || !std::sync::Arc::ptr_eq(&face.data, data))
        {
            match FaceInfo::inspect(data, index) {
                Ok(info) => self.last_face = Some(info),
                Err(message) => {
                    self.paint_error
                        .get_or_insert_with(|| fulgur_core::Error::PdfGeneration(message.into()));
                    return None;
                }
            }
        }
        self.last_face.as_ref()
    }

    pub(in crate::paint) fn placed_text(&mut self, run: Text<'_>, fonts: &crate::paint::PdfFonts) {
        if !self.try_place_text(run, fonts) {
            self.missing_font = true;
        }
    }

    // A missing face is handled by the source (HTML or SVG). Placement
    // errors are reported when the page surface is closed.
    pub(in crate::paint) fn try_place_text(
        &mut self,
        run: Text<'_>,
        fonts: &crate::paint::PdfFonts,
    ) -> bool {
        let run = self.capture_placed(run, fonts);
        #[cfg(feature = "legacy")]
        if let Some(run) = run {
            return run.replay(self.compatibility(), fonts);
        }
        #[cfg(not(feature = "legacy"))]
        debug_assert!(run.is_none());
        true
    }

    pub(super) fn capture_placed<'t>(
        &mut self,
        input: Text<'t>,
        fonts: &crate::paint::PdfFonts,
    ) -> Option<CheckedText<'t>> {
        let info = self.inspect_face(&input.data, input.index)?;
        let (bitmap_only, colr, count) = (info.bitmap_only, info.colr, info.count);
        let glyphs = match GlyphRun::new(
            input.text,
            input.glyphs,
            (input.start.0, -input.start.1),
            input.size,
            count,
        ) {
            Ok(run) => run,
            Err(error) => {
                self.paint_error
                    .get_or_insert_with(|| fulgur_core::Error::PdfGeneration(error.to_string()));
                return None;
            }
        };
        let mut checked = CheckedText {
            data: input.data,
            index: input.index,
            axes: input.axes,
            color: input.color,
            gradient: input.gradient,
            stroke: input.stroke,
            outlined: input.outlined,
            run: glyphs,
        };
        if colr == Some(1) {
            let check = fonts.check_colr(
                &checked.data,
                checked.index,
                &checked.axes,
                checked.run.source(),
                checked.foreground(),
            );
            #[cfg(feature = "legacy")]
            let check = if self.recording() {
                check
            } else {
                match check {
                    Err(error) if error.kind() != std::io::ErrorKind::Unsupported => Err(error),
                    _ => {
                        fonts.check_replay_clips(&checked.data, checked.index, checked.run.source())
                    }
                }
            };
            if let Err(error) = check {
                self.paint_error
                    .get_or_insert_with(|| fulgur_core::Error::PdfGeneration(error.to_string()));
                return None;
            }
        }
        // A bitmap has no contour to stroke. Render its intrinsic colors
        // once, using the visible paint's opacity or mask.
        if bitmap_only {
            let stroke = checked.stroke.take();
            if let Some(stroke) = stroke.filter(|s| !s.fill) {
                checked.color = stroke.line.color;
                checked.gradient = stroke.gradient;
            }
        }
        let Some(ops) = self.ops() else {
            return Some(checked);
        };
        ops.push(Op::Text(checked.into_owned()));
        None
    }
}

impl CheckedText<'_> {
    // SVG and joined HTML runs already own their text. Borrowed layout
    // slices are copied only when recorded for delivery after layout.
    fn into_owned(self) -> CheckedText<'static> {
        CheckedText {
            data: self.data,
            index: self.index,
            axes: self.axes,
            run: self.run.into_owned(),
            color: self.color,
            stroke: self.stroke,
            gradient: self.gradient,
            outlined: self.outlined,
        }
    }

    fn foreground(&self) -> CssColor {
        if let Some(stroke) = &self.stroke
            && (!stroke.fill || self.gradient.is_some())
        {
            return stroke.line.color;
        }
        self.color
    }

    pub(crate) fn emit<W: Write>(
        self,
        page: &mut yuba::Page<'_, W>,
        ctm: yuba::geom::Transform,
    ) -> Result<()> {
        let font = page.register_font(self.data.clone(), self.index, &self.axes)?;
        let fg = self.foreground();
        if self.stroke.is_none() && self.gradient.is_none() && !self.outlined {
            return self.run.draw(
                page,
                font,
                [fg.r, fg.g, fg.b, fg.a],
                Some([1., 0., 0., -1., 0., 0.]),
            );
        }
        page.set_glyph_foreground([fg.r, fg.g, fg.b]);
        if self.gradient.is_some()
            || self
                .stroke
                .as_ref()
                .is_some_and(|s| s.gradient.is_some() || s.clipped)
        {
            return self.draw_separate_passes(page, font, ctm);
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

    fn draw_separate_passes<W: Write>(
        mut self,
        page: &mut yuba::Page<'_, W>,
        font: yuba::FontId,
        ctm: yuba::geom::Transform,
    ) -> Result<()> {
        let fill = self.gradient.take();
        let stroke = self.stroke.take();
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
                page.draw_clustered_glyphs(font, self.run.size(), self.run.glyphs())?;
                page.content().restore_state();
                Ok(())
            };
            match fill {
                Some(g) => {
                    let ids = g.paint.register(page, || Ok(g.bounds))?;
                    g.paint.with_pattern(
                        page,
                        ids,
                        ctm,
                        || Ok(g.bounds),
                        |p, pat| draw(p, Some(pat)),
                    )
                }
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
                let glyphs = self.run.glyphs().map(|(_, g)| g);
                if let Some(style) = &expanded {
                    page.fill_expanded_glyph_strokes(
                        font,
                        self.run.size(),
                        glyphs,
                        style,
                        ctm,
                        !has_fill,
                    )?;
                } else {
                    page.stroke_mixed_glyph_outlines(
                        font,
                        self.run.size(),
                        glyphs,
                        ink,
                        !has_fill,
                    )?;
                }
                if !has_fill {
                    page.draw_invisible_clustered_glyphs(font, self.run.size(), self.run.glyphs())?;
                }
                page.content().restore_state();
                Ok(())
            };
            match s.gradient {
                Some(g) => {
                    let ids = g.paint.register(page, || Ok(g.bounds))?;
                    g.paint.with_pattern(
                        page,
                        ids,
                        ctm,
                        || Ok(g.bounds),
                        |p, pat| draw(p, yuba::GlyphStroke::Pattern(&style, pat)),
                    )
                }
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
        let glyphs = self.run.glyphs();
        if let Some(stroke) = stroke {
            let style = stroke.line.style();
            if stroke.first {
                page.stroke_mixed_glyph_outlines(
                    font,
                    self.run.size(),
                    glyphs.clone().map(|(_, g)| g),
                    &style,
                    false,
                )?;
                page.draw_clustered_glyphs(font, self.run.size(), glyphs)?;
            } else {
                page.stroke_clustered_glyphs(font, self.run.size(), glyphs, &style, stroke.fill)?;
            }
        } else if self.outlined {
            page.draw_glyph_outlines(font, self.run.size(), glyphs.map(|(_, g)| g))?;
        } else {
            page.draw_clustered_glyphs(font, self.run.size(), glyphs)?;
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
