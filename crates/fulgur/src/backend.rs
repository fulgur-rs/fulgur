//! Selection of the layout backend used to render HTML.

use crate::{Engine, Error, PageLayout, Result};
use std::path::Path;

/// The layout backend that turns HTML into a PDF.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Backend {
    /// The Blitz backend, which supports the full `Engine` feature set.
    /// This is the default.
    #[default]
    Blitz,
    /// The Raikiri backend, which is still under development.
    ///
    /// Available only with the `raikiri` feature.
    #[cfg(feature = "raikiri")]
    Raikiri,
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for crate::Engine {}
}

/// Backend selection for [`Engine`].
///
/// This trait is sealed: it is implemented only for [`Engine`], so methods can
/// be added later without breaking implementors.
///
/// [crate::EngineBuilder::verifier] applies strict validation to all PDF
/// outputs, including templates, batches and Raikiri input streaming.
/// A rejected document can leave a partial stream. Discard it on error.
///
/// For Raikiri templates with a base path, a single-component template
/// name identifies the document for links such as `report.html#details`.
/// Directory components in a template name do not change the asset root
/// or provide a document name. Plain HTML input ignores registered templates.
pub trait EngineExt: sealed::Sealed {
    /// Renders `html` to PDF bytes with the chosen backend.
    ///
    /// * [`Backend::Blitz`] is equivalent to [`Engine::render`].
    /// * `Backend::Raikiri` renders with the engine's configuration, base
    ///   path, asset bundle and system-font setting. Like
    ///   [`Engine::render`], it renders `html` and not a template registered
    ///   on the engine; use [`render_template_with`](Self::render_template_with)
    ///   for that. Both backends use [`Engine::pdf_settings`].
    ///   Raikiri rejects settings that conflict with tagging or PDF/UA.
    ///   Without installed or bundled fonts, graphics can still render,
    ///   but HTML text without a usable face produces an asset error.
    fn render_html_with(&self, backend: Backend, html: &str) -> Result<Vec<u8>>;

    /// Lay out the full HTML input, then write finished pages without retaining
    /// the complete PDF. This applies styles from the entire document.
    ///
    /// # Errors
    /// Discard partial output on failure. PDF/UA requires a verifier.
    fn render_html_to_with(
        &self,
        backend: Backend,
        html: &str,
        out: &mut dyn std::io::Write,
    ) -> Result<()>;

    /// Expand the template in memory and write the resulting PDF page by page.
    ///
    /// # Errors
    /// Propagates expansion errors and [Self::render_html_to_with] errors.
    fn render_template_to_with(&self, backend: Backend, out: &mut dyn std::io::Write)
    -> Result<()>;

    /// Reads an HTML file incrementally and paints pages as they become final.
    /// Returns the complete PDF in memory. Relative resources resolve under
    /// the input file's directory, independently of the engine's base path.
    /// The file is read as HTML without template expansion.
    ///
    /// Raikiri ignores style elements inside the body and fixed elements
    /// introduced after the first page is delivered. Put styles in the head.
    ///
    /// # Errors
    /// Only the Raikiri backend supports streaming, with the `raikiri` feature.
    /// PDF/UA requires a verifier. Input, asset, layout and
    /// PDF serialization errors are propagated without a batch retry.
    fn render_streaming_with(&self, backend: Backend, input: &Path) -> Result<Vec<u8>>;

    /// Stream the expanded template into Raikiri using the engine's base path.
    /// The template, data and final PDF stay in memory.
    ///
    /// # Errors
    /// Returns template errors and the same streaming restrictions as
    /// [`Self::render_streaming_with`].
    fn render_template_streaming_with(&self, backend: Backend) -> Result<Vec<u8>>;

    /// Deliver final Raikiri pages to a forward-only writer.
    /// Discard partial output if this returns an error.
    ///
    /// # Errors
    /// Same restrictions as [Self::render_streaming_with]. Output,
    /// verification and final flush errors are propagated.
    fn render_streaming_to_with(
        &self,
        backend: Backend,
        input: &Path,
        out: &mut dyn std::io::Write,
    ) -> Result<()>;

    /// Read UTF-8 HTML incrementally and return the complete PDF in memory.
    /// Relative assets resolve under the engine's base path. Registered
    /// templates are ignored.
    ///
    /// # Errors
    /// Same restrictions and errors as [Self::render_reader_streaming_to_with].
    fn render_reader_streaming_with(
        &self,
        backend: Backend,
        input: impl std::io::Read,
    ) -> Result<Vec<u8>>;

    /// Stream UTF-8 HTML from a reader and deliver final pages to a writer.
    /// Neither side needs to seek. Raikiri can flush pages before input EOF.
    /// Relative assets resolve under the engine's base path. Registered
    /// templates are ignored.
    ///
    /// ```no_run
    /// # #[cfg(feature = "raikiri")]
    /// # fn example() -> fulgur::Result<()> {
    /// use fulgur::{Backend, Engine, EngineExt};
    /// Engine::builder().build().render_reader_streaming_to_with(
    ///     Backend::Raikiri,
    ///     std::io::stdin().lock(),
    ///     &mut std::io::stdout().lock(),
    /// )?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// Same restrictions as [Self::render_streaming_to_with]. Discard partial
    /// output on any input, rendering, verification or output error.
    fn render_reader_streaming_to_with(
        &self,
        backend: Backend,
        input: impl std::io::Read,
        out: &mut dyn std::io::Write,
    ) -> Result<()>;

    /// Expand a template while streaming final pages to the writer.
    ///
    /// # Errors
    /// Propagates template errors and [Self::render_streaming_to_with] errors.
    fn render_template_streaming_to_with(
        &self,
        backend: Backend,
        out: &mut dyn std::io::Write,
    ) -> Result<()>;

    /// Expands the engine's template with its data and renders the result
    /// with the chosen backend.
    ///
    /// * [`Backend::Blitz`] is equivalent to [`Engine::render_template`].
    /// * `Backend::Raikiri` renders [`Engine::expand_template`] as
    ///   [`render_html_with`](Self::render_html_with) does.
    ///
    /// Either backend returns `Error::Template` when no template is set.
    fn render_template_with(&self, backend: Backend) -> Result<Vec<u8>>;

    /// Renders each HTML string with the chosen backend, returning one
    /// result per input in input order. A failure in one item does not
    /// abort the rest.
    ///
    /// * [`Backend::Blitz`] is equivalent to [`Engine::render_batch`].
    /// * `Backend::Raikiri` renders each item as
    ///   [`render_html_with`](Self::render_html_with) does.
    ///
    /// With the `parallel` feature, items run concurrently on rayon's global
    /// thread pool with either backend; without it they run in order. The
    /// Raikiri backend registers bundled fonts once per batch. Each item
    /// retains its own document and PDF caches.
    fn render_batch_with<S: AsRef<str> + Sync>(
        &self,
        backend: Backend,
        htmls: &[S],
    ) -> Vec<Result<Vec<u8>>>;

    /// Lays out `html` with the chosen backend and reports its pages: the
    /// page count and each page's size and resolved margins, in PDF points.
    ///
    /// The pages are the ones [`render_html_with`](Self::render_html_with)
    /// produces with the same backend, and each size is that page's
    /// `MediaBox`. A page turned by `page-orientation` (Raikiri only) is
    /// reported before the turn, which the PDF applies with `/Rotate`.
    /// Checks that need the painted PDF, such as the document language
    /// `pdf_ua` requires, are not made, so a document `render_html_with`
    /// refuses for that reason still has a layout.
    ///
    /// * [`Backend::Blitz`] is equivalent to [`Engine::page_layout`].
    /// * `Backend::Raikiri` ignores PDF serialization settings during layout.
    ///
    /// The Blitz-only [`Engine::layout`] has no Raikiri counterpart: its
    /// output carries the Blitz backend's own drawing data.
    fn page_layout_with(&self, backend: Backend, html: &str) -> Result<PageLayout>;
}

#[cfg(feature = "raikiri")]
fn raikiri_options(engine: &Engine) -> fulgur_raikiri::RenderOptions<'_> {
    fulgur_raikiri::RenderOptions {
        assets: engine.assets(),
        system_fonts: engine.system_fonts(),
        ..Default::default()
    }
}

#[cfg(feature = "raikiri")]
/// Prepare the Raikiri renderer with this engine’s fonts, assets and PDF settings.
///
/// # Errors
/// Returns registration errors for invalid assets or incompatible checked PDF settings.
pub fn raikiri_renderer(engine: &Engine) -> Result<fulgur_raikiri::Renderer<'_>> {
    let renderer = fulgur_raikiri::Renderer::new(raikiri_options(engine))?;
    let renderer = match engine.svg_glyph_renderer() {
        Some(callback) => renderer.with_svg_glyph_renderer(callback),
        None => renderer,
    };
    let (settings, inherited) = engine.pdf_settings_for_validation()?;
    let renderer = match engine.verification() {
        Some(factory) => renderer.with_verification(factory.borrowed()),
        None => renderer,
    };
    Ok(match inherited {
        Some(profile) => renderer.with_profiled_pdf_settings(settings, profile),
        None => renderer.with_pdf_settings(settings),
    })
}

#[cfg(feature = "raikiri")]
/// Prepare a renderer for expanded template HTML. With a base directory,
/// a simple template filename identifies same-document links. Names with
/// directory components never change the asset root.
///
/// # Errors
/// Returns the asset errors of [raikiri_renderer].
pub fn raikiri_template_renderer(engine: &Engine) -> Result<fulgur_raikiri::Renderer<'_>> {
    let renderer = raikiri_renderer(engine)?;
    Ok(match engine.template_name() {
        Some(name) => renderer.with_document_name(Path::new(name)),
        None => renderer,
    })
}

impl EngineExt for Engine {
    fn render_html_with(&self, backend: Backend, html: &str) -> Result<Vec<u8>> {
        match backend {
            Backend::Blitz => self.render(html),
            #[cfg(feature = "raikiri")]
            Backend::Raikiri => {
                raikiri_renderer(self)?.render_html(html, self.base_path(), self.config())
            }
        }
    }

    fn render_html_to_with(
        &self,
        backend: Backend,
        html: &str,
        out: &mut dyn std::io::Write,
    ) -> Result<()> {
        match backend {
            Backend::Blitz => self.render_to(html, out),
            #[cfg(feature = "raikiri")]
            Backend::Raikiri => {
                raikiri_renderer(self)?.render_html_to(html, self.base_path(), self.config(), out)
            }
        }
    }

    fn render_template_to_with(
        &self,
        backend: Backend,
        out: &mut dyn std::io::Write,
    ) -> Result<()> {
        let html = self.expand_template()?;
        match backend {
            Backend::Blitz => self.render_to(&html, out),
            #[cfg(feature = "raikiri")]
            Backend::Raikiri => raikiri_template_renderer(self)?.render_html_to(
                &html,
                self.base_path(),
                self.config(),
                out,
            ),
        }
    }

    fn render_streaming_with(&self, backend: Backend, input: &Path) -> Result<Vec<u8>> {
        match (backend, input) {
            (Backend::Blitz, _) => Err(Error::Other(
                "streaming requires the Raikiri backend".into(),
            )),
            #[cfg(feature = "raikiri")]
            (Backend::Raikiri, path) => {
                raikiri_renderer(self)?.render_streaming(path, self.config())
            }
        }
    }

    fn render_template_streaming_with(&self, backend: Backend) -> Result<Vec<u8>> {
        match backend {
            Backend::Blitz => Err(Error::Other(
                "streaming requires the Raikiri backend".into(),
            )),
            #[cfg(feature = "raikiri")]
            Backend::Raikiri => raikiri_template_renderer(self)?.render_generated_streaming(
                self.base_path(),
                self.config(),
                |out| self.expand_template_to(out),
            ),
        }
    }

    fn render_streaming_to_with(
        &self,
        backend: Backend,
        input: &Path,
        out: &mut dyn std::io::Write,
    ) -> Result<()> {
        match (backend, input, out) {
            (Backend::Blitz, ..) => Err(Error::Other(
                "streaming requires the Raikiri backend".into(),
            )),
            #[cfg(feature = "raikiri")]
            (Backend::Raikiri, path, out) => {
                raikiri_renderer(self)?.render_streaming_to(path, self.config(), out)
            }
        }
    }

    fn render_reader_streaming_with(
        &self,
        backend: Backend,
        input: impl std::io::Read,
    ) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.render_reader_streaming_to_with(backend, input, &mut bytes)?;
        Ok(bytes)
    }

    fn render_reader_streaming_to_with(
        &self,
        backend: Backend,
        input: impl std::io::Read,
        out: &mut dyn std::io::Write,
    ) -> Result<()> {
        match (backend, input, out) {
            (Backend::Blitz, ..) => Err(Error::Other(
                "streaming requires the Raikiri backend".into(),
            )),
            #[cfg(feature = "raikiri")]
            (Backend::Raikiri, reader, out) => raikiri_renderer(self)?.render_reader_streaming_to(
                reader,
                self.base_path(),
                self.config(),
                out,
            ),
        }
    }

    fn render_template_streaming_to_with(
        &self,
        backend: Backend,
        out: &mut dyn std::io::Write,
    ) -> Result<()> {
        match (backend, out) {
            (Backend::Blitz, _) => Err(Error::Other(
                "streaming requires the Raikiri backend".into(),
            )),
            #[cfg(feature = "raikiri")]
            (Backend::Raikiri, out) => raikiri_template_renderer(self)?
                .render_generated_streaming_to(self.base_path(), self.config(), out, |input| {
                    self.expand_template_to(input)
                }),
        }
    }

    fn render_template_with(&self, backend: Backend) -> Result<Vec<u8>> {
        match backend {
            Backend::Blitz => self.render_template(),
            #[cfg(feature = "raikiri")]
            Backend::Raikiri => {
                let html = self.expand_template()?;
                raikiri_template_renderer(self)?.render_html(&html, self.base_path(), self.config())
            }
        }
    }

    fn render_batch_with<S: AsRef<str> + Sync>(
        &self,
        backend: Backend,
        htmls: &[S],
    ) -> Vec<Result<Vec<u8>>> {
        match backend {
            Backend::Blitz => self.render_batch(htmls),
            #[cfg(feature = "raikiri")]
            Backend::Raikiri => {
                if htmls.is_empty() {
                    return Vec::new();
                }
                let renderer = raikiri_renderer(self);
                let render = |html: &S| match &renderer {
                    Ok(renderer) => {
                        renderer.render_html(html.as_ref(), self.base_path(), self.config())
                    }
                    // Setup errors belong to every input, in the same slots as render errors.
                    Err(Error::Asset(message)) => Err(Error::Asset(message.clone())),
                    Err(error) => Err(Error::Other(error.to_string())),
                };
                #[cfg(feature = "parallel")]
                {
                    use rayon::prelude::*;
                    htmls.par_iter().map(render).collect()
                }
                #[cfg(not(feature = "parallel"))]
                htmls.iter().map(render).collect()
            }
        }
    }

    fn page_layout_with(&self, backend: Backend, html: &str) -> Result<PageLayout> {
        match backend {
            Backend::Blitz => self.page_layout(html),
            #[cfg(feature = "raikiri")]
            Backend::Raikiri => fulgur_raikiri::page_layout_html_with_options(
                html,
                self.base_path(),
                self.config(),
                &raikiri_options(self),
            ),
        }
    }
}
