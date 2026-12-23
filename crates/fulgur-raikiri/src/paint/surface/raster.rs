//! Compact regularly spaced backgrounds before recording the page.
use crate::paint::tiling;
use yuba::geom::{Size, Transform};

#[derive(Default)]
pub(crate) enum RasterPlacement {
    #[default]
    Single,
    Individual {
        columns: Vec<f64>,
        rows: Vec<f64>,
    },
    Pattern(tiling::TilePattern),
}

impl RasterPlacement {
    pub(in crate::paint) fn background(
        columns: Vec<f64>,
        rows: Vec<f64>,
        width: f64,
        height: f64,
    ) -> fulgur_core::Result<Self> {
        // Keep small grids as individual images to avoid pattern seams.
        if columns.len().saturating_mul(rows.len()) > 64 {
            match tiling::layout(&columns, &rows, width, height) {
                tiling::Layout::Pattern(pattern) => return Ok(Self::Pattern(pattern)),
                tiling::Layout::Empty => {
                    return Err(fulgur_core::Error::PdfGeneration(
                        "irregular image grid exceeds tile budget".into(),
                    ));
                }
                tiling::Layout::Individual => {}
            }
        }
        Ok(Self::Individual { columns, rows })
    }

    pub(in crate::paint) fn replay(
        &self,
        surface: &mut krilla::surface::Surface<'_>,
        image: krilla::image::Image,
        size: Size,
    ) {
        let size = super::compat_size(size);
        match self {
            Self::Single => surface.draw_image(image, size),
            Self::Individual { columns, rows } => {
                for y in rows {
                    for x in columns {
                        surface.push_transform(&krilla::geom::Transform::from_translate(
                            *x as f32, *y as f32,
                        ));
                        surface.draw_image(image.clone(), size);
                        surface.pop();
                    }
                }
            }
            Self::Pattern(pattern) => {
                pattern.replay(surface, &mut |tile| tile.draw_image(image.clone(), size))
            }
        }
    }

    pub(crate) fn emit<W: std::io::Write>(
        &self,
        page: &mut yuba::Page<'_, W>,
        image: yuba::ImageId,
        size: Size,
        ctm: Transform,
        can_flush: bool,
    ) -> std::io::Result<()> {
        let bounds = yuba::PageBox::new(0., 0., size.width(), size.height());
        let draw = |p: &mut yuba::Page<'_, W>, x: f32, y: f32| {
            // CSS image coordinates are top-down, PDF image space is bottom-up.
            p.content()
                .save_state()
                .transform([1., 0., 0., -1., x, y + size.height()]);
            p.draw_image(image, bounds)?;
            p.content().restore_state();
            Ok(())
        };
        match self {
            Self::Single => draw(page, 0., 0.),
            Self::Individual { columns, rows } => {
                let points = rows
                    .iter()
                    .flat_map(|y| columns.iter().map(move |x| (*x as f32, *y as f32)));
                for (i, (x, y)) in points.enumerate() {
                    if can_flush && i > 0 && i % 1024 == 0 {
                        page.flush_content()?;
                    }
                    draw(page, x, y)?;
                }
                Ok(())
            }
            Self::Pattern(pattern) => pattern.emit(page, bounds, ctm, |tile| draw(tile, 0., 0.)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raster_grid_retains_axes_only_for_individual_draws() {
        let grid = |n: usize, uneven: bool| {
            let mut x: Vec<_> = (0..n).map(|i| i as f64 * 2.).collect();
            if uneven {
                x[2] += 0.25;
            }
            RasterPlacement::background(x, vec![4.], 1., 1.)
        };
        for (n, uneven) in [(8, false), (1025, true)] {
            let RasterPlacement::Individual { columns, .. } = grid(n, uneven).unwrap() else {
                panic!("expected individual tiles");
            };
            assert_eq!(columns.len(), n);
        }
        assert!(matches!(
            grid(100_001, false),
            Ok(RasterPlacement::Pattern(_))
        ));
        assert!(grid(100_001, true).is_err());
    }
}
