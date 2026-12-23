//! Pair the writer used for painting with the matching document finalizer.
use crate::{PdfSettings, Validation};
use std::io::{self, Write};
use yuba::{
    Document, Metadata,
    validation::{CheckedWriter, Diagnostic, Targets, Verifier},
};

pub(crate) trait Finalize<W: Write>:
    FnOnce(Document<W>, &Metadata<'_>) -> io::Result<()>
{
}
impl<W: Write, F: FnOnce(Document<W>, &Metadata<'_>) -> io::Result<()>> Finalize<W> for F {}

type Started<W, F> = io::Result<(Document<W>, F)>;

pub(crate) trait Target {
    type Writer: Write;
    fn start(self, settings: PdfSettings) -> Started<Self::Writer, impl Finalize<Self::Writer>>;
}

impl Target for &mut dyn Write {
    type Writer = Self;
    fn start(self, settings: PdfSettings) -> Started<Self, impl Finalize<Self>> {
        Ok((
            settings.start(self)?,
            move |doc: Document<Self>, metadata: &Metadata<'_>| {
                doc.finish_with_metadata(metadata, settings.xmp_metadata, |_| {})?
                    .flush()
            },
        ))
    }
}

pub(crate) struct Checked<'w, 'f, V> {
    pub out: &'w mut dyn Write,
    pub targets: Targets,
    pub check: Validation<'f, V>,
    pub diagnostics: &'w mut Vec<Diagnostic>,
}

impl<'w, V: Verifier> Target for Checked<'w, '_, V> {
    type Writer = CheckedWriter<&'w mut dyn Write, V>;
    fn start(self, settings: PdfSettings) -> Started<Self::Writer, impl Finalize<Self::Writer>> {
        let mut doc = Document::new_checked(self.out, self.targets, self.check.verifier)?;
        doc.compress_content(settings.compress_content_streams);
        if settings.no_device_cs && self.targets.archive.is_none() {
            doc.use_srgb()?;
        }
        Ok((
            doc,
            move |mut doc: Document<Self::Writer>, metadata: &Metadata<'_>| {
                for (file, reader) in self.check.attachments {
                    doc.attach_reader(file, reader)?;
                }
                let (out, diagnostics) = doc.finish_checked(metadata, self.check.mode, |_| {})?;
                out.flush()?;
                *self.diagnostics = diagnostics;
                Ok(())
            },
        ))
    }
}
