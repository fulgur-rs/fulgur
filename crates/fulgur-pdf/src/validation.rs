use yuba::validation::{Mode, PdfA};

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
