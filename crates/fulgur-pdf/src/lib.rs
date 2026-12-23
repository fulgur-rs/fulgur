//! Shared PDF output for fulgur layout backends.
use std::io::Write;
pub use yuba::PdfVersion;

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
        doc.compress_content(self.compress_content_streams);
        Ok(doc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
