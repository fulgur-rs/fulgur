//! Compact regularly spaced backgrounds before recording the page.
use crate::paint::tiling::Grid;
use raikiri_traits::DecodedImage;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};
use yuba::geom::{Size, Transform};

/// Only the immediate renderer needs split channels. The weak reference
/// keeps the allocation address unique without holding the original RGBA.
#[derive(Default)]
pub(super) struct Pictures {
    converted: HashMap<(usize, bool), (Weak<DecodedImage>, krilla::image::Image)>,
}

impl super::Surface<'_> {
    pub(in crate::paint) fn picture(
        &mut self,
        pixels: &Arc<DecodedImage>,
        size: Size,
        smooth: bool,
    ) -> fulgur_core::Result<()> {
        if !crate::paint::raster::valid_rgba(pixels) {
            return Err(fulgur_core::Error::PdfGeneration(
                "invalid RGBA image dimensions".into(),
            ));
        }
        if self.capture_raster(pixels, size, None, smooth) {
            return Ok(());
        }
        let key = (Arc::as_ptr(pixels) as usize, smooth);
        let pictures = self.pictures.get_or_insert_with(Default::default);
        let image = match pictures.converted.entry(key) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.get().1.clone(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let image = crate::paint::raster::krilla_image(pixels, smooth)?;
                entry.insert((Arc::downgrade(pixels), image.clone()));
                image
            }
        };
        self.draw_image(image, size);
        Ok(())
    }

    #[cfg(test)]
    pub(in crate::paint) fn converted_pictures(&self) -> usize {
        self.pictures
            .as_ref()
            .map_or(0, |cache| cache.converted.len())
    }
}

#[derive(Default)]
pub(crate) enum RasterPlacement {
    #[default]
    Single,
    Background(Grid),
}

impl RasterPlacement {
    pub(in crate::paint) fn background(
        columns: Vec<f64>,
        rows: Vec<f64>,
        width: f64,
        height: f64,
    ) -> fulgur_core::Result<Self> {
        // Keep small grids as individual images to avoid pattern seams.
        let grid = Grid::with_threshold(columns, rows, width, height, 65)?;
        Ok(Self::Background(grid))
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
            Self::Background(grid) => {
                grid.replay(surface, &mut |tile| tile.draw_image(image.clone(), size))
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
            Self::Background(Grid::Individual { columns, rows }) => {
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
            Self::Background(Grid::Pattern(pattern)) => {
                pattern.emit(page, ctm, |tile| draw(tile, 0., 0.))
            }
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
            let RasterPlacement::Background(Grid::Individual { columns, .. }) =
                grid(n, uneven).unwrap()
            else {
                panic!("expected individual tiles");
            };
            assert_eq!(columns.len(), n);
        }
        assert!(matches!(
            grid(100_001, false),
            Ok(RasterPlacement::Background(Grid::Pattern(_)))
        ));
        assert!(grid(100_001, true).is_err());
    }
}
