//! Resolve a raster once, then reuse its PDF handle for subsequent placements.
use crate::images::{NativeImage, Originals};
use raikiri_traits::DecodedImage;
use std::{
    collections::HashMap,
    io::{self, Write},
    sync::{Arc, Weak},
};

#[cfg(test)]
mod tests;

type Key = (usize, bool);

#[derive(Default)]
pub(super) struct ImageIds {
    // The Originals store already pins these addresses for the document.
    direct: HashMap<Key, NativeImage>,
    // The weak reference prevents address reuse without keeping the RGBA Vec alive.
    decoded: HashMap<Key, (Weak<DecodedImage>, NativeImage)>,
    sweep_at: usize,
}

impl ImageIds {
    pub fn page<'a>(
        &'a mut self,
        originals: &'a Originals,
        limit: Option<usize>,
    ) -> PageImages<'a> {
        PageImages {
            document: self,
            originals,
            limit,
            local: HashMap::new(),
        }
    }

    fn len(&self) -> usize {
        self.direct.len() + self.decoded.len()
    }

    fn remember_original(&mut self, key: Key, id: NativeImage, limit: Option<usize>) {
        if limit == Some(0) {
            return;
        }
        // Keep the previous budget for originals, which may need a spill
        // file read on a miss. Decoded images share the remaining slots.
        if limit == Some(self.direct.len()) {
            self.direct.clear();
        } else if limit == Some(self.len()) {
            self.decoded = HashMap::new();
            self.sweep_at = 0;
        }
        self.direct.insert(key, id);
    }

    fn remember_pixels(
        &mut self,
        key: Key,
        pixels: &Arc<DecodedImage>,
        id: NativeImage,
        limit: Option<usize>,
    ) {
        // A single remaining owner is the operation being consumed (e.g. a shadow).
        if limit == Some(self.direct.len()) || Arc::strong_count(pixels) == 1 {
            return;
        }
        if limit == Some(self.len()) {
            self.decoded.clear();
        } else if self.decoded.len() >= self.sweep_at {
            // Scanning costs O(capacity). Leave room to reclaim dead entries
            // before the table grows even when a few images stay live.
            self.decoded
                .retain(|_, (pixels, _)| pixels.strong_count() != 0);
            self.sweep_at = self.decoded.len() + (self.decoded.capacity() / 2).max(1);
        }
        self.decoded.insert(key, (Arc::downgrade(pixels), id));
    }
}

pub(super) struct PageImages<'a> {
    document: &'a mut ImageIds,
    originals: &'a Originals,
    limit: Option<usize>,
    local: HashMap<Key, NativeImage>,
}

impl PageImages<'_> {
    pub fn register(
        &mut self,
        page: &mut yuba::Page<'_, impl Write>,
        pixels: &Arc<DecodedImage>,
        interpolate: bool,
    ) -> io::Result<NativeImage> {
        let key = (Arc::as_ptr(pixels) as usize, interpolate);
        // A bounded document index can evict an ID mid-page. All placements
        // are already recorded, so a local address cannot be recycled here.
        if self.limit.is_some()
            && let Some(id) = self.local.get(&key)
        {
            return Ok(*id);
        }
        let id = if let Some((_, id)) = self.document.decoded.get(&key) {
            *id
        } else if let Some(id) = self.document.direct.get(&key) {
            *id
        } else {
            self.embed(page, pixels, key)?
        };
        if let Some(limit) = self.limit {
            debug_assert!(self.document.len() <= limit);
            self.local.insert(key, id);
        }
        Ok(id)
    }

    fn embed(
        &mut self,
        page: &mut yuba::Page<'_, impl Write>,
        pixels: &Arc<DecodedImage>,
        key @ (_, interpolate): Key,
    ) -> io::Result<NativeImage> {
        let options = yuba::ImageOptions {
            interpolate,
            ..Default::default()
        };
        if let Some((bytes, orientation)) = self.originals.get(pixels)? {
            // Layout may have converted tagged pixels to sRGB. Pair
            // the source profile only with the original samples.
            let original = if bytes.starts_with(&[0xff, 0xd8]) {
                page.register_direct_jpeg(&bytes, Default::default(), options)?
            } else {
                Some(page.register_sized_image(&bytes, Default::default(), options)?)
            };
            if let Some((id, w, h)) = original {
                use yuba::ImageOrientation::*;
                let size = match orientation {
                    Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH => (h, w),
                    _ => (w, h),
                };
                if size != (pixels.width, pixels.height) {
                    return Err(io::Error::other("inconsistent image dimensions"));
                }
                let image = NativeImage { id, orientation };
                self.document.remember_original(key, image, self.limit);
                return Ok(image);
            }
        }
        let image = NativeImage {
            orientation: yuba::ImageOrientation::NoTransforms,
            id: page.register_pixels_with_options(
                pixels.width,
                pixels.height,
                yuba::PixelFormat::Rgba,
                &pixels.rgba,
                options,
            )?,
        };
        self.document
            .remember_pixels(key, pixels, image, self.limit);
        Ok(image)
    }
}
