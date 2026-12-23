use fulgur_core::{AssetBundle, Config, Result};
use std::path::Path;

pub(super) fn render(
    input: &Path,
    config: &Config,
    assets: AssetBundle,
    system_fonts: bool,
    verifier: Option<&Path>,
    out: &mut dyn std::io::Write,
) -> Result<()> {
    let html = std::fs::read_to_string(input)?;
    let base_path = input
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    render_html(
        &html,
        base_path,
        config,
        assets,
        system_fonts,
        verifier,
        out,
    )
}

pub(super) fn render_html(
    html: &str,
    base_path: &Path,
    config: &Config,
    assets: AssetBundle,
    system_fonts: bool,
    verifier: Option<&Path>,
    out: &mut dyn std::io::Write,
) -> Result<()> {
    let mut builder = fulgur_blitz::Engine::builder()
        .base_path(base_path)
        .system_fonts(system_fonts);
    if config.overrides.page_size {
        builder = builder.page_size(config.page_size);
    }
    if config.overrides.margin {
        builder = builder.margin(config.margin);
    }
    if config.overrides.landscape {
        builder = builder.landscape(config.landscape);
    }
    builder = builder.assets(assets);
    if let Some(program) = verifier {
        builder = builder.verapdf(program, None);
    }
    if let Some(value) = &config.title {
        builder = builder.title(value);
    }
    if let Some(value) = &config.description {
        builder = builder.description(value);
    }
    if let Some(value) = &config.lang {
        builder = builder.lang(value);
    }
    if let Some(value) = &config.creator {
        builder = builder.creator(value);
    }
    if let Some(value) = &config.producer {
        builder = builder.producer(value);
    }
    if let Some(value) = &config.creation_date {
        builder = builder.creation_date(value);
    }
    builder = builder
        .authors(config.authors.iter())
        .keywords(config.keywords.iter());
    let engine = builder
        .bookmarks(config.bookmarks)
        .tagged(config.enable_tagging)
        .pdf_ua(config.pdf_ua)
        .build();
    #[cfg(feature = "legacy")]
    if config.pdf_ua && verifier.is_none() {
        return Ok(out.write_all(&engine.render(html)?)?);
    }
    engine.render_to(html, out)
}

#[cfg(test)]
mod tests;
