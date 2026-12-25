//! Document options shared by completed layouts and streaming output.
use crate::{Config, Error, PdfSettings, Renderer, Result};
use yuba::validation::Profile;

#[derive(Clone, Default)]
pub(crate) struct Settings {
    pub pdf: PdfSettings,
    pub required: Option<Profile>,
}

impl Renderer<'_> {
    /// Set output options for subsequent documents, replacing previous settings.
    /// Use [crate::Validation] with the checked APIs for PDF/A and PDF/UA.
    /// With content compression enabled, Raikiri writes the final index as
    /// a cross-reference stream for PDF 1.5 and later. PDF 1.4 keeps its table.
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
        };
        self
    }
}

impl Renderer<'_> {
    pub(crate) fn render_settings(&self, config: &Config) -> Result<&Settings> {
        let settings = &self.settings;
        if config.effective_tagging() && !settings.pdf.enable_tagging {
            return Err(Error::Other(
                "PDF tagging is requested but serialize settings disable tagging".into(),
            ));
        }
        Ok(settings)
    }

    pub(crate) fn pdf_settings(&self, config: &Config) -> Result<PdfSettings> {
        let settings = self.render_settings(config)?;
        if config.pdf_ua {
            settings.pdf.check_ua_options()?;
        }
        if settings.required.is_some() || config.pdf_ua {
            return Err(Error::Other(
                "profiled PDF output requires a verifier".into(),
            ));
        }
        Ok(settings.pdf)
    }
}
