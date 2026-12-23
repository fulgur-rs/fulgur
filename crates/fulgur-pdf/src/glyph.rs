//! Positioned text shared by the two layout backends.
use std::{borrow::Cow, io};

/// Advances and offsets in em units, with positive offsets pointing up.
/// Glyphs in one cluster share a byte range in the source string.
#[derive(Clone, Debug)]
pub struct ShapedGlyph {
    pub id: u32,
    pub x_advance: f32,
    pub x_offset: f32,
    pub y_offset: f32,
    pub text_range: std::ops::Range<usize>,
}

impl ShapedGlyph {
    /// Normalize layout measurements to ems. A zero-size font or invalid
    /// measurement must not introduce non-finite coordinates.
    pub fn normalize_by_font_size(v: f32, font_size: f32) -> f32 {
        if font_size > 0.0 {
            let ratio = v / font_size;
            if ratio.is_finite() {
                return ratio;
            }
        }
        0.0
    }
}

/// A checked run with a baseline in PDF user space. Borrowed runs can be drawn
/// immediately. Recording a page transfers ownership of its glyph buffer.
pub struct GlyphRun<'a> {
    text: Cow<'a, str>,
    glyphs: Cow<'a, [ShapedGlyph]>,
    start: (f32, f32),
    size: f32,
    vertical: bool,
}

impl<'a> GlyphRun<'a> {
    /// Validate the complete visual run against a face's glyph count.
    /// Source text and ranges remain immutable until all paint passes finish.
    pub fn new(
        text: impl Into<Cow<'a, str>>,
        glyphs: impl Into<Cow<'a, [ShapedGlyph]>>,
        start: (f32, f32),
        size: f32,
        count: u32,
    ) -> io::Result<Self> {
        let text = text.into();
        let glyphs = glyphs.into();
        let mut pen = start.0;
        if !size.is_finite()
            || size <= 0.
            || !start.0.is_finite()
            || !start.1.is_finite()
            || glyphs.iter().any(|g| {
                let x = pen + g.x_offset * size;
                let y = start.1 + g.y_offset * size;
                pen += g.x_advance * size;
                g.id >= count.min(u16::MAX as u32)
                    || text.get(g.text_range.clone()).is_none()
                    || !x.is_finite()
                    || !y.is_finite()
                    || !pen.is_finite()
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid positioned glyph or text range",
            ));
        }
        Ok(Self {
            text,
            glyphs,
            start,
            size,
            vertical: false,
        })
    }

    pub fn into_owned(self) -> GlyphRun<'static> {
        GlyphRun {
            text: Cow::Owned(self.text.into_owned()),
            glyphs: Cow::Owned(self.glyphs.into_owned()),
            start: self.start,
            size: self.size,
            vertical: self.vertical,
        }
    }

    /// Use vertical PDF writing mode for upright glyphs. This leaves
    /// the positions provided by layout unchanged.
    pub fn with_vertical(mut self, vertical: bool) -> Self {
        self.vertical = vertical;
        self
    }

    /// Fill using the current graphics state and the run's writing mode.
    pub fn fill<W: io::Write>(
        &self,
        page: &mut yuba::Page<'_, W>,
        font: yuba::FontId,
    ) -> io::Result<()> {
        if self.vertical {
            page.draw_vertical_clustered_glyphs(font, self.size, self.glyphs())
        } else {
            page.draw_clustered_glyphs(font, self.size, self.glyphs())
        }
    }

    pub fn size(&self) -> f32 {
        self.size
    }
    pub fn start(&self) -> (f32, f32) {
        self.start
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn source(&self) -> &[ShapedGlyph] {
        &self.glyphs
    }

    /// Draw selectable text with a solid foreground. Coordinates use PDF
    /// user space. The run borrows the original UTF-8 text for extraction.
    /// The optional transform applies only to this text, for instance
    /// a y-axis reflection when painting on a top-down canvas.
    pub fn draw<W: io::Write>(
        &self,
        page: &mut yuba::Page<'_, W>,
        font: yuba::FontId,
        rgba: [u8; 4],
        transform: Option<[f32; 6]>,
    ) -> io::Result<()> {
        let [r, g, b, alpha] = rgba;
        let previous = page.glyph_foreground();
        page.set_glyph_foreground([r, g, b]);
        let draw = |page: &mut yuba::Page<'_, W>| {
            let [r, g, b] = [r, g, b].map(|v| f32::from(v) / 255.);
            page.content().save_state().set_fill_rgb(r, g, b);
            if let Some(matrix) = transform {
                page.content().transform(matrix);
            }
            let result = self.fill(page, font);
            page.content().restore_state();
            result
        };
        let result = if alpha == 255 {
            draw(page)
        } else {
            page.with_transparency(
                yuba::Transparency {
                    fill: Some(f32::from(alpha) / 255.),
                    stroke: Some(1.),
                    ..Default::default()
                },
                draw,
            )
        };
        page.set_glyph_foreground(previous);
        result
    }

    /// Positions are in upright PDF text coordinates. On a top-down
    /// canvas, flip the y axis before drawing the run.
    pub fn glyphs(&self) -> impl Iterator<Item = (usize, yuba::Glyph<'_>)> + Clone {
        self.glyphs.iter().scan(self.start.0, |pen, g| {
            let glyph = yuba::Glyph {
                id: g.id as u16,
                x: *pen + g.x_offset * self.size,
                y: self.start.1 + g.y_offset * self.size,
                text: &self.text[g.text_range.clone()],
            };
            *pen += g.x_advance * self.size;
            Some((g.text_range.start, glyph))
        })
    }
}
