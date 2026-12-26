//! Border painting (CSS Backgrounds 3 §3 and §4.4).
//!
//! Each side is painted in its own region: the part of the border area
//! between the lines that join the outer corners of the border box to the
//! inner corners of the padding box. Corner curves come from the shared
//! outer and inner rounded rectangles, so every style follows them.

use super::fill;
use super::shape::{Edges, RoundedRect, Slice, polygon, ring};
use super::surface::Surface;
use krilla::color::rgb;
use krilla::geom::{Path, PathBuilder};
use krilla::num::NormalizedF32;
use krilla::paint::{FillRule, LineCap, Stroke, StrokeDash};
use raikiri_dom::paint_rules::{CollapsedCorners, CornerOwner};
use raikiri_html::computed::{
    BorderColor, BorderStyle, ComputedBorder, ComputedValues, CssColor, Sides,
};

/// The used width, style and color of one border side.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Side {
    width: f32,
    style: BorderStyle,
    color: CssColor,
}

impl Side {
    fn is_visible(&self) -> bool {
        self.width > 0.0
            && self.color.a > 0
            && !matches!(self.style, BorderStyle::None | BorderStyle::Hidden)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Position {
    Top,
    Right,
    Bottom,
    Left,
}

impl Position {
    fn is_top_or_left(self) -> bool {
        matches!(self, Position::Top | Position::Left)
    }
}

/// The used border widths of `style`: zero for `none` and `hidden`.
pub(super) fn widths(style: &ComputedValues) -> Edges {
    used_widths(&style.border)
}

fn used_widths(borders: &Sides<ComputedBorder>) -> Edges {
    let width = |border: &ComputedBorder| {
        if matches!(border.style(), BorderStyle::None | BorderStyle::Hidden) {
            0.0
        } else {
            border.width().px().max(0.0)
        }
    };
    Edges {
        top: width(&borders.top),
        right: width(&borders.right),
        bottom: width(&borders.bottom),
        left: width(&borders.left),
    }
}

// Conflict resolution assigns each junction to a single line. Stop the
// other strips at the edge of that line, even for asymmetric borders.
fn paint_collapsed(
    surface: &mut Surface<'_>,
    outer: &RoundedRect,
    widths: Edges,
    sides: [(Position, Side); 4],
    corners: CollapsedCorners,
    color: CssColor,
) {
    let x = outer.x;
    let y = outer.y;
    let right = x + outer.width;
    let bottom = y + outer.height;
    let mut corner = |index: usize, owner, left, top, width, height: f32| {
        let extra = (corners.junction_heights[index] - height).max(0.0) * 0.5;
        if let CornerOwner::Neither(line) = owner
            && line.style() == BorderStyle::Solid
            && height > 0.0
            && width > 0.0
        {
            let square = RoundedRect::rect(left, top - extra, width, height + extra * 2.0);
            fill_ring(
                surface,
                &square,
                &RoundedRect::rect(0.0, 0.0, 0.0, 0.0),
                resolve_border_color(line.color, color),
            );
        }
        (
            if owner == CornerOwner::Horizontal {
                0.0
            } else {
                width
            },
            if owner == CornerOwner::Vertical {
                0.0
            } else {
                height + extra
            },
        )
    };
    let tl = corner(0, corners.top_left, x, y, widths.left, widths.top);
    let tr = corner(
        1,
        corners.top_right,
        right - widths.right,
        y,
        widths.right,
        widths.top,
    );
    let br = corner(
        2,
        corners.bottom_right,
        right - widths.right,
        bottom - widths.bottom,
        widths.right,
        widths.bottom,
    );
    let bl = corner(
        3,
        corners.bottom_left,
        x,
        bottom - widths.bottom,
        widths.left,
        widths.bottom,
    );
    for (position, side) in sides {
        if !side.is_visible() {
            continue;
        }
        let mut edges = Edges::default();
        let strip = match position {
            Position::Top => {
                edges.top = widths.top;
                RoundedRect::rect(x + tl.0, y, outer.width - tl.0 - tr.0, widths.top)
            }
            Position::Right => {
                edges.right = widths.right;
                RoundedRect::rect(
                    right - widths.right,
                    y + tr.1,
                    widths.right,
                    outer.height - tr.1 - br.1,
                )
            }
            Position::Bottom => {
                edges.bottom = widths.bottom;
                RoundedRect::rect(
                    x + bl.0,
                    bottom - widths.bottom,
                    outer.width - bl.0 - br.0,
                    widths.bottom,
                )
            }
            Position::Left => {
                edges.left = widths.left;
                RoundedRect::rect(x, y + tl.1, widths.left, outer.height - tl.1 - bl.1)
            }
        };
        if strip.is_empty() {
            continue;
        }
        // Dots are centered on the strip endpoints, and the stroke extends
        // past the last one. Keep both round caps out of adjacent cells.
        let dotted = side.style == BorderStyle::Dotted;
        if dotted {
            let Some(clip) = strip.path() else {
                continue;
            };
            surface.push_clip_path(&clip, &FillRule::NonZero);
        }
        paint_side(surface, &strip, &strip.inset(edges), edges, position, side);
        if dotted {
            surface.pop();
        }
    }
}

/// Draw the four borders of a box fragment whose border box is `outer`.
/// The broken edges of `slice` have no border.
pub(super) fn paint_borders(
    surface: &mut Surface<'_>,
    outer: &RoundedRect,
    style: &ComputedValues,
    slice: Slice,
    node: Option<&raikiri_dom::Node>,
) {
    let (borders, cell) = if let Some(node) = node
        && let Some(resolved) = node.collapsed_border()
    {
        (resolved, Some(node))
    } else {
        (&style.border, None)
    };
    let widths = slice.edges(used_widths(borders));
    let side = |border: &ComputedBorder, width: f32| Side {
        width,
        style: border.style(),
        color: resolve_border_color(border.color, style.color),
    };
    let sides = [
        (Position::Top, side(&borders.top, widths.top)),
        (Position::Right, side(&borders.right, widths.right)),
        (Position::Bottom, side(&borders.bottom, widths.bottom)),
        (Position::Left, side(&borders.left, widths.left)),
    ];
    if sides.iter().all(|(_, side)| !side.is_visible()) || outer.is_empty() {
        return;
    }
    if let Some(node) = cell {
        // Centered cell fragments end on the grid lines. Expand the border
        // geometry only, leaving the background at its layout bounds.
        let mut bounds = *outer;
        if node.centered_collapsed_borders() {
            bounds = RoundedRect::rect(
                outer.x - widths.left * 0.5,
                outer.y - widths.top * 0.5,
                outer.width + (widths.left + widths.right) * 0.5,
                outer.height + (widths.top + widths.bottom) * 0.5,
            );
        }
        return paint_collapsed(
            surface,
            &bounds,
            widths,
            sides,
            node.collapsed_corners().unwrap_or_default(),
            style.color,
        );
    }
    let inner = outer.inset(widths);

    // Four identical sides whose style does not shade per side are drawn as
    // one shape, which leaves no seams at the corner joins.
    let first = sides[0].1;
    if sides.iter().all(|(_, side)| *side == first) {
        match first.style {
            BorderStyle::Solid => return fill_ring(surface, outer, &inner, first.color),
            BorderStyle::Double => {
                return paint_double(surface, outer, widths, first.width, first.color);
            }
            BorderStyle::Dashed | BorderStyle::Dotted if outer.is_rounded() => {
                return stroke_rounded(surface, outer, widths, first);
            }
            _ => {}
        }
    }

    let mut partition_inner = inner;
    if !inner.is_empty() && inner.path().is_none() {
        // A vanished curved padding shape leaves the entire outer shape as
        // border area; join the side partitions at the inner box's center.
        partition_inner.x += partition_inner.width * 0.5;
        partition_inner.y += partition_inner.height * 0.5;
        partition_inner.width = 0.0;
        partition_inner.height = 0.0;
    }

    for (position, side) in sides {
        if !side.is_visible() {
            continue;
        }
        let Some(region) = side_region(outer, &partition_inner, position) else {
            continue;
        };
        surface.push_clip_path(&region, &FillRule::NonZero);
        paint_side(surface, outer, &inner, widths, position, side);
        surface.pop();
    }
}

/// Paint one producer-positioned rule with the same style primitives as borders.
/// Its complete pattern geometry is retained across page clips.
pub(super) fn paint_column_rule(surface: &mut Surface<'_>, rule: &raikiri_html::ColumnRule) {
    let side = Side {
        width: rule.rect.width,
        style: rule.style,
        color: rule.color,
    };
    if !side.is_visible() || rule.rect.height <= 0.0 || rule.pattern_height <= 0.0 {
        return;
    }
    let visible = RoundedRect {
        x: rule.rect.x,
        y: rule.rect.y,
        width: rule.rect.width,
        height: rule.rect.height,
        radii: [[0.0; 2]; 4],
    };
    let Some(clip) = visible.path() else {
        return;
    };
    surface.push_clip_path(&clip, &FillRule::NonZero);
    if side.style == BorderStyle::Dotted {
        fill_column_rule_dots(surface, rule, side);
    } else if side.style == BorderStyle::Dashed {
        stroke_column_rule(surface, rule, side);
    } else {
        let outer = RoundedRect {
            y: rule.pattern_origin,
            height: rule.pattern_height,
            ..visible
        };
        let widths = Edges {
            left: side.width,
            ..Edges::default()
        };
        let inner = outer.inset(widths);
        paint_side(surface, &outer, &inner, widths, Position::Left, side);
    }
    surface.pop();
}

// Bound backend segments across the complete pattern, independently of
// the visible page slice, matching the native painter's complexity cap.
const MAX_RULE_SEGMENTS: f32 = 4096.0;

fn fill_column_rule_dots(surface: &mut Surface<'_>, rule: &raikiri_html::ColumnRule, side: Side) {
    let count = (rule.pattern_height / (2.0 * side.width))
        .round()
        .clamp(1.0, MAX_RULE_SEGMENTS - 1.0);
    let spacing = rule.pattern_height / count;
    let radius = side.width / 2.0;
    let first = ((rule.rect.y - radius - rule.pattern_origin) / spacing)
        .ceil()
        .max(0.0) as usize;
    let last = ((rule.rect.y + rule.rect.height + radius - rule.pattern_origin) / spacing)
        .floor()
        .min(count) as usize;
    surface.set_stroke(None);
    surface.set_fill(Some(fill(side.color)));
    for index in first..=last {
        let dot = RoundedRect {
            x: rule.rect.x,
            y: rule.pattern_origin + index as f32 * spacing - radius,
            width: side.width,
            height: side.width,
            radii: [[radius; 2]; 4],
        };
        if let Some(path) = dot.path() {
            surface.draw_path(&path);
        }
    }
}

fn stroke_column_rule(surface: &mut Surface<'_>, rule: &raikiri_html::ColumnRule, side: Side) {
    let length = rule.pattern_height;
    let natural_dash = 3.0 * side.width;
    let natural_count = ((length + natural_dash) / (2.0 * natural_dash))
        .round()
        .max(1.0);
    let count = natural_count.min(MAX_RULE_SEGMENTS);
    let dash = natural_dash * (natural_count / count);
    let (dash, gap) = if count < 2.0 {
        (length, 0.0)
    } else {
        (dash, (length - count * dash) / (count - 1.0))
    };
    let x = rule.rect.x + side.width / 2.0;
    let mut path = PathBuilder::new();
    path.move_to(x, rule.pattern_origin);
    path.line_to(x, rule.pattern_origin + length);
    if let Some(path) = path.finish() {
        surface.set_fill(None);
        surface.set_stroke(Some(dash_stroke(side, dash, gap)));
        surface.draw_path(&path);
        surface.set_stroke(None);
    }
}

fn resolve_border_color(color: BorderColor, current: CssColor) -> CssColor {
    match color {
        BorderColor::Resolved(color) => color,
        // `currentcolor`, and any color form this painter does not know yet.
        _ => current,
    }
}

/// The quadrilateral that owns one side: its outer edge plus the lines from
/// the outer corners to the inner corners.
fn side_region(outer: &RoundedRect, inner: &RoundedRect, position: Position) -> Option<Path> {
    let (ox0, oy0) = (outer.x, outer.y);
    let (ox1, oy1) = (outer.x + outer.width, outer.y + outer.height);
    let (ix0, iy0) = (inner.x, inner.y);
    let (ix1, iy1) = (inner.x + inner.width, inner.y + inner.height);
    let points = match position {
        Position::Top => [(ox0, oy0), (ox1, oy0), (ix1, iy0), (ix0, iy0)],
        Position::Right => [(ox1, oy0), (ox1, oy1), (ix1, iy1), (ix1, iy0)],
        Position::Bottom => [(ox1, oy1), (ox0, oy1), (ix0, iy1), (ix1, iy1)],
        Position::Left => [(ox0, oy1), (ox0, oy0), (ix0, iy0), (ix0, iy1)],
    };
    polygon(&points)
}

/// Paint one side inside its region (already clipped).
fn paint_side(
    surface: &mut Surface<'_>,
    outer: &RoundedRect,
    inner: &RoundedRect,
    widths: Edges,
    position: Position,
    side: Side,
) {
    match side.style {
        BorderStyle::Double => paint_double(surface, outer, widths, side.width, side.color),
        // CSS Backgrounds 3 §3.2 leaves the colors of the 3D styles to the
        // UA; the lit and shaded halves follow common browser practice.
        BorderStyle::Groove | BorderStyle::Ridge => {
            let middle = outer.inset(widths.scale(0.5));
            let (light, dark) = (lighten(side.color), darken(side.color));
            // Groove looks carved in: the outer half of the top and left
            // sides is shaded. Ridge is the reverse.
            let outer_dark = (side.style == BorderStyle::Groove) == position.is_top_or_left();
            let (outer_color, inner_color) = if outer_dark {
                (dark, light)
            } else {
                (light, dark)
            };
            fill_ring(surface, outer, &middle, outer_color);
            fill_ring(surface, &middle, inner, inner_color);
        }
        BorderStyle::Inset | BorderStyle::Outset => {
            let shaded = (side.style == BorderStyle::Inset) == position.is_top_or_left();
            let color = if shaded {
                darken(side.color)
            } else {
                lighten(side.color)
            };
            fill_ring(surface, outer, inner, color);
        }
        BorderStyle::Dashed | BorderStyle::Dotted => {
            if outer.is_rounded() {
                // The dashes follow the corner curves; the ring keeps the
                // strokes of a wider neighbor out of this side's area.
                let Some(area) = ring(outer, inner) else {
                    return;
                };
                surface.push_clip_path(&area, &FillRule::EvenOdd);
                stroke_rounded(surface, outer, widths, side);
                surface.pop();
            } else {
                stroke_straight(surface, outer, widths, position, side);
            }
        }
        // `solid`, and any style this painter does not know yet.
        _ => fill_ring(surface, outer, inner, side.color),
    }
}

fn fill_ring(surface: &mut Surface<'_>, outer: &RoundedRect, inner: &RoundedRect, color: CssColor) {
    if color.a == 0 {
        return;
    }
    if let Some(path) = ring(outer, inner) {
        surface.set_fill(Some(krilla::paint::Fill {
            rule: FillRule::EvenOdd,
            ..fill(color)
        }));
        surface.draw_path(&path);
    }
}

/// `double`: two lines with a gap between them, the three taking a third of
/// the border width each. Below 3px there is no room for a visible gap, so
/// the side is drawn solid, as browsers do. `width` is the width of the
/// side being painted (each side is painted inside its own region).
fn paint_double(
    surface: &mut Surface<'_>,
    outer: &RoundedRect,
    widths: Edges,
    width: f32,
    color: CssColor,
) {
    let inner = outer.inset(widths);
    if width < 3.0 {
        return fill_ring(surface, outer, &inner, color);
    }
    let first = outer.inset(widths.scale(1.0 / 3.0));
    let second = outer.inset(widths.scale(2.0 / 3.0));
    fill_ring(surface, outer, &first, color);
    fill_ring(surface, &second, &inner, color);
}

/// Dash pattern for a stroke of `width`. CSS Backgrounds 3 §3.2 leaves the
/// dash and gap lengths to the UA: dashes are three widths long with equal
/// gaps, dots are round with one width between them.
fn dash_stroke(side: Side, dash: f32, gap: f32) -> Stroke {
    let dotted = side.style == BorderStyle::Dotted;
    Stroke {
        paint: rgb::Color::new(side.color.r, side.color.g, side.color.b).into(),
        width: side.width,
        opacity: NormalizedF32::new(f32::from(side.color.a) / 255.0).unwrap_or(NormalizedF32::ONE),
        line_cap: if dotted {
            LineCap::Round
        } else {
            LineCap::Butt
        },
        dash: Some(StrokeDash {
            array: vec![dash, gap],
            offset: 0.0,
        }),
        ..Default::default()
    }
}

/// Stroke the center line of the border area of a rounded box. Used both
/// for four identical sides and, clipped, for one side.
fn stroke_rounded(surface: &mut Surface<'_>, outer: &RoundedRect, widths: Edges, side: Side) {
    let center = outer.inset(widths.scale(0.5));
    let Some(path) = center.path() else {
        return;
    };
    // Fit a whole number of dashes or dots around the closed outline, so
    // the pattern does not collide where it starts and ends.
    let w = side.width;
    let perimeter = perimeter(&center);
    let stroke = if side.style == BorderStyle::Dotted {
        let count = (perimeter / (2.0 * w)).round().max(1.0);
        dash_stroke(side, 0.0, perimeter / count)
    } else {
        let count = (perimeter / (6.0 * w)).round().max(1.0);
        let period = perimeter / count;
        dash_stroke(side, period / 2.0, period / 2.0)
    };
    surface.set_fill(None);
    surface.set_stroke(Some(stroke));
    surface.draw_path(&path);
    surface.set_stroke(None);
}

/// Length of the outline of `shape`, with Ramanujan's approximation for the
/// quarter ellipses.
fn perimeter(shape: &RoundedRect) -> f32 {
    let mut length = 2.0 * (shape.width + shape.height);
    for [rx, ry] in shape.radii {
        if rx > 0.0 && ry > 0.0 {
            let h = ((rx - ry) / (rx + ry)).powi(2);
            let ellipse = std::f32::consts::PI
                * (rx + ry)
                * (1.0 + 3.0 * h / (10.0 + (4.0 - 3.0 * h).sqrt()));
            length += ellipse / 4.0 - rx - ry;
        }
    }
    length
}

/// Stroke one straight side, spacing the dashes or dots so that the side
/// starts and ends with one.
fn stroke_straight(
    surface: &mut Surface<'_>,
    outer: &RoundedRect,
    widths: Edges,
    position: Position,
    side: Side,
) {
    let w = side.width;
    let (x0, y0) = (outer.x, outer.y);
    let (x1, y1) = (outer.x + outer.width, outer.y + outer.height);
    // The side's center line from one corner to the other, along the side.
    // Dots start at the center of each corner square; dashes at the edge.
    let dotted = side.style == BorderStyle::Dotted;
    let ((ax, ay), (bx, by)) = match position {
        Position::Top => {
            let y = y0 + w / 2.0;
            if dotted {
                ((x0 + widths.left / 2.0, y), (x1 - widths.right / 2.0, y))
            } else {
                ((x0, y), (x1, y))
            }
        }
        Position::Bottom => {
            let y = y1 - w / 2.0;
            if dotted {
                ((x0 + widths.left / 2.0, y), (x1 - widths.right / 2.0, y))
            } else {
                ((x0, y), (x1, y))
            }
        }
        Position::Left => {
            let x = x0 + w / 2.0;
            if dotted {
                ((x, y0 + widths.top / 2.0), (x, y1 - widths.bottom / 2.0))
            } else {
                ((x, y0), (x, y1))
            }
        }
        Position::Right => {
            let x = x1 - w / 2.0;
            if dotted {
                ((x, y0 + widths.top / 2.0), (x, y1 - widths.bottom / 2.0))
            } else {
                ((x, y0), (x, y1))
            }
        }
    };
    let length = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
    let (mut bx, mut by) = (bx, by);
    let stroke = if dotted {
        // `n` dots with equal spacing, one at each end. The line goes on
        // for half a space so that rounding cannot drop the last dot.
        let count = (length / (2.0 * w)).round().max(1.0);
        let spacing = length / count;
        if length > 0.0 {
            bx += (bx - ax) / length * spacing / 2.0;
            by += (by - ay) / length * spacing / 2.0;
        }
        dash_stroke(side, 0.0, spacing)
    } else {
        // `n` dashes and `n - 1` gaps; the gaps absorb the remainder.
        let dash = 3.0 * w;
        let count = ((length + dash) / (2.0 * dash)).round().max(1.0);
        if count < 2.0 {
            dash_stroke(side, length, 0.0)
        } else {
            dash_stroke(side, dash, (length - count * dash) / (count - 1.0))
        }
    };
    let mut builder = PathBuilder::new();
    builder.move_to(ax, ay);
    builder.line_to(bx, by);
    if let Some(path) = builder.finish() {
        surface.set_fill(None);
        surface.set_stroke(Some(stroke));
        surface.draw_path(&path);
        surface.set_stroke(None);
    }
}

fn lighten(color: CssColor) -> CssColor {
    let mix = |c: u8| c + ((255 - c) / 2);
    CssColor {
        r: mix(color.r),
        g: mix(color.g),
        b: mix(color.b),
        ..color
    }
}

fn darken(color: CssColor) -> CssColor {
    let mix = |c: u8| c / 2;
    CssColor {
        r: mix(color.r),
        g: mix(color.g),
        b: mix(color.b),
        ..color
    }
}

#[cfg(test)]
mod tests;
