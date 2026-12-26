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
    // The weak reference prevents address reuse without keeping the RGBA Vec alive.
    entries: HashMap<Key, (Weak<DecodedImage>, NativeImage)>,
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

    fn remember(
        &mut self,
        key: Key,
        pixels: &Arc<DecodedImage>,
        id: NativeImage,
        limit: Option<usize>,
    ) {
        // A single remaining owner is the operation being consumed (e.g. a shadow).
        if limit == Some(0) || Arc::strong_count(pixels) == 1 {
            return;
        }
        if limit == Some(self.entries.len()) {
            self.entries.clear();
        } else if self.entries.len() >= self.sweep_at {
            // Scanning costs O(capacity). Leave room to reclaim dead entries
            // before the table grows even when a few images stay live.
            self.entries
                .retain(|_, (pixels, _)| pixels.strong_count() != 0);
            self.sweep_at = self.entries.len() + (self.entries.capacity() / 2).max(1);
        }
        self.entries.insert(key, (Arc::downgrade(pixels), id));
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
        let id = if let Some((_, id)) = self.document.entries.get(&key) {
            *id
        } else {
            let id = self.embed(page, pixels, interpolate)?;
            self.document.remember(key, pixels, id, self.limit);
            id
        };
        if self.limit.is_some() {
            self.local.insert(key, id);
        }
        Ok(id)
    }

    fn embed(
        &self,
        page: &mut yuba::Page<'_, impl Write>,
        pixels: &Arc<DecodedImage>,
        interpolate: bool,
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
                return Ok(NativeImage { id, orientation });
            }
        }
        Ok(NativeImage {
            orientation: yuba::ImageOrientation::NoTransforms,
            id: page.register_pixels_with_options(
                pixels.width,
                pixels.height,
                yuba::PixelFormat::Rgba,
                &pixels.rgba,
                options,
            )?,
        })
    }
}
