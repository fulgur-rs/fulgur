//! Vector geometry for backgrounds, borders, shadows and text decorations.
use super::{Op, Surface};
use crate::paint::CssColor;
use std::sync::Arc;
use yuba::{
    geom::Path,
    paint::{self, FillRule},
};

/// Rectangles stay compact. Background layers can share the same glyph
/// outline or border ring without copying their points.
pub(crate) enum Area {
    Box(crate::paint::RoundedRect),
    Outline(Arc<Path>, FillRule),
}

impl Area {
    pub(in crate::paint) fn clip(self, surface: &mut Surface<'_>) {
        match self {
            Self::Box(shape) => surface.push_box_clip(&crate::paint::clip::Clip { shape }),
            Self::Outline(path, rule) => surface.clip(path, rule),
        }
    }
}

/// Keep one-use paths inline and reference shared background geometry.
pub(crate) enum RecordedPath {
    Owned(Path),
    Shared(Arc<Path>),
}
impl From<Path> for RecordedPath {
    fn from(path: Path) -> Self {
        Self::Owned(path)
    }
}
impl From<Arc<Path>> for RecordedPath {
    fn from(path: Arc<Path>) -> Self {
        Self::Shared(path)
    }
}
impl AsRef<Path> for RecordedPath {
    fn as_ref(&self) -> &Path {
        match self {
            Self::Owned(path) => path,
            Self::Shared(path) => path,
        }
    }
}

pub(crate) struct Line {
    pub(in crate::paint) color: CssColor,
    pub(in crate::paint) width: f32,
    pub(in crate::paint) cap: paint::LineCap,
    pub(in crate::paint) join: paint::LineJoin,
    pub(in crate::paint) miter_limit: f32,
    pub(in crate::paint) dash: Option<(Vec<f32>, f32)>,
}

/// A solid fill followed by its stroke. Keep SVG alpha at full precision
/// and serialize opaque geometry just once, including for open subpaths.
pub(crate) struct SolidPath {
    pub(in crate::paint) color: CssColor,
    pub(in crate::paint) rule: FillRule,
    pub(in crate::paint) line: Line,
    pub(in crate::paint) alpha: [yuba::geom::NormalizedF32; 2],
}

impl SolidPath {
    pub(crate) fn emit<W: std::io::Write>(
        self,
        page: &mut yuba::Page<'_, W>,
        path: &Path,
    ) -> std::io::Result<()> {
        let c = self.color;
        let fill = paint::Fill {
            color: paint::Color::Rgb(c.r, c.g, c.b),
            rule: self.rule,
        };
        let stroke = self.line.style();
        let [a, b] = self.alpha.map(|v| v.get());
        if a == 1. && b == 1. {
            return paint::fill_and_stroke_path(page.content(), path, fill, &stroke);
        }
        // Ghostscript treats B/B* as a knockout for translucent strokes.
        // SVG requires the stroke to composite over the painted fill.
        page.with_transparency(
            yuba::Transparency {
                fill: Some(a),
                stroke: Some(b),
                ..Default::default()
            },
            |page| {
                paint::fill_path(page.content(), path, fill)?;
                paint::stroke_path(page.content(), path, &stroke)
            },
        )
    }
}

impl Surface<'_> {
    pub(in crate::paint) fn fill_and_stroke(&mut self, path: Path, style: SolidPath) {
        self.ops.push(Op::FillStroke(path, style));
    }

    pub(in crate::paint) fn fill_path(
        &mut self,
        path: impl Into<RecordedPath>,
        rule: FillRule,
        color: CssColor,
    ) {
        let path = path.into();
        self.ops.push(Op::FilledPath(path, rule, color));
    }

    pub(in crate::paint) fn clip(&mut self, path: impl Into<RecordedPath>, rule: FillRule) {
        let path = path.into();
        self.ops.push(Op::PathClip(path, rule));
        self.open += 1;
    }

    pub(in crate::paint) fn stroke(&mut self, path: impl Into<RecordedPath>, line: Line) {
        let path = path.into();
        // A collapsed side can have no length left for even one dot.
        if line
            .dash
            .as_ref()
            .is_some_and(|(array, _)| array.iter().all(|d| *d == 0.))
        {
            return;
        }
        self.ops.push(Op::Stroke(path, line));
    }
}

impl Line {
    pub(in crate::paint) fn css(
        color: CssColor,
        width: f32,
        round: bool,
        dash: Option<(Vec<f32>, f32)>,
    ) -> Self {
        Self {
            color,
            width,
            cap: if round {
                paint::LineCap::Round
            } else {
                paint::LineCap::Butt
            },
            join: paint::LineJoin::Miter,
            miter_limit: 10.,
            dash,
        }
    }

    pub(in crate::paint) fn style(self) -> paint::Stroke {
        let c = self.color;
        let (dash, dash_offset) = self.dash.unwrap_or_default();
        paint::Stroke {
            color: paint::Color::Rgb(c.r, c.g, c.b),
            width: self.width,
            cap: self.cap,
            join: self.join,
            miter_limit: self.miter_limit,
            dash,
            dash_offset,
        }
    }
    pub(crate) fn emit<W: std::io::Write>(
        self,
        page: &mut yuba::Page<'_, W>,
        path: &Path,
    ) -> std::io::Result<()> {
        let c = self.color;
        let stroke = self.style();
        if c.a == 255 {
            paint::stroke_path(page.content(), path, &stroke)
        } else {
            page.with_transparency(yuba::Transparency::opacity(f32::from(c.a) / 255.), |page| {
                paint::stroke_path(page.content(), path, &stroke)
            })
        }
    }
}

/// Move the dash array into the geometry used to expand an SVG miter-clip.
pub(in crate::paint) fn clipped_style(
    style: &mut paint::Stroke,
) -> std::io::Result<yuba::geom::Stroke> {
    use yuba::geom::{LineCap, LineJoin, Stroke, StrokeDash};
    let dash = if style.dash.is_empty() {
        None
    } else {
        let mut lengths = std::mem::take(&mut style.dash);
        if lengths.len() % 2 == 1 {
            lengths.extend_from_within(..);
        }
        Some(StrokeDash::new(lengths, style.dash_offset).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid SVG dash pattern")
        })?)
    };
    Ok(Stroke {
        width: style.width,
        miter_limit: style.miter_limit,
        line_cap: match style.cap {
            paint::LineCap::Round => LineCap::Round,
            paint::LineCap::Square => LineCap::Square,
            paint::LineCap::Butt => LineCap::Butt,
        },
        line_join: LineJoin::MiterClip,
        dash,
    })
}
