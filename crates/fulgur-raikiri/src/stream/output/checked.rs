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

    fn checked(
        &self,
        source: Source<'_>,
        config: &Config,
        out: &mut dyn Write,
        check: Validation<'_, impl Verifier>,
        produce: impl FnOnce(&mut dyn Write) -> Result<()>,
    ) -> Result<Vec<Diagnostic>> {
        crate::validate_render(config)?;
        let mut settings = self.pdf_settings(config)?;
        let targets = Targets {
            archive: check.archive,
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
        if !std::ptr::fn_addr_eq(
            settings.render_svg_glyph_fn,
            krilla::SerializeSettings::default().render_svg_glyph_fn,
        ) {
            return Err(Error::Other(
                "checked output cannot use custom SVG glyph callbacks".into(),
            ));
        }
        if matches!(check.archive, Some(PdfA::A1a | PdfA::A2a | PdfA::A3a))
            && !config.effective_tagging()
        {
            return Err(Error::Other("PDF/A level A requires tagging".into()));
        }
        settings.configuration = krilla::configure::Configuration::new_with_version(version);
        with_resources(source, config, self, |resources, document_url| {
            let failure = Rc::new(RefCell::new(None));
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
                doc,
                failure.clone(),
            )?;
            drive(
                resources,
                config,
                &self.options,
                Checked {
                    sink,
                    mode: check.mode,
                    attachments: check.attachments,
                },
                failure,
                produce,
            )
        })
    }
}

struct Checked<'a, 'u, 'w, 'f, V: Verifier> {
    sink: Sink<'a, 'u, CheckedWriter<&'w mut dyn Write, V>>,
    mode: Mode,
    attachments: Vec<(crate::Attachment<'f>, &'f mut dyn std::io::Read)>,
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
        Ok(self.sink.finalize(
            &summary.anchors,
            summary.page_count_margin_boxes.into_iter().collect(),
            |mut doc, m| {
                for (file, reader) in self.attachments {
                    doc.attach_reader(file, reader)?;
                }
                Ok(doc.finish_checked(m, self.mode, |_| {})?.1)
            },
        ))
    }
}
