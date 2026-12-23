//! Repeated tiles of an image, drawn one by one or through one tiling
//! pattern.

#[cfg(feature = "legacy")]
use super::shape::RoundedRect;
#[cfg(feature = "legacy")]
use krilla::geom::Transform;
#[cfg(feature = "legacy")]
use krilla::num::NormalizedF32;
#[cfg(feature = "legacy")]
use krilla::paint::{Fill, FillRule, Pattern};
#[cfg(feature = "legacy")]
use krilla::surface::Surface;

/// Grids with at least this many tiles are drawn through one tiling pattern
/// instead of one placement per tile. A few tiles are drawn one by one,
/// which avoids the seams some viewers show between pattern cells.
const PATTERN_MIN_TILES: usize = 5;

/// Limit work only when the positions cannot be encoded as a pattern.
const MAX_SINGLE_TILES: usize = 100_000;

/// The distance between consecutive tile edges when they are evenly
/// spaced, `Some(0.0)` for a single tile, and `None` otherwise.
fn uniform_step(edges: &[f64]) -> Option<f64> {
    let [first, second, ..] = edges else {
        return Some(0.0);
    };
    let step = second - first;
    if step <= 0. || !step.is_finite() {
        return None;
    }
    let tolerance = step.abs() * 1e-6;
    edges
        .windows(2)
        .all(|pair| (pair[1] - pair[0] - step).abs() <= tolerance)
        .then_some(step)
}

/// Backgrounds own their axes only for individual draws. Border slices
/// borrow the axes already supplied by the layout engine.
pub(crate) enum Grid<T = Vec<f64>> {
    Pattern(TilePattern),
    Individual { columns: T, rows: T },
}

impl<T: AsRef<[f64]>> Grid<T> {
    pub(super) fn new(columns: T, rows: T, width: f64, height: f64) -> std::io::Result<Self> {
        Self::with_threshold(columns, rows, width, height, PATTERN_MIN_TILES)
    }

    pub(super) fn with_threshold(
        columns: T,
        rows: T,
        width: f64,
        height: f64,
        minimum: usize,
    ) -> std::io::Result<Self> {
        let (xs, ys) = (columns.as_ref(), rows.as_ref());
        let cell = [width as f32, height as f32];
        if !cell.iter().all(|v| v.is_finite() && *v > 0.) {
            return Err(std::io::Error::other("invalid tile dimensions"));
        }
        let count = xs.len().saturating_mul(ys.len());
        if count >= minimum.max(PATTERN_MIN_TILES)
            && let Some((dx, dy)) = uniform_step(xs).zip(uniform_step(ys))
        {
            let area = yuba::geom::Rect::from_xywh(
                xs[0] as f32,
                ys[0] as f32,
                (xs[xs.len() - 1] - xs[0] + width) as f32,
                (ys[ys.len() - 1] - ys[0] + height) as f32,
            )
            .ok_or_else(|| std::io::Error::other("invalid tile bounds"))?;
            let step = [
                if dx > 0. { dx } else { width } as f32,
                if dy > 0. { dy } else { height } as f32,
            ];
            if !step.iter().all(|v| v.is_finite() && *v > 0.) {
                return Err(std::io::Error::other("invalid tile interval"));
            }
            Ok(Self::Pattern(TilePattern { area, step, cell }))
        } else if count <= MAX_SINGLE_TILES {
            if !xs.iter().chain(ys).all(|&v| (v as f32).is_finite()) {
                return Err(std::io::Error::other("invalid tile position"));
            }
            Ok(Self::Individual { columns, rows })
        } else {
            Err(std::io::Error::other("irregular grid exceeds tile budget"))
        }
    }

    #[cfg(feature = "legacy")]
    pub(super) fn replay(&self, surface: &mut Surface<'_>, draw: &mut dyn FnMut(&mut Surface<'_>)) {
        match self {
            Self::Pattern(pattern) => pattern.replay(surface, draw),
            Self::Individual { columns, rows } => {
                for &y in rows.as_ref() {
                    for &x in columns.as_ref() {
                        surface.push_transform(&Transform::from_translate(x as f32, y as f32));
                        draw(surface);
                        surface.pop();
                    }
                }
            }
        }
    }

    pub(super) fn emit<W: std::io::Write>(
        &self,
        page: &mut yuba::Page<'_, W>,
        ctm: yuba::geom::Transform,
        mut draw: impl FnMut(&mut yuba::Page<'_, W>) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        match self {
            Self::Pattern(pattern) => pattern.emit(page, ctm, draw),
            Self::Individual { columns, rows } => {
                for &y in rows.as_ref() {
                    for &x in columns.as_ref() {
                        page.content()
                            .save_state()
                            .transform([1., 0., 0., 1., x as f32, y as f32]);
                        draw(page)?;
                        page.content().restore_state();
                    }
                }
                Ok(())
            }
        }
    }
}

/// A rectangular region covered by one repeated cell. Spacing may include
/// a gap; the cell itself is clipped to the supplied bounds.
pub(crate) struct TilePattern {
    area: yuba::geom::Rect,
    step: [f32; 2],
    cell: [f32; 2],
}

impl TilePattern {
    pub(crate) fn bounds(&self) -> yuba::PageBox {
        yuba::PageBox::new(0., 0., self.cell[0], self.cell[1])
    }

    pub(crate) fn finish<W: std::io::Write>(
        self,
        page: &mut yuba::Page<'_, W>,
        ctm: yuba::geom::Transform,
    ) -> std::io::Result<()> {
        let pattern =
            page.end_group_as_pattern(self.step, ctm.pre_translate(self.area.x(), self.area.y()))?;
        page.fill_pattern_rect(&pattern, self.area)
    }

    pub(super) fn emit<W: std::io::Write>(
        &self,
        page: &mut yuba::Page<'_, W>,
        ctm: yuba::geom::Transform,
        draw: impl FnOnce(&mut yuba::Page<'_, W>) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let pattern = page.create_pattern(
            self.bounds(),
            self.step,
            ctm.pre_translate(self.area.x(), self.area.y()),
            draw,
        )?;
        page.fill_pattern_rect(&pattern, self.area)
    }

    #[cfg(feature = "legacy")]
    pub(super) fn replay(
        &self,
        surface: &mut Surface<'_>,
        draw_tile: &mut dyn FnMut(&mut Surface<'_>),
    ) {
        self.replay_cell(surface, |mut cell| {
            draw_tile(&mut cell);
            cell.finish();
        });
    }

    #[cfg(feature = "legacy")]
    pub(super) fn replay_cell(&self, surface: &mut Surface<'_>, draw: impl FnOnce(Surface<'_>)) {
        let [width, height] = self.step;
        let area = RoundedRect::rect(
            self.area.x(),
            self.area.y(),
            self.area.width(),
            self.area.height(),
        );
        let Some(tiles) = super::surface::compat_box(area) else {
            return;
        };
        let mut builder = surface.stream_builder();
        draw(builder.surface());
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regular_grids_release_positions_and_invalid_grids_report_errors() {
        let mut columns: Vec<_> = (0..100_001).map(f64::from).collect();
        assert!(matches!(
            Grid::new(columns.clone(), vec![0.], 1., 2.),
            Ok(Grid::Pattern(_))
        ));
        columns[5] += 0.25;
        assert!(Grid::new(columns.as_slice(), &[0.][..], 1., 2.).is_err());
        assert!(Grid::new(columns, vec![0.], 1., 2.).is_err());
        assert!(Grid::new(vec![0., 1., 2., 3., 4.], vec![0.], f64::MAX, 1.).is_err());
    }

    #[test]
    fn unrepresentable_steps_and_positions_fail_before_painting() {
        for x in [f64::INFINITY, f64::NAN, f64::MAX] {
            assert!(Grid::new(vec![x], vec![0.], 1., 1.).is_err());
        }
        let tiny = f64::from(f32::from_bits(1)) / 4.;
        assert!(Grid::new(vec![0., tiny], vec![0., 1., 2.], 1., 1.).is_err());
    }

    #[test]
    fn uniform_steps_need_evenly_spaced_edges() {
        assert_eq!(uniform_step(&[5.0]), Some(0.0));
        assert_eq!(uniform_step(&[1., 1., 1.]), None);
        assert_eq!(uniform_step(&[3., 2., 1.]), None);
        assert_eq!(uniform_step(&[0.0, 2.0, 4.0]), Some(2.0));
        assert_eq!(uniform_step(&[0.0, 2.0, 5.0]), None);
    }
}
