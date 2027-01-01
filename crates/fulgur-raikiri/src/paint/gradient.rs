//! Gradient background images (CSS Images 3 §3) as PDF shadings.
//!
//! A gradient has no natural size, so a background layer sizes, places and
//! repeats it in tiles like any other image (CSS Backgrounds 3 §2); the
//! gradient box is one tile. Colors are
//! interpolated in sRGB, the PDF shading's color space; the
//! `<color-interpolation-method>` of CSS Images 4 is not applied.

mod resolved;
use super::shape::RoundedRect;
use super::surface::{Area, Surface};
use super::tiling;
use raikiri_html::PaintRect;
use raikiri_html::computed::{
    AnglePercentage, AngularColorStop, ComputedBackgroundLayer, ComputedBackgroundSize,
    ComputedGradient, ComputedLengthPercentageOrAuto, ConicGradient, CssColor, CssPosition,
    CssPositionOffset, GradientColorStop, GradientStopColor, HorizontalSide, Length,
    LengthPercentageOrCalc, LinearGradient, LinearGradientDirection, RadialExtent, RadialGradient,
    RadialShape, RadialSize, VerticalSide,
};
use raikiri_html::image_geometry::background_tiles;
use resolved::Domain;
pub(crate) use resolved::Layer;
pub(super) use resolved::Resolved;
use yuba::RgbaStop as Stop;
use yuba::geom::{NormalizedF32, Transform};

/// Draw the gradient `gradient` of the background layer `layer`.
///
/// `positioning` is the `background-origin` box that the size and position
/// resolve against; tiles cover `painting`, the bounds of the
/// `background-clip` area, and are clipped to `area`. Tiles use the same
/// geometry as `url()` layers and as Raikiri's own painter. `current`
/// resolves `currentcolor` stops.
pub(super) fn paint_layer(
    surface: &mut Surface<'_>,
    gradient: &ComputedGradient,
    layer: &ComputedBackgroundLayer,
    (positioning, painting): (PaintRect, PaintRect),
    current: CssColor,
    area: Area,
) -> fulgur_core::Result<()> {
    let Some(size) = tile_size(&layer.size, positioning) else {
        return Ok(());
    };
    let rect = |rect: PaintRect| {
        (
            f64::from(rect.x),
            f64::from(rect.y),
            f64::from(rect.width),
            f64::from(rect.height),
        )
    };
    let place = |size| {
        background_tiles(
            rect(positioning),
            rect(painting),
            size,
            &layer.position,
            &layer.repeat,
        )
    };
    let Some(mut tiles) = place(size) else {
        return Ok(());
    };
    // Repeated tiles below one pixel cannot be drawn without coverage gaps;
    // like browsers and Raikiri's own painter, such an axis repeats the
    // gradient in one-pixel tiles. An axis with a single tile keeps its size.
    let widen = |count: usize, used: f64, size: f64| {
        if count > 1 && used < 1.0 { 1.0 } else { size }
    };
    let widened = (
        widen(tiles.x.len(), tiles.width, size.0),
        widen(tiles.y.len(), tiles.height, size.1),
    );
    if widened != size {
        let Some(wider) = place(widened) else {
            return Ok(());
        };
        tiles = wider;
    }
    let (width, height) = (tiles.width as f32, tiles.height as f32);
    // A single tile is built where it is drawn. When it covers the painting
    // area, as the default `auto` size and `padding-box` origin do for a box
    // without borders, the area is filled directly.
    if let ([x], [y]) = (tiles.x.as_slice(), tiles.y.as_slice()) {
        let tile = RoundedRect::rect(*x as f32, *y as f32, width, height);
        let Some(resolved) = resolve(gradient, &tile, current) else {
            return Ok(());
        };
        let covers = tile.x <= painting.x
            && tile.y <= painting.y
            && tile.x + tile.width >= painting.x + painting.width
            && tile.y + tile.height >= painting.y + painting.height;
        let area = if covers {
            area
        } else {
            area.clip(surface);
            Area::Box(tile)
        };
        let layer = Layer {
            gradient: resolved,
            area,
            placement: resolved::Placement::Fill,
        };
        layer.paint(surface);
        if !covers {
            surface.pop();
        }
        return Ok(());
    }
    // `round` rescales the tile, so the gradient is built for the used size.
    let tile = RoundedRect::rect(0.0, 0.0, width, height);
    let Some(resolved) = resolve(gradient, &tile, current) else {
        return Ok(());
    };
    let layer = Layer {
        gradient: resolved,
        area: Area::Box(tile),
        placement: resolved::Placement::Grid(tiling::Grid::new(
            tiles.x,
            tiles.y,
            tiles.width,
            tiles.height,
        )?),
    };
    area.clip(surface);
    layer.paint(surface);
    surface.pop();
    Ok(())
}

/// The used size of a gradient tile (CSS Backgrounds 3 §3.9), before
/// `round` rescales it.
///
/// A gradient has no natural dimensions or ratio, so `auto`, `contain` and
/// `cover` all take the size of the positioning area on that axis.
fn tile_size(size: &ComputedBackgroundSize, area: PaintRect) -> Option<(f64, f64)> {
    let (area_w, area_h) = (f64::from(area.width), f64::from(area.height));
    let resolve = |value: &ComputedLengthPercentageOrAuto, basis: f64| match value {
        ComputedLengthPercentageOrAuto::Px(px) => f64::from(*px),
        ComputedLengthPercentageOrAuto::Percent(percent) => basis * f64::from(*percent) / 100.0,
        ComputedLengthPercentageOrAuto::Calc(calc) => {
            basis * f64::from(calc.percent) / 100.0 + f64::from(calc.px)
        }
        _ => basis,
    };
    let (width, height) = match size {
        ComputedBackgroundSize::Explicit { width, height } => {
            (resolve(width, area_w), resolve(height, area_h))
        }
        _ => (area_w, area_h),
    };
    (width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0)
        .then_some((width, height))
}

/// Resolve a CSS gradient in its image box before slicing or tiling it.
pub(super) fn resolve(
    gradient: &ComputedGradient,
    area: &RoundedRect,
    current: CssColor,
) -> Option<Resolved> {
    if area.is_empty() {
        return None;
    }
    match gradient {
        ComputedGradient::Linear(linear) => linear_paint(linear, area, current),
        ComputedGradient::Radial(radial) => radial_paint(radial, area, current),
        ComputedGradient::Conic(conic) => conic_paint(conic, area, current),
        _ => None,
    }
}

/// CSS Images 3 §3.1.1: the gradient line passes through the center of the
/// box at the gradient angle, and its length makes the corners in the
/// direction of the line (and its opposite) reach the 100% (and 0%) stop.
fn linear_paint(
    gradient: &LinearGradient,
    area: &RoundedRect,
    current: CssColor,
) -> Option<Resolved> {
    let (w, h) = (area.width, area.height);
    // Unit direction of the line in y-down space.
    let (dx, dy) = match gradient.direction {
        // 0deg points up and angles grow clockwise.
        LinearGradientDirection::Angle(angle) => {
            let radians = angle.0.to_radians();
            (radians.sin(), -radians.cos())
        }
        LinearGradientDirection::Side(side) => {
            let sx = match side.horizontal {
                Some(HorizontalSide::Left) => -1.0,
                Some(HorizontalSide::Right) => 1.0,
                _ => 0.0,
            };
            let sy = match side.vertical {
                Some(VerticalSide::Top) => -1.0,
                Some(VerticalSide::Bottom) => 1.0,
                _ => 0.0,
            };
            if sx != 0.0 && sy != 0.0 {
                // A corner: the angle that makes the 50% line join the two
                // neighboring corners, so the line is perpendicular to that
                // diagonal and points into the named quadrant.
                let length = (w * w + h * h).sqrt();
                if length <= 0.0 {
                    return None;
                }
                (sx * h / length, sy * w / length)
            } else if sx == 0.0 && sy == 0.0 {
                // No side at all; `to bottom` is the default direction.
                (0.0, 1.0)
            } else {
                (sx, sy)
            }
        }
        _ => (0.0, 1.0),
    };
    let length = (w * dx).abs() + (h * dy).abs();
    if length <= 0.0 {
        return None;
    }
    let (cx, cy) = (area.x + w / 2.0, area.y + h / 2.0);
    let start = (cx - dx * length / 2.0, cy - dy * length / 2.0);
    let stops = resolve_positions(&gradient.stops, length, current);
    // The line runs from corner to corner, so one repetition of it covers
    // the box.
    let line = if gradient.repeating {
        ColorLine::periodic(&stops, 1.)?
    } else {
        ColorLine::new(&stops, None, ALL)?
    };
    let at = |t: f32| (start.0 + dx * length * t, start.1 + dy * length * t);
    let (x1, y1) = at(line.start);
    let (x2, y2) = at(line.end);
    Some(Resolved {
        spread: yuba::GradientSpread::Pad,
        shape: yuba::Gradient::Linear([x1, y1, x2, y2]),
        transform: Transform::identity(),
        domain: line.interval.map_or(Domain::Full, Domain::Period),
        stops: line.stops,
    })
}

/// CSS Images 3 §3.2. PDF radial shadings are circular, so an ellipse is a
/// circle of the horizontal radius scaled vertically about the center.
fn radial_paint(
    gradient: &RadialGradient,
    area: &RoundedRect,
    current: CssColor,
) -> Option<Resolved> {
    let (w, h) = (area.width, area.height);
    let (px, py) = resolve_position(gradient.position, w, h);
    let (rx, ry) = radial_size(gradient.shape, gradient.size, px, py, w, h);
    if !(rx > 0.0 && ry > 0.0) {
        // §3.2.3 degenerate ending shapes: draw the last color, with its
        // alpha, as a shading of flat stops (a plain color paint has no
        // opacity of its own).
        let last = stop_color(gradient.stops.last()?.color, current);
        if last.a == 0 {
            return None;
        }
        return Some(Resolved {
            spread: yuba::GradientSpread::Pad,
            shape: yuba::Gradient::Linear([area.x, area.y, area.x + w, area.y]),
            transform: Transform::identity(),
            domain: Domain::Full,
            stops: ColorLine::flat(last).stops,
        });
    }
    let stops = resolve_positions(&gradient.stops, rx, current);
    // Repetitions reach from the center to the farthest corner, in units of
    // the ending shape.
    let reach = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)]
        .iter()
        .map(|(x, y)| ((x - px) / rx).hypot((y - py) / ry))
        .fold(0.0, f32::max);
    let line = if gradient.repeating {
        ColorLine::periodic(&stops, reach)?
    } else {
        ColorLine::resolve(
            &stops,
            None,
            (0.0, f32::INFINITY),
            usize::MAX,
            Extent::Pad(reach),
        )?
    };
    let (cx, cy) = (area.x + px, area.y + py);
    // Scale y by `ry / rx` about the center.
    let scale = ry / rx;
    let transform = Transform::from_row(1.0, 0.0, 0.0, scale, 0.0, cy * (1.0 - scale));
    Some(Resolved {
        spread: yuba::GradientSpread::Pad,
        shape: yuba::Gradient::Radial([cx, cy, (line.start * rx).max(0.), cx, cy, line.end * rx]),
        transform,
        domain: line.interval.map_or(Domain::Full, Domain::Period),
        stops: line.stops,
    })
}

/// CSS Images 3 §3.2.2 ending-shape size, as `(rx, ry)`. `(px, py)` is the
/// center relative to the gradient box of `w` x `h`.
fn radial_size(
    shape: RadialShape,
    size: RadialSize,
    px: f32,
    py: f32,
    w: f32,
    h: f32,
) -> (f32, f32) {
    let (near_x, far_x) = (px.abs().min((w - px).abs()), px.abs().max((w - px).abs()));
    let (near_y, far_y) = (py.abs().min((h - py).abs()), py.abs().max((h - py).abs()));
    let circle = matches!(shape, RadialShape::Circle);
    match size {
        RadialSize::Circle(radius) => {
            let r = resolve_length_or_calc(radius, 0.0);
            (r, r)
        }
        RadialSize::Ellipse(x, y) => (resolve_length_or_calc(x, w), resolve_length_or_calc(y, h)),
        RadialSize::Extent(extent) => match (extent, circle) {
            (RadialExtent::ClosestSide, true) => {
                let r = near_x.min(near_y);
                (r, r)
            }
            (RadialExtent::FarthestSide, true) => {
                let r = far_x.max(far_y);
                (r, r)
            }
            (RadialExtent::ClosestCorner, true) => {
                let r = near_x.hypot(near_y);
                (r, r)
            }
            (RadialExtent::ClosestSide, false) => (near_x, near_y),
            (RadialExtent::FarthestSide, false) => (far_x, far_y),
            // The ellipse keeps the aspect ratio of the matching `-side`
            // ellipse and passes through the corner, which scales both
            // radii by sqrt(2).
            (RadialExtent::ClosestCorner, false) => (
                near_x * std::f32::consts::SQRT_2,
                near_y * std::f32::consts::SQRT_2,
            ),
            (_, false) => (
                far_x * std::f32::consts::SQRT_2,
                far_y * std::f32::consts::SQRT_2,
            ),
            // `farthest-corner`, the default.
            (_, true) => {
                let r = far_x.hypot(far_y);
                (r, r)
            }
        },
        _ => {
            let r = far_x.hypot(far_y);
            (r, r)
        }
    }
}

/// CSS Images 4 §3.3 conic gradients: 0deg points up and angles grow
/// clockwise. PDF sweep angles start on the positive x axis.
fn conic_paint(
    gradient: &ConicGradient,
    area: &RoundedRect,
    current: CssColor,
) -> Option<Resolved> {
    let (px, py) = resolve_position(gradient.position, area.width, area.height);
    let stops = resolve_angular_positions(&gradient.stops, current);
    sweep_paint(
        &stops,
        gradient.repeating,
        [area.x + px, area.y + py, gradient.angle.0 - 90.],
    )
}

// Resolve once, before the page retains the drawing command. Repeating sweeps retain one period.
fn sweep_paint(stops: &[ColorStop], repeating: bool, geometry: [f32; 3]) -> Option<Resolved> {
    let turn = (0., 1.);
    let shape = yuba::Gradient::Sweep(geometry);
    let line = if repeating {
        ColorLine::periodic(stops, 1.)?
    } else {
        ColorLine::resolve(stops, None, turn, usize::MAX, Extent::Turn)?
    };
    Some(Resolved {
        shape,
        spread: yuba::GradientSpread::Pad,
        // The mesh already includes the starting angle.
        transform: Transform::identity(),
        domain: line.interval.map_or(Domain::Full, Domain::Period),
        stops: line.stops,
    })
}

fn stop_color(color: GradientStopColor, current: CssColor) -> CssColor {
    match color {
        GradientStopColor::Resolved(color) => color,
        // `currentcolor`, and any color form this painter does not know yet.
        _ => current,
    }
}

/// A length inside a gradient. The cascade leaves only `px` and
/// percentages there; a percentage refers to `basis`.
fn resolve_length(length: Length, basis: f32) -> f32 {
    match length {
        Length::Px(px) => px,
        Length::Percent(percent) => basis * percent / 100.0,
        _ => 0.0,
    }
}

/// [`resolve_length`] for a value that may be a `calc()` of a percentage and
/// an absolute length. The cascade has already absolutized any font-relative
/// or viewport term.
fn resolve_length_or_calc(length: LengthPercentageOrCalc, basis: f32) -> f32 {
    match length {
        LengthPercentageOrCalc::Length(length) => resolve_length(length, basis),
        LengthPercentageOrCalc::Calc(calc) => calc.px + basis * calc.percent / 100.0,
        _ => 0.0,
    }
}

/// A `<position>` in a box of `w` x `h`, from its top-left corner.
fn resolve_position(position: CssPosition, w: f32, h: f32) -> (f32, f32) {
    let axis = |offset: CssPositionOffset, size: f32| match offset {
        CssPositionOffset::Start(length) => resolve_length(length, size),
        CssPositionOffset::End(length) => size - resolve_length(length, size),
        _ => size / 2.0,
    };
    (axis(position.horizontal, w), axis(position.vertical, h))
}

struct ColorStop {
    position: Option<f32>,
    hint: Option<f32>,
    color: CssColor,
}

fn resolve_positions(
    stops: &[GradientColorStop],
    length: f32,
    current: CssColor,
) -> Vec<ColorStop> {
    let resolve = |position| match position {
        LengthPercentageOrCalc::Length(Length::Percent(percent)) => percent / 100.0,
        other => resolve_length_or_calc(other, length) / length,
    };
    stops
        .iter()
        .map(|stop| ColorStop {
            position: stop.position.map(resolve),
            hint: stop.hint.map(resolve),
            color: stop_color(stop.color, current),
        })
        .collect()
}

fn resolve_angular_positions(stops: &[AngularColorStop], current: CssColor) -> Vec<ColorStop> {
    let resolve = |position| match position {
        AnglePercentage::Angle(angle) => angle.0 / 360.0,
        AnglePercentage::Percent(percent) => percent / 100.0,
        _ => 0.0,
    };
    stops
        .iter()
        .map(|stop| ColorStop {
            position: stop.position.map(resolve),
            hint: stop.hint.map(resolve),
            color: stop_color(stop.color, current),
        })
        .collect()
}

/// CSS Images 3 §3.4. Hints participate in position fix-up and mark
/// the halfway color of the interval between the two surrounding stops.
fn fixed_stops(
    stops: &[ColorStop],
    repeat: Option<(f32, f32)>,
    limit: usize,
) -> (Vec<f32>, Vec<CssColor>) {
    let mut raw = Vec::with_capacity(stops.len());
    for stop in stops {
        if stop.hint.is_some() {
            raw.push(stop.hint);
        }
        raw.push(stop.position);
    }
    let offsets = fix_up(&raw);
    let hints = offsets.len() - stops.len();
    if hints == 0 {
        return (offsets, stops.iter().map(|s| s.color).collect());
    }
    // Reserve room for the authored stops in every copy before sampling.
    // Extra shading samples must never turn a repeating gradient flat.
    // A transparent stop may need a distinct color on each side.
    let transparent = stops.iter().filter(|s| s.color.a == 0).count();
    let available = limit.saturating_sub(stops.len() + transparent);
    let mut steps = 16.min(1usize.saturating_add(available / hints));
    if let Some((from, to)) = repeat {
        let first = offsets[0];
        let period = offsets[offsets.len() - 1] - first;
        let copies = ((to - first) / period).ceil() - ((from - first) / period).floor();
        let budget = MAX_REPEATED_STOPS / (copies as usize).max(1);
        steps = steps.min(1 + budget.saturating_sub(stops.len()) / hints);
    }
    let mut positions = vec![offsets[0]];
    let mut colors = vec![stops[0].color];
    let mut at = 0;
    for pair in stops.windows(2) {
        let start = offsets[at];
        at += 1;
        if pair[1].hint.is_some() {
            let hint = offsets[at];
            at += 1;
            sample_hint(
                (start, pair[0].color),
                (offsets[at], pair[1].color),
                hint,
                steps,
                |x, color| {
                    positions.push(x);
                    colors.push(color);
                },
            );
        }
        positions.push(offsets[at]);
        colors.push(pair[1].color);
    }
    (positions, colors)
}

fn sample_hint(
    (start, a): (f32, CssColor),
    (end, b): (f32, CssColor),
    hint: f32,
    steps: usize,
    mut emit: impl FnMut(f32, CssColor),
) {
    if steps <= 1 || end <= start || a == b {
        return;
    }
    if hint == start || hint == end {
        emit(hint, if hint == start { b } else { a });
        return;
    }
    // Two finite CSS offsets can have a difference larger than f32::MAX.
    let span = f64::from(end) - f64::from(start);
    let h = ((f64::from(hint) - f64::from(start)) / span) as f32;
    if (h - 0.5).abs() <= f32::EPSILON {
        return;
    }
    // Invert the CSS power curve to space samples evenly in color,
    // concentrating them where color changes fast.
    let power = -h.log2();
    for i in 1..steps {
        let t = i as f32 / steps as f32;
        let x = (f64::from(start) + span * f64::from(t.powf(power))) as f32;
        if x > start && x < end {
            emit(x, mix_premultiplied(a, b, t));
        }
    }
}

/// The whole gradient line.
const ALL: (f32, f32) = (f32::NEG_INFINITY, f32::INFINITY);

/// Color stops ready for a PDF shading: offsets in [0, 1] along the
/// segment from `start` to `end`, expressed as fractions of the gradient
/// line. The shading pads: its end colors extend beyond the segment.
struct ColorLine {
    interval: Option<std::ops::Range<f32>>,
    start: f32,
    end: f32,
    stops: Vec<Stop>,
}

/// Upper bound on the stops a repeating gradient expands to.
const MAX_REPEATED_STOPS: usize = 4096;

// Test budget for preserving authored stops during hint interpolation.
#[cfg(test)]
const MAX_SWEEP_STOPS: usize = 97;

enum Extent {
    /// Extend a hard edge into the painted area, up to the farthest corner.
    Pad(f32),
    /// A sweep mesh must span a full turn.
    Turn,
    /// Keep one exact period for the repeating function.
    Period,
}

impl ColorLine {
    /// Retain just one CSS period. Reduce the phase in f64 and normalize
    /// before sampling alpha so distant stops preserve their relative offsets.
    fn periodic(stops: &[ColorStop], reach: f32) -> Option<Self> {
        if stops.len() < 2 || !reach.is_finite() || reach <= 0. {
            return None;
        }
        let (mut fixed, colors) = fixed_stops(stops, None, usize::MAX);
        let first = f64::from(fixed[0]);
        let period = f64::from(*fixed.last()?) - first;
        if !period.is_finite() || period <= 0. || !((f64::from(reach) / period) as f32).is_finite()
        {
            return Some(Self::flat(*colors.last()?));
        }
        let phase = first.rem_euclid(period);
        let extent = f64::from(reach);
        let interval = (phase / extent) as f32..((phase + period) / extent) as f32;
        if !interval.end.is_finite() {
            // The entire visible range is inside a fraction of one period.
            return Self::resolve(
                stops,
                Some((0., reach)),
                (0., reach),
                usize::MAX,
                Extent::Pad(reach),
            );
        }
        for p in &mut fixed {
            *p = ((f64::from(*p) - first) / period) as f32;
        }
        let mut line = Self::from_fixed(fixed, colors, ALL, usize::MAX, Extent::Period)?;
        line.start = 0.;
        line.end = reach;
        line.interval = Some(interval);
        Some(line)
    }

    /// CSS Images 3 §3.4.3 stop fix-up, then a remap of the stops to the
    /// span between the first and the last one, since PDF stop offsets
    /// cannot leave [0, 1].
    ///
    /// `repeat` holds the part of the gradient line a repeating gradient
    /// must cover when the normalized period exceeds the numeric range.
    ///
    /// `visible` is the part of the line that can be seen; the stops are
    /// cut to it, keeping the colors the line has at its ends. A radial
    /// gradient has no negative radii, and a conic one no angle outside its
    /// turn.
    ///
    /// Translucent stops are expanded so that the shading, which
    /// interpolates color and opacity separately, reproduces interpolation
    /// in premultiplied alpha (CSS Images 4 §3.4.4, CSS Color 4 §12.3).
    fn new(stops: &[ColorStop], repeat: Option<(f32, f32)>, visible: (f32, f32)) -> Option<Self> {
        Self::resolve(stops, repeat, visible, usize::MAX, Extent::Pad(1.))
    }

    fn resolve(
        stops: &[ColorStop],
        repeat: Option<(f32, f32)>,
        visible: (f32, f32),
        limit: usize,
        extent: Extent,
    ) -> Option<Self> {
        if stops.len() < 2 {
            return None;
        }
        // Only the covered part of an expanded cycle is visible. Clip it
        // before normalizing offsets or scaling them to physical coordinates.
        let visible = repeat.unwrap_or(visible);
        let (mut fixed, mut colors) = fixed_stops(stops, repeat, limit);
        if let Some((from, to)) = repeat {
            let (first, last) = (f64::from(fixed[0]), f64::from(*fixed.last()?));
            let (from, to) = (f64::from(from), f64::from(to));
            let period = last - first;
            // Anchor the cycle count at the nearer endpoint. Subtracting
            // a huge negative first stop can erase both viewport edges.
            let (anchor, offset) = if first.abs() <= last.abs() {
                (first, 0.)
            } else {
                (last, 1.)
            };
            let first_repeat = ((from - anchor) / period).floor() + offset;
            let last_repeat = ((to - anchor) / period).ceil() + offset;
            let repeats = last_repeat - first_repeat;
            let over_budget = repeats * fixed.len() as f64 > MAX_REPEATED_STOPS as f64;
            if !period.is_finite()
                || repeats <= 0.0
                || period <= f64::from(f32::EPSILON)
                || !repeats.is_finite()
                || over_budget
            {
                // §3.4.4: a zero-length repeating gradient is drawn as its
                // average color; the last color stands in for it, as it
                // does for repetitions too fine to tell apart.
                return Some(Self::flat(*colors.last()?));
            }
            let count = repeats as usize * fixed.len();
            let mut expanded = Vec::with_capacity(count);
            let mut expanded_colors = Vec::with_capacity(count);
            // A large f32 index can round index + 1 back to itself.
            for index in 0..repeats as usize {
                let turn = first_repeat + index as f64;
                for (position, color) in fixed.iter().zip(&colors) {
                    let p = f64::from(*position);
                    // Preserve the exact join even when the period is too
                    // large to represent the smaller endpoint in its sum.
                    let shifted = match turn {
                        -1. => first + (p - last),
                        1. => last + (p - first),
                        _ => p + turn * period,
                    };
                    expanded.push(shifted as f32);
                    expanded_colors.push(*color);
                }
            }
            fixed = expanded;
            colors = expanded_colors;
        }
        Self::from_fixed(fixed, colors, visible, limit, extent)
    }

    fn from_fixed(
        mut fixed: Vec<f32>,
        mut colors: Vec<CssColor>,
        visible: (f32, f32),
        limit: usize,
        extent: Extent,
    ) -> Option<Self> {
        if fixed[0] < visible.0 {
            (fixed, colors) = trim_below(&fixed, &colors, visible.0);
        }
        if *fixed.last()? > visible.1 {
            (fixed, colors) = trim_above(&fixed, &colors, visible.1);
        }
        if colors.iter().any(|color| color.a != colors[0].a) {
            (fixed, colors) = premultiplied(&fixed, &colors, limit);
        }
        let last = fixed.len() - 1;
        let (mut start, mut end) = (fixed[0], fixed[last]);
        match extent {
            Extent::Turn => (start, end) = visible,
            Extent::Pad(reach) => {
                // PDF allows repeated interior offsets but needs a single
                // color at each endpoint. Make visible jumps interior.
                if fixed.get(1) == Some(&start) {
                    start = start.min(0.);
                }
                if last > 0 && fixed[last - 1] == end {
                    end = end.max(reach);
                }
            }
            Extent::Period => {}
        }
        if end <= start {
            return Some(Self::flat(if end <= 0. { colors[last] } else { colors[0] }));
        }
        let span = end - start;
        let mut stops = Vec::with_capacity(
            fixed.len() + usize::from(start < fixed[0]) + usize::from(end > fixed[last]),
        );
        stops.push(stop(0., colors[0]));
        for (position, color) in fixed.into_iter().zip(colors.iter().copied()) {
            let t = (position - start) / span;
            if t <= 0. {
                stops[0].color = [color.r, color.g, color.b, color.a];
            } else if t >= 1. {
                stops.push(stop(1., color));
                break;
            } else {
                stops.push(stop(t, color));
            }
        }
        if stops.last()?.offset != NormalizedF32::ONE {
            stops.push(stop(1., colors[last]));
        }
        Some(Self {
            start,
            end,
            stops,
            interval: None,
        })
    }

    fn flat(color: CssColor) -> Self {
        Self {
            interval: None,
            start: 0.0,
            end: 1.0,
            stops: vec![stop(0.0, color), stop(1.0, color)],
        }
    }
}

/// The stops from `floor` on, with the color the line has at `floor` as
/// the first one.
fn trim_below(positions: &[f32], colors: &[CssColor], floor: f32) -> (Vec<f32>, Vec<CssColor>) {
    let first_kept = positions.iter().position(|position| *position >= floor);
    let Some(index) = first_kept else {
        // The whole line is before the floor: its last color remains.
        let last = colors[colors.len() - 1];
        return (vec![floor], vec![last]);
    };
    if index == 0 {
        return (positions.to_vec(), colors.to_vec());
    }
    let (p0, p1) = (positions[index - 1], positions[index]);
    let t = if p1 > p0 {
        ((f64::from(floor) - f64::from(p0)) / (f64::from(p1) - f64::from(p0))) as f32
    } else {
        1.0
    };
    let at_floor = mix_premultiplied(colors[index - 1], colors[index], t);
    let mut kept_positions = vec![floor];
    kept_positions.extend_from_slice(&positions[index..]);
    let mut kept_colors = vec![at_floor];
    kept_colors.extend_from_slice(&colors[index..]);
    (kept_positions, kept_colors)
}

/// The stops up to `ceiling`, with the color the line has at `ceiling` as
/// the last one.
fn trim_above(positions: &[f32], colors: &[CssColor], ceiling: f32) -> (Vec<f32>, Vec<CssColor>) {
    // Trim the mirrored line from below.
    let mirrored: Vec<f32> = positions.iter().rev().map(|position| -position).collect();
    let reversed: Vec<CssColor> = colors.iter().rev().copied().collect();
    let (positions, colors) = trim_below(&mirrored, &reversed, -ceiling);
    (
        positions.iter().rev().map(|position| -position).collect(),
        colors.into_iter().rev().collect(),
    )
}

/// Steps that approximate the color curve between two stops whose
/// opacities differ and are both above zero.
const ALPHA_STEPS: u8 = 8;

/// Stops whose straight (color, opacity) interpolation matches the
/// premultiplied interpolation of the given ones. Between stops of equal
/// opacity the two agree. Next to a transparent stop the premultiplied
/// color is the other stop's color, so the transparent stop takes that
/// color, once for each side. Between two other opacities the color is not
/// linear and is sampled.
fn premultiplied(
    positions: &[f32],
    colors: &[CssColor],
    limit: usize,
) -> (Vec<f32>, Vec<CssColor>) {
    let transparent = colors.iter().filter(|c| c.a == 0).count();
    let available = limit.saturating_sub(1 + transparent);
    let alpha_steps = (available / (colors.len() - 1)).clamp(1, usize::from(ALPHA_STEPS)) as u8;
    let mut out_positions = vec![positions[0]];
    let mut out_colors = vec![mix_premultiplied(colors[0], colors[1], 0.0)];
    for index in 0..colors.len() - 1 {
        let (a, b) = (colors[index], colors[index + 1]);
        let (p0, p1) = (positions[index], positions[index + 1]);
        let steps = if a.a == b.a || a.a == 0 || b.a == 0 {
            1
        } else {
            alpha_steps
        };
        for step in 0..=steps {
            let t = f32::from(step) / f32::from(steps);
            let position = if step == steps {
                p1
            } else {
                p0 + (p1 - p0) * t
            };
            let color = mix_premultiplied(a, b, t);
            let last = out_colors.len() - 1;
            if out_positions[last] == position && out_colors[last] == color {
                continue;
            }
            out_positions.push(position);
            out_colors.push(color);
        }
    }
    (out_positions, out_colors)
}

/// The color a fraction `t` of the way from `a` to `b`, interpolated with
/// premultiplied alpha. Where the result is transparent next to an opaque
/// end, it takes that end's color, the limit of the premultiplied color.
fn mix_premultiplied(a: CssColor, b: CssColor, t: f32) -> CssColor {
    let (alpha_a, alpha_b) = (f32::from(a.a) / 255.0, f32::from(b.a) / 255.0);
    let alpha = alpha_a + (alpha_b - alpha_a) * t;
    let channel = |ca: u8, cb: u8| {
        let (ca, cb) = (f32::from(ca), f32::from(cb));
        let value = if alpha > 0.0 {
            (ca * alpha_a * (1.0 - t) + cb * alpha_b * t) / alpha
        } else if alpha_a > 0.0 {
            ca
        } else if alpha_b > 0.0 {
            cb
        } else {
            ca + (cb - ca) * t
        };
        value.round().clamp(0.0, 255.0) as u8
    };
    CssColor {
        r: channel(a.r, b.r),
        g: channel(a.g, b.g),
        b: channel(a.b, b.b),
        a: (alpha * 255.0).round().clamp(0.0, 255.0) as u8,
    }
}

fn stop(offset: f32, color: CssColor) -> Stop {
    Stop {
        offset: NormalizedF32::new(offset.clamp(0.0, 1.0)).unwrap_or(NormalizedF32::ZERO),
        color: [color.r, color.g, color.b, color.a],
    }
}

/// CSS Images 3 §3.4.3 "Color Stop Fixup": a missing first or last
/// position becomes 0% or 100%, a position before an earlier one moves up
/// to it, and runs of missing positions are spread evenly between their
/// neighbors.
fn fix_up(positions: &[Option<f32>]) -> Vec<f32> {
    let count = positions.len();
    let mut fixed: Vec<Option<f32>> = positions.to_vec();
    if let Some(first) = fixed.first_mut() {
        first.get_or_insert(0.0);
    }
    if count > 1 {
        fixed[count - 1].get_or_insert(1.0);
    }
    let mut highest = f32::NEG_INFINITY;
    for position in fixed.iter_mut().flatten() {
        *position = position.max(highest);
        highest = *position;
    }
    let mut index = 0;
    while index < count {
        if fixed[index].is_some() {
            index += 1;
            continue;
        }
        // `fixed[index - 1]` is set (the first entry always is); find the
        // next set entry (the last entry always is).
        let before = fixed[index - 1].unwrap_or(0.0);
        let after_index = (index..count)
            .find(|&i| fixed[i].is_some())
            .unwrap_or(count - 1);
        let after = fixed[after_index].unwrap_or(before);
        let before = f64::from(before);
        let step = (f64::from(after) - before) / (after_index - index + 1) as f64;
        for (offset, slot) in fixed[index..after_index].iter_mut().enumerate() {
            *slot = Some((before + step * (offset + 1) as f64) as f32);
        }
        index = after_index;
    }
    fixed.into_iter().map(|p| p.unwrap_or(0.0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_stops<const N: usize>(positions: [f32; N], color: CssColor) -> [ColorStop; N] {
        positions.map(|p| ColorStop {
            position: Some(p),
            hint: None,
            color,
        })
    }

    #[test]
    fn hints_anchor_implicit_stops_and_handle_hard_edges() {
        let black = CssColor {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        let white = CssColor {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        };
        let mut stops = solid_stops([0., 0.5, 1.], black);
        stops[1].position = None;
        stops[2].color = white;
        stops[2].hint = Some(0.8);
        let (positions, colors) = fixed_stops(&stops, None, usize::MAX);
        assert_eq!(positions[1], 0.4);
        let mid = positions
            .iter()
            .position(|p| (*p - 0.8).abs() < 1e-6)
            .unwrap();
        assert_eq!(colors[mid].r, 128);

        stops[1].position = Some(0.5);
        for (hint, expected) in [(0.25, white), (1.0, black)] {
            stops[2].hint = Some(hint);
            let (positions, colors) = fixed_stops(&stops, None, usize::MAX);
            assert_eq!(colors[2], expected);
            assert_eq!(positions[2], hint.max(0.5));
        }
    }

    #[test]
    fn sweep_resolves_only_the_range_used_by_the_target() {
        let mut stops = solid_stops(
            [0.25, 0.5],
            CssColor {
                r: 255,
                g: 0,
                b: 0,
                a: 255,
            },
        );
        stops[1].color.r = 0;
        let mesh = sweep_paint(&stops, true, [10., 20., 45.]).unwrap();
        assert_eq!(mesh.stops.len(), 2);
        assert!(matches!(mesh.domain, Domain::Period(ref r) if *r == (0.0..0.25)));
        assert_eq!(mesh.transform, Transform::identity());
        assert_eq!(mesh.spread, yuba::GradientSpread::Pad);
    }

    #[test]
    fn sweeps_keep_authored_stops_with_multiple_hints_and_alpha() {
        for alpha in [255, 128, 0] {
            let stops: Vec<_> = (0..=8)
                .map(|i| ColorStop {
                    position: Some(i as f32 / 8.),
                    hint: (i > 0).then_some((i as f32 - 0.75) / 8.),
                    color: if i % 2 == 0 {
                        CssColor {
                            r: 0,
                            g: 0,
                            b: 0,
                            a: 255,
                        }
                    } else {
                        CssColor {
                            r: 255,
                            g: 255,
                            b: 255,
                            a: alpha,
                        }
                    },
                })
                .collect();
            let line =
                ColorLine::resolve(&stops, None, ALL, MAX_SWEEP_STOPS, Extent::Period).unwrap();
            assert!(line.stops.len() > stops.len());
            assert!(line.stops.len() <= MAX_SWEEP_STOPS);
            for stop in &stops {
                assert!(
                    line.stops
                        .iter()
                        .any(|s| (s.offset.get() - stop.position.unwrap()).abs() < 1e-4)
                );
            }
        }
    }

    #[test]
    fn repeated_hint_samples_fit_the_stop_budget() {
        let mut stops = solid_stops(
            [0., 1. / 1024.],
            CssColor {
                r: 0,
                g: 0,
                b: 0,
                a: 255,
            },
        );
        stops[1].color.r = 255;
        stops[1].hint = Some(0.25 / 1024.);
        let line = ColorLine::new(&stops, Some((0., 1.)), ALL).unwrap();
        let native = ColorLine::periodic(&stops, 1.).unwrap();
        assert_eq!(native.stops.len(), 17);
        assert_eq!(native.interval, Some(0.0..1. / 1024.));
        assert!(line.stops.len() > 2048);
        assert!(line.stops.len() <= MAX_REPEATED_STOPS);
    }

    #[test]
    fn stop_fix_up_fills_ends_clamps_and_spaces_evenly() {
        assert_eq!(fix_up(&[None, None]), [0.0, 1.0]);
        assert_eq!(fix_up(&[None, None, None]), [0.0, 0.5, 1.0]);
        assert_eq!(fix_up(&[Some(0.5), Some(0.2), None]), [0.5, 0.5, 1.0]);
        let spread = fix_up(&[Some(0.0), None, None, Some(0.9), None]);
        for (got, want) in spread.iter().zip([0.0, 0.3, 0.6, 0.9, 1.0]) {
            assert!((got - want).abs() < 1e-6, "{spread:?}");
        }
    }

    #[test]
    fn a_calc_that_keeps_relative_terms_resolves_to_zero() {
        // The cascade absolutizes font-relative and viewport terms, so a value
        // that still holds them has nothing to paint with.
        let unresolved = LengthPercentageOrCalc::RelativeCalc(Default::default());
        assert_eq!(resolve_length_or_calc(unresolved, 40.0), 0.0);
    }

    #[test]
    fn stops_outside_the_line_move_the_shading_ends() {
        let red = CssColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let line = ColorLine::new(&solid_stops([-0.5, 1.5], red), None, ALL).unwrap();
        assert_eq!((line.start, line.end), (-0.5, 1.5));
    }

    #[test]
    fn distant_repeats_cover_partial_cycles_at_both_edges() {
        let red = CssColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let stops = solid_stops([-16777216., -16777215.], red);
        let visible = (0.5, 3.5);
        let line = ColorLine::new(&stops, Some(visible), visible).unwrap();
        assert_eq!((line.start, line.end), visible);
        assert_eq!(line.stops.len(), 8);
        for (edge, pair) in line.stops[1..7].as_chunks::<2>().0.iter().enumerate() {
            let expected = (edge as f32 + 0.5) / 3.;
            assert!(
                pair.iter()
                    .all(|s| (s.offset.get() - expected).abs() < 0.0001)
            );
        }
    }

    #[test]
    fn repeating_gradient_keeps_visible_colors_across_wide_intervals() {
        let black = CssColor {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        let visible = (0., 1.);
        let ramp = |positions| {
            let mut stops = solid_stops(positions, black);
            stops[1].color.r = 255;
            ColorLine::new(&stops, Some(visible), visible).unwrap()
        };
        let midpoint = stop(0., CssColor { r: 128, ..black });
        let line = ramp([-f32::MAX, f32::MAX]);
        assert_eq!((line.start, line.end), visible);
        for sample in &line.stops {
            assert_eq!(sample.color, midpoint.color);
        }
        for positions in [[0.25, f32::MAX], [-f32::MAX, 0.25]] {
            let line = ramp(positions);
            let seam: Vec<_> = line
                .stops
                .iter()
                .filter(|s| (s.offset.get() - 0.25).abs() < 0.0001)
                .collect();
            assert_eq!(seam.len(), 2);
            assert_eq!(seam[0].color, stop(0., CssColor { r: 255, ..black }).color);
            assert_eq!(seam[1].color, stop(0., black).color);
        }
    }

    #[test]
    fn repeating_stops_are_expanded_over_the_covered_part() {
        let red = CssColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        // A period of a quarter repeated over [0, 1] gives four copies.
        let line = ColorLine::new(&solid_stops([0.0, 0.25], red), Some((0.0, 1.0)), ALL).unwrap();
        assert_eq!(line.stops.len(), 8);
    }

    #[test]
    fn implicit_stops_keep_their_phase_across_large_finite_endpoints() {
        let red = CssColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let mut stops = solid_stops([-f32::MAX, 0., f32::MAX], red);
        stops[1].position = None;
        stops[1].color.b = 255;
        let line = ColorLine::periodic(&stops, 4.).unwrap();
        let offsets: Vec<_> = line.stops.iter().map(|s| s.offset.get()).collect();
        assert_eq!(offsets, [0., 0.5, 1.]);
        assert!(line.interval.unwrap().end.is_finite());
    }

    #[test]
    fn a_quarter_hint_survives_a_span_larger_than_f32() {
        let red = CssColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let mut stops = solid_stops([-f32::MAX, f32::MAX], red);
        stops[1].hint = Some(-f32::MAX / 2.);
        stops[1].color.b = 255;
        let line = ColorLine::periodic(&stops, 4.).unwrap();
        assert!(line.stops.iter().any(|s| s.offset.get() == 0.25));
    }

    #[test]
    fn oversized_period_clips_to_the_interpolated_midpoint() {
        let black = CssColor {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        let mut stops = solid_stops([-f32::MAX, f32::MAX], black);
        stops[1].color.r = 255;
        for reach in [0.5, 1.] {
            let line = ColorLine::periodic(&stops, reach).unwrap();
            let midpoint = stop(0., CssColor { r: 128, ..black });
            for sample in line.stops {
                assert_eq!(sample.color, midpoint.color);
            }
        }
    }

    #[test]
    fn oversized_period_keeps_the_wrap_inside_the_visible_range() {
        let black = CssColor {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        for positions in [[0.25, f32::MAX], [-f32::MAX, 0.25]] {
            let mut stops = solid_stops(positions, black);
            stops[1].color.r = 255;
            let line = ColorLine::periodic(&stops, 0.5).unwrap();
            let edge = line
                .stops
                .windows(2)
                .find(|pair| pair[0].offset == pair[1].offset)
                .unwrap();
            assert_eq!(edge[0].offset.get(), 0.5);
            assert_eq!(edge[0].color, stop(0., stops[1].color).color);
            assert_eq!(edge[1].color, stop(0., black).color);
        }
    }

    #[test]
    fn large_negative_start_preserves_every_repeat() {
        let red = CssColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let stops = solid_stops([-16777216., -16777215.], red);
        let native = ColorLine::periodic(&stops, 4.).unwrap();
        assert_eq!(native.interval, Some(0.0..0.25));
        assert_eq!(native.stops.len(), 2);
        let line = ColorLine::new(&stops, Some((0., 4.)), ALL).unwrap();
        assert_eq!((line.start, line.end), (0., 4.));
        for (index, pair) in line.stops.as_chunks::<2>().0.iter().enumerate() {
            assert!((pair[0].offset.get() - index as f32 / 4.).abs() < 0.0001);
            assert!((pair[1].offset.get() - (index + 1) as f32 / 4.).abs() < 0.0001);
        }
        assert_eq!(line.stops.len(), 8);
    }

    #[test]
    fn css_hard_edges_preserve_exact_interior_offsets() {
        let red = CssColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        for offsets in [[0., 0.5, 0.5, 1.], [0., 0.5, 0.500001, 1.]] {
            let mut stops = solid_stops(offsets, red);
            stops[2].color.b = 255;
            let line = ColorLine::new(&stops, None, ALL).unwrap();
            assert_eq!(
                line.stops
                    .iter()
                    .map(|s| s.offset.get())
                    .collect::<Vec<_>>(),
                offsets
            );
        }
    }

    #[test]
    fn coincident_final_stops_extend_to_the_visible_edge() {
        let red = CssColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let line = ColorLine::new(&solid_stops([0.0, 0.2, 0.2], red), None, ALL).unwrap();
        let offsets: Vec<f32> = line.stops.iter().map(|stop| stop.offset.get()).collect();
        assert_eq!(offsets, [0., 0.2, 0.2, 1.]);
    }

    #[test]
    fn a_floor_keeps_the_color_the_line_has_there() {
        let black = CssColor {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        let white = CssColor {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        };
        let (positions, colors) = trim_below(&[-1.0, 1.0], &[black, white], 0.0);
        assert_eq!(positions, [0.0, 1.0]);
        assert_eq!(colors[0].r, 128);
    }

    #[test]
    fn farthest_corner_ellipse_keeps_the_side_ratio() {
        let (rx, ry) = radial_size(
            RadialShape::Ellipse,
            RadialSize::Extent(RadialExtent::FarthestCorner),
            50.0,
            25.0,
            100.0,
            50.0,
        );
        assert!((rx - 50.0 * std::f32::consts::SQRT_2).abs() < 1e-3);
        assert!((ry - 25.0 * std::f32::consts::SQRT_2).abs() < 1e-3);
    }

    #[test]
    fn a_ceiling_keeps_the_color_the_line_has_there() {
        let black = CssColor {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        let white = CssColor {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        };
        let (positions, colors) = trim_above(&[0.0, 2.0], &[black, white], 1.0);
        assert_eq!(positions, [0.0, 1.0]);
        assert_eq!(colors[1].r, 128);
    }

    #[test]
    fn premultiplied_mix_keeps_the_opaque_color_next_to_transparent() {
        let red = CssColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let clear = CssColor {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        };
        let half = mix_premultiplied(red, clear, 0.5);
        assert_eq!((half.r, half.g, half.b, half.a), (255, 0, 0, 128));
        assert_eq!(mix_premultiplied(red, clear, 1.0).r, 255);
        assert_eq!(mix_premultiplied(clear, red, 0.0).r, 255);
        // Two transparent ends interpolate their colors directly.
        let blue_clear = CssColor { b: 255, ..clear };
        assert_eq!(mix_premultiplied(clear, blue_clear, 0.5).b, 128);
    }
}
