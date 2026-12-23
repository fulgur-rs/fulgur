//! Document options shared by completed layouts and streaming output.
use crate::{Config, Error, PdfSettings, PdfVersion, Renderer, Result};
#[cfg(feature = "legacy")]
use krilla::configure::{Configuration, PdfVersion as LegacyVersion, Validator};
use yuba::validation::{Profile, Targets};

#[derive(Clone, Default)]
pub(crate) struct Settings {
    pub pdf: PdfSettings,
    required: Option<Profile>,
    // Only legacy validators, CMYK profiles and custom callbacks require
    // additional state. The native page path never constructs a legacy PDF.
    #[cfg(feature = "legacy")]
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
        self.settings = Settings {
            pdf,
            ..Default::default()
        };
        self
    }

    /// Replace previous output settings and require a profile for every
    /// document. Use [Self::with_verifier] or the explicit checked methods.
    /// A conflicting PDF/A selection fails before any bytes are written.
    /// PDF/UA-1 also requires enabling PDF/UA in the document configuration.
    #[must_use]
    pub fn with_profiled_pdf_settings(mut self, pdf: PdfSettings, profile: Profile) -> Self {
        self.settings = Settings {
            pdf,
            required: Some(profile),
            #[cfg(feature = "legacy")]
            legacy: None,
        };
        self
    }

    /// Accept serialization settings from existing callers. For native output
    /// use [Self::with_pdf_settings] and [Self::with_svg_glyph_renderer].
    #[must_use]
    #[cfg(feature = "legacy")]
    pub fn with_serialize_settings(mut self, settings: krilla::SerializeSettings) -> Self {
        self.settings = Settings::legacy(settings);
        self
    }
}

#[cfg(feature = "legacy")]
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
            required: None,
            legacy: retain.then(|| Box::new(settings)),
        }
    }
}

impl Renderer<'_> {
    pub(crate) fn render_settings(&self, config: &Config) -> Result<&Settings> {
        let settings = &self.settings;
        #[cfg(feature = "legacy")]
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
        #[cfg(feature = "legacy")]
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
        if settings.required.is_some() || (cfg!(not(feature = "legacy")) && config.pdf_ua) {
            return Err(Error::Other(
                "profiled PDF output requires a verifier".into(),
            ));
        }
        if !settings.custom_callback() && !settings.requires_validation(config) {
            settings.check_native_profile()?;
        }
        if (settings.custom_callback() || settings.requires_validation(config))
            && self
                .options
                .assets
                .is_some_and(|assets| assets.cmyk_profile.is_some())
        {
            return Err(Error::Other(
                "CMYK profiles require native PDF output or checked validation".into(),
            ));
        }
        let targets = Targets {
            archive: match settings.profile()? {
                Some(Profile::Archive(a)) => Some(a),
                _ => None,
            },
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

#[cfg(feature = "legacy")]
fn custom_callback(settings: &krilla::SerializeSettings) -> bool {
    !std::ptr::fn_addr_eq(
        settings.render_svg_glyph_fn,
        krilla::SerializeSettings::default().render_svg_glyph_fn,
    )
}

impl Settings {
    #[cfg(feature = "legacy")]
    fn validator(&self) -> Validator {
        self.legacy
            .as_ref()
            .map_or(Validator::None, |s| s.configuration.validator())
    }

    pub fn requires_validation(&self, config: &Config) -> bool {
        #[cfg(feature = "legacy")]
        if self.validator() != Validator::None {
            return true;
        }
        config.pdf_ua
    }

    /// Resolve all writer restrictions before opening the input. Only
    /// native settings may reach a page sink or a table replay.
    pub fn for_writer(&self, config: &Config) -> Result<PdfSettings> {
        if self.requires_validation(config) {
            return Err(Error::Other(
                "validated writer output requires a verifier".into(),
            ));
        }
        self.native()
    }

    pub fn native(&self) -> Result<PdfSettings> {
        if self.custom_callback() {
            return Err(Error::Other(
                "writer output cannot use legacy SVG glyph callbacks".into(),
            ));
        }
        self.check_native_profile()?;
        Ok(self.pdf)
    }

    // An opaque profile cannot be transferred to the native image writer.
    // Refuse the document before any output, even for a verifier-backed job.
    pub fn check_native_profile(&self) -> Result<()> {
        #[cfg(feature = "legacy")]
        if self
            .legacy
            .as_ref()
            .is_some_and(|s| s.cmyk_profile.is_some())
        {
            return Err(Error::Other(
                "native output needs original CMYK profile bytes in AssetBundle.cmyk_profile"
                    .into(),
            ));
        }
        Ok(())
    }

    pub fn custom_callback(&self) -> bool {
        #[cfg(feature = "legacy")]
        {
            self.legacy.as_deref().is_some_and(custom_callback)
        }
        #[cfg(not(feature = "legacy"))]
        {
            false
        }
    }

    pub fn profile(&self) -> Result<Option<Profile>> {
        if let Some(profile) = self.required {
            return Ok(Some(profile));
        }
        #[cfg(not(feature = "legacy"))]
        return Ok(None);
        #[cfg(feature = "legacy")]
        {
            let validator = self.validator();
            Ok((validator != Validator::None)
                .then(|| validator.as_str().parse())
                .transpose()?)
        }
    }

    #[cfg(feature = "legacy")]
    pub fn with_ua_validator(self) -> Result<Self> {
        let mut settings = self.into_legacy();
        settings.configuration =
            Configuration::new_with(Validator::UA1, settings.configuration.version())
                .ok_or_else(|| Error::Other("PDF/UA-1 requires PDF 1.7 or earlier".into()))?;
        Ok(Self::legacy(settings))
    }

    #[cfg(feature = "legacy")]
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

#[cfg(feature = "legacy")]
fn legacy_version(version: PdfVersion) -> LegacyVersion {
    match version {
        PdfVersion::V1_4 => LegacyVersion::Pdf14,
        PdfVersion::V1_5 => LegacyVersion::Pdf15,
        PdfVersion::V1_6 => LegacyVersion::Pdf16,
        PdfVersion::V1_7 => LegacyVersion::Pdf17,
        PdfVersion::V2_0 => LegacyVersion::Pdf20,
    }
}
