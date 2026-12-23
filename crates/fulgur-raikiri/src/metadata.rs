#[cfg(feature = "legacy")]
use fulgur_core::Config;
use fulgur_core::{Error, Result};
#[cfg(feature = "legacy")]
use krilla::metadata::{DateTime, Metadata};

/// The document metadata. `html_title` and `html_lang` are the document's
/// `<title>` and root `lang`, used when the configuration sets neither.
#[cfg(feature = "legacy")]
pub(super) fn build(
    config: &Config,
    html_title: Option<String>,
    html_lang: Option<String>,
) -> Result<Metadata> {
    let mut metadata = Metadata::new()
        .authors(config.authors.clone())
        .keywords(config.keywords.clone());
    if let Some(value) = config.title.clone().or(html_title) {
        metadata = metadata.title(value);
    }
    if let Some(value) = &config.description {
        metadata = metadata.description(value.clone());
    }
    let lang = config.lang.clone().filter(|lang| !lang.trim().is_empty());
    if let Some(value) = lang.or(html_lang) {
        metadata = metadata.language(value);
    }
    if let Some(value) = &config.creator {
        metadata = metadata.creator(value.clone());
    }
    if let Some(value) = &config.producer {
        metadata = metadata.producer(value.clone());
    }
    if let Some(value) = &config.creation_date {
        metadata = metadata.creation_date(parse_date(value)?);
    }
    Ok(metadata)
}

pub(super) fn timestamp(value: &str) -> Result<yuba::Timestamp> {
    value
        .parse()
        .map_err(|err: std::io::Error| Error::PdfGeneration(err.to_string()))
}

#[cfg(feature = "legacy")]
fn parse_date(value: &str) -> Result<DateTime> {
    let (y, m, d, h, min, sec) = timestamp(value)?.components();
    let date = DateTime::new(y)
        .month(m)
        .day(d)
        .hour(h)
        .minute(min)
        .second(sec);
    Ok(if value.ends_with('Z') {
        date.utc_offset_hour(0)
    } else {
        date
    })
}
