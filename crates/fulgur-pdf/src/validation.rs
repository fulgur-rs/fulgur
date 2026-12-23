use crate::PdfSettings;
use fulgur_core::{Config, Error, Result};
use std::io::Write;
use yuba::validation::{CheckedWriter, Diagnostic, Mode, PdfA, Profile, Targets, Verifier};

impl PdfSettings {
    /// Check ordinary output options before selecting a PDF/UA-1 verifier.
    /// Checked jobs instead derive their version from [Self::checked].
    ///
    /// # Errors
    /// Reject disabled XMP or a PDF version newer than 1.7.
    pub fn check_ua_options(&self) -> Result<()> {
        if !self.xmp_metadata {
            return Err(Error::Other("PDF/UA requires XMP metadata".into()));
        }
        if self.version > crate::PdfVersion::V1_7 {
            return Err(Error::Other("PDF/UA-1 requires PDF 1.7 or earlier".into()));
        }
        Ok(())
    }

    /// Resolve both requested and inherited profiles before creating a verifier.
    ///
    /// # Errors
    /// Reject conflicting profiles, disabled metadata, ASCII output and
    /// incompatible tagging options before publishing any document bytes.
    pub fn checked(
        mut self,
        config: &Config,
        inherited: Option<Profile>,
        requested: Option<PdfA>,
    ) -> Result<(Self, Targets)> {
        let mut targets = Targets {
            archive: requested,
            ua1: config.pdf_ua,
        };
        match inherited {
            Some(Profile::Archive(profile)) => {
                if requested.is_some_and(|other| other != profile) {
                    return Err(Error::Other("conflicting PDF/A profiles".into()));
                }
                targets.archive = Some(profile);
            }
            Some(Profile::Ua1) if !targets.ua1 => {
                return Err(Error::Other(
                    "the PDF/UA validator requires pdf_ua(true)".into(),
                ));
            }
            _ => {}
        }
        self.version = targets.pdf_version()?;
        if !self.xmp_metadata || self.ascii_compatible {
            return Err(Error::Other(
                "checked output requires XMP and binary PDF".into(),
            ));
        }
        if targets.requires_tagging() && !config.effective_tagging() {
            return Err(Error::Other("PDF/A level A requires tagging".into()));
        }
        if config.effective_tagging() && !self.enable_tagging {
            return Err(Error::Other(
                "PDF tagging is requested but PDF settings disable tagging".into(),
            ));
        }
        Ok((self, targets))
    }

    /// Start the candidate using settings resolved by [Self::checked].
    ///
    /// # Errors
    /// Propagates output, verifier and color profile errors.
    pub fn start_checked<W: Write, V: Verifier>(
        self,
        out: W,
        targets: Targets,
        verifier: V,
    ) -> std::io::Result<yuba::Document<CheckedWriter<W, V>>> {
        let mut doc = yuba::Document::new_checked(out, targets, verifier)?;
        doc.compress_content(self.compress_content_streams);
        if self.no_device_cs && targets.archive.is_none() {
            doc.use_srgb()?;
        }
        Ok(doc)
    }
}

/// Validation for one document. The profiles determine the PDF version.
/// Enable PDF/UA-1 through `Config::pdf_ua`. Use a trusted verifier that
/// checks all requested profiles. Human accessibility checks still apply.
pub struct Validation<'f, V> {
    /// Optional PDF/A profile. Level A requires tagging.
    /// Both backends inherit an existing PDF/A profile when omitted.
    /// Conflicting profiles fail before writing any bytes.
    pub archive: Option<PdfA>,
    /// Reject invalid output or complete it without conformance claims.
    pub mode: Mode,
    /// Receives the complete candidate including the index.
    pub verifier: V,
    /// Files read after page delivery and before validation.
    pub attachments: Vec<(yuba::Attachment<'f>, &'f mut dyn std::io::Read)>,
}

// Only renderer-wide factories need dynamic dispatch. Per-call Validation
// keeps its concrete verifier and may borrow non-static state.
trait FinishVerifier: Write {
    fn finish(self: Box<Self>, targets: Targets) -> std::io::Result<Vec<Diagnostic>>;
}

impl<V: Verifier> FinishVerifier for V {
    fn finish(self: Box<Self>, targets: Targets) -> std::io::Result<Vec<Diagnostic>> {
        (*self).verify(targets)
    }
}

impl Verifier for Box<dyn FinishVerifier + '_> {
    fn verify(self, targets: Targets) -> std::io::Result<Vec<Diagnostic>> {
        self.finish(targets)
    }
}

type CreateVerifier<'a> =
    dyn Fn() -> std::io::Result<Box<dyn FinishVerifier + 'a>> + Send + Sync + 'a;

/// Reusable factory for strict verification, shared across layout backends.
/// Only the factory is shared. Each output owns a fresh verifier.
pub struct Verification<'a> {
    archive: Option<PdfA>,
    create: Box<CreateVerifier<'a>>,
}

impl<'a> Verification<'a> {
    /// Supply a trusted verifier factory and an optional PDF/A profile.
    pub fn new<V: Verifier + 'a>(
        archive: Option<PdfA>,
        create: impl Fn() -> std::io::Result<V> + Send + Sync + 'a,
    ) -> Self {
        Self {
            archive,
            create: Box::new(move || Ok(Box::new(create()?))),
        }
    }

    /// Share a factory with a renderer that borrows this policy.
    pub fn borrowed(&self) -> Verification<'_> {
        Verification {
            archive: self.archive,
            create: Box::new(move || (self.create)()),
        }
    }

    /// PDF/A profile selected by the factory.
    pub fn archive(&self) -> Option<PdfA> {
        self.archive
    }

    /// Start one strict validation after resolving any inherited profile.
    pub fn strict(
        &self,
        archive: Option<PdfA>,
    ) -> std::io::Result<Validation<'static, impl Verifier + 'a + use<'a>>> {
        Ok(Validation {
            archive,
            mode: Mode::Strict,
            verifier: (self.create)()?,
            attachments: Vec::new(),
        })
    }
}
