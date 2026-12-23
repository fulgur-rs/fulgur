//! Import only the current compatibility page. Its drawing resources and
//! encoded streams are copied by Yuba, independently of the output size.
use super::{Attributes, Doc};
use fulgur_core::{Error, Result};
use pdf_writer::Ref;
use yuba::import::{AppendOptions, Limits, lopdf};

pub(super) fn page(
    doc: &mut Doc<impl std::io::Write>,
    bytes: Vec<u8>,
    attrs: Attributes<'_>,
    as_form: Option<yuba::DeferredForm>,
) -> Result<(Ref, Option<yuba::DeferredAnnotations>)> {
    let input = lopdf::Document::load_mem(&bytes)
        .map_err(|e| Error::PdfGeneration(format!("page resources: {e}")))?;
    drop(bytes);
    let mut source = doc.pdf_source(&input, Limits::default())?;
    if let Some(form) = as_form {
        return Ok((doc.finish_imported_form(&mut source, 0, form)?, None));
    }
    Ok(doc.append_pdf_page_with(
        &mut source,
        0,
        AppendOptions {
            rotation: attrs.rotation,
            underlay: attrs.margin.map(|(id, _)| ("FulgurMarginBoxes", id)),
            defer_annotations: attrs.annotations,
        },
    )?)
}
