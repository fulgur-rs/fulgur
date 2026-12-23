//! Document options shared by completed layouts and streaming output.
use crate::{Config, Error, PdfVersion, Renderer, Result};
use krilla::configure::{Configuration, PdfVersion as LegacyVersion, Validator};
use yuba::validation::{PdfA, Targets};

/// Serialization options for [Renderer::with_pdf_settings].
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

#[derive(Clone, Default)]
pub(crate) struct Settings {
    pub pdf: PdfSettings,
    // Only legacy validators, CMYK profiles and custom callbacks require
    // additional state. The native page path never constructs a legacy PDF.
    legacy: Option<Box<krilla::SerializeSettings>>,
}

impl Renderer<'_> {
    /// Set output options for subsequent documents, replacing previous settings.
    /// Use [crate::Validation] with the checked APIs for PDF/A and PDF/UA.
    ///
    /// ```
    /// use fulgur_raikiri::{PdfSettings, PdfVersion, Renderer, RenderOptions};
    /// let renderer = Renderer::new(RenderOptions::default())?
    ///     .with_pdf_settings(PdfSettings {
    ///         version: PdfVersion::V2_0,
    ///         ..Default::default()
    ///     });
    /// # Ok::<(), fulgur_core::Error>(())
    /// ```
    #[must_use]
    pub fn with_pdf_settings(mut self, pdf: PdfSettings) -> Self {
        self.settings = Settings { pdf, legacy: None };
        self
    }

    /// Accept serialization settings from existing callers. For native output
    /// use [Self::with_pdf_settings] and [Self::with_svg_glyph_renderer].
    #[must_use]
    pub fn with_serialize_settings(mut self, settings: krilla::SerializeSettings) -> Self {
        self.settings = Settings::legacy(settings);
        self
    }
}

impl Settings {
    fn legacy(settings: krilla::SerializeSettings) -> Self {
        let pdf = PdfSettings {
            version: match settings.configuration.version() {
                LegacyVersion::Pdf14 => PdfVersion::V1_4,
                LegacyVersion::Pdf15 => PdfVersion::V1_5,
                LegacyVersion::Pdf16 => PdfVersion::V1_6,
                LegacyVersion::Pdf17 => PdfVersion::V1_7,
                LegacyVersion::Pdf20 => PdfVersion::V2_0,
            },
            ascii_compatible: settings.ascii_compatible,
            compress_content_streams: settings.compress_content_streams,
            no_device_cs: settings.no_device_cs,
            xmp_metadata: settings.xmp_metadata,
            enable_tagging: settings.enable_tagging,
        };
        let retain = settings.configuration.validator() != Validator::None
            || settings.cmyk_profile.is_some()
            || custom_callback(&settings);
        Settings {
            pdf,
            legacy: retain.then(|| Box::new(settings)),
        }
    }
}

impl Renderer<'_> {
    pub(crate) fn render_settings(&self, config: &Config) -> Result<&Settings> {
        let settings = &self.settings;
        if self.glyph_renderer.is_some() && settings.custom_callback() {
            return Err(Error::Other(
                "cannot combine native and legacy SVG glyph callbacks".into(),
            ));
        }
        if config.effective_tagging() && !settings.pdf.enable_tagging {
            return Err(Error::Other(
                "PDF tagging is requested but serialize settings disable tagging".into(),
            ));
        }
        if !config.pdf_ua && settings.validator() == Validator::UA1 {
            return Err(Error::Other(
                "the PDF/UA validator requires pdf_ua(true)".into(),
            ));
        }
        Ok(settings)
    }

    // Only the ordinary renderer uses the configured header version and
    // single validator. Checked rendering resolves both from Yuba targets.
    pub(crate) fn pdf_settings(&self, config: &Config) -> Result<Settings> {
        let settings = self.render_settings(config)?;
        let targets = Targets {
            archive: settings.archive(),
            ua1: config.pdf_ua,
        };
        if config.pdf_ua {
            if !settings.pdf.xmp_metadata {
                return Err(Error::Other("PDF/UA requires XMP metadata".into()));
            }
            if targets.archive.is_some() {
                return Err(Error::Other(
                    "PDF/UA cannot be combined with a PDF/A validator".into(),
                ));
            }
            if settings.pdf.version > PdfVersion::V1_7 {
                return Err(Error::Other("PDF/UA-1 requires PDF 1.7 or earlier".into()));
            }
        } else if !config.effective_tagging() && targets.requires_tagging() {
            return Err(Error::Other(
                "the selected PDF/A validator requires tagging".into(),
            ));
        }
        Ok(settings.clone())
    }
}

fn custom_callback(settings: &krilla::SerializeSettings) -> bool {
    !std::ptr::fn_addr_eq(
        settings.render_svg_glyph_fn,
        krilla::SerializeSettings::default().render_svg_glyph_fn,
    )
}

impl Settings {
    fn validator(&self) -> Validator {
        self.legacy
            .as_ref()
            .map_or(Validator::None, |s| s.configuration.validator())
    }

    pub fn requires_validation(&self, config: &Config) -> bool {
        config.pdf_ua || self.validator() != Validator::None
    }

    pub fn custom_callback(&self) -> bool {
        self.legacy.as_deref().is_some_and(custom_callback)
    }

    pub fn archive(&self) -> Option<PdfA> {
        Some(match self.validator() {
            Validator::None | Validator::UA1 => return None,
            Validator::A1_A => PdfA::A1a,
            Validator::A1_B => PdfA::A1b,
            Validator::A2_A => PdfA::A2a,
            Validator::A2_B => PdfA::A2b,
            Validator::A2_U => PdfA::A2u,
            Validator::A3_A => PdfA::A3a,
            Validator::A3_B => PdfA::A3b,
            Validator::A3_U => PdfA::A3u,
            Validator::A4 => PdfA::A4,
            Validator::A4E => PdfA::A4e,
            Validator::A4F => PdfA::A4f,
        })
    }

    pub fn for_checked_output(&self, version: PdfVersion) -> Self {
        // Never carry a document validator into individual page painters.
        // Keep the color profile only when needed for replay.
        let legacy = self
            .legacy
            .as_ref()
            .filter(|s| s.cmyk_profile.is_some())
            .map(|s| {
                let mut s = s.clone();
                s.configuration = Configuration::new_with_version(legacy_version(version));
                s
            });
        Self {
            pdf: PdfSettings {
                version,
                ..self.pdf
            },
            legacy,
        }
    }

    pub fn with_ua_validator(self) -> Result<Self> {
        let mut settings = self.into_legacy();
        settings.configuration =
            Configuration::new_with(Validator::UA1, settings.configuration.version())
                .ok_or_else(|| Error::Other("PDF/UA-1 requires PDF 1.7 or earlier".into()))?;
        Ok(Self::legacy(settings))
    }

    pub fn into_legacy(self) -> krilla::SerializeSettings {
        let pdf = self.pdf;
        let mut settings = self
            .legacy
            .map(|s| *s)
            .unwrap_or_else(|| krilla::SerializeSettings {
                configuration: Configuration::new_with_version(legacy_version(pdf.version)),
                ascii_compatible: pdf.ascii_compatible,
                compress_content_streams: pdf.compress_content_streams,
                no_device_cs: pdf.no_device_cs,
                enable_tagging: pdf.enable_tagging,
                ..Default::default()
            });
        settings.xmp_metadata = pdf.xmp_metadata;
        settings
    }
}

fn legacy_version(version: PdfVersion) -> LegacyVersion {
    match version {
        PdfVersion::V1_4 => LegacyVersion::Pdf14,
        PdfVersion::V1_5 => LegacyVersion::Pdf15,
        PdfVersion::V1_6 => LegacyVersion::Pdf16,
        PdfVersion::V1_7 => LegacyVersion::Pdf17,
        PdfVersion::V2_0 => LegacyVersion::Pdf20,
    }
}
