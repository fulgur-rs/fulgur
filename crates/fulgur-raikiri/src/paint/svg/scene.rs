//! Vector scenes of `raikiri-svg` for PDF output.
//!
//! A scene is plain data in CSS pixels: nested groups of paths, shaped text
//! and decoded pictures. Shapes can go directly into the page stream,
//! so the output keeps vector paths, shadings, clip paths, opacity groups and
//! selectable text instead of pixels.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Weak};

use crate::paint::surface::{PlacedGlyph, Surface, Text, TextGradient, TextStroke, compat_unit};
use crate::paint::transform::matrix as transform;
use fulgur_core::Result;
use krilla::color::rgb;
use krilla::geom::{Path, PathBuilder, Point};
use krilla::image::Image;
use krilla::paint::{
    Fill, FillRule, LineCap, LineJoin, LinearGradient, Paint, RadialGradient, SpreadMethod, Stop,
    Stroke, StrokeDash,
};
use krilla::text::Font;
use raikiri_traits::vector as scene;
use raikiri_traits::{DecodedImage, PaintColor, PaintTransform};
use skrifa::MetadataProvider;
use yuba::geom::{NormalizedF32, Size};

use crate::paint::raster::krilla_image;

/// The tolerance within which two linear transforms count as the same one.
const LINEAR_EPSILON: f32 = 1e-4;

/// Fonts and pictures converted for Krilla, shared by the scenes of one cache
/// so that a face or a picture is converted once there.
#[derive(Default)]
pub(in crate::paint) struct SceneAssets {
    pub(in crate::paint) fonts: crate::paint::PdfFonts,
    /// Converted pictures by the address of their pixels, which the weak
    /// reference keeps unique.
    images: HashMap<usize, Vec<ConvertedImage>>,
}

struct ConvertedImage {
    _pixels: Weak<DecodedImage>,
    smooth: bool,
    image: Image,
}

impl SceneAssets {
    fn font(&mut self, face: &scene::FontFace, axes: &[([u8; 4], f32)]) -> Option<Font> {
        self.fonts
            .resolve(face.data().clone(), face.index(), axes.iter().copied())
    }

    fn image(&mut self, picture: &scene::RasterImage) -> Result<Image> {
        self.pixels(&picture.image, picture.smooth)
    }

    /// The pixels as an image for Krilla, converted once for each way of
    /// smoothing them.
    pub(in crate::paint) fn pixels(
        &mut self,
        pixels: &Arc<DecodedImage>,
        smooth: bool,
    ) -> Result<Image> {
        let key = Arc::as_ptr(pixels) as usize;
        let converted = self.images.entry(key).or_default();
        if let Some(known) = converted.iter().find(|known| known.smooth == smooth) {
            return Ok(known.image.clone());
        }
        let image = krilla_image(pixels, smooth)?;
        converted.push(ConvertedImage {
            _pixels: Arc::downgrade(pixels),
            smooth,
            image: image.clone(),
        });
        Ok(image)
    }

    #[cfg(test)]
    pub(in crate::paint) fn converted_images(&self) -> usize {
        self.images.values().map(Vec::len).sum()
    }
}

/// The variation coordinates that make `face` differ from its default
/// instance. The parser lists every axis of the text's style, such as the
/// weight of a font that has none; leaving those out lets the text share the
/// embedded font of the page's own text instead of embedding an equal copy.
fn instance_coords(
    face: &scene::FontFace,
    variations: &[scene::FontVariation],
) -> Vec<([u8; 4], f32)> {
    if variations.is_empty() {
        return Vec::new();
    }
    let Ok(font) = skrifa::FontRef::from_index(face.bytes(), face.index()) else {
        return Vec::new();
    };
    let axes = font.axes();
    variations
        .iter()
        .filter(|variation| {
            axes.iter().any(|axis| {
                axis.tag().to_be_bytes() == variation.tag && axis.default_value() != variation.value
            })
        })
        .map(|variation| (variation.tag, variation.value))
        .collect()
}

/// Draws `scene` into the current space of `surface`: `(0, 0)` is the top
/// left corner of the scene's viewport box and one unit is one CSS pixel.
pub(in crate::paint) fn paint(
    surface: &mut Surface<'_>,
    scene: &scene::VectorImage,
    assets: &mut SceneAssets,
) -> Result<()> {
    group(surface, &scene.root, assets, PaintTransform::IDENTITY)
}

/// Whether [`paint`] can draw `scene` without distorting it. Krilla strokes
/// text in the space the glyph is drawn in, so a glyph whose transform is not
/// a rotation, a reflection and a uniform scale cannot be stroked there; the
/// caller draws such an image another way.
pub(in crate::paint) fn paintable(scene: &scene::VectorImage) -> bool {
    group_paintable(&scene.root)
}

fn group_paintable(group: &scene::Group) -> bool {
    group.children.iter().all(|node| match node {
        scene::Node::Group(group) => group_paintable(group),
        scene::Node::Text(run) => {
            visible_stroke(&run.stroke).is_none()
                || run
                    .glyphs
                    .iter()
                    .all(|glyph| is_similarity(glyph.transform))
        }
        _ => true,
    })
}

/// Whether `transform` keeps shapes similar: angles stay, and so does the
/// ratio between lengths in every direction.
fn is_similarity(transform: PaintTransform) -> bool {
    let PaintTransform { a, b, c, d, .. } = transform;
    let (x, y) = (a * a + b * b, c * c + d * d);
    (x - y).abs() <= LINEAR_EPSILON * x.max(y) && (a * c + b * d).abs() <= LINEAR_EPSILON * x
}

fn group(
    surface: &mut Surface<'_>,
    group: &scene::Group,
    assets: &mut SceneAssets,
    parent: PaintTransform,
) -> Result<()> {
    if group.opacity <= 0.0 || group.clip.as_deref().is_some_and(clip_covers_nothing) {
        return Ok(());
    }
    let current = parent * group.transform;
    let mut pushed = push_frame(surface, group);
    if group.opacity < 1.0 {
        surface.push_opacity(unit(group.opacity));
        pushed += 1;
    }
    let result = group
        .children
        .iter()
        .try_for_each(|child| node(surface, child, assets, current));
    for _ in 0..pushed {
        surface.pop();
    }
    result
}

fn node(
    surface: &mut Surface<'_>,
    node: &scene::Node,
    assets: &mut SceneAssets,
    current: PaintTransform,
) -> Result<()> {
    match node {
        scene::Node::Group(inner) => group(surface, inner, assets, current)?,
        scene::Node::Path(shape) => path(surface, shape, current)?,
        scene::Node::Text(run) => text(surface, run, assets),
        scene::Node::Image(picture) => {
            let (width, height) = (picture.image.width as f32, picture.image.height as f32);
            if let Some(size) = Size::from_wh(width, height)
                && !surface.capture_raster(&picture.image, size, None, picture.smooth)
            {
                surface.draw_image(assets.image(picture)?, size);
            }
        }
        _ => {}
    }
    Ok(())
}

// SVG 2 §14.2.3.2 leaves the surface untouched for coincident circles.
// Discard only this pass. A separate fill or stroke can still be visible.
fn coincident(paint: &scene::Paint) -> bool {
    matches!(paint, scene::Paint::RadialGradient(g)
        if g.focal == g.center && g.focal_radius == g.radius)
}

fn visible_fill(fill: &Option<scene::Fill>) -> Option<&scene::Fill> {
    fill.as_ref().filter(|f| !coincident(&f.paint))
}

fn visible_stroke(stroke: &Option<scene::Stroke>) -> Option<&scene::Stroke> {
    stroke
        .as_ref()
        .filter(|s| s.width > 0. && !coincident(&s.paint))
}

fn solid(paint: &scene::Paint, opacity: f32) -> Option<crate::paint::CssColor> {
    let scene::Paint::Color(c) = paint else {
        return None;
    };
    Some(crate::paint::CssColor {
        r: byte(c.red),
        g: byte(c.green),
        b: byte(c.blue),
        a: byte(c.alpha * opacity),
    })
}

fn gradient_layer(
    paint: &scene::Paint,
    opacity: f32,
    rule: yuba::paint::FillRule,
    line: Option<crate::paint::surface::Line>,
    path: Arc<yuba::geom::Path>,
) -> Option<crate::paint::gradient::Layer> {
    Some(crate::paint::gradient::Layer::for_path(
        resolve_gradient(paint, opacity, PaintTransform::IDENTITY)?,
        crate::paint::surface::Area::Outline(path, rule),
        line,
    ))
}

fn resolve_gradient(
    paint: &scene::Paint,
    opacity: f32,
    to_space: PaintTransform,
) -> Option<crate::paint::gradient::Resolved> {
    use yuba::Gradient;
    let (shape, t, method, stops) = match paint {
        scene::Paint::LinearGradient(g) => (
            Gradient::Linear([g.start.0, g.start.1, g.end.0, g.end.1]),
            g.transform,
            g.spread,
            &g.stops,
        ),
        scene::Paint::RadialGradient(g) => (
            Gradient::Radial([
                g.focal.0,
                g.focal.1,
                g.focal_radius,
                g.center.0,
                g.center.1,
                g.radius,
            ]),
            g.transform,
            g.spread,
            &g.stops,
        ),
        _ => return None,
    };
    crate::paint::gradient::Resolved::for_svg(
        shape,
        transform(to_space * t),
        match method {
            scene::SpreadMethod::Reflect => yuba::GradientSpread::Reflect,
            scene::SpreadMethod::Repeat => yuba::GradientSpread::Repeat,
            _ => yuba::GradientSpread::Pad,
        },
        stops.iter().map(|s| {
            let c = s.color;
            (
                unit(s.offset),
                crate::paint::CssColor {
                    r: byte(c.red),
                    g: byte(c.green),
                    b: byte(c.blue),
                    a: byte(c.alpha * opacity),
                },
            )
        }),
    )
}

fn line_style(
    s: &scene::Stroke,
    color: crate::paint::CssColor,
) -> Option<crate::paint::surface::Line> {
    use crate::paint::surface::Line;
    use yuba::paint::{LineCap, LineJoin};
    let dash = match &s.dash {
        Some(d) => {
            let mut offset = d.offset;
            if offset < 0. {
                let period =
                    d.array.iter().sum::<f32>() * if d.array.len() % 2 == 1 { 2. } else { 1. };
                if period <= 0. || !period.is_finite() {
                    return None;
                }
                offset = offset.rem_euclid(period);
            }
            Some((d.array.clone(), offset))
        }
        None => None,
    };
    Some(Line {
        color,
        width: s.width,
        cap: match s.cap {
            scene::LineCap::Round => LineCap::Round,
            scene::LineCap::Square => LineCap::Square,
            _ => LineCap::Butt,
        },
        join: match s.join {
            scene::LineJoin::Round => LineJoin::Round,
            scene::LineJoin::Bevel => LineJoin::Bevel,
            _ => LineJoin::Miter,
        },
        miter_limit: s.miter_limit,
        dash,
    })
}

enum Pass {
    Fill(yuba::paint::FillRule, crate::paint::CssColor),
    Stroke(crate::paint::surface::Line),
    Gradient(Box<crate::paint::gradient::Layer>),
}

impl Pass {
    fn record(self, surface: &mut Surface<'_>, path: &Arc<yuba::geom::Path>) {
        match self {
            Self::Fill(rule, c) => surface.fill_path(path.clone(), rule, c),
            Self::Stroke(line) => surface.stroke(path.clone(), line),
            Self::Gradient(layer) => surface.capture_gradient(layer),
        }
    }
}

fn native_path(
    surface: &mut Surface<'_>,
    shape: &scene::Path,
    fill: Option<&scene::Fill>,
    stroke: Option<&scene::Stroke>,
) -> Option<()> {
    let path = native_outline(&shape.segments, PaintTransform::IDENTITY)?;
    // The common solid, single-pass cases do not need shared ownership.
    if let (Some(f), None) = (fill, stroke)
        && let Some(color) = solid(&f.paint, f.opacity)
    {
        surface.fill_path(path, native_rule(Some(f.rule)), color);
        return Some(());
    }
    if let (None, Some(s)) = (fill, stroke)
        && let Some(color) = solid(&s.paint, s.opacity)
    {
        surface.stroke(path, line_style(s, color)?);
        return Some(());
    }
    let path = Arc::new(path);
    // Resolve both paints before recording either so replay cannot
    // duplicate one pass of a partially supported shape.
    let fill = match fill {
        Some(f) => {
            let rule = native_rule(Some(f.rule));
            Some(match solid(&f.paint, f.opacity) {
                Some(color) => Pass::Fill(rule, color),
                None => Pass::Gradient(Box::new(gradient_layer(
                    &f.paint,
                    f.opacity,
                    rule,
                    None,
                    path.clone(),
                )?)),
            })
        }
        None => None,
    };
    let stroke = match stroke {
        Some(s) => Some(match solid(&s.paint, s.opacity) {
            Some(color) => Pass::Stroke(line_style(s, color)?),
            None => {
                let line = line_style(
                    s,
                    crate::paint::CssColor {
                        r: 0,
                        g: 0,
                        b: 0,
                        a: 255,
                    },
                )?;
                Pass::Gradient(Box::new(gradient_layer(
                    &s.paint,
                    s.opacity,
                    Default::default(),
                    Some(line),
                    path.clone(),
                )?))
            }
        }),
        None => None,
    };
    let passes = if shape.paint_order == scene::PaintOrder::StrokeThenFill {
        [stroke, fill]
    } else {
        [fill, stroke]
    };
    for pass in passes.into_iter().flatten() {
        pass.record(surface, &path);
    }
    Some(())
}

fn path(surface: &mut Surface<'_>, shape: &scene::Path, current: PaintTransform) -> Result<()> {
    let fill = visible_fill(&shape.fill);
    let stroke = visible_stroke(&shape.stroke);
    if let Some(line) = stroke.filter(|s| s.join == scene::LineJoin::MiterClip) {
        // PDF miter joins bevel the entire tip above the limit. Fill a
        // clipped outline instead, retaining the original gradient space.
        let Some(path) = native_outline(&shape.segments, PaintTransform::IDENTITY) else {
            return Ok(());
        };
        let outline = clipped_outline(&path, line, current)?;
        let fill = fill.map(|f| (path, &f.paint, f.opacity, native_rule(Some(f.rule))));
        let stroke = Some((
            outline,
            &line.paint,
            line.opacity,
            yuba::paint::FillRule::NonZero,
        ));
        let passes = if shape.paint_order == scene::PaintOrder::StrokeThenFill {
            [stroke, fill]
        } else {
            [fill, stroke]
        };
        for (outline, paint, opacity, rule) in passes.into_iter().flatten() {
            if let Some(color) = solid(paint, opacity) {
                surface.fill_path(outline, rule, color);
            } else {
                let layer = gradient_layer(paint, opacity, rule, None, Arc::new(outline))
                    .ok_or_else(|| {
                        fulgur_core::Error::PdfGeneration("invalid SVG gradient".into())
                    })?;
                surface.capture_gradient(Box::new(layer));
            }
        }
    } else {
        paint_path(surface, shape, fill, stroke);
    }
    Ok(())
}

fn clipped_outline(
    path: &yuba::geom::Path,
    line: &scene::Stroke,
    current: PaintTransform,
) -> Result<yuba::geom::Path> {
    use yuba::geom::{LineCap, LineJoin, Stroke, StrokeDash};
    let dash =
        if let Some(d) = &line.dash {
            let mut lengths = d.array.clone();
            if lengths.len() % 2 == 1 {
                lengths.extend_from_within(..);
            }
            Some(StrokeDash::new(lengths, d.offset).ok_or_else(|| {
                fulgur_core::Error::PdfGeneration("invalid SVG dash pattern".into())
            })?)
        } else {
            None
        };
    let style = Stroke {
        width: line.width,
        miter_limit: line.miter_limit,
        line_cap: match line.cap {
            scene::LineCap::Round => LineCap::Round,
            scene::LineCap::Square => LineCap::Square,
            _ => LineCap::Butt,
        },
        line_join: LineJoin::MiterClip,
        dash,
    };
    Ok(yuba::geom::stroke_outline(
        path,
        &style,
        transform(current),
    )?)
}

fn paint_path(
    surface: &mut Surface<'_>,
    shape: &scene::Path,
    fill: Option<&scene::Fill>,
    stroke: Option<&scene::Stroke>,
) {
    if (fill.is_none() && stroke.is_none())
        || (surface.recording() && native_path(surface, shape, fill, stroke).is_some())
    {
        return;
    }
    let Some(outline) = outline(&shape.segments, PaintTransform::IDENTITY) else {
        return;
    };
    let fill = fill.map(|fill| krilla_fill(fill, PaintTransform::IDENTITY));
    let stroke = stroke.and_then(|stroke| krilla_stroke(stroke, PaintTransform::IDENTITY, 1.0));
    match (fill, stroke) {
        (Some(fill), Some(stroke)) if shape.paint_order == scene::PaintOrder::StrokeThenFill => {
            // Other painters leave their fill set, which the stroke pass would
            // paint under the SVG's own fill.
            surface.set_fill(None);
            surface.set_stroke(Some(stroke));
            surface.draw_path(&outline);
            surface.set_stroke(None);
            surface.set_fill(Some(fill));
            surface.draw_path(&outline);
            surface.set_fill(None);
        }
        (None, None) => {}
        (fill, stroke) => {
            surface.set_fill(fill);
            surface.set_stroke(stroke);
            surface.draw_path(&outline);
            surface.set_fill(None);
            surface.set_stroke(None);
        }
    }
}

/// Pushes the transform and the clip of `group` and returns how many pushes
/// were made.
fn push_frame(surface: &mut Surface<'_>, group: &scene::Group) -> usize {
    let mut pushed = 0;
    if group.transform != PaintTransform::IDENTITY {
        surface.push_transform(&transform(group.transform));
        pushed += 1;
    }
    if let Some(clip) = group.clip.as_deref() {
        pushed += push_clip(surface, clip);
    }
    pushed
}

/// A Krilla path along `segments` with `to_space` applied to every point.
fn outline(segments: &[scene::PathSegment], to_space: PaintTransform) -> Option<Path> {
    let mut builder = PathBuilder::new();
    append(&mut builder, segments, to_space)?;
    builder.finish()
}

fn native_outline(
    segments: &[scene::PathSegment],
    to_space: PaintTransform,
) -> Option<yuba::geom::Path> {
    let mut builder = yuba::geom::PathBuilder::new();
    append(&mut builder, segments, to_space)?;
    builder.finish()
}

fn native_rule(rule: Option<scene::FillRule>) -> yuba::paint::FillRule {
    match rule {
        Some(scene::FillRule::EvenOdd) => yuba::paint::FillRule::EvenOdd,
        _ => yuba::paint::FillRule::NonZero,
    }
}

fn append(
    builder: &mut impl crate::paint::text_clip::PathSink,
    segments: &[scene::PathSegment],
    to_space: PaintTransform,
) -> Option<()> {
    let at = |point: (f32, f32)| to_space.apply(point);
    for segment in segments {
        match *segment {
            scene::PathSegment::MoveTo(point) => {
                let (x, y) = at(point);
                builder.move_to(x, y);
            }
            scene::PathSegment::LineTo(point) => {
                let (x, y) = at(point);
                builder.line_to(x, y);
            }
            scene::PathSegment::QuadTo { control, to } => {
                let ((x1, y1), (x, y)) = (at(control), at(to));
                builder.quad_to(x1, y1, x, y);
            }
            scene::PathSegment::CubicTo {
                control1,
                control2,
                to,
            } => {
                let ((x1, y1), (x2, y2), (x, y)) = (at(control1), at(control2), at(to));
                builder.cubic_to(x1, y1, x2, y2, x, y);
            }
            scene::PathSegment::Close => builder.close(),
            _ => return None,
        }
    }
    Some(())
}

// Clips

/// Whether nothing can be drawn through `clip`: a link of its chain has no
/// shape that makes a path.
fn clip_covers_nothing(clip: &scene::ClipPath) -> bool {
    let mut link = Some(clip);
    while let Some(current) = link {
        if !has_shape(&current.root) {
            return true;
        }
        link = current.clip.as_deref();
    }
    false
}

fn has_shape(group: &scene::Group) -> bool {
    group.children.iter().any(|node| match node {
        scene::Node::Path(shape) => {
            native_outline(&shape.segments, PaintTransform::IDENTITY).is_some()
        }
        scene::Node::Group(inner) => has_shape(inner),
        _ => false,
    })
}

/// Intersects the drawing area with every link of `clip`'s chain and returns
/// how many pushes were made. Each link's area is a union of shapes: a single
/// shape is a clip path, several are a mask.
fn push_clip(surface: &mut Surface<'_>, clip: &scene::ClipPath) -> usize {
    let mut pushed = 0;
    let mut link = Some(clip);
    while let Some(current) = link {
        let single =
            single_shape(&current.root, current.transform).and_then(|(to_space, shape)| {
                Some((native_outline(&shape.segments, to_space)?, shape))
            });
        if let Some((area, shape)) = single {
            let rule = native_rule(shape.fill.as_ref().map(|fill| fill.rule));
            surface.clip(area, rule);
        } else {
            push_mask(surface, current);
        }
        pushed += 1;
        link = current.clip.as_deref();
    }
    pushed
}

/// The only shape below `group` and the transform from its space to the
/// space `to_space` maps to, when there is exactly one and nothing else
/// limits or hides it.
fn single_shape(
    group: &scene::Group,
    to_space: PaintTransform,
) -> Option<(PaintTransform, &scene::Path)> {
    if group.clip.is_some() {
        return None;
    }
    let to_space = to_space * group.transform;
    match group.children.as_slice() {
        [scene::Node::Path(shape)] => Some((to_space, shape)),
        [scene::Node::Group(inner)] => single_shape(inner, to_space),
        _ => None,
    }
}

fn push_mask(surface: &mut Surface<'_>, clip: &scene::ClipPath) {
    surface.push_clip_mask(|inner| {
        let moved = clip.transform != PaintTransform::IDENTITY;
        if moved {
            inner.push_transform(&transform(clip.transform));
        }
        clip_group(inner, &clip.root);
        if moved {
            inner.pop();
        }
    });
}

/// Draws the area of the shapes below `group` in black, opaque and without
/// strokes, into the mask of a clip. Opacity, text and pictures do not
/// change an area, so they do not count.
fn clip_group(surface: &mut Surface<'_>, group: &scene::Group) {
    if group.clip.as_deref().is_some_and(clip_covers_nothing) {
        return;
    }
    let pushed = push_frame(surface, group);
    for child in &group.children {
        match child {
            scene::Node::Group(inner) => clip_group(surface, inner),
            scene::Node::Path(shape) => clip_path(surface, shape),
            _ => {}
        }
    }
    for _ in 0..pushed {
        surface.pop();
    }
}

fn clip_path(surface: &mut Surface<'_>, shape: &scene::Path) {
    if let Some(path) = native_outline(&shape.segments, PaintTransform::IDENTITY) {
        surface.fill_path(
            path,
            native_rule(shape.fill.as_ref().map(|fill| fill.rule)),
            crate::paint::CssColor {
                r: 0,
                g: 0,
                b: 0,
                a: 255,
            },
        );
    }
}

// Text

fn text(surface: &mut Surface<'_>, run: &scene::TextRun, assets: &mut SceneAssets) {
    if run.glyphs.is_empty()
        || run.font_size.is_nan()
        || run.font_size <= 0.0
        || (visible_fill(&run.fill).is_none() && visible_stroke(&run.stroke).is_none())
    {
        return;
    }
    let mut start = 0;
    while start < run.glyphs.len() {
        let first = &run.glyphs[start];
        use skrifa::raw::TableProvider;
        let Some(units) = skrifa::FontRef::from_index(first.font.bytes(), first.font.index())
            .ok()
            .and_then(|face| face.head().ok().map(|h| h.units_per_em()))
        else {
            start += 1;
            continue;
        };
        // Strip the scale already supplied by the PDF font size.
        let scale = f32::from(units) / run.font_size;
        let linear = linear_part(first.transform, scale);
        let mut end = start + 1;
        while end < run.glyphs.len()
            && run.glyphs[end].font.is_same_face(&first.font)
            && same_linear(linear_part(run.glyphs[end].transform, scale), linear)
        {
            end += 1;
        }
        text_batch(surface, run, &run.glyphs[start..end], assets, linear);
        start = end;
    }
}

/// The `(a, b, c, d)` of a glyph's transform followed by the scale from the
/// font size to Krilla's design units.
fn linear_part(transform: PaintTransform, scale: f32) -> [f32; 4] {
    [transform.a, transform.b, transform.c, transform.d].map(|value| value * scale)
}

fn same_linear(left: [f32; 4], right: [f32; 4]) -> bool {
    left.iter()
        .zip(right)
        .all(|(left, right)| (left - right).abs() <= LINEAR_EPSILON * (1.0 + right.abs()))
}

struct TextStyle {
    color: crate::paint::CssColor,
    gradient: Option<Box<TextGradient>>,
    stroke: Option<Box<TextStroke>>,
}

/// Cover every glyph origin with the face bounds. Only gradient runs need
/// this rectangle for soft masks and repeat extents.
fn text_bounds(
    glyphs: &[scene::Glyph],
    inverse: PaintTransform,
    size: f32,
    pad: f32,
) -> Option<yuba::geom::Rect> {
    use skrifa::raw::TableProvider;
    let face = &glyphs[0].font;
    let head = skrifa::FontRef::from_index(face.bytes(), face.index())
        .ok()?
        .head()
        .ok()?;
    let scale = size / f32::from(head.units_per_em());
    let mut x0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    let mut y0 = x0;
    let mut y1 = x1;
    for g in glyphs {
        let (x, y) = inverse.apply((g.transform.e, g.transform.f));
        x0 = x0.min(x);
        x1 = x1.max(x);
        y0 = y0.min(y);
        y1 = y1.max(y);
    }
    yuba::geom::Rect::from_ltrb(
        x0 + scale * f32::from(head.x_min()) - pad,
        y0 - scale * f32::from(head.y_max()) - pad,
        x1 + scale * f32::from(head.x_max()) + pad,
        y1 - scale * f32::from(head.y_min()) + pad,
    )
}

fn text_style(
    run: &scene::TextRun,
    glyphs: &[scene::Glyph],
    inverse: PaintTransform,
    width_scale: f32,
) -> Option<TextStyle> {
    let opaque = crate::paint::CssColor {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };
    let mut style = TextStyle {
        color: opaque,
        gradient: None,
        stroke: None,
    };
    let stroke = visible_stroke(&run.stroke);
    let mut bounds = None;
    let mut gradient = |paint: &scene::Paint, opacity: f32| {
        let paint = resolve_gradient(paint, opacity, inverse)?;
        let pad = stroke.map_or(0., |s| s.width * width_scale * s.miter_limit.max(2.) * 0.5);
        let bounds =
            *bounds.get_or_insert_with(|| text_bounds(glyphs, inverse, run.font_size, pad));
        Some(Box::new(TextGradient {
            paint,
            bounds: bounds?,
        }))
    };
    let fill = visible_fill(&run.fill);
    if let Some(f) = fill {
        if let Some(c) = solid(&f.paint, f.opacity) {
            style.color = c;
        } else {
            style.gradient = Some(gradient(&f.paint, f.opacity)?);
        }
    } else if stroke.is_none() {
        return None;
    }
    if let Some(s) = stroke {
        let color = solid(&s.paint, s.opacity);
        let mut line = line_style(s, color.unwrap_or(opaque))?;
        line.width *= width_scale;
        if let Some((array, offset)) = &mut line.dash {
            for length in array {
                *length *= width_scale;
            }
            *offset *= width_scale;
        }
        style.stroke = Some(Box::new(TextStroke {
            line,
            fill: fill.is_some(),
            first: fill.is_some() && run.paint_order == scene::PaintOrder::StrokeThenFill,
            gradient: if color.is_none() {
                Some(gradient(&s.paint, s.opacity)?)
            } else {
                None
            },
        }));
    }
    Some(style)
}

/// Draws glyphs of one face that share their linear transform as one text
/// run in the space of that transform, where they sit on a straight line.
fn text_batch(
    surface: &mut Surface<'_>,
    run: &scene::TextRun,
    glyphs: &[scene::Glyph],
    assets: &mut SceneAssets,
    [a, b, c, d]: [f32; 4],
) {
    let linear = PaintTransform::new(a, b, c, d, 0.0, 0.0);
    // A transform that cannot be inverted collapses the glyphs to a line.
    let Some(inverse) = invert(linear) else {
        return;
    };
    let size = run.font_size;
    let origin = |glyph: &scene::Glyph| inverse.apply((glyph.transform.e, glyph.transform.f));
    let start = origin(&glyphs[0]);
    let mut current = start;
    let mut text = String::new();
    let mut previous: Option<Range<usize>> = None;
    let mut positioned = Vec::with_capacity(glyphs.len());
    for (index, glyph) in glyphs.iter().enumerate() {
        // A glyph that spells nothing belongs to the cluster before it.
        let range = if glyph.text.is_empty() {
            previous.clone().unwrap_or(text.len()..text.len())
        } else {
            let start = text.len();
            text.push_str(&glyph.text);
            start..text.len()
        };
        previous = Some(range.clone());
        let next = glyphs.get(index + 1).map(origin).unwrap_or(current);
        positioned.push(PlacedGlyph {
            id: glyph.id,
            text_range: range,
            x_advance: (next.0 - current.0) / size,
            x_offset: 0.,
            y_offset: -(current.1 - start.1) / size,
        });
        current = next;
    }
    let face = &glyphs[0].font;
    let mut axes = instance_coords(face, &run.variations);
    let moved = linear != PaintTransform::IDENTITY;
    let width_scale = 1.0 / (a * d - b * c).abs().sqrt();
    if surface.recording()
        && let Some(TextStyle {
            color,
            stroke,
            gradient,
        }) = text_style(run, glyphs, inverse, width_scale)
    {
        if moved {
            surface.push_transform(&transform(linear));
        }
        let remaining = surface.capture_placed(Text {
            stroke,
            gradient,
            data: face.data().clone(),
            index: face.index(),
            axes,
            start,
            size,
            color,
            text,
            outlined: false,
            glyphs: positioned,
        });
        if moved {
            surface.pop();
        }
        let Some(remaining) = remaining else {
            return;
        };
        text = remaining.text;
        positioned = remaining.glyphs;
        axes = remaining.axes;
    } else {
        let Some(info) =
            surface.check_placement(face.data(), face.index(), start, size, &text, &positioned)
        else {
            return;
        };
        if info.colr == Some(1) {
            let color = visible_fill(&run.fill)
                .and_then(|f| solid(&f.paint, f.opacity))
                .or_else(|| visible_stroke(&run.stroke).and_then(|s| solid(&s.paint, s.opacity)))
                .unwrap_or(crate::paint::CssColor::BLACK);
            if let Err(error) =
                assets
                    .fonts
                    .check_colr(face.data(), face.index(), &axes, &positioned, color)
                && error.kind() != std::io::ErrorKind::Unsupported
            {
                surface
                    .replay_error
                    .get_or_insert_with(|| fulgur_core::Error::PdfGeneration(error.to_string()));
                return;
            }
        }
    }
    if let Err(err) = assets
        .fonts
        .check_replay_clips(face.data(), face.index(), &positioned)
    {
        surface
            .replay_error
            .get_or_insert_with(|| fulgur_core::Error::PdfGeneration(err.to_string()));
        return;
    }
    let Some(font) = assets.font(face, &axes) else {
        return;
    };
    // Paints and widths are in the space of the run, and Krilla draws in the
    // space of the glyphs.
    let fill = visible_fill(&run.fill).map(|fill| krilla_fill(fill, inverse));
    let stroke =
        visible_stroke(&run.stroke).and_then(|stroke| krilla_stroke(stroke, inverse, width_scale));
    if moved {
        surface.push_transform(&transform(linear));
    }
    let start = Point::from_xy(start.0, start.1);
    match (fill, stroke) {
        (Some(fill), Some(stroke)) if run.paint_order == scene::PaintOrder::StrokeThenFill => {
            // Only the fill is text, so the characters are not there twice.
            surface.set_fill(None);
            surface.set_stroke(Some(stroke));
            surface.draw_glyphs(start, &positioned, font.clone(), &text, size, true);
            surface.set_stroke(None);
            surface.set_fill(Some(fill));
            surface.draw_glyphs(start, &positioned, font.clone(), &text, size, false);
            surface.set_fill(None);
        }
        (fill, stroke) => {
            surface.set_fill(fill);
            surface.set_stroke(stroke);
            surface.draw_glyphs(start, &positioned, font.clone(), &text, size, false);
            surface.set_fill(None);
            surface.set_stroke(None);
        }
    }
    if moved {
        surface.pop();
    }
}

fn invert(transform: PaintTransform) -> Option<PaintTransform> {
    let PaintTransform {
        a, b, c, d, e, f, ..
    } = transform;
    let det = a * d - b * c;
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let (a, b, c, d) = (d / det, -b / det, -c / det, a / det);
    Some(PaintTransform::new(
        a,
        b,
        c,
        d,
        -(a * e + c * f),
        -(b * e + d * f),
    ))
}

// Paints

fn unit(value: f32) -> NormalizedF32 {
    NormalizedF32::new(value.clamp(0.0, 1.0)).unwrap_or(NormalizedF32::ONE)
}

fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn color(value: PaintColor) -> rgb::Color {
    rgb::Color::new(byte(value.red), byte(value.green), byte(value.blue))
}

fn fill_rule(rule: Option<scene::FillRule>) -> FillRule {
    match rule {
        Some(scene::FillRule::EvenOdd) => FillRule::EvenOdd,
        _ => FillRule::NonZero,
    }
}

fn stops(stops: &[scene::GradientStop]) -> Vec<Stop> {
    stops
        .iter()
        .map(|stop| Stop {
            offset: compat_unit(unit(stop.offset)),
            color: color(stop.color).into(),
            opacity: compat_unit(unit(stop.color.alpha)),
        })
        .collect()
}

fn spread(method: scene::SpreadMethod) -> SpreadMethod {
    match method {
        scene::SpreadMethod::Reflect => SpreadMethod::Reflect,
        scene::SpreadMethod::Repeat => SpreadMethod::Repeat,
        _ => SpreadMethod::Pad,
    }
}

/// The Krilla paint for `paint` and the opacity its own alpha adds. `to_space`
/// maps the space the paint is given in to the space it is used in.
fn krilla_paint(paint: &scene::Paint, to_space: PaintTransform) -> (Paint, f32) {
    match paint {
        scene::Paint::Color(value) => (color(*value).into(), value.alpha),
        scene::Paint::LinearGradient(gradient) => (
            LinearGradient {
                x1: gradient.start.0,
                y1: gradient.start.1,
                x2: gradient.end.0,
                y2: gradient.end.1,
                transform: crate::paint::surface::compat_transform(transform(
                    to_space * gradient.transform,
                )),
                spread_method: spread(gradient.spread),
                stops: stops(&gradient.stops),
                anti_alias: false,
            }
            .into(),
            1.0,
        ),
        scene::Paint::RadialGradient(gradient) => (
            RadialGradient {
                fx: gradient.focal.0,
                fy: gradient.focal.1,
                fr: gradient.focal_radius,
                cx: gradient.center.0,
                cy: gradient.center.1,
                cr: gradient.radius,
                transform: crate::paint::surface::compat_transform(transform(
                    to_space * gradient.transform,
                )),
                spread_method: spread(gradient.spread),
                stops: stops(&gradient.stops),
                anti_alias: false,
            }
            .into(),
            1.0,
        ),
        _ => (rgb::Color::black().into(), 0.0),
    }
}

fn krilla_fill(fill: &scene::Fill, to_space: PaintTransform) -> Fill {
    let (paint, alpha) = krilla_paint(&fill.paint, to_space);
    Fill {
        paint,
        opacity: compat_unit(unit(fill.opacity * alpha)),
        rule: fill_rule(Some(fill.rule)),
    }
}

/// A Krilla stroke for `stroke`. Lengths of the stroke are multiplied by
/// `length_scale`, for a stroke drawn in a space that scales the path's own.
/// `None` when the stroke has no width to draw.
fn krilla_stroke(
    stroke: &scene::Stroke,
    to_space: PaintTransform,
    length_scale: f32,
) -> Option<Stroke> {
    let width = stroke.width * length_scale;
    if width.is_nan() || width <= 0.0 {
        return None;
    }
    let (paint, alpha) = krilla_paint(&stroke.paint, to_space);
    Some(Stroke {
        paint,
        width,
        miter_limit: stroke.miter_limit,
        line_cap: match stroke.cap {
            scene::LineCap::Round => LineCap::Round,
            scene::LineCap::Square => LineCap::Square,
            _ => LineCap::Butt,
        },
        line_join: match stroke.join {
            scene::LineJoin::Round => LineJoin::Round,
            scene::LineJoin::Bevel => LineJoin::Bevel,
            // PDF has no clipped miter.
            _ => LineJoin::Miter,
        },
        opacity: compat_unit(unit(stroke.opacity * alpha)),
        dash: stroke.dash.as_ref().map(|dash| StrokeDash {
            array: dash.array.iter().map(|len| len * length_scale).collect(),
            offset: dash.offset * length_scale,
        }),
    })
}

#[cfg(test)]
mod tests;
