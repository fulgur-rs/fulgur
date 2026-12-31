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
        self.configure(&mut doc)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PdfVersion;
    use std::sync::{Arc, Mutex};

    fn ua_config() -> Config {
        Config::builder().pdf_ua(true).build()
    }

    /// Verifier that records forwarded bytes and returns canned diagnostics.
    #[derive(Clone, Default)]
    struct Recorder {
        bytes: Arc<Mutex<Vec<u8>>>,
        diagnostics: Vec<Diagnostic>,
    }

    impl Write for Recorder {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.bytes.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Verifier for Recorder {
        fn verify(self, _targets: Targets) -> std::io::Result<Vec<Diagnostic>> {
            Ok(self.diagnostics)
        }
    }

    fn err_text(r: Result<impl std::fmt::Debug>) -> String {
        r.unwrap_err().to_string()
    }

    #[test]
    fn check_ua_options_accepts_defaults_and_older_versions() {
        for version in [PdfVersion::V1_4, PdfVersion::V1_7] {
            let settings = PdfSettings {
                version,
                ..Default::default()
            };
            assert!(settings.check_ua_options().is_ok(), "{version:?}");
        }
    }

    #[test]
    fn check_ua_options_rejects_missing_xmp_and_new_versions() {
        let no_xmp = PdfSettings {
            xmp_metadata: false,
            ..Default::default()
        };
        assert!(err_text(no_xmp.check_ua_options()).contains("XMP"));

        let v2 = PdfSettings {
            version: PdfVersion::V2_0,
            ..Default::default()
        };
        assert!(err_text(v2.check_ua_options()).contains("1.7"));
    }

    #[test]
    fn checked_derives_version_from_targets() {
        // (archive profile, pdf_ua, expected version)
        let cases = [
            (Some(PdfA::A1b), false, PdfVersion::V1_4),
            (Some(PdfA::A2u), false, PdfVersion::V1_7),
            (Some(PdfA::A3b), true, PdfVersion::V1_7),
            (None, true, PdfVersion::V1_7),
            (Some(PdfA::A4), false, PdfVersion::V2_0),
        ];
        for (archive, ua, expected) in cases {
            let config = Config::builder().pdf_ua(ua).build();
            let settings = PdfSettings {
                // The input version must be overwritten by the targets.
                version: PdfVersion::V1_5,
                ..Default::default()
            };
            let (out, targets) = settings.checked(&config, None, archive).unwrap();
            assert_eq!(out.version, expected, "{archive:?} ua={ua}");
            assert_eq!(targets.archive, archive);
            assert_eq!(targets.ua1, ua);
        }
    }

    #[test]
    fn checked_rejects_empty_or_incompatible_targets() {
        // No profile at all, and PDF/A-1 combined with PDF/UA-1.
        let none = PdfSettings::default().checked(&Config::default(), None, None);
        assert!(none.is_err());
        let a1_ua = PdfSettings::default().checked(&ua_config(), None, Some(PdfA::A1b));
        assert!(a1_ua.is_err());
    }

    #[test]
    fn checked_inherits_archive_profile() {
        let inherited = Some(Profile::Archive(PdfA::A2b));
        let (_, targets) = PdfSettings::default()
            .checked(&Config::default(), inherited, None)
            .unwrap();
        assert_eq!(targets.archive, Some(PdfA::A2b));
        assert!(!targets.ua1);

        // An identical explicit request is not a conflict.
        let same = PdfSettings::default().checked(&Config::default(), inherited, Some(PdfA::A2b));
        assert!(same.is_ok());
    }

    #[test]
    fn checked_rejects_conflicting_archive_profiles() {
        let r = PdfSettings::default().checked(
            &Config::default(),
            Some(Profile::Archive(PdfA::A2b)),
            Some(PdfA::A3b),
        );
        assert!(err_text(r).contains("conflicting"));
    }

    #[test]
    fn checked_inherited_ua1_requires_pdf_ua_config() {
        let inherited = Some(Profile::Ua1);
        let r = PdfSettings::default().checked(&Config::default(), inherited, None);
        assert!(err_text(r).contains("pdf_ua(true)"));

        let (_, targets) = PdfSettings::default()
            .checked(&ua_config(), inherited, None)
            .unwrap();
        assert!(targets.ua1);
    }

    #[test]
    fn checked_rejects_disabled_xmp_and_ascii_output() {
        for settings in [
            PdfSettings {
                xmp_metadata: false,
                ..Default::default()
            },
            PdfSettings {
                ascii_compatible: true,
                ..Default::default()
            },
        ] {
            let r = settings.checked(&ua_config(), None, None);
            assert!(err_text(r).contains("XMP and binary"));
        }
    }

    #[test]
    fn checked_requires_tagging_for_level_a() {
        // PDF/A-2a needs tags, but neither tagging nor pdf_ua is enabled.
        let config = Config::builder().tagged(false).build();
        let r = PdfSettings::default().checked(&config, None, Some(PdfA::A2a));
        assert!(err_text(r).contains("level A"));

        // Level B does not need tags.
        let b = PdfSettings::default().checked(&config, None, Some(PdfA::A2b));
        assert!(b.is_ok());

        // Enabling tagging satisfies level A.
        let tagged = Config::builder().tagged(true).build();
        let a = PdfSettings::default().checked(&tagged, None, Some(PdfA::A2a));
        assert!(a.is_ok());
    }

    #[test]
    fn checked_rejects_tagging_disabled_in_settings() {
        let settings = PdfSettings {
            enable_tagging: false,
            ..Default::default()
        };
        let r = settings.checked(&ua_config(), None, None);
        assert!(err_text(r).contains("disable tagging"));

        // Without requested tagging the same setting is harmless.
        let tagless = Config::builder().tagged(false).build();
        let ok = settings.checked(&tagless, None, Some(PdfA::A2b));
        assert!(ok.is_ok());
    }

    #[test]
    fn start_checked_forwards_header_to_verifier() {
        for (archive, ua) in [(Some(PdfA::A2b), false), (None, true)] {
            let config = Config::builder().pdf_ua(ua).build();
            let (settings, targets) = PdfSettings::default()
                .checked(&config, None, archive)
                .unwrap();
            let recorder = Recorder::default();
            let seen = recorder.bytes.clone();
            let mut out = Vec::new();
            let doc = settings.start_checked(&mut out, targets, recorder).unwrap();
            drop(doc);
            assert!(seen.lock().unwrap().starts_with(b"%PDF-1.7"));
        }
    }

    #[test]
    fn verification_strict_builds_fresh_validation_each_time() {
        let created = Arc::new(Mutex::new(0usize));
        let counter = created.clone();
        let verification = Verification::new(Some(PdfA::A2b), move || {
            *counter.lock().unwrap() += 1;
            Ok(Recorder::default())
        });
        assert_eq!(verification.archive(), Some(PdfA::A2b));

        let first = verification.strict(Some(PdfA::A2b)).unwrap();
        assert_eq!(first.archive, Some(PdfA::A2b));
        assert_eq!(first.mode, Mode::Strict);
        assert!(first.attachments.is_empty());
        let second = verification.strict(None).unwrap();
        assert_eq!(second.archive, None);
        assert_eq!(*created.lock().unwrap(), 2);
    }

    #[test]
    fn verification_borrowed_shares_profile_and_factory() {
        let created = Arc::new(Mutex::new(0usize));
        let counter = created.clone();
        let verification = Verification::new(Some(PdfA::A3b), move || {
            *counter.lock().unwrap() += 1;
            Ok(Recorder::default())
        });
        let borrowed = verification.borrowed();
        assert_eq!(borrowed.archive(), Some(PdfA::A3b));
        borrowed.strict(None).unwrap();
        verification.strict(None).unwrap();
        assert_eq!(*created.lock().unwrap(), 2);
    }

    #[test]
    fn verification_strict_propagates_factory_error() {
        let verification = Verification::new(None, || -> std::io::Result<Recorder> {
            Err(std::io::Error::other("no validator"))
        });
        let err = verification.strict(None).err().expect("factory must fail");
        assert_eq!(err.to_string(), "no validator");
    }

    #[test]
    fn boxed_verifier_returns_inner_diagnostics() {
        let diagnostic = Diagnostic {
            profile: Profile::Ua1,
            rule: "rule".into(),
            message: "message".into(),
        };
        let verification = Verification::new(None, {
            let diagnostic = diagnostic.clone();
            move || {
                Ok(Recorder {
                    diagnostics: vec![diagnostic.clone()],
                    ..Default::default()
                })
            }
        });
        let validation = verification.strict(None).unwrap();
        let targets = Targets {
            archive: None,
            ua1: true,
        };
        let found = validation.verifier.verify(targets).unwrap();
        assert_eq!(found, vec![diagnostic]);
    }
}
