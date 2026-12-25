use fulgur_core::{Error, Result};

pub(super) fn timestamp(value: &str) -> Result<yuba::Timestamp> {
    value
        .parse()
        .map_err(|err: std::io::Error| Error::PdfGeneration(err.to_string()))
}
