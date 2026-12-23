//! Repeated tiles of an image, drawn one by one or through one tiling
//! pattern.

use super::shape::RoundedRect;
use krilla::geom::Transform;
use krilla::num::NormalizedF32;
use krilla::paint::{Fill, FillRule, Pattern};
use krilla::surface::Surface;

/// Grids with more tiles than this are drawn through one tiling pattern
/// instead of one placement per tile. A few tiles are drawn one by one,
/// which avoids the seams some viewers show between pattern cells.
const PATTERN_MIN_TILES: usize = 5;

/// The most tiles of an unevenly spaced grid drawn one by one; a larger
/// grid draws nothing.
const MAX_SINGLE_TILES: usize = 100_000;

/// Draw a tile of `width` x `height` at every position of the grid
/// `(xs, ys)`, where each position is the top left corner of a tile.
/// `draw_tile` draws one tile with its top left corner at the origin.
pub(super) fn draw(
    surface: &mut Surface<'_>,
    (xs, ys): (&[f64], &[f64]),
    (width, height): (f64, f64),
    draw_tile: &mut dyn FnMut(&mut Surface<'_>),
) {
    match layout(xs, ys, width, height) {
        Layout::Pattern { area, step } => draw_pattern(surface, area, step, draw_tile),
        Layout::Individual => {
            for y in ys {
                for x in xs {
                    surface.push_transform(&Transform::from_translate(*x as f32, *y as f32));
                    draw_tile(surface);
                    surface.pop();
                }
            }
        }
        Layout::Empty => {}
    }
}

/// The distance between consecutive tile edges when they are evenly
/// spaced, `Some(0.0)` for a single tile, and `None` otherwise.
fn uniform_step(edges: &[f64]) -> Option<f64> {
    let [first, second, ..] = edges else {
        return Some(0.0);
    };
    let step = second - first;
    let tolerance = step.abs() * 1e-6;
    edges
        .windows(2)
        .all(|pair| (pair[1] - pair[0] - step).abs() <= tolerance)
        .then_some(step)
}

pub(super) enum Layout {
    Pattern { area: RoundedRect, step: [f32; 2] },
    Individual,
    Empty,
}

/// A single cell on an axis uses its own size as the repeat interval.
/// Limit painting to the actual grid so no-repeat and space retain their gaps.
pub(super) fn layout(xs: &[f64], ys: &[f64], width: f64, height: f64) -> Layout {
    let count = xs.len().saturating_mul(ys.len());
    if count >= PATTERN_MIN_TILES
        && let Some((dx, dy)) = uniform_step(xs).zip(uniform_step(ys))
    {
        let area = RoundedRect::rect(
            xs[0] as f32,
            ys[0] as f32,
            (xs[xs.len() - 1] - xs[0] + width) as f32,
            (ys[ys.len() - 1] - ys[0] + height) as f32,
        );
        let step = [
            if dx > 0. { dx } else { width } as f32,
            if dy > 0. { dy } else { height } as f32,
        ];
        Layout::Pattern { area, step }
    } else if count <= MAX_SINGLE_TILES {
        Layout::Individual
    } else {
        Layout::Empty
    }
}

fn draw_pattern(
    surface: &mut Surface<'_>,
    area: RoundedRect,
    [width, height]: [f32; 2],
    draw_tile: &mut dyn FnMut(&mut Surface<'_>),
) {
    let Some(tiles) = super::surface::compat_box(area) else {
        return;
    };
    let mut builder = surface.stream_builder();
    {
        let mut cell = builder.surface();
        draw_tile(&mut cell);
        cell.finish();
    }
    let pattern = Pattern {
        stream: builder.finish(),
        transform: Transform::from_translate(area.x, area.y),
        width,
        height,
    };
    surface.set_fill(Some(Fill {
        paint: pattern.into(),
        opacity: NormalizedF32::ONE,
        rule: FillRule::NonZero,
    }));
    surface.draw_path(&tiles);
    surface.set_fill(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_steps_need_evenly_spaced_edges() {
        assert_eq!(uniform_step(&[5.0]), Some(0.0));
        assert_eq!(uniform_step(&[0.0, 2.0, 4.0]), Some(2.0));
        assert_eq!(uniform_step(&[0.0, 2.0, 5.0]), None);
    }
}
