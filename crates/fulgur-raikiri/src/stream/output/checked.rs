//! Stream the common prefix and gate the final metadata and index on validation.
use super::*;
use yuba::validation::{CheckedWriter, Diagnostic, Mode, PdfA, Targets, Verifier};

pub use fulgur_pdf::{Validation, Verification};

impl<'a> crate::Renderer<'a> {
    /// Require strict Yuba validation on every ordinary rendering method.
    /// The factory must provide a fresh, trusted [Verifier] per document.
    /// It must check all requested profiles and report an error if validation
    /// cannot be completed. It receives the candidate before its final
    /// metadata and index are released to the destination.
    ///
    /// Set PDF/A here or inherit it from the serialization settings. Enable
    /// PDF/UA-1 through the document config. At least one profile is required.
    /// This replaces a previous factory. Explicit checked methods always use
    /// the [Validation] supplied by the caller.
    ///
    /// ```
    /// use fulgur_raikiri::{Renderer, validation::{PdfA, Verifier}};
    /// fn reports<V: Verifier + 'static>(
    ///     create: impl Fn() -> std::io::Result<V> + Send + Sync + 'static,
    /// ) -> fulgur_core::Result<Renderer<'static>> {
    ///     Ok(Renderer::new(Default::default())?.with_verifier(Some(PdfA::A2u), create))
    /// }
    /// ```
    #[must_use]
    pub fn with_verifier<V: Verifier + 'a>(
        mut self,
        archive: Option<PdfA>,
        create: impl Fn() -> std::io::Result<V> + Send + Sync + 'a,
    ) -> Self {
        self.verification = Some(Verification::new(archive, create));
        self
    }

    /// Apply the same strict verification policy as another layout backend.
    #[must_use]
    pub fn with_verification(mut self, verification: Verification<'a>) -> Self {
        self.verification = Some(verification);
        self
    }

    pub(crate) fn strict_validation(
        &self,
        config: &Config,
    ) -> Result<Option<Validation<'static, impl Verifier + 'a>>> {
        let Some(factory) = &self.verification else {
            return Ok(None);
        };
        let mut archive = factory.archive();
        self.checked_settings(config, &mut archive)?;
        Ok(Some(factory.strict(archive)?))
    }
}

impl crate::Renderer<'_> {
    /// Stream a file with validated conformance declarations.
    ///
    /// # Errors
    /// Discard partial output on any failure, including strict rejection.
    pub fn render_checked_streaming_to(
        &self,
        input: &Path,
        config: &Config,
        out: &mut dyn Write,
        mut check: Validation<'_, impl Verifier>,
    ) -> Result<Vec<Diagnostic>> {
        let settings = self.checked_settings(config, &mut check.archive)?;
        let mut file = std::fs::File::open(input)?;
        self.checked(Source::File(input), config, settings, out, check, |dest| {
            std::io::copy(&mut file, dest)?;
            Ok(())
        })
    }

    /// Stream UTF-8 HTML from a reader with the supplied conformance checks.
    /// Pages can reach the writer before input EOF and verification.
    ///
    /// # Errors
    /// Discard partial output on input, rendering, verifier or output errors.
    pub fn render_reader_checked_streaming_to(
        &self,
        mut input: impl std::io::Read,
        base_dir: Option<&Path>,
        config: &Config,
        out: &mut dyn Write,
        check: Validation<'_, impl Verifier>,
    ) -> Result<Vec<Diagnostic>> {
        self.render_generated_checked_streaming_to(base_dir, config, out, check, |dest| {
            std::io::copy(&mut input, dest)?;
            Ok(())
        })
    }

    /// Stream generated HTML. Pages reach the writer before validation.
    /// Report mode returns diagnostics and omits failed declarations.
    ///
    /// # Errors
    /// Discard partial output on producer, rendering, verifier or writer
    /// errors, including strict rejection.
    pub fn render_generated_checked_streaming_to(
        &self,
        base_dir: Option<&Path>,
        config: &Config,
        out: &mut dyn Write,
        mut check: Validation<'_, impl Verifier>,
        produce: impl FnOnce(&mut dyn Write) -> Result<()>,
    ) -> Result<Vec<Diagnostic>> {
        let settings = self.checked_settings(config, &mut check.archive)?;
        self.checked(
            Source::Html { html: "", base_dir },
            config,
            settings,
            out,
            check,
            produce,
        )
    }

    /// Lay out a whole file, then return the PDF and validation diagnostics.
    /// Unlike streaming layout, this honors styles encountered late in the body.
    ///
    /// # Errors
    /// Returns input, rendering and validation errors. Strict rejection returns no PDF.
    pub fn render_checked(
        &self,
        input: &Path,
        config: &Config,
        check: Validation<'_, impl Verifier>,
    ) -> Result<(Vec<u8>, Vec<Diagnostic>)> {
        let mut bytes = Vec::new();
        let diagnostics = self.render_checked_to(input, config, &mut bytes, check)?;
        Ok((bytes, diagnostics))
    }

    /// Lay out the whole HTML string, then return the PDF and validation diagnostics.
    ///
    /// # Errors
    /// Returns rendering and validation errors. Strict rejection returns no PDF.
    pub fn render_html_checked(
        &self,
        html: &str,
        base_dir: Option<&Path>,
        config: &Config,
        check: Validation<'_, impl Verifier>,
    ) -> Result<(Vec<u8>, Vec<Diagnostic>)> {
        let mut bytes = Vec::new();
        let diagnostics = self.render_html_checked_to(html, base_dir, config, &mut bytes, check)?;
        Ok((bytes, diagnostics))
    }

    /// Complete file layout before painting pages directly to a forward-only writer.
    ///
    /// # Errors
    /// Discard partial output on input, rendering, validation or writer errors.
    pub fn render_checked_to(
        &self,
        input: &Path,
        config: &Config,
        out: &mut dyn Write,
        check: Validation<'_, impl Verifier>,
    ) -> Result<Vec<Diagnostic>> {
        self.checked_layout(Source::File(input), config, out, check)
    }

    /// Complete HTML layout before painting pages directly to a forward-only writer.
    /// Report mode returns diagnostics and omits failed declarations.
    ///
    /// # Errors
    /// Discard partial output on rendering, validation or writer errors.
    pub fn render_html_checked_to(
        &self,
        html: &str,
        base_dir: Option<&Path>,
        config: &Config,
        out: &mut dyn Write,
        check: Validation<'_, impl Verifier>,
    ) -> Result<Vec<Diagnostic>> {
        self.checked_layout(Source::Html { html, base_dir }, config, out, check)
    }

    fn checked_layout(
        &self,
        source: Source<'_>,
        config: &Config,
        out: &mut dyn Write,
        mut check: Validation<'_, impl Verifier>,
    ) -> Result<Vec<Diagnostic>> {
        let settings = self.checked_settings(config, &mut check.archive)?;
        crate::with_layout(
            source,
            config,
            self,
            LayoutConfig::default(),
            |status, resources, mut collector, url| {
                let layout = crate::completed(status)?;
                let mut checked = Checked::new(resources, url, config, self, settings, out, check)?;
                checked.sink.paint_layout(&layout, &mut collector)?;
                checked.complete(layout.anchors())
            },
        )
    }

    fn checked(
        &self,
        source: Source<'_>,
        config: &Config,
        settings: PdfSettings,
        out: &mut dyn Write,
        check: Validation<'_, impl Verifier>,
        produce: impl FnOnce(&mut dyn Write) -> Result<()>,
    ) -> Result<Vec<Diagnostic>> {
        with_resources(source, config, self, |resources, document_url| {
            let checked =
                Checked::new(resources, document_url, config, self, settings, out, check)?;
            let failure = checked.sink.failure.clone();
            drive(resources, config, self, checked, failure, produce)
        })
    }

    fn checked_settings(
        &self,
        config: &Config,
        requested: &mut Option<PdfA>,
    ) -> Result<PdfSettings> {
        crate::validate_render(config)?;
        let settings = self.render_settings(config)?;
        let (pdf, targets) = settings
            .pdf
            .checked(config, settings.required, *requested)?;
        *requested = targets.archive;
        Ok(pdf)
    }
}

struct Checked<'a, 'u, 'w, 'f, V: Verifier> {
    sink: Sink<'a, 'u, CheckedWriter<&'w mut dyn Write, V>>,
    mode: Mode,
    attachments: Vec<(crate::Attachment<'f>, &'f mut dyn std::io::Read)>,
}
impl<'a, 'u, 'w, 'f, V: Verifier> Checked<'a, 'u, 'w, 'f, V> {
    fn new(
        resources: &'a crate::images::Resources<'a>,
        document_url: &'u url::Url,
        config: &'u Config,
        renderer: &crate::Renderer<'_>,
        settings: PdfSettings,
        out: &'w mut dyn Write,
        check: Validation<'f, V>,
    ) -> Result<Self> {
        let targets = Targets {
            archive: check.archive,
            ua1: config.pdf_ua,
        };
        let doc = settings.start_checked(out, targets, check.verifier)?;
        let sink = Sink::with_document(
            resources,
            document_url,
            config,
            settings,
            renderer.glyph_renderer,
            doc,
            Default::default(),
        )?;
        Ok(Self {
            sink,
            mode: check.mode,
            attachments: check.attachments,
        })
    }

    fn complete(self, anchors: &raikiri_html::AnchorIndex) -> Result<Vec<Diagnostic>> {
        self.sink.finalize(anchors, |mut doc, m| {
            for (file, reader) in self.attachments {
                doc.attach_reader(file, reader)?;
            }
            Ok(doc.finish_checked(m, self.mode, |_| {})?.1)
        })
    }
}

impl<V: Verifier> PageSink for Checked<'_, '_, '_, '_, V> {
    type Output = Result<Vec<Diagnostic>>;
    fn page(
        &mut self,
        page: StreamPage<'_>,
        events: Vec<ConsumerPropertyEvent>,
    ) -> std::io::Result<()> {
        self.sink.deliver(page, events)
    }
    fn page_count_margins(
        &mut self,
        page: &raikiri_html::Page<'_>,
        boxes: &[MarginBox],
    ) -> std::io::Result<bool> {
        self.sink.deliver_margins(page, boxes)
    }
    fn finish(self, summary: StreamSummary) -> std::io::Result<Self::Output> {
        if let Err(error) = crate::images::check_limits(&summary.warnings) {
            return Ok(Err(error));
        }
        Ok(self.complete(&summary.anchors))
    }
}
