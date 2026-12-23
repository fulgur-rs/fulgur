//! Vector geometry for backgrounds, borders, shadows and text decorations.
use super::{Op, Surface};
use crate::paint::CssColor;
#[cfg(feature = "legacy")]
use crate::paint::fill;
use std::sync::Arc;
#[cfg(feature = "legacy")]
use yuba::geom::PathSegment;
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
    #[cfg(feature = "legacy")]
    pub(in crate::paint) fn compatibility(
        &self,
    ) -> Option<(krilla::geom::Path, krilla::paint::FillRule)> {
        Some(match self {
            Self::Box(shape) => (compat_box(*shape)?, krilla::paint::FillRule::NonZero),
            Self::Outline(path, rule) => (compat_path(path), compat_rule(*rule)),
        })
    }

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
                paint::fill_path(page.content(), path, fill);
                paint::stroke_path(page.content(), path, &stroke)
            },
        )
    }
}

impl Surface<'_> {
    pub(in crate::paint) fn fill_and_stroke(&mut self, path: Path, style: SolidPath) {
        if let Some(ops) = self.ops() {
            ops.push(Op::FillStroke(path, style));
        } else {
            #[cfg(feature = "legacy")]
            {
                let surface = self.compatibility();
                let [a, b] = style.alpha.map(super::compat_unit);
                surface.set_fill(Some(krilla::paint::Fill {
                    rule: compat_rule(style.rule),
                    opacity: a,
                    ..fill(style.color)
                }));
                let outline = compat_path(&path);
                if a.get() != 1. || b.get() != 1. {
                    surface.set_stroke(None);
                    surface.draw_path(&outline);
                    surface.set_fill(None);
                }
                let paint = fill(style.line.color).paint;
                surface.set_stroke(Some(style.line.compatibility(paint, b)));
                surface.draw_path(&outline);
                surface.set_stroke(None);
                surface.set_fill(None);
            }
        }
    }

    pub(in crate::paint) fn fill_path(
        &mut self,
        path: impl Into<RecordedPath>,
        rule: FillRule,
        color: CssColor,
    ) {
        let path = path.into();
        if let Some(ops) = self.ops() {
            ops.push(Op::FilledPath(path, rule, color));
        } else {
            #[cfg(feature = "legacy")]
            replay_fill(self.compatibility(), path.as_ref(), rule, color);
        }
    }

    pub(in crate::paint) fn clip(&mut self, path: impl Into<RecordedPath>, rule: FillRule) {
        let path = path.into();
        if let Some(ops) = self.ops() {
            ops.push(Op::PathClip(path, rule));
        } else {
            #[cfg(feature = "legacy")]
            replay_clip(self.compatibility(), path.as_ref(), rule);
        }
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
        if let Some(ops) = self.ops() {
            ops.push(Op::Stroke(path, line));
        } else {
            #[cfg(feature = "legacy")]
            line.replay(self.compatibility(), path.as_ref());
        }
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

    #[cfg(feature = "legacy")]
    pub(super) fn replay(self, surface: &mut krilla::surface::Surface<'_>, path: &Path) {
        let color = fill(self.color);
        self.replay_with(surface, &compat_path(path), color.paint, color.opacity);
    }

    #[cfg(feature = "legacy")]
    pub(in crate::paint) fn replay_with(
        self,
        surface: &mut krilla::surface::Surface<'_>,
        path: &krilla::geom::Path,
        paint: krilla::paint::Paint,
        opacity: krilla::num::NormalizedF32,
    ) {
        surface.set_fill(None);
        surface.set_stroke(Some(self.compatibility(paint, opacity)));
        surface.draw_path(path);
        surface.set_stroke(None);
    }

    #[cfg(feature = "legacy")]
    pub(super) fn compatibility(
        self,
        paint: krilla::paint::Paint,
        opacity: krilla::num::NormalizedF32,
    ) -> krilla::paint::Stroke {
        use krilla::paint::{LineCap, Stroke, StrokeDash};
        Stroke {
            paint,
            opacity,
            width: self.width,
            line_cap: match self.cap {
                paint::LineCap::Butt => LineCap::Butt,
                paint::LineCap::Round => LineCap::Round,
                paint::LineCap::Square => LineCap::Square,
            },
            line_join: match self.join {
                paint::LineJoin::Miter => krilla::paint::LineJoin::Miter,
                paint::LineJoin::Round => krilla::paint::LineJoin::Round,
                paint::LineJoin::Bevel => krilla::paint::LineJoin::Bevel,
            },
            miter_limit: self.miter_limit,
            dash: self
                .dash
                .map(|(array, offset)| StrokeDash { array, offset }),
        }
    }
}

#[cfg(feature = "legacy")]
pub(super) fn replay_clip(surface: &mut krilla::surface::Surface<'_>, path: &Path, rule: FillRule) {
    surface.push_clip_path(&compat_path(path), &compat_rule(rule));
}

#[cfg(feature = "legacy")]
pub(super) fn replay_fill(
    surface: &mut krilla::surface::Surface<'_>,
    path: &Path,
    rule: FillRule,
    color: CssColor,
) {
    surface.set_fill(Some(krilla::paint::Fill {
        rule: compat_rule(rule),
        ..fill(color)
    }));
    surface.draw_path(&compat_path(path));
}

#[cfg(feature = "legacy")]
fn compat_rule(rule: FillRule) -> krilla::paint::FillRule {
    match rule {
        FillRule::NonZero => krilla::paint::FillRule::NonZero,
        FillRule::EvenOdd => krilla::paint::FillRule::EvenOdd,
    }
}

// Straight tiles and image slices need no intermediate path.
#[cfg(feature = "legacy")]
pub(in crate::paint) fn compat_box(shape: crate::paint::RoundedRect) -> Option<krilla::geom::Path> {
    if shape.is_empty() {
        return None;
    }
    if shape.is_rounded() {
        return Some(compat_path(&shape.path()?));
    }
    let mut b = krilla::geom::PathBuilder::new();
    b.push_rect(krilla::geom::Rect::from_xywh(
        shape.x,
        shape.y,
        shape.width,
        shape.height,
    )?);
    b.finish()
}

#[cfg(feature = "legacy")]
pub(super) fn replay_box_clip(
    surface: &mut krilla::surface::Surface<'_>,
    clip: crate::paint::clip::Clip,
) {
    // An empty clip must hide all subsequent marks until the matching pop.
    let path = compat_box(clip.shape).unwrap_or_else(|| {
        let mut b = krilla::geom::PathBuilder::new();
        b.move_to(0., 0.);
        b.line_to(0., 0.);
        b.close();
        b.finish().expect("constant empty clip")
    });
    surface.push_clip_path(&path, &krilla::paint::FillRule::NonZero);
}

// Both builders use tiny-skia-path. Only convert on the compatibility path.
#[cfg(feature = "legacy")]
pub(in crate::paint) fn compat_path(path: &Path) -> krilla::geom::Path {
    let mut b = krilla::geom::PathBuilder::new();
    for segment in path.segments() {
        match segment {
            PathSegment::MoveTo(p) => b.move_to(p.x, p.y),
            PathSegment::LineTo(p) => b.line_to(p.x, p.y),
            PathSegment::QuadTo(q, p) => b.quad_to(q.x, q.y, p.x, p.y),
            PathSegment::CubicTo(a, b2, p) => b.cubic_to(a.x, a.y, b2.x, b2.y, p.x, p.y),
            PathSegment::Close => b.close(),
        }
    }
    b.finish().expect("copy of a finished path")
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
