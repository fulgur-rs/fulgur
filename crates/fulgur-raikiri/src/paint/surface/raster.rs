//! Compact regularly spaced backgrounds before recording the page.
use crate::paint::tiling::Grid;
#[cfg(feature = "legacy")]
use krilla::image::{BitsPerComponent, CustomImage, Image, ImageColorspace};
use raikiri_traits::DecodedImage;
#[cfg(not(feature = "legacy"))]
use std::sync::Arc;
#[cfg(feature = "legacy")]
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};
use yuba::geom::{Size, Transform};

/// Only the immediate renderer needs split channels. The weak reference
/// keeps the allocation address unique without holding the original RGBA.
#[derive(Default)]
#[cfg(feature = "legacy")]
pub(super) struct Pictures {
    converted: HashMap<(usize, bool), (Weak<DecodedImage>, krilla::image::Image)>,
}

impl super::Surface<'_> {
    /// Shadows are generated for a single placement. Do not cache their channels.
    pub(in crate::paint) fn shadow_picture(
        &mut self,
        rgba: Vec<u8>,
        width: u32,
        height: u32,
        size: Size,
    ) {
        if let Some(ops) = self.ops() {
            ops.push(super::Op::Raster {
                pixels: Arc::new(DecodedImage::new(width, height, rgba)),
                size,
                grid: RasterPlacement::Single,
                interpolate: false,
            });
        } else {
            #[cfg(feature = "legacy")]
            self.compatibility().draw_image(
                Image::from_rgba8(rgba, width, height),
                super::compat_size(size),
            );
        }
    }

    pub(in crate::paint) fn picture(
        &mut self,
        pixels: &Arc<DecodedImage>,
        size: Size,
        smooth: bool,
    ) -> fulgur_core::Result<()> {
        self.place_picture(pixels, size, RasterPlacement::Single, smooth)
    }

    pub(in crate::paint) fn place_picture(
        &mut self,
        pixels: &Arc<DecodedImage>,
        size: Size,
        grid: RasterPlacement,
        smooth: bool,
    ) -> fulgur_core::Result<()> {
        if !crate::paint::raster::valid_rgba(pixels) {
            return Err(fulgur_core::Error::PdfGeneration(
                "invalid RGBA image dimensions".into(),
            ));
        }
        if let Some(ops) = self.ops() {
            ops.push(super::Op::Raster {
                pixels: pixels.clone(),
                size,
                grid,
                interpolate: smooth,
            });
        } else {
            #[cfg(feature = "legacy")]
            {
                let image = self.converted_picture(pixels, smooth)?;
                grid.replay(self.compatibility(), image, size);
            }
        }
        Ok(())
    }

    #[cfg(feature = "legacy")]
    pub(in crate::paint) fn converted_picture(
        &mut self,
        pixels: &Arc<DecodedImage>,
        smooth: bool,
    ) -> fulgur_core::Result<Image> {
        let key = (Arc::as_ptr(pixels) as usize, smooth);
        let super::Output::Immediate(inner) = &mut self.output else {
            unreachable!("recorded images retain their source pixels");
        };
        let pictures = &mut inner.pictures;
        let image = match pictures.converted.entry(key) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.get().1.clone(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let image = split_channels(pixels, smooth)?;
                entry.insert((Arc::downgrade(pixels), image.clone()));
                image
            }
        };
        Ok(image)
    }

    #[cfg(feature = "legacy")]
    #[cfg(test)]
    pub(in crate::paint) fn converted_pictures(&self) -> usize {
        match &self.output {
            super::Output::Immediate(inner) => inner.pictures.converted.len(),
            super::Output::Record(_) => 0,
        }
    }
}

#[derive(Clone, Hash)]
#[cfg(feature = "legacy")]
struct Pixels {
    width: u32,
    height: u32,
    colors: Arc<Vec<u8>>,
    alpha: Option<Arc<Vec<u8>>>,
}

#[cfg(feature = "legacy")]
impl CustomImage for Pixels {
    fn color_channel(&self) -> &[u8] {
        self.colors.as_slice()
    }
    fn alpha_channel(&self) -> Option<&[u8]> {
        self.alpha.as_ref().map(|alpha| alpha.as_slice())
    }
    fn bits_per_component(&self) -> BitsPerComponent {
        BitsPerComponent::Eight
    }
    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    fn icc_profile(&self) -> Option<&[u8]> {
        None
    }
    fn color_space(&self) -> ImageColorspace {
        ImageColorspace::Rgb
    }
}

/// The Krilla image of straight RGBA8 `pixels`. The color and alpha
/// channels are split once for PDF, so repeated placements should share the
/// returned image. `interpolate` asks viewers to smooth it when scaled.
#[cfg(feature = "legacy")]
fn split_channels(pixels: &DecodedImage, interpolate: bool) -> fulgur_core::Result<Image> {
    // Both placement and background lookup have validated the RGBA dimensions.
    let count = pixels.rgba.len() / 4;
    let mut colors = Vec::with_capacity(count * 3);
    let has_alpha = pixels
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .any(|pixel| pixel[3] != 255);
    let mut alpha = has_alpha.then(|| Vec::with_capacity(count));
    for pixel in pixels.rgba.as_chunks::<4>().0 {
        colors.extend_from_slice(&pixel[..3]);
        if let Some(alpha) = &mut alpha {
            alpha.push(pixel[3]);
        }
    }
    Image::from_custom(
        Pixels {
            width: pixels.width,
            height: pixels.height,
            colors: Arc::new(colors),
            alpha: alpha.map(Arc::new),
        },
        interpolate,
    )
    .map_err(fulgur_core::Error::PdfGeneration)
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

    #[cfg(feature = "legacy")]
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
        image: crate::images::NativeImage,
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
            image.draw(p, bounds)?;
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
