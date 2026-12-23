use std::io::Write;
use yuba::validation::{Diagnostic, Mode, PdfA, Targets, Verifier};

/// Validation for one document. The profiles determine the PDF version.
/// Enable PDF/UA-1 through `Config::pdf_ua`. Use a trusted verifier that
/// checks all requested profiles. Human accessibility checks still apply.
pub struct Validation<'f, V> {
    /// Optional PDF/A profile. Level A requires tagging.
    /// Raikiri inherits an existing renderer PDF/A profile when omitted.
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
