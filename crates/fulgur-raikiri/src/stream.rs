//! Streaming rendering: pages are painted as Raikiri finalizes them, while
//! the input is still being read.
//!
//! Deferred forms and annotations resolve page counts and destinations at
//! completion. Only a private buffer may stage speculative table pages.

mod fixed_table;
pub(super) mod output;

use crate::bookmarks::{BookmarkCollector, OutlineBuilder};
use crate::images::layout_error;
use crate::paint::navigation::PageLink;
#[cfg(feature = "legacy")]
use crate::paint::{Destinations, LegacyPainter};
use crate::paint::{LinkTargets, RootSpace, document_lang, html_title, margin_boxes};
#[cfg(feature = "legacy")]
use crate::tagging::Tags;
use crate::{RenderOptions, Source, bookmarks, metadata, page_defaults, with_resources};
use fulgur_core::{Config, Error, Result};
use raikiri_html::{
    LayoutConfig, MarginBox, PageSink, PaintRect, RenderResources, StreamPage, StreamStatus,
    StreamSummary, StreamingLayout,
};
use raikiri_traits::ConsumerPropertyEvent;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::rc::Rc;

/// Input bytes handed to the layout at a time.
const READ_CHUNK: usize = 64 * 1024;

#[cfg(test)]
thread_local! {
    pub(crate) static DIRECT_TABLES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static COMPLETED_TABLE_SAMPLES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Read, lay out, and paint an HTML file, painting each page as soon as no
/// later input can change it.
///
/// The PDF shows the same pages as [`crate::render_with_options`], with
/// these differences, which keep delivered pages final: `<style>` elements
/// inside `<body>` are ignored, as is a `position: fixed` element that
/// starts after the first page was delivered. A heading whose element has
/// no fragment of its own gets no bookmark. On a page whose margin boxes
/// show the page count, a margin box that shows a running element draws
/// that element's text instead.
///
/// # Errors
/// Returns the errors of [`crate::render_with_options`], and an error when
/// the config asks for PDF/UA, which requires validation
/// before delivery.
pub fn render_streaming(
    input: &Path,
    config: &Config,
    options: &RenderOptions<'_>,
) -> Result<Vec<u8>> {
    validate_stream(config)?;
    render_prepared(input, config, &crate::Renderer::new(*options)?)
}

pub(super) fn validate_stream(config: &Config) -> Result<()> {
    crate::validate_render(config)?;
    if config.pdf_ua {
        return Err(Error::Other(
            "PDF/UA is not supported with streaming".into(),
        ));
    }
    Ok(())
}

pub(super) fn render_prepared(
    input: &Path,
    config: &Config,
    renderer: &crate::Renderer<'_>,
) -> Result<Vec<u8>> {
    render_generated(Source::File(input), config, renderer, |out| {
        std::io::copy(&mut std::fs::File::open(input)?, out)?;
        Ok(())
    })
}

pub(super) fn render_generated(
    source: Source<'_>,
    config: &Config,
    renderer: &crate::Renderer<'_>,
    produce: impl FnOnce(&mut dyn Write) -> Result<()>,
) -> Result<Vec<u8>> {
    let settings = renderer.pdf_settings(config)?;
    if config.effective_tagging() {
        // A tag tree cannot be rewound along with tentative table bytes.
        let mut pdf = Vec::new();
        output::render(
            source,
            config,
            renderer,
            settings.for_writer(config)?,
            &mut pdf as &mut dyn Write,
            produce,
        )?;
        return Ok(pdf);
    }
    #[cfg(feature = "legacy")]
    if settings.requires_validation(config) {
        if renderer.glyph_renderer.is_some() {
            return Err(Error::Other(
                "native SVG glyph callbacks require checked streaming for validation".into(),
            ));
        }
        // Preserve document-wide validation.
        let options = &renderer.options;
        return with_resources(source, config, renderer, |resources, document_url| {
            let failure = Rc::new(RefCell::new(None));
            let sink = ValidatedSink {
                resources,
                config,
                settings,
                painter: None,
                lang: None,
                document_url,
                outline: config.effective_bookmarks().then(OutlineBuilder::default),
                pages: Vec::new(),
                failure: Rc::clone(&failure),
            };
            drive(resources, config, options, sink, failure, produce)
        });
    }
    output::render(
        source,
        config,
        renderer,
        settings.native()?,
        Vec::new(),
        produce,
    )
}

fn drive<T>(
    resources: &RenderResources<'_>,
    config: &Config,
    options: &RenderOptions<'_>,
    sink: impl PageSink<Output = Result<T>>,
    failure: Rc<RefCell<Option<Error>>>,
    produce: impl FnOnce(&mut dyn Write) -> Result<()>,
) -> Result<T> {
    let registrations = if config.effective_bookmarks() {
        bookmarks::registrations()
    } else {
        Vec::new()
    };
    let defaults = page_defaults(config);
    let layout_config = crate::print_layout_config(config, LayoutConfig::default());
    let mut stream = StreamingLayout::new(resources, defaults, layout_config, sink)
        .consumer_properties(&registrations)
        .svg_rendering(options.svg_rendering)
        .svg_raster_scale(options.svg_raster_scale);
    let mut feed = Feed {
        stream: &mut stream,
        error: None,
        pending: Vec::new(),
    };
    // On failure discard any partial chunk without a second write on drop.
    let result = produce(&mut feed).and_then(|()| feed.flush().map_err(Error::from));
    if let Some(error) = feed.error.take() {
        return Err(failure.take().unwrap_or_else(|| layout_error(error)));
    }
    result?;
    match stream.finish() {
        Ok(StreamStatus::Completed(result)) => result,
        Ok(_) => Err(Error::Layout(
            "Raikiri layout was aborted or did not complete".into(),
        )),
        Err(error) => Err(failure.take().unwrap_or_else(|| layout_error(error))),
    }
}

/// Coalesce short producer writes, but deliver a complete layout chunk
/// immediately. Waiting for the next write can deadlock a pipe producer
/// that needs the first page before supplying more input.
struct Feed<'s, 'r, 'a, S: PageSink> {
    stream: &'s mut StreamingLayout<'r, 'a, S>,
    pending: Vec<u8>,
    /// The layout error that failed a write, which the writer can only
    /// report as an IO error.
    error: Option<raikiri_traits::RenderError>,
}

impl<S: PageSink> Write for Feed<'_, '_, '_, S> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(error) = &self.error {
            return Err(std::io::Error::other(error.to_string()));
        }
        let len = buf.len().min(READ_CHUNK - self.pending.len());
        let bytes = if self.pending.is_empty() && len == READ_CHUNK {
            &buf[..len]
        } else {
            if len == 0 {
                return Ok(0);
            }
            if self.pending.capacity() == 0 {
                self.pending.reserve_exact(READ_CHUNK);
            }
            self.pending.extend_from_slice(&buf[..len]);
            if self.pending.len() < READ_CHUNK {
                return Ok(len);
            }
            &self.pending
        };
        let result = self.stream.feed(bytes);
        self.pending.clear();
        self.record(result)?;
        Ok(len)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(error) = &self.error {
            return Err(std::io::Error::other(error.to_string()));
        }
        if self.pending.is_empty() {
            return Ok(());
        }
        let result = self.stream.feed(&self.pending);
        self.pending.clear();
        self.record(result)
    }
}

impl<S: PageSink> Feed<'_, '_, '_, S> {
    fn record(
        &mut self,
        result: std::result::Result<(), raikiri_traits::RenderError>,
    ) -> std::io::Result<()> {
        result.map_err(|error| {
            let io = std::io::Error::other(error.to_string());
            self.error = Some(error);
            io
        })
    }
}

#[cfg(feature = "legacy")]
/// What a delivered page still needs once the layout ends.
struct PendingPage {
    page_box: PaintRect,
    /// Whether its margin boxes were left out for showing the page count.
    margin_boxes: bool,
    internal_links: Vec<PageLink>,
    /// The space the page draws its content in, which moves the destinations
    /// of links to its anchors.
    space: RootSpace,
}

#[cfg(feature = "legacy")]
struct ValidatedSink<'a, 'u> {
    resources: &'a RenderResources<'a>,
    config: &'u Config,
    settings: crate::Settings,
    /// Started with the first page, whose `<head>` gives the metadata and
    /// the base URL of images.
    painter: Option<LegacyPainter<'a>>,
    lang: Option<String>,
    document_url: &'u url::Url,
    outline: Option<OutlineBuilder>,
    pages: Vec<PendingPage>,
    /// A painting error, kept because the sink can only report IO errors.
    failure: Rc<RefCell<Option<Error>>>,
}

#[cfg(feature = "legacy")]
impl<'a> ValidatedSink<'a, '_> {
    /// Start the PDF with the metadata of `page`, the first page, and with
    /// images resolving against `base`.
    fn start(&mut self, page: Option<&raikiri_html::Page<'_>>, base: url::Url) -> Result<()> {
        self.lang = document_lang(self.config, page);
        let mut painter = LegacyPainter::new(
            self.resources,
            self.settings.clone(),
            base,
            Tags::disabled(),
        );
        painter.set_metadata(metadata::build(
            self.config,
            page.and_then(html_title),
            self.lang.clone(),
        )?);
        self.painter = Some(painter);
        Ok(())
    }

    fn paint(&mut self, page: StreamPage<'_>, events: Vec<ConsumerPropertyEvent>) -> Result<()> {
        let index = page.index();
        let base_url = page.base_url();
        let page = page.page();
        if self.painter.is_none() {
            let base = base_url.unwrap_or(self.document_url).clone();
            self.start(Some(&page), base)?;
        }
        let painter = self.painter.as_mut().expect("started above");
        let margin_boxes = margin_boxes(&page);
        let deferred = margin_boxes
            .iter()
            .any(|margin_box| !margin_box.deferred.is_empty());
        let shown: &[MarginBox] = if deferred { &[] } else { &margin_boxes };
        let targets = LinkTargets {
            base_url,
            document_url: self.document_url,
            anchors: None,
        };
        let internal_links = painter.page(&page, shown, &targets)?;
        if let Some(outline) = &mut self.outline {
            outline.add_stream_page(&page, events)?;
        }
        debug_assert_eq!(self.pages.len(), index as usize);
        self.pages.push(PendingPage {
            page_box: page.geometry().page_box,
            margin_boxes: deferred,
            internal_links,
            space: RootSpace::of_page(&page),
        });
        Ok(())
    }

    fn finish(mut self, summary: StreamSummary) -> Result<Vec<u8>> {
        crate::images::check_limits(&summary.warnings)?;
        #[cfg(feature = "streaming-diagnostics")]
        eprintln!("{:?}", summary.diagnostics);
        if self.painter.is_none() {
            self.start(None, self.document_url.clone())?;
        }
        let mut painter = self.painter.take().expect("started above");
        let open = match self.outline.take() {
            Some(outline) => {
                let outline = outline.finish();
                painter.set_outline(outline.outline);
                outline.open
            }
            None => Vec::new(),
        };
        let mut margin_boxes: BTreeMap<_, _> =
            summary.page_count_margin_boxes.into_iter().collect();
        let mut extra_pages = Vec::new();
        let spaces: Vec<RootSpace> = self.pages.iter().map(|page| page.space).collect();
        let destinations = Destinations {
            anchors: &summary.anchors,
            spaces: &spaces,
        };
        for (index, page) in self.pages.iter().enumerate() {
            let boxes = if page.margin_boxes {
                margin_boxes.remove(&(index as u32)).unwrap_or_default()
            } else {
                Vec::new()
            };
            let resolves = page
                .internal_links
                .iter()
                .any(|link| link.annotation(Some(destinations)).is_some());
            if boxes.is_empty() && !resolves {
                continue;
            }
            painter.margin_page(page.page_box, &boxes, &page.internal_links, destinations)?;
            extra_pages.push(index as u32);
        }
        let rotations = painter.take_rotations();
        let pdf = painter.finish(self.lang)?;
        // Before the merge, which writes object streams and a cross-reference
        // stream that this in-place rewrite does not handle.
        let pdf = bookmarks::apply_open_state(pdf, &open)?;
        // The extra pages come after the delivered ones, so merging them
        // leaves the page indices of the rotations as they are.
        if extra_pages.is_empty() {
            rotations.apply(pdf, self.settings.pdf.ascii_compatible)
        } else {
            crate::merge::merge_extra_pages(pdf, &extra_pages, &self.settings.pdf, rotations)
        }
    }
}

#[cfg(feature = "legacy")]
impl PageSink for ValidatedSink<'_, '_> {
    type Output = Result<Vec<u8>>;

    fn page(
        &mut self,
        page: StreamPage<'_>,
        events: Vec<ConsumerPropertyEvent>,
    ) -> std::io::Result<()> {
        self.paint(page, events).map_err(|error| {
            let io = std::io::Error::other(error.to_string());
            *self.failure.borrow_mut() = Some(error);
            io
        })
    }

    fn finish(self, summary: StreamSummary) -> std::io::Result<Self::Output> {
        Ok(ValidatedSink::finish(self, summary))
    }
}

type PdfSink<'a, 'u> = output::Sink<'a, 'u, Vec<u8>>;
