//! Raikiri layout backend for Fulgur.
//!
//! The input is a file path or an HTML string and the output is PDF bytes. Drawing covers page
//! geometry, box backgrounds and borders, text, and resolved images. No other backend is used
//! as a fallback.
//!
//! For an ICC-tagged local image whose encoded source is larger than its
//! decoded RGBA buffer, the renderer may retain the original in an anonymous
//! temporary file until the document is finished. Bundled images share the
//! caller's buffer. The PDF output itself remains forward-only.

use fulgur_core::units::F32Units;
use fulgur_core::{AssetBundle, Config, Error, Margin, PageGeometry, PageLayout, PageSize, Result};
pub use raikiri_html::SvgRendering;
use raikiri_html::{
    DocumentLayout, LayoutConfig, LayoutOptions, LayoutStatus, MediaContext, MediaType,
    PageDefaults, RenderResources, layout, parse_html_with_resources,
};
use raikiri_traits::PageBox;
pub use raikiri_traits::RenderLimits;
use std::path::Path;
mod settings;
pub use fulgur_pdf::{PdfSettings, PdfVersion};
use settings::Settings;
pub use stream::output::Validation;
pub use yuba::{AssociationKind, Attachment, svg::GlyphRenderer as SvgGlyphRenderer, validation};

/// Drawing types for [Renderer::with_svg_glyph_renderer].
pub mod svg_glyph {
    pub use yuba::{geom, paint, svg::Glyph};
}

/// Rendering resources for the Raikiri development backend.
///
/// Fonts supplied by the bundle are registered in order. Each bundle image
/// is a file at the URL its name resolves to against the base directory (the
/// input file's directory); documents reach it with ordinary URL resolution,
/// ahead of the files in that directory.
#[derive(Clone, Copy)]
pub struct RenderOptions<'a> {
    /// Optional user stylesheets and bundled fonts.
    pub assets: Option<&'a AssetBundle>,
    /// Whether host-dependent system font fallback is enabled.
    pub system_fonts: bool,
    /// How an SVG picture is drawn when its element declares no
    /// `--raikiri-svg-rendering`. Vector, unless set.
    pub svg_rendering: SvgRendering,
    /// Device pixels per CSS pixel of an SVG drawn as pixels. One, unless set;
    /// a value that is not finite and greater than zero is ignored.
    pub svg_raster_scale: f32,
}

impl Default for RenderOptions<'_> {
    fn default() -> Self {
        Self {
            assets: None,
            system_fonts: true,
            svg_rendering: SvgRendering::default(),
            svg_raster_scale: 1.0,
        }
    }
}

/// A reusable renderer for documents with the same immutable asset bundle.
/// Font registration is shared. Each call creates its own document, image
/// resolver, web font layer and PDF caches.
pub struct Renderer<'a> {
    options: RenderOptions<'a>,
    limits: Option<RenderLimits>,
    fonts: Option<raikiri_html::RenderFonts>,
    settings: Settings,
    glyph_renderer: Option<SvgGlyphRenderer>,
    verification: Option<stream::output::Verification<'a>>,
    document_name: Option<&'a Path>,
}

impl<'a> Renderer<'a> {
    /// Register the bundled fonts once.
    ///
    /// # Errors
    /// Returns an asset error if the font configuration is invalid.
    pub fn new(options: RenderOptions<'a>) -> Result<Self> {
        Ok(Self {
            fonts: assets::fonts(&options)?,
            limits: None,
            settings: Default::default(),
            glyph_renderer: None,
            verification: None,
            document_name: None,
            options,
        })
    }

    /// Apply Raikiri's parsing and layout budgets to each document.
    ///
    /// Batch and streaming renders use the same limits, including when a
    /// verifier is configured. Each render starts with fresh counters.
    /// These limits do not impose a process memory cap or a PDF size limit.
    /// Discard any partial output if a render exceeds a limit.
    ///
    /// ```
    /// use fulgur_raikiri::{Renderer, RenderLimits};
    ///
    /// let limits = RenderLimits::builder()
    ///     .max_dom_nodes(Some(50_000))
    ///     .max_cascade_output_bytes(Some(128 << 20))
    ///     .max_document_pages(Some(100))
    ///     .build();
    /// let renderer = Renderer::new(Default::default())?.with_render_limits(limits);
    /// # Ok::<(), fulgur_core::Error>(())
    /// ```
    #[must_use]
    pub fn with_render_limits(mut self, limits: RenderLimits) -> Self {
        self.limits = Some(limits);
        self
    }

    fn layout_config(&self, config: &Config, mut layout: LayoutConfig) -> LayoutConfig {
        if let Some(limits) = &self.limits {
            layout.limits = limits.clone();
        }
        print_layout_config(config, layout)
    }

    /// Give generated HTML a file name for same-document links. Only a
    /// single file name with a base directory is used. The file need not
    /// exist. File inputs always retain their own URL.
    #[must_use]
    pub fn with_document_name(mut self, name: &'a Path) -> Self {
        self.document_name = (name.file_name() == Some(name.as_os_str())).then_some(name);
        self
    }

    /// Override OpenType SVG glyphs in native batch and streaming output.
    /// Returning `None` selects the built-in renderer for that glyph.
    /// Use the checked streaming APIs for conformance validation.
    ///
    /// ```
    /// use fulgur_raikiri::{RenderOptions, Renderer, svg_glyph::{geom, paint}};
    /// let renderer = Renderer::new(RenderOptions::default())?
    ///     .with_svg_glyph_renderer(|glyph, surface| {
    ///         if glyph.id != 42 { return Ok(None); }
    ///         let em = f32::from(glyph.units_per_em);
    ///         let bounds = geom::Rect::from_xywh(0., -em, em, em).unwrap();
    ///         surface.set_fill(Some(paint::Color::Rgb(0, 0, 255).into()));
    ///         surface.draw_path(&geom::PathBuilder::from_rect(bounds))?;
    ///         Ok(Some(bounds))
    ///     });
    /// # Ok::<(), fulgur_core::Error>(())
    /// ```
    #[must_use]
    pub fn with_svg_glyph_renderer(mut self, renderer: SvgGlyphRenderer) -> Self {
        self.glyph_renderer = Some(renderer);
        self
    }

    /// Require strict veraPDF validation on every ordinary render call.
    /// Supply a trusted executable path independent of the input document.
    /// Select PDF/A here or in serialization settings, or enable PDF/UA
    /// through the document config. Missing targets and conflicts are errors.
    /// Each call uses a fresh verifier and never retries without validation.
    /// Explicit checked methods take their own [Validation] instead.
    /// Discard partial output after any error.
    #[cfg(feature = "verapdf")]
    #[must_use]
    pub fn with_verapdf(
        self,
        program: impl Into<std::path::PathBuf>,
        archive: Option<validation::PdfA>,
    ) -> Self {
        let program = program.into();
        self.with_verifier(archive, move || validation::VeraPdf::new(&program))
    }

    /// Render a file with the prepared fonts.
    ///
    /// # Errors
    /// Returns the errors of [`render_with_options`].
    pub fn render(&self, input: &Path, config: &Config) -> Result<Vec<u8>> {
        if let Some(check) = self.strict_validation(config)? {
            return self
                .render_checked(input, config, check)
                .map(|(bytes, _)| bytes);
        }
        validate_render(config)?;
        render_source(Source::File(input), config, self)
    }

    /// Render an in-memory document with the prepared fonts.
    ///
    /// # Errors
    /// Returns the errors of [`render_html_with_options`].
    pub fn render_html(
        &self,
        html: &str,
        base_dir: Option<&Path>,
        config: &Config,
    ) -> Result<Vec<u8>> {
        if let Some(check) = self.strict_validation(config)? {
            return self
                .render_html_checked(html, base_dir, config, check)
                .map(|(bytes, _)| bytes);
        }
        validate_render(config)?;
        render_source(Source::Html { html, base_dir }, config, self)
    }

    /// Lay out the complete file, then paint pages to a forward-only writer.
    /// Unlike streaming input, this applies styles from the entire document.
    ///
    /// # Errors
    /// Discard partial output on layout, validation or I/O errors. Conformance
    /// targets require a configured verifier.
    pub fn render_to(
        &self,
        input: &Path,
        config: &Config,
        out: &mut dyn std::io::Write,
    ) -> Result<()> {
        if let Some(check) = self.strict_validation(config)? {
            return self.render_checked_to(input, config, out, check).map(drop);
        }
        self.write_source(Source::File(input), config, out)
    }

    /// Paint a complete HTML string to a forward-only writer. Relative URLs
    /// resolve under the same base directory as in [Self::render_html].
    ///
    /// # Errors
    /// See [Self::render_to]. Discard partial output on error.
    pub fn render_html_to(
        &self,
        html: &str,
        base_dir: Option<&Path>,
        config: &Config,
        out: &mut dyn std::io::Write,
    ) -> Result<()> {
        if let Some(check) = self.strict_validation(config)? {
            return self
                .render_html_checked_to(html, base_dir, config, out, check)
                .map(drop);
        }
        self.write_source(Source::Html { html, base_dir }, config, out)
    }

    fn write_source(
        &self,
        source: Source<'_>,
        config: &Config,
        out: &mut dyn std::io::Write,
    ) -> Result<()> {
        validate_render(config)?;
        let settings = self.pdf_settings(config)?;
        let writer = stream::output::LayoutWriter {
            settings,
            glyph_renderer: self.glyph_renderer,
            out,
        };
        with_layout(
            source,
            config,
            self,
            LayoutConfig::default(),
            |status, resources, collector, url| {
                let layout = completed(status)?;
                writer
                    .paint(&layout, resources, config, collector, url)
                    .map(drop)
            },
        )
    }

    /// Stream a file with the prepared fonts.
    ///
    /// # Errors
    /// Returns the errors of [`render_streaming`].
    pub fn render_streaming(&self, input: &Path, config: &Config) -> Result<Vec<u8>> {
        if let Some(check) = self.strict_validation(config)? {
            let mut bytes = Vec::new();
            self.render_checked_streaming_to(input, config, &mut bytes, check)?;
            return Ok(bytes);
        }
        stream::validate_stream(config)?;
        stream::render_prepared(input, config, self)
    }

    /// Stream final pages to a forward-only output. Discard partial output on error.
    ///
    /// # Errors
    /// Propagates input, rendering and output errors.
    pub fn render_streaming_to(
        &self,
        input: &Path,
        config: &Config,
        out: &mut dyn std::io::Write,
    ) -> Result<()> {
        if let Some(check) = self.strict_validation(config)? {
            return self
                .render_checked_streaming_to(input, config, out, check)
                .map(|_| ());
        }
        stream::validate_stream(config)?;
        let settings = self.pdf_settings(config)?;
        let file = std::fs::File::open(input)?;
        stream::output::render(Source::File(input), config, self, settings, out, |dest| {
            crate::stream::feed_reader(file, dest)
        })
    }

    /// Read UTF-8 HTML incrementally from a pipe or other forward-only reader.
    /// Relative assets resolve against `base_dir`. Final pages can reach `out`
    /// before the reader returns EOF. Neither side needs to seek.
    ///
    /// # Errors
    /// Propagates input, rendering and output errors. Discard partial output on error.
    pub fn render_reader_streaming_to(
        &self,
        input: impl std::io::Read,
        base_dir: Option<&Path>,
        config: &Config,
        out: &mut dyn std::io::Write,
    ) -> Result<()> {
        self.render_generated_streaming_to(base_dir, config, out, |dest| {
            crate::stream::feed_reader(input, dest)
        })
    }

    /// Supply generated UTF-8 HTML while receiving final pages on a separate writer.
    ///
    /// # Errors
    /// Propagates producer, rendering and output errors. Partial output is invalid.
    pub fn render_generated_streaming_to(
        &self,
        base_dir: Option<&Path>,
        config: &Config,
        out: &mut dyn std::io::Write,
        produce: impl FnOnce(&mut dyn std::io::Write) -> Result<()>,
    ) -> Result<()> {
        if let Some(check) = self.strict_validation(config)? {
            return self
                .render_generated_checked_streaming_to(base_dir, config, out, check, produce)
                .map(|_| ());
        }
        stream::validate_stream(config)?;
        stream::output::render(
            Source::Html { html: "", base_dir },
            config,
            self,
            self.pdf_settings(config)?,
            out,
            produce,
        )
    }

    /// Stream generated HTML into layout, resolving assets under `base_dir`.
    /// The producer writes UTF-8 and must propagate write errors.
    ///
    /// # Errors
    /// Returns producer errors and the errors of [`render_streaming`].
    pub fn render_generated_streaming(
        &self,
        base_dir: Option<&Path>,
        config: &Config,
        produce: impl FnOnce(&mut dyn std::io::Write) -> Result<()>,
    ) -> Result<Vec<u8>> {
        if let Some(check) = self.strict_validation(config)? {
            let mut bytes = Vec::new();
            self.render_generated_checked_streaming_to(
                base_dir, config, &mut bytes, check, produce,
            )?;
            return Ok(bytes);
        }
        stream::validate_stream(config)?;
        stream::render_generated(Source::Html { html: "", base_dir }, config, self, produce)
    }
}

fn validate_render(config: &Config) -> Result<()> {
    config.validate()?;
    config
        .creation_date
        .as_deref()
        .map(metadata::timestamp)
        .transpose()?;
    Ok(())
}

/// Read, lay out, and paint an HTML file using default rendering resources.
///
/// Page settings act as CSS defaults unless marked explicit in the config.
/// Local resources are limited to the input file's directory.
///
/// # Errors
/// Returns an error for invalid config, input IO, layout, or PDF generation.
pub fn render(input: &Path, config: &Config) -> Result<Vec<u8>> {
    render_with_options(input, config, &RenderOptions::default())
}

/// Render with additional user stylesheets and bundled fonts.
///
/// The same resources remain alive throughout parsing, layout, and painting.
///
/// # Errors
/// Returns an asset error for invalid fonts or text without a usable face
/// when system fonts are disabled. Other errors match [`render`].
pub fn render_with_options(
    input: &Path,
    config: &Config,
    options: &RenderOptions<'_>,
) -> Result<Vec<u8>> {
    validate_render(config)?;
    render_source(Source::File(input), config, &Renderer::new(*options)?)
}

/// Lay out and paint an HTML string using default rendering resources.
///
/// Relative URLs resolve against `base_dir`, and local resources are limited
/// to that directory, as for a file inside it. Without a base directory the
/// document behaves like `about:blank`: no resource is read and only
/// same-document fragment links resolve.
///
/// # Errors
/// Returns an error for invalid config, an unreadable base directory, layout,
/// or PDF generation.
pub fn render_html(html: &str, base_dir: Option<&Path>, config: &Config) -> Result<Vec<u8>> {
    render_html_with_options(html, base_dir, config, &RenderOptions::default())
}

/// Render an HTML string with additional user stylesheets and bundled fonts.
///
/// # Errors
/// Returns an asset error as [`render_with_options`] does; other errors match
/// [`render_html`].
pub fn render_html_with_options(
    html: &str,
    base_dir: Option<&Path>,
    config: &Config,
    options: &RenderOptions<'_>,
) -> Result<Vec<u8>> {
    validate_render(config)?;
    render_source(
        Source::Html { html, base_dir },
        config,
        &Renderer::new(*options)?,
    )
}

/// Lay out an HTML string and report its pages, without painting a PDF.
///
/// The pages and their page boxes are the ones
/// [`render_html_with_options`] paints with the same arguments: the page
/// count and each page's `MediaBox` size and resolved margins, in PDF
/// points. A page that `page-orientation` turns is reported before the
/// turn: the PDF shows it through the page's `/Rotate` entry, which this
/// summary does not carry.
///
/// # Errors
/// Returns the configuration, metadata, input and layout errors
/// [`render_html_with_options`] returns, including a layout that did not
/// complete. Checks that need the painted document, such as the document
/// language PDF/UA requires, are not made.
pub fn page_layout_html_with_options(
    html: &str,
    base_dir: Option<&Path>,
    config: &Config,
    options: &RenderOptions<'_>,
) -> Result<PageLayout> {
    validate_render(config)?;
    with_layout(
        Source::Html { html, base_dir },
        config,
        &Renderer::new(*options)?,
        LayoutConfig::default(),
        |status, _resources, _collector, _document_url| Ok(page_layout(&completed(status)?)),
    )
}

/// The page boxes of `document`, in PDF points.
fn page_layout(document: &DocumentLayout) -> PageLayout {
    let pt = |px: f32| px.as_px().in_pt().to_f32();
    PageLayout::new(
        document
            .pages()
            .map(|page| {
                let geometry = page.geometry();
                let (page_box, margins) = (geometry.page_box, geometry.margins);
                PageGeometry::new(
                    PageSize {
                        width: pt(page_box.width),
                        height: pt(page_box.height),
                    },
                    Margin {
                        top: pt(margins.top),
                        right: pt(margins.right),
                        bottom: pt(margins.bottom),
                        left: pt(margins.left),
                    },
                )
            })
            .collect(),
    )
}

/// The document of a completed layout.
fn completed(status: LayoutStatus) -> Result<DocumentLayout> {
    // `LayoutStatus` is non-exhaustive; anything but a completed layout,
    // including an abort, leaves no pages to draw.
    let LayoutStatus::Completed(document) = status else {
        return Err(Error::Layout(
            "Raikiri layout was aborted or did not complete".into(),
        ));
    };
    images::check_limits(document.warnings())?;
    Ok(document)
}

fn render_source(source: Source<'_>, config: &Config, renderer: &Renderer<'_>) -> Result<Vec<u8>> {
    let settings = renderer.pdf_settings(config)?;
    with_layout(
        source,
        config,
        renderer,
        LayoutConfig::default(),
        |status, resources, collector, document_url| {
            draw(
                status,
                resources,
                config,
                collector,
                document_url,
                settings,
                renderer.glyph_renderer,
            )
        },
    )
}

/// Where the HTML comes from and which directory its resources come from.
#[derive(Clone, Copy)]
enum Source<'a> {
    /// A file, read whole; resources come from its directory.
    File(&'a Path),
    /// HTML already in memory, with an optional base directory.
    Html {
        html: &'a str,
        base_dir: Option<&'a Path>,
    },
}

impl<'a> Source<'a> {
    /// The file provider and the document URL.
    fn files(
        self,
        document_name: Option<&Path>,
    ) -> Result<(files::BaseDirectoryProvider, url::Url)> {
        match self {
            Self::File(input) => {
                let files = files::BaseDirectoryProvider::for_input(input)?;
                let document_url = files.document_url(input)?;
                Ok((files, document_url))
            }
            Self::Html { base_dir, .. } => {
                let files = match base_dir {
                    Some(dir) => files::BaseDirectoryProvider::for_directory(dir)?,
                    None => files::BaseDirectoryProvider::none(),
                };
                let document_url = match (base_dir, document_name) {
                    (Some(_), Some(name)) => files.document_url(name)?,
                    _ => files.directory_url()?,
                };
                Ok((files, document_url))
            }
        }
    }
}

/// Draw a layout result as PDF bytes.
fn draw(
    status: LayoutStatus,
    resources: &images::Resources<'_>,
    config: &Config,
    collector: bookmarks::BookmarkCollector,
    document_url: &url::Url,
    settings: PdfSettings,
    glyph_renderer: Option<SvgGlyphRenderer>,
) -> Result<Vec<u8>> {
    let document = completed(status)?;
    stream::output::LayoutWriter {
        settings,
        glyph_renderer,
        out: Vec::new(),
    }
    .paint(&document, resources, config, collector, document_url)
}

#[cfg(test)]
fn layout_file(input: &Path, config: &Config, layout_config: LayoutConfig) -> Result<LayoutStatus> {
    with_layout(
        Source::File(input),
        config,
        &Renderer::new(RenderOptions::default())?,
        layout_config,
        |status, _resources, _collector, _document_url| Ok(status),
    )
}

fn with_layout<T>(
    source: Source<'_>,
    config: &Config,
    renderer: &Renderer<'_>,
    layout_config: LayoutConfig,
    consume: impl FnOnce(
        LayoutStatus,
        &images::Resources<'_>,
        bookmarks::BookmarkCollector,
        &url::Url,
    ) -> Result<T>,
) -> Result<T> {
    let options = &renderer.options;
    with_resources(source, config, renderer, |resources, document_url| {
        // Let the parser enforce its byte budget while reading the file.
        let document = match source {
            Source::File(path) => parse_html_with_resources(std::fs::File::open(path)?, resources),
            Source::Html { html, .. } => parse_html_with_resources(html.as_bytes(), resources),
        }
        .map_err(|error| match error {
            raikiri_traits::RenderError::Parse(raikiri_traits::ParseError::Io(e)) => Error::Io(e),
            other => images::layout_error(other),
        })?;
        let registrations = if config.effective_bookmarks() {
            bookmarks::registrations()
        } else {
            Vec::new()
        };
        let mut collector = bookmarks::BookmarkCollector::default();
        let mut layout_options = LayoutOptions::new()
            .resources(resources)
            .svg_rendering(options.svg_rendering)
            .svg_raster_scale(options.svg_raster_scale);
        if config.effective_bookmarks() {
            layout_options = layout_options.consumer_properties(&registrations, &mut collector);
        }
        let defaults = page_defaults(config);
        let layout_config = renderer.layout_config(config, layout_config);
        let status = layout(&document, defaults, layout_config, layout_options)
            .map_err(images::layout_error)?;
        consume(status, resources, collector, document_url)
    })
}

/// Build the parse and layout resources for `source` and pass them to
/// `consume` with the URL of the document.
fn with_resources<T>(
    source: Source<'_>,
    config: &Config,
    renderer: &Renderer<'_>,
    consume: impl FnOnce(&images::Resources<'_>, &url::Url) -> Result<T>,
) -> Result<T> {
    let options = &renderer.options;
    let fonts = renderer.fonts.clone();
    let (files, document_url) = source.files(renderer.document_name)?;
    let network = bundle::Sandbox::new(options.assets, files);
    let mut resources = RenderResources::new()
        .stylesheet(DEFAULT_FONT_STYLESHEET)
        .stylesheet(page_stylesheet(config))
        .network_provider(&network)
        .base_url(document_url.clone())
        // Browsers snap a used border width to whole CSS pixels (CSS Values 4,
        // "snap a length as a border width"): `1pt` is `1px`, and `thin` is
        // `1px`. Without a scale Raikiri keeps the fractional width, which makes
        // every bordered box slightly taller than in Chromium and moves page
        // breaks. The scale is 1.0 because Chromium's print layout uses one
        // device pixel per CSS pixel; layout, painting and streaming all build
        // their resources here, so they agree on the snapped widths.
        .border_width_device_scale(Some(1.0));
    if let Some(limits) = &renderer.limits {
        resources = resources.render_limits(limits.clone());
    }
    if config.effective_bookmarks() {
        resources = resources.stylesheet(bookmarks::heading_stylesheet());
    }
    if let Some(bundle) = options.assets {
        for css in &bundle.css {
            resources = resources.stylesheet(css.clone());
        }
    }
    if let Some(fonts) = fonts {
        resources = resources.fonts(fonts);
    }
    let originals = images::Originals::default();
    let pending = images::Pending::default();
    let svg_fonts = std::sync::Arc::new(resources.svg_fonts());
    #[cfg(feature = "chart")]
    let svg_fonts = std::sync::Arc::new(chart::ChartSvgFonts::new(svg_fonts));
    let images = raikiri_net::ImageResolver::new_with_svg_fonts(
        images::Capture(&network, &pending),
        svg_fonts,
    );
    let resolver = images::OptionalImages(&images, &pending, &originals);
    let resources = resources
        .replaced_resolver(&resolver)
        .image_pixel_source(&images);
    #[cfg(feature = "chart")]
    let resources = resources.element_hook(&chart::ChartRenderer);
    consume(
        &images::Resources {
            inner: resources,
            originals: &originals,
            cmyk_profile: options
                .assets
                .and_then(|assets| assets.cmyk_profile.as_deref().map(Vec::as_slice)),
        },
        &document_url,
    )
}

/// Fulgur's default typeface, the generic `sans-serif` family, as a
/// user-origin rule on the root element.
///
/// The initial `font-family` is up to the user agent (CSS Fonts 4 §2.1).
/// Raikiri starts from `serif` like browsers do, while the Blitz backend
/// starts from `sans-serif`; this keeps text the document does not style
/// in the same family with either engine. Set on the root, it also reaches
/// the page context and its margin boxes, which inherit from the root
/// element (CSS Paged Media 3 §6). Every author declaration beats it, and
/// user-agent rules on descendants such as `pre` still apply to them.
///
/// Bundled stylesheets share the user origin, so the rule sits in the first
/// anonymous layer with zero specificity: any bundled rule for the root,
/// unlayered or in a later layer, still wins (CSS Cascade 5 §6.4).
const DEFAULT_FONT_STYLESHEET: &str = "@layer { :where(html) { font-family: sans-serif } }";

/// The configured page size as the page box Raikiri uses wherever CSS leaves
/// the size to the user agent.
///
/// That covers no `@page size`, `size: auto`, and an orientation alone
/// (`size: landscape`), which rotates this box. This matches the Blitz backend,
/// where the configured size is the default and `auto` means that size.
fn page_defaults(config: &Config) -> PageDefaults {
    let size = configured_page_size(config);
    let mut page_box = PageBox::new();
    page_box.width = size.width.as_pt().in_px().to_f32();
    page_box.height = size.height.as_pt().in_px().to_f32();
    let mut defaults = PageDefaults::builder().page_box(page_box);
    // An explicit size is already oriented in the user stylesheet.
    if config.overrides.landscape && config.landscape && !config.overrides.page_size {
        defaults = defaults.orientation_override(raikiri_html::PageOrientation::Landscape);
    }
    defaults.build()
}

// Print queries use the selected sheet before margins or authored page rules.
// Raikiri keeps this viewport independent of the layout's page defaults.
fn print_layout_config(config: &Config, mut layout: LayoutConfig) -> LayoutConfig {
    // The historical A4 and A3 page boxes use point values rounded to
    // hundredths. Recover their nominal dimensions for queries only.
    let size = configured_page_size(config);
    let landscape = size.width > size.height;
    let size = if landscape { size.landscape() } else { size };
    let (width, height) = if size == PageSize::A4 {
        (210.0 * 96.0 / 25.4, 297.0 * 96.0 / 25.4)
    } else if size == PageSize::A3 {
        (297.0 * 96.0 / 25.4, 420.0 * 96.0 / 25.4)
    } else {
        (
            size.width.as_pt().in_px().to_f32(),
            size.height.as_pt().in_px().to_f32(),
        )
    };
    let (width, height) = if landscape {
        (height, width)
    } else {
        (width, height)
    };
    layout.media_context = MediaContext::with_fractional_viewport(MediaType::Print, width, height);
    layout
}

fn configured_page_size(config: &Config) -> fulgur_core::PageSize {
    if config.landscape {
        config.page_size.landscape()
    } else {
        config.page_size
    }
}

/// The margins of `config`, and its page size when explicitly set, as a
/// user-origin `@page` rule.
///
/// User declarations lose to the document's own `@page` rules, which matches
/// Fulgur's defaults: CSS `margin` wins unless the caller set it explicitly.
/// The default page size comes from [`page_defaults`] instead, so that
/// `size: auto` and an orientation alone also resolve against it. A field
/// marked in [`Config::overrides`] is declared `!important`, and important
/// user declarations beat every author declaration (CSS Cascade 4 §6.2).
fn page_stylesheet(config: &Config) -> String {
    let margin = config.margin;
    let margin_priority = important(config.overrides.margin);
    let size = if config.overrides.page_size {
        let size = configured_page_size(config);
        format!("size: {}pt {}pt !important; ", size.width, size.height)
    } else {
        String::new()
    };
    format!(
        "@page {{ {size}margin: {}pt {}pt {}pt {}pt{margin_priority}; }}",
        margin.top, margin.right, margin.bottom, margin.left,
    )
}

fn important(set: bool) -> &'static str {
    if set { " !important" } else { "" }
}

#[cfg(test)]
mod tests;

mod bundle;
#[cfg(feature = "chart")]
mod chart;
mod files;
mod images;
mod paint;

mod assets;

mod metadata;

mod bookmarks;

mod tagging;

mod orientation;
mod stream;

pub use stream::render_streaming;
