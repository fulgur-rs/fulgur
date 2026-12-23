//! Stream the common prefix and gate the final metadata and index on validation.
use super::*;
use yuba::validation::{CheckedWriter, Diagnostic, Mode, PdfA, Targets, Verifier};

/// Validation for one document. The profiles determine the PDF version.
/// Enable PDF/UA-1 through `Config::pdf_ua`. Use a trusted verifier that
/// checks all requested profiles. Human accessibility checks still apply.
pub struct Validation<'f, V> {
    /// Optional PDF/A profile. Level A requires tagging.
    pub archive: Option<PdfA>,
    /// Reject invalid output or complete it without conformance claims.
    pub mode: Mode,
    /// Receives the complete candidate including the index.
    pub verifier: V,
    /// Files read after page delivery and before validation.
    pub attachments: Vec<(crate::Attachment<'f>, &'f mut dyn std::io::Read)>,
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
        check: Validation<'_, impl Verifier>,
    ) -> Result<Vec<Diagnostic>> {
        let mut file = std::fs::File::open(input)?;
        self.checked(Source::File(input), config, out, check, |dest| {
            std::io::copy(&mut file, dest)?;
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
        check: Validation<'_, impl Verifier>,
        produce: impl FnOnce(&mut dyn Write) -> Result<()>,
    ) -> Result<Vec<Diagnostic>> {
        self.checked(
            Source::Html { html: "", base_dir },
            config,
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
        check: Validation<'_, impl Verifier>,
    ) -> Result<Vec<Diagnostic>> {
        let settings = self.checked_settings(config, check.archive)?;
        crate::with_layout(
            source,
            config,
            self,
            LayoutConfig::default(),
            |status, resources, mut collector, url| {
                let layout = crate::completed(status)?;
                let mut checked = Checked::new(resources, url, config, self, settings, out, check)?;
                if let PageOutput::RequiresTaggedReplay =
                    checked.sink.paint_layout(&layout, &mut collector)?
                {
                    return Err(Error::PdfGeneration(
                        "tagged output requires native page drawing".into(),
                    ));
                }
                checked.complete(layout.anchors(), BTreeMap::new())
            },
        )
    }

    fn checked(
        &self,
        source: Source<'_>,
        config: &Config,
        out: &mut dyn Write,
        check: Validation<'_, impl Verifier>,
        produce: impl FnOnce(&mut dyn Write) -> Result<()>,
    ) -> Result<Vec<Diagnostic>> {
        let settings = self.checked_settings(config, check.archive)?;
        with_resources(source, config, self, |resources, document_url| {
            let checked =
                Checked::new(resources, document_url, config, self, settings, out, check)?;
            let failure = checked.sink.failure.clone();
            drive(resources, config, &self.options, checked, failure, produce)
        })
    }

    fn checked_settings(
        &self,
        config: &Config,
        archive: Option<PdfA>,
    ) -> Result<krilla::SerializeSettings> {
        crate::validate_render(config)?;
        let mut settings = self.pdf_settings(config)?;
        let targets = Targets {
            archive,
            ua1: config.pdf_ua,
        };
        let version = match targets.version()? {
            (1, 4) => PdfVersion::Pdf14,
            (1, 7) => PdfVersion::Pdf17,
            (2, 0) => PdfVersion::Pdf20,
            _ => return Err(Error::Other("unsupported checked PDF version".into())),
        };
        if !settings.xmp_metadata || settings.ascii_compatible {
            return Err(Error::Other(
                "checked output requires XMP and binary PDF".into(),
            ));
        }
        if !matches!(
            settings.configuration.validator(),
            Validator::None | Validator::UA1
        ) {
            return Err(Error::Other(
                "select PDF/A through Validation.archive".into(),
            ));
        }
        check_glyph_renderer(&settings)?;
        if matches!(archive, Some(PdfA::A1a | PdfA::A2a | PdfA::A3a)) && !config.effective_tagging()
        {
            return Err(Error::Other("PDF/A level A requires tagging".into()));
        }
        settings.configuration = krilla::configure::Configuration::new_with_version(version);
        Ok(settings)
    }
}

struct Checked<'a, 'u, 'w, 'f, V: Verifier> {
    sink: Sink<'a, 'u, CheckedWriter<&'w mut dyn Write, V>>,
    mode: Mode,
    attachments: Vec<(crate::Attachment<'f>, &'f mut dyn std::io::Read)>,
}
impl<'a, 'u, 'w, 'f, V: Verifier> Checked<'a, 'u, 'w, 'f, V> {
    fn new(
        resources: &'a RenderResources<'a>,
        document_url: &'u url::Url,
        config: &'u Config,
        renderer: &crate::Renderer<'_>,
        settings: krilla::SerializeSettings,
        out: &'w mut dyn Write,
        check: Validation<'f, V>,
    ) -> Result<Self> {
        let targets = Targets {
            archive: check.archive,
            ua1: config.pdf_ua,
        };
        let mut doc = yuba::Document::new_checked(out, targets, check.verifier)?;
        doc.compress_content(settings.compress_content_streams);
        if settings.no_device_cs && targets.archive.is_none() {
            doc.use_srgb()?;
        }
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

    fn complete(
        self,
        anchors: &raikiri_html::AnchorIndex,
        margins: BTreeMap<u32, Vec<MarginBox>>,
    ) -> Result<Vec<Diagnostic>> {
        self.sink.finalize(anchors, margins, |mut doc, m| {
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
    fn finish(self, summary: StreamSummary) -> std::io::Result<Self::Output> {
        Ok(self.complete(
            &summary.anchors,
            summary.page_count_margin_boxes.into_iter().collect(),
        ))
    }
}
