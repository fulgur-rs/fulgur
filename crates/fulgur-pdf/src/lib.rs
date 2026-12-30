//! Shared PDF output for fulgur layout backends.
mod glyph;
mod sweep;
pub use sweep::fill_opaque_sweep;
#[cfg(not(target_arch = "wasm32"))]
pub mod output;
mod tables;
mod tagging;
pub use tables::{HeaderRefs, RowContext, TableLinks, cell_spans};
mod validation;
pub use glyph::{GlyphRun, ShapedGlyph};
use std::io::Write;
pub use tagging::{grouping_role, is_document_note, structure_tag};
pub use validation::{Validation, Verification};
pub use yuba::Page;
pub use yuba::PdfVersion;

/// Apply a CMYK default before registering any paint resources.
/// The document owns the encoded stream, not the source profile.
///
/// # Errors
/// Rejects other channel counts, incompatible ICC versions and invalid headers.
pub fn apply_cmyk<W: Write>(
    doc: &mut yuba::Document<W>,
    profile: Option<&[u8]>,
) -> std::io::Result<()> {
    if let Some(bytes) = profile {
        if bytes.get(16..20) != Some(b"CMYK") {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "expected a CMYK ICC profile",
            ));
        }
        let id = doc.register_icc_profile(bytes)?;
        doc.set_default_profile(id)?;
    }
    Ok(())
}

/// Flate level for image samples. The workspace compresses with zlib-rs, whose
/// level 1 output is up to a third larger than level 2 for little time saved on
/// logos and screenshots. Higher levels gain less than a tenth over level 2.
const IMAGE_COMPRESSION_LEVEL: u32 = 2;

/// Serialization options shared by layout backends.
/// Checked output takes its version from the validation profiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PdfSettings {
    /// Header version for ordinary documents. Defaults to PDF 1.7.
    pub version: PdfVersion,
    /// Encode all output as seven-bit ASCII. Checked output requires binary PDF.
    pub ascii_compatible: bool,
    /// Compress page content streams.
    pub compress_content_streams: bool,
    /// Compress embedded outline font subsets and ToUnicode maps at finalization.
    /// Defaults to false and is independent of page content compression.
    pub compress_fonts: bool,
    /// Maximum entries in the image deduplication index. Zero disables it.
    pub image_cache_limit: Option<usize>,
    /// Maximum entries per gradient, pattern and graphics state index.
    /// Zero disables these indexes. Both limits default to unbounded.
    pub paint_cache_limit: Option<usize>,
    /// Use ICC profiles for RGB and grayscale.
    pub no_device_cs: bool,
    /// Write XMP metadata. Required for checked output.
    pub xmp_metadata: bool,
    /// Allow tagging when requested by the document configuration.
    pub enable_tagging: bool,
}

impl Default for PdfSettings {
    fn default() -> Self {
        Self {
            version: PdfVersion::default(),
            ascii_compatible: false,
            compress_content_streams: true,
            compress_fonts: false,
            image_cache_limit: None,
            paint_cache_limit: None,
            no_device_cs: false,
            xmp_metadata: true,
            enable_tagging: true,
        }
    }
}

impl PdfSettings {
    /// Start an ordinary PDF on a forward-only writer.
    /// The backend supplies tags and metadata as it paints and finishes the document.
    /// Checked output selects its header from the requested profiles instead.
    ///
    /// # Errors
    /// Propagates errors writing the header or setting up color profiles.
    pub fn start<W: Write>(self, out: W) -> std::io::Result<yuba::Document<W>> {
        let mut doc = if self.ascii_compatible {
            yuba::Document::new_ascii(out, self.version.numbers())?
        } else {
            yuba::Document::with_version(out, self.version)?
        };
        if self.xmp_metadata {
            doc.enable_content_ids()?;
        }
        if self.no_device_cs {
            doc.use_srgb()?;
        }
        self.configure(&mut doc)?;
        Ok(doc)
    }

    fn configure<W: Write>(self, doc: &mut yuba::Document<W>) -> std::io::Result<()> {
        doc.set_image_compression_level(IMAGE_COMPRESSION_LEVEL)?;
        doc.compress_content(self.compress_content_streams);
        doc.compress_fonts(self.compress_fonts);
        doc.set_image_cache_limit(self.image_cache_limit);
        doc.set_paint_cache_limit(self.paint_cache_limit);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_index_limits_are_independent_of_paint_limits() {
        for (limit, entries, images) in [(None, 2, 2), (Some(1), 1, 3), (Some(0), 0, 3)] {
            let mut doc = PdfSettings {
                image_cache_limit: limit,
                paint_cache_limit: Some(0),
                ..Default::default()
            }
            .start(std::io::sink())
            .unwrap();
            for red in [1, 2, 1] {
                doc.register_pixels(1, 1, yuba::PixelFormat::Rgb, &[red, 0, 0])
                    .unwrap();
            }
            assert_eq!(doc.stats().cached_images, entries);
            assert_eq!(doc.stats().images, images);
        }
    }

    #[test]
    fn image_samples_use_the_shared_compression_level() {
        // Varied enough for the levels to produce different streams.
        let pixels: Vec<u8> = (0..64u32 * 64 * 3).map(|i| (i * i / 7) as u8).collect();
        let render = |level: Option<u32>| {
            let mut doc = PdfSettings::default().start(Vec::new()).unwrap();
            if let Some(level) = level {
                doc.set_image_compression_level(level).unwrap();
            }
            doc.register_pixels(64, 64, yuba::PixelFormat::Rgb, &pixels)
                .unwrap();
            doc.start_page(10., 10.).unwrap().finish().unwrap();
            doc.finish().unwrap()
        };
        assert!(render(None) == render(Some(IMAGE_COMPRESSION_LEVEL)));
        assert!(render(None) != render(Some(1)));
    }

    #[test]
    fn header_errors_propagate_before_drawing() {
        for ascii_compatible in [false, true] {
            let settings = PdfSettings {
                ascii_compatible,
                ..Default::default()
            };
            let mut short = [0; 3];
            let Err(error) = settings.start(&mut short[..]) else {
                panic!("header write unexpectedly succeeded");
            };
            assert_eq!(error.kind(), std::io::ErrorKind::WriteZero);
        }
    }
}

#[cfg(test)]
mod glyph_tests {
    use super::*;

    #[test]
    fn offsets_move_ink_without_moving_the_next_baseline() {
        let first = ShapedGlyph {
            id: 9,
            text_range: 0..3,
            x_advance: 0.5,
            x_offset: 0.25,
            y_offset: -0.5,
        };
        let glyphs = [
            first.clone(),
            ShapedGlyph {
                id: 42,
                text_range: 3..5,
                x_offset: -0.25,
                y_offset: 0.5,
                ..first
            },
        ];
        let run = GlyphRun::new("水fi", &glyphs[..], (10., -20.), 8., 43).unwrap();
        // The recorded page owns the source after layout releases its buffers.
        let run = run.into_owned();
        assert_eq!(run.start(), (10., -20.));
        assert_eq!(run.text(), "水fi");
        assert_eq!(run.source()[1].text_range, 3..5);
        let mut iter = run.glyphs();
        let (key, a) = iter.next().unwrap();
        assert_eq!((key, a.x, a.y, a.text), (0, 12., -24., "水"));
        let (key, b) = iter.next().unwrap();
        assert_eq!((key, b.x, b.y, b.text), (3, 12., -16., "fi"));
        assert!(iter.next().is_none());
    }

    #[test]
    fn invalid_clusters_and_overflow_are_rejected_before_drawing() {
        let g = ShapedGlyph {
            id: 1,
            text_range: 0..3,
            x_advance: 1.,
            x_offset: 0.,
            y_offset: 0.,
        };
        for bad in [
            ShapedGlyph {
                id: 65536,
                ..g.clone()
            },
            ShapedGlyph { id: 2, ..g.clone() },
            ShapedGlyph {
                text_range: 0..1,
                ..g.clone()
            },
            ShapedGlyph {
                text_range: 0..4,
                ..g.clone()
            },
            ShapedGlyph {
                x_offset: f32::NAN,
                ..g.clone()
            },
            ShapedGlyph {
                y_offset: f32::INFINITY,
                ..g.clone()
            },
            ShapedGlyph {
                x_advance: f32::MAX,
                ..g.clone()
            },
        ] {
            assert!(GlyphRun::new("水", &[g.clone(), bad][..], (0., 0.), 12., 2).is_err());
        }
    }
}
