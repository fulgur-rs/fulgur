use crate::RenderOptions;
use fulgur_core::{Error, Result};
use raikiri_html::{FontCollectionBuilder, RenderFonts};
use skrifa::{
    MetadataProvider,
    raw::{FileRef, types::NameId},
};

pub(super) fn fonts(options: &RenderOptions<'_>) -> Result<Option<RenderFonts>> {
    let bundle = options.assets.filter(|bundle| !bundle.fonts.is_empty());
    if bundle.is_none() && !cfg!(feature = "chart") {
        return if options.system_fonts {
            Ok(None)
        } else {
            Ok(Some(RenderFonts::without_fonts()))
        };
    }
    let mut builder = FontCollectionBuilder::new().system_fonts(options.system_fonts);
    for data in bundle.iter().flat_map(|bundle| &bundle.fonts) {
        let bytes = data.clone();
        let file = FileRef::new(&bytes)
            .map_err(|error| Error::Asset(format!("invalid bundled font: {error}")))?;
        if matches!(file, FileRef::Collection(_)) {
            // Every face of a TTC/OTC is registered under the family name it
            // records, so the faces are selected by family name in CSS. A face
            // that records none stays available as a fallback.
            builder = builder.shared_font(None, bytes);
            continue;
        }
        for family in family_names(&file)? {
            builder = builder.shared_font(Some(family), bytes.clone());
        }
    }
    // Chart labels name the family fulgur-chart measures them with, so the
    // same face must be available to the SVG text of the chart image.
    #[cfg(feature = "chart")]
    {
        builder = builder.font_bytes(
            fulgur_chart::font::DEFAULT_FAMILY,
            fulgur_chart::font::DEFAULT_FONT,
        );
    }
    builder
        .build()
        .map(Some)
        .map_err(|error| Error::Asset(error.to_string()))
}

fn family_names(file: &FileRef<'_>) -> Result<Vec<String>> {
    let mut families = Vec::new();
    for font in file.fonts() {
        let font =
            font.map_err(|error| Error::Asset(format!("invalid bundled font face: {error}")))?;
        let family = font
            .localized_strings(NameId::TYPOGRAPHIC_FAMILY_NAME)
            .english_or_first()
            .or_else(|| {
                font.localized_strings(NameId::FAMILY_NAME)
                    .english_or_first()
            })
            .map(|value| value.to_string())
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| Error::Asset("bundled font has no family name".into()))?;
        if !families.contains(&family) {
            families.push(family);
        }
    }
    if families.is_empty() {
        return Err(Error::Asset("bundled font has no faces".into()));
    }
    Ok(families)
}
