//! Cached raster pixels inside the existing page paint stack.

use std::sync::Arc;
use std::{collections::HashMap, rc::Rc};

use super::surface::Surface;
use fulgur_core::Result;
use yuba::geom::{NormalizedF32, Size, Transform};

use raikiri_html::computed::{
    ComputedBackgroundRepeat, ComputedBackgroundSize, ComputedCssPosition, ComputedImageRendering,
    ComputedValues,
};
use raikiri_html::image_geometry::{background_image_dimensions, background_tiles};
use raikiri_html::{
    Fragment, GeneratedImageId, ImageContent, NodeId, Page, PaintRect, PlacedImage, SvgRendering,
};
use raikiri_traits::vector::VectorImage;
use raikiri_traits::{
    DecodedImage, ImageIntrinsicSize, ImagePixelSource, ImageRasterSize, ImageVectorRequest,
};
use url::Url;

use super::svg::rect_clip;
use super::svg::scene;

pub(super) fn valid_rgba(pixels: &DecodedImage) -> bool {
    pixels.width != 0
        && pixels.height != 0
        && (pixels.width as usize)
            .checked_mul(pixels.height as usize)
            .and_then(|count| count.checked_mul(4))
            == Some(pixels.rgba.len())
}

/// Above this threshold, reuse a single vector cell on regular grids.
/// Irregular grids keep the raster fallback to avoid expanding the scene.
const DIRECT_VECTOR_TILES: usize = 64;

/// Raster interpolation and SVG policy of the element owning an image.
#[derive(Clone, Copy)]
pub(super) struct ImageChoice {
    pub rendering: SvgRendering,
    smooth: bool,
    /// Device pixels per CSS pixel of an SVG image drawn as pixels.
    pub scale: f32,
}

impl Default for ImageChoice {
    fn default() -> Self {
        Self {
            rendering: SvgRendering::default(),
            scale: 1.0,
            smooth: true,
        }
    }
}

impl ImageChoice {
    /// The choice for the images that `owner` owns on `page`.
    pub(super) fn of(page: &Page<'_>, owner: NodeId, style: &ComputedValues) -> Self {
        Self {
            rendering: page.svg_rendering(owner),
            scale: page.svg_raster_scale(),
            smooth: smooth_image(style),
        }
    }
}

// PDF has a single interpolation hint. Keep auto smooth and let
// viewers preserve hard edges for both pixel-oriented CSS values.
pub(super) fn smooth_image(style: &ComputedValues) -> bool {
    !matches!(
        style.image_rendering,
        ComputedImageRendering::CrispEdges | ComputedImageRendering::Pixelated
    )
}

/// One `url()` background image layer as computed for a box.
pub(super) struct BackgroundLayer<'s> {
    /// The computed `url()` value.
    pub url: &'s str,
    pub size: &'s ComputedBackgroundSize,
    pub position: &'s ComputedCssPosition,
    pub repeat: &'s ComputedBackgroundRepeat,
    pub choice: ImageChoice,
}

/// Parsed CSS image URLs live only for the current drawing surface.
pub(super) type ImageUrls = HashMap<Box<str>, Option<Rc<Url>>>;

pub(super) struct RasterCache<'a> {
    source: Option<&'a dyn ImagePixelSource>,
    base: Url,
    /// Raster pixels left for the document's blurred box shadows.
    pub(super) box_shadows: super::shadow::Budget,
    pub(super) fonts: super::PdfFonts,
}

impl<'a> RasterCache<'a> {
    pub(super) fn new(source: Option<&'a dyn ImagePixelSource>, base: Url) -> Self {
        Self {
            source,
            base,
            box_shadows: super::shadow::Budget::default(),
            fonts: super::PdfFonts::default(),
        }
    }

    pub(super) fn paint(
        &mut self,
        surface: &mut Surface<'_>,
        page: &Page<'_>,
        fragment: &Fragment<'_>,
        host_group: bool,
    ) -> Result<()> {
        let Some(source) = self.source else {
            return Ok(());
        };
        let Some(placed) = page.placed_image(fragment, source) else {
            return Ok(());
        };
        let Some(placed) = self.drawable(placed, || page.raster_image(fragment, source)) else {
            return Ok(());
        };
        self.paint_placement(surface, page, &placed, host_group)
    }

    pub(super) fn marker(&self, page: &Page<'_>, owner: NodeId) -> Option<PlacedImage> {
        let source = self.source?;
        let placed = page.placed_marker(owner, source)?;
        self.drawable(placed, || page.raster_marker(owner, source))
    }

    /// The image of `::before` or `::after` content, as laid out on `page`,
    /// with its rectangle.
    pub(super) fn generated_image(
        &self,
        page: &Page<'_>,
        image: GeneratedImageId,
    ) -> Option<PlacedImage> {
        let source = self.source?;
        let placed = page.placed_generated_image(image, source)?;
        self.drawable(placed, || page.raster_generated_image(image, source))
    }

    /// `placed`, with the pixels `pixels` gives where its scene is one this
    /// painter cannot draw faithfully.
    fn drawable(
        &self,
        mut placed: PlacedImage,
        pixels: impl FnOnce() -> Option<raikiri_html::RasterImage>,
    ) -> Option<PlacedImage> {
        if let ImageContent::Vector(scene) = &placed.content
            && !scene::paintable(scene)
        {
            placed.content = ImageContent::Raster(pixels()?.pixels);
        }
        Some(placed)
    }

    pub(super) fn paint_placement(
        &mut self,
        surface: &mut Surface<'_>,
        page: &Page<'_>,
        placement: &PlacedImage,
        host_group: bool,
    ) -> Result<()> {
        let path = super::clip::clip_path(placement.clip, page.geometry().page_box);
        let Some(size) = Size::from_wh(placement.rect.width, placement.rect.height) else {
            return Ok(());
        };
        let opacity = (!host_group)
            .then(|| page.computed(placement.node))
            .flatten()
            .and_then(|style| NormalizedF32::new(style.opacity))
            .filter(|opacity| *opacity != NormalizedF32::ONE);
        if let Some(opacity) = opacity {
            surface.push_opacity(opacity);
        }
        surface.push_box_clip(&path);
        surface.push_transform(&Transform::from_translate(
            placement.rect.x,
            placement.rect.y,
        ));
        let result = match &placement.content {
            ImageContent::Raster(pixels) => surface.picture(
                pixels,
                size,
                page.computed(placement.node).is_none_or(smooth_image),
            ),
            ImageContent::Vector(scene) => self.draw_tile(surface, scene, size),
            _ => Ok(()),
        };
        surface.pop();
        surface.pop();
        if opacity.is_some() {
            surface.pop();
        }
        result
    }

    /// Draws `tile` with its top left corner at the origin of `surface`'s
    /// current space, in a box of `size`.
    fn draw_tile(
        &mut self,
        surface: &mut Surface<'_>,
        tile: &VectorImage,
        size: Size,
    ) -> Result<()> {
        let path = rect_clip(0.0, 0.0, size.width(), size.height(), "tile")?;
        surface.push_box_clip(&path);
        let result = scene::paint(surface, tile, &self.fonts);
        surface.pop();
        result
    }

    /// Draw one `url()` background layer (CSS Backgrounds 3 §3).
    ///
    /// `positioning` is the `background-origin` box that the size and
    /// position resolve against; tiles cover `painting`, the bounds of the
    /// `background-clip` area, and are clipped to `area`. Tiles use the same
    /// geometry as Raikiri's own painter. An image that cannot be fetched or
    /// decoded draws nothing, like an unavailable `<img>`.
    pub(super) fn paint_background(
        &mut self,
        surface: &mut Surface<'_>,
        layer: &BackgroundLayer<'_>,
        positioning: PaintRect,
        painting: PaintRect,
        area: super::surface::Area,
    ) -> Result<()> {
        let Some(source) = self.source else {
            return Ok(());
        };
        let Some(url) = self.resolve_cached(surface, layer.url) else {
            return Ok(());
        };
        let Some(intrinsic) = source.intrinsic_size(&url) else {
            return Ok(());
        };
        let Some((width, height)) = background_image_dimensions(
            layer.size,
            f64::from(positioning.width),
            f64::from(positioning.height),
            intrinsic,
        ) else {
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
        let Some(tiles) = background_tiles(
            rect(positioning),
            rect(painting),
            (width, height),
            layer.position,
            layer.repeat,
        ) else {
            return Ok(());
        };
        let Some(size) = Size::from_wh(tiles.width as f32, tiles.height as f32) else {
            return Ok(());
        };
        // `round` rescales the tile, so draw it at the size actually drawn.
        let count = tiles.x.len().saturating_mul(tiles.y.len());
        let choice = layer.choice;
        if choice.rendering == SvgRendering::Vector
            && let Some(scene) = source.get_vector(
                &url,
                &ImageVectorRequest::new(ImageRasterSize {
                    width: size.width(),
                    height: size.height(),
                }),
            )
            && scene::paintable(&scene)
        {
            if count <= DIRECT_VECTOR_TILES {
                area.clip(surface);
                let result = self.draw_tiles(surface, (&tiles.x, &tiles.y), &scene, size);
                surface.pop();
                return result;
            }
            if let super::tiling::Grid::Pattern(pattern) = super::tiling::Grid::new(
                tiles.x.as_slice(),
                tiles.y.as_slice(),
                tiles.width,
                tiles.height,
            )? {
                area.clip(surface);
                let result = surface.tile(pattern, |cell| self.draw_tile(cell, &scene, size));
                surface.pop();
                return result;
            }
        }
        let Some(pixels) = self.sized_pixels(
            &url,
            size.width() * choice.scale,
            size.height() * choice.scale,
        ) else {
            return Ok(());
        };
        let grid = super::surface::RasterPlacement::background(
            tiles.x,
            tiles.y,
            tiles.width,
            tiles.height,
        )?;
        area.clip(surface);
        let result = surface.place_picture(&pixels, size, grid, choice.smooth);
        surface.pop();
        result
    }

    /// Draws `tile` once at every position of the grid `(xs, ys)`.
    fn draw_tiles(
        &mut self,
        surface: &mut Surface<'_>,
        (xs, ys): (&[f64], &[f64]),
        tile: &VectorImage,
        size: Size,
    ) -> Result<()> {
        for y in ys {
            for x in xs {
                surface.push_transform(&Transform::from_translate(*x as f32, *y as f32));
                let drawn = self.draw_tile(surface, tile, size);
                surface.pop();
                drawn?;
            }
        }
        Ok(())
    }

    /// The resolved URL and natural size of a `url()` image, or `None` when
    /// it cannot be fetched or decoded.
    pub(super) fn natural_size(
        &self,
        surface: &mut Surface<'_>,
        raw: &str,
    ) -> Option<(Rc<Url>, ImageIntrinsicSize)> {
        let url = self.resolve_cached(surface, raw)?;
        let natural = self.source?.intrinsic_size(&url)?;
        Some((url, natural))
    }

    /// The image at `url` decoded for drawing at `width` × `height` px.
    pub(super) fn sized_pixels(
        &self,
        url: &Url,
        width: f32,
        height: f32,
    ) -> Option<Arc<DecodedImage>> {
        let pixels =
            self.source?
                .get_decoded_at_size(url, ImageRasterSize { width, height }, None)?;
        valid_rgba(&pixels).then_some(pixels)
    }

    /// [`Self::resolve`], remembered per `url()` value.
    pub(super) fn resolve_cached(&self, surface: &mut Surface<'_>, raw: &str) -> Option<Rc<Url>> {
        let urls = surface.image_urls.get_or_insert_with(Default::default);
        if let Some(url) = urls.get(raw) {
            return url.clone();
        }
        let url = self.resolve(raw).map(Rc::new);
        urls.insert(raw.into(), url.clone());
        url
    }

    /// The absolute image URL of a computed `url()` value, without its
    /// fragment, which names no separate resource. `url()` and `url(#id)`
    /// name no external image, so they resolve to nothing rather than to
    /// the document itself.
    fn resolve(&self, raw: &str) -> Option<Url> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return None;
        }
        let mut url = Url::parse(raw).or_else(|_| self.base.join(raw)).ok()?;
        url.set_fragment(None);
        Some(url)
    }
}

#[cfg(test)]
impl<'a> RasterCache<'a> {
    /// A cache whose relative `url()` values resolve against `file:///`.
    pub(super) fn for_tests(source: Option<&'a dyn ImagePixelSource>) -> Self {
        Self::new(source, Url::parse("file:///").expect("valid URL"))
    }
}

#[cfg(test)]
mod tests {
    use super::RasterCache;

    #[test]
    fn images_without_a_pixel_source_are_unavailable() {
        let cache = RasterCache::for_tests(None);
        let url = url::Url::parse("file:///a.png").unwrap();
        let mut ops = vec![];
        let mut surface = super::Surface::record(&mut ops);
        assert!(cache.natural_size(&mut surface, "a.png").is_none());
        assert!(cache.sized_pixels(&url, 10.0, 10.0).is_none());
    }

    #[test]
    fn local_and_empty_references_resolve_to_nothing() {
        let cache = RasterCache::for_tests(None);
        assert_eq!(cache.resolve("#frag"), None);
        assert_eq!(cache.resolve(""), None);
        assert_eq!(cache.resolve("  "), None);
        assert_eq!(
            cache.resolve("img/a.svg#x").map(|url| url.to_string()),
            Some("file:///img/a.svg".to_string())
        );
    }

    struct Sizes(Vec<std::sync::Arc<raikiri_traits::DecodedImage>>);

    impl raikiri_traits::ImagePixelSource for Sizes {
        fn get_decoded(
            &self,
            _url: &url::Url,
        ) -> Option<std::sync::Arc<raikiri_traits::DecodedImage>> {
            None
        }

        fn get_decoded_at_size(
            &self,
            _url: &url::Url,
            size: raikiri_traits::ImageRasterSize,
            _max_output_bytes: Option<u64>,
        ) -> Option<std::sync::Arc<raikiri_traits::DecodedImage>> {
            self.0
                .iter()
                .find(|image| image.width as f32 == size.width)
                .cloned()
        }
    }

    #[test]
    fn images_drawn_at_two_sizes_in_turn_are_converted_once_per_size() {
        let image = |side: u32| {
            std::sync::Arc::new(raikiri_traits::DecodedImage::new(
                side,
                side,
                vec![255; (side * side * 4) as usize],
            ))
        };
        let source = Sizes(vec![image(16), image(24)]);
        let cache = RasterCache::for_tests(Some(&source));
        let url = url::Url::parse("data:image/svg+xml,<svg/>").unwrap();
        let mut ops = Vec::new();
        let mut surface = super::Surface::record(&mut ops);
        for side in [16.0, 24.0, 16.0, 24.0] {
            let pixels = cache.sized_pixels(&url, side, side).unwrap();
            let size = super::Size::from_wh(side, side).unwrap();
            surface.picture(&pixels, size, true).unwrap();
            let grid = crate::paint::surface::RasterPlacement::background(
                vec![0., 10.],
                vec![0.],
                10.,
                10.,
            )
            .unwrap();
            surface.place_picture(&pixels, size, grid, true).unwrap();
        }
        surface.finish();
        let pdf = lopdf::Document::load_mem(&crate::stream::output::test_page((100., 100.), ops))
            .unwrap();
        assert_eq!(
            pdf.objects
                .values()
                .filter_map(|v| v.as_stream().ok())
                .filter(|stream| stream
                    .dict
                    .get(b"Subtype")
                    .and_then(|v| v.as_name())
                    .is_ok_and(|name| name == b"Image"))
                .count(),
            2
        );
        for image in &source.0 {
            assert_eq!(super::Arc::strong_count(image), 1);
        }
    }

    #[test]
    fn url_values_resolve_once() {
        let cache = RasterCache::for_tests(None);
        let mut ops = vec![];
        let mut surface = super::Surface::record(&mut ops);
        let long = format!("data:image/png;base64,{}", "A".repeat(4096));
        for raw in [long.as_str(), "a.png", long.as_str(), "#x"] {
            assert_eq!(
                cache.resolve_cached(&mut surface, raw).as_deref(),
                cache.resolve(raw).as_ref()
            );
        }
        assert_eq!(surface.image_urls.as_ref().unwrap().len(), 3);
    }
}
