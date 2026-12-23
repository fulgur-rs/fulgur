//! Border images (CSS Backgrounds 3 §6).
//!
//! Raikiri computes the nine parts of the image and their tiles
//! ([`border_image_geometry`]); this module draws each tile as the part's
//! rectangle of the sized image, clipped to the part's area.

use super::shape::{Edges, RoundedRect, Slice};
use super::surface::{Area, Surface};
use super::{border, gradient, raster, tiling};
use fulgur_core::Result;
use krilla::geom::{Size, Transform};
use krilla::image::Image;
use krilla::num::NormalizedF32;
use krilla::paint::{Fill, FillRule, Paint};
use raikiri_html::PaintRect;
use raikiri_html::computed::{ComputedBackgroundImage, ComputedValues, Sides};
use raikiri_html::image_geometry::{BorderImageGeometry, BorderImagePart, border_image_geometry};
use raikiri_traits::DecodedImage;
use std::{io::Write, sync::Arc};
use yuba::{PageBox, geom::Transform as Matrix};

/// What one tile draws: the sized image, or a gradient over its box.
enum Source {
    Image(Image),
    Gradient(Paint),
}

/// Draw the border image of the box fragment `rect`, whose broken edges
/// are `slice`. Returns whether the image replaces the border styles: true
/// for an available image even when no part is drawn (§6.1), false for no
/// image or one that cannot be fetched or decoded, so that the caller
/// draws the borders instead.
///
/// A broken edge has no border width, so number widths and outsets on it
/// count as zero and the fragment shows the image only on the edges it
/// keeps.
pub(super) fn paint(
    surface: &mut Surface<'_>,
    raster: &mut raster::RasterCache<'_>,
    rect: PaintRect,
    slice: Slice,
    style: &ComputedValues,
) -> Result<bool> {
    let image = &style.border_image;
    let widths = slice.edges(border::widths(style));
    let geometry = |natural| {
        border_image_geometry(
            (
                f64::from(rect.x),
                f64::from(rect.y),
                f64::from(rect.width),
                f64::from(rect.height),
            ),
            sides(widths),
            image,
            natural,
        )
    };
    match &image.source {
        ComputedBackgroundImage::Url(url) => {
            let Some((url, natural)) = raster.natural_size(url) else {
                return Ok(false);
            };
            let Some(geometry) = geometry(Some(natural)) else {
                return Ok(true);
            };
            let (width, height) = geometry.image_size;
            if surface.recording() {
                let Some(pixels) = raster.sized_pixels(&url, width as f32, height as f32) else {
                    return Ok(false);
                };
                surface.capture_border(Border {
                    geometry,
                    source: Native::Pixels(pixels),
                });
                return Ok(true);
            }
            let Some(image) = raster.sized_image(&url, width as f32, height as f32)? else {
                return Ok(false);
            };
            draw(surface.compatibility(), &geometry, &Source::Image(image));
            Ok(true)
        }
        ComputedBackgroundImage::Gradient(gradient) => {
            let Some(geometry) = geometry(None) else {
                return Ok(true);
            };
            let (width, height) = geometry.image_size;
            let area = RoundedRect::rect(0.0, 0.0, width as f32, height as f32);
            if let Some(g) = gradient::resolve(gradient, &area, style.color) {
                if surface.recording() && g.supported() {
                    surface.capture_border(Border {
                        geometry,
                        source: Native::Gradient(g),
                    });
                } else {
                    draw(
                        surface.compatibility(),
                        &geometry,
                        &Source::Gradient(g.compatibility()),
                    );
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn sides(edges: Edges) -> Sides<f64> {
    Sides {
        top: f64::from(edges.top),
        right: f64::from(edges.right),
        bottom: f64::from(edges.bottom),
        left: f64::from(edges.left),
    }
}

/// Draw every tile of every part of `geometry`.
fn draw(
    surface: &mut krilla::surface::Surface<'_>,
    geometry: &BorderImageGeometry,
    source: &Source,
) {
    let (image_width, image_height) = geometry.image_size;
    let Some(image_size) = Size::from_wh(image_width as f32, image_height as f32) else {
        return;
    };
    for part in &geometry.parts {
        let (area_x, area_y, area_w, area_h) = part.area;
        // Raikiri only returns non-empty parts of a non-empty image, with a
        // bounded number of tiles each.
        let Some(area) = super::surface::compat_box(RoundedRect::rect(
            area_x as f32,
            area_y as f32,
            area_w as f32,
            area_h as f32,
        )) else {
            continue;
        };
        surface.push_clip_path(&area, &FillRule::NonZero);
        tiling::draw(
            surface,
            (&part.x, &part.y),
            (part.tile_width, part.tile_height),
            &mut |tile| draw_tile(tile, part, source, image_size),
        );
        surface.pop();
    }
}

/// Draw one tile of `part` with its top left corner at the origin.
fn draw_tile(
    surface: &mut krilla::surface::Surface<'_>,
    part: &BorderImagePart,
    source: &Source,
    image_size: Size,
) {
    let (src_x, src_y, src_w, src_h) = part.source;
    let Some(source_rect) = super::surface::compat_box(RoundedRect::rect(
        src_x as f32,
        src_y as f32,
        src_w as f32,
        src_h as f32,
    )) else {
        return;
    };
    let [a, b, c, d, e, f] = tile_matrix(part);
    surface.push_transform(&Transform::from_row(a, b, c, d, e, f));
    match source {
        Source::Image(image) => {
            surface.push_clip_path(&source_rect, &FillRule::NonZero);
            surface.draw_image(image.clone(), image_size);
            surface.pop();
        }
        Source::Gradient(paint) => {
            surface.set_fill(Some(Fill {
                paint: paint.clone(),
                opacity: NormalizedF32::ONE,
                rule: FillRule::NonZero,
            }));
            surface.draw_path(&source_rect);
        }
    }
    surface.pop();
}

#[cfg(test)]
mod tests;

/// Map a rectangle in the original image onto one tile at the origin.
fn tile_matrix(part: &BorderImagePart) -> [f32; 6] {
    let (x, y, w, h) = part.source;
    let sx = part.tile_width / w;
    let sy = part.tile_height / h;
    [
        sx as f32,
        0.,
        0.,
        sy as f32,
        (-x * sx) as f32,
        (-y * sy) as f32,
    ]
}

pub(crate) struct Border {
    geometry: BorderImageGeometry,
    source: Native,
}
enum Native {
    Pixels(Arc<DecodedImage>),
    Gradient(gradient::Resolved),
}

enum Resource {
    Image(yuba::ImageId),
    Group(yuba::Group),
}

impl Border {
    pub(in crate::paint) fn replay(self, surface: &mut krilla::surface::Surface<'_>) -> Result<()> {
        let source = match self.source {
            Native::Pixels(pixels) => Source::Image(raster::krilla_image(&pixels, true)?),
            Native::Gradient(g) => Source::Gradient(g.compatibility()),
        };
        draw(surface, &self.geometry, &source);
        Ok(())
    }

    pub(crate) fn pixels(&self) -> Option<&Arc<DecodedImage>> {
        match &self.source {
            Native::Pixels(p) => Some(p),
            _ => None,
        }
    }
    pub(crate) fn register<W: Write>(
        &self,
        doc: &mut yuba::Document<W>,
        gradients: &mut Vec<gradient::GradientIds>,
    ) -> std::io::Result<()> {
        if let Native::Gradient(g) = &self.source {
            let (w, h) = self.geometry.image_size;
            gradients.push(g.register(doc, || {
                yuba::geom::Rect::from_xywh(0., 0., w as f32, h as f32)
                    .ok_or_else(|| std::io::Error::other("invalid border dimensions"))
            })?);
        }
        Ok(())
    }

    pub(crate) fn emit<W: Write>(
        self,
        page: &mut yuba::Page<'_, W>,
        ctm: Matrix,
        gradients: &mut impl Iterator<Item = gradient::GradientIds>,
        image: impl FnOnce(&Arc<DecodedImage>) -> yuba::ImageId,
    ) -> std::io::Result<()> {
        let (w, h) = self.geometry.image_size;
        let bounds = PageBox::new(0., 0., w as f32, h as f32);
        let resource = match self.source {
            Native::Pixels(p) => Resource::Image(image(&p)),
            Native::Gradient(g) => {
                // Resolve the entire image once. Every slice must use the
                // same interpolation domain, including its opacity mask.
                page.begin_group(bounds)?;
                let area = Area::Box(RoundedRect::rect(0., 0., w as f32, h as f32));
                gradient::Layer::for_path(g, area, None).emit(
                    page,
                    gradients.next().expect("registered border gradient"),
                    Matrix::identity(),
                )?;
                Resource::Group(page.end_group(Default::default())?)
            }
        };
        for part in &self.geometry.parts {
            let (x, y, w, h) = part.area;
            page.content()
                .save_state()
                .rect(x as f32, y as f32, w as f32, h as f32)
                .clip_nonzero()
                .end_path();
            match tiling::layout(&part.x, &part.y, part.tile_width, part.tile_height) {
                tiling::Layout::Empty => {}
                tiling::Layout::Individual => {
                    for &y in &part.y {
                        for &x in &part.x {
                            page.content()
                                .save_state()
                                .transform([1., 0., 0., 1., x as f32, y as f32]);
                            resource.tile(page, part, bounds)?;
                            page.content().restore_state();
                        }
                    }
                }
                tiling::Layout::Pattern { area, step } => {
                    if let Some(path) = area.path() {
                        let cell =
                            PageBox::new(0., 0., part.tile_width as f32, part.tile_height as f32);
                        let pattern = page.create_pattern(
                            cell,
                            step,
                            ctm.pre_translate(area.x, area.y),
                            |tile| resource.tile(tile, part, bounds),
                        )?;
                        page.fill_pattern(&pattern, &path, yuba::paint::FillRule::NonZero)?;
                    }
                }
            }
            page.content().restore_state();
        }
        Ok(())
    }
}

impl Resource {
    fn tile<W: Write>(
        &self,
        page: &mut yuba::Page<'_, W>,
        part: &BorderImagePart,
        bounds: PageBox,
    ) -> std::io::Result<()> {
        let (x, y, w, h) = part.source;
        page.content()
            .save_state()
            .transform(tile_matrix(part))
            .rect(x as f32, y as f32, w as f32, h as f32)
            .clip_nonzero()
            .end_path();
        match self {
            Self::Image(id) => {
                page.content().transform([1., 0., 0., -1., 0., bounds.y2]);
                page.draw_image(*id, bounds)?;
            }
            Self::Group(group) => page.draw_group(group)?,
        }
        page.content().restore_state();
        Ok(())
    }
}
