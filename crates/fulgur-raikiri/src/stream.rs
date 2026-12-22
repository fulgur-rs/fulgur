//! Streaming rendering: pages are painted as Raikiri finalizes them, while
//! the input is still being read.
//!
//! A page delivered before the end of the input does not know two things:
//! the number of pages, which `counter(pages)` shows in its margin boxes,
//! and the destinations of its links to anchors of the document. Such a page
//! is painted without its margin boxes and its internal links. When the
//! layout ends, they are drawn on an extra page of the same size, which
//! [`crate::merge`] then lays under the original page and removes.

mod fixed_table;
pub(super) mod output;

use crate::bookmarks::{BookmarkCollector, OutlineBuilder};
use crate::paint::navigation::PageLink;
use crate::paint::{
    Destinations, LinkTargets, Painter, RootSpace, document_lang, html_title, margin_boxes,
};
use crate::tagging::Tags;
use crate::{RenderOptions, Source, bookmarks, metadata, page_defaults, with_resources};
use fulgur_core::{Config, Error, Result};
use raikiri_html::{
    LayoutConfig, MarginBox, PageSink, PaintRect, RenderResources, StreamPage, StreamStatus,
    StreamSummary, StreamingLayout,
};
use raikiri_traits::{ConsumerPropertyEvent, ConsumerPropertyObserver};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{BufWriter, Write};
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
    if config.effective_tagging() {
        let mut pdf = Vec::new();
        output::render(source, config, renderer, &mut pdf, produce)?;
        return Ok(pdf);
    }
    let options = &renderer.options;
    with_resources(source, config, renderer, |resources, document_url| {
        let failure = Rc::new(RefCell::new(None));
        let sink = PdfSink {
            resources,
            config,
            settings: renderer.pdf_settings(config)?,
            painter: None,
            lang: None,
            document_url,
            outline: config.effective_bookmarks().then(OutlineBuilder::default),
            pages: Vec::new(),
            failure: Rc::clone(&failure),
        };
        drive(resources, config, options, sink, failure, produce)
    })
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
    };
    let mut out = BufWriter::with_capacity(READ_CHUNK, &mut feed);
    let result = produce(&mut out).and_then(|()| out.flush().map_err(Error::from));
    // Discard pending bytes on failure without retrying writes on drop.
    let (feed, _) = out.into_parts();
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

/// A writer that hands every write to the streaming layout.
struct Feed<'s, 'r, 'a, S: PageSink> {
    stream: &'s mut StreamingLayout<'r, 'a, S>,
    /// The layout error that failed a write, which the writer can only
    /// report as an IO error.
    error: Option<raikiri_traits::RenderError>,
}

impl<S: PageSink> Write for Feed<'_, '_, '_, S> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(error) = &self.error {
            return Err(std::io::Error::other(error.to_string()));
        }
        let len = buf.len().min(READ_CHUNK);
        match self.stream.feed(&buf[..len]) {
            Ok(()) => Ok(len),
            Err(error) => {
                let io = std::io::Error::other(error.to_string());
                self.error = Some(error);
                Err(io)
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn layout_error(error: raikiri_traits::RenderError) -> Error {
    Error::Layout(error.to_string())
}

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

struct PdfSink<'a, 'u> {
    resources: &'a RenderResources<'a>,
    config: &'u Config,
    settings: krilla::SerializeSettings,
    /// Started with the first page, whose `<head>` gives the metadata and
    /// the base URL of images.
    painter: Option<Painter<'a>>,
    lang: Option<String>,
    document_url: &'u url::Url,
    outline: Option<OutlineBuilder>,
    pages: Vec<PendingPage>,
    /// A painting error, kept because the sink can only report IO errors.
    failure: Rc<RefCell<Option<Error>>>,
}

impl<'a> PdfSink<'a, '_> {
    /// Start the PDF with the metadata of `page`, the first page, and with
    /// images resolving against `base`.
    fn start(&mut self, page: Option<&raikiri_html::Page<'_>>, base: url::Url) -> Result<()> {
        self.lang = document_lang(self.config, page);
        let mut painter = Painter::new(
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
            outline.add_page(&page);
            let mut collector = BookmarkCollector::default();
            for event in events {
                collector.observe_event(event)?;
            }
            outline.add_headings(&page, collector);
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
        let pdf = if extra_pages.is_empty() {
            pdf
        } else {
            crate::merge::merge_extra_pages(pdf, &extra_pages, &self.settings)?
        };
        rotations.apply(pdf, self.settings.ascii_compatible)
    }
}

impl PageSink for PdfSink<'_, '_> {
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

    fn accepts_fixed_table_pages(&self) -> bool {
        true
    }

    fn validates_wrapped_cells(&self) -> bool {
        true
    }

    fn validates_fixed_table_sample_ranges(&self) -> bool {
        true
    }

    fn stage_table_page(&mut self, page: StreamPage<'_>) -> std::io::Result<bool> {
        self.page(page, Vec::new())?;
        Ok(true)
    }

    fn wants_table_sample(&self) -> bool {
        true
    }

    fn wants_direct_table(&self) -> bool {
        true
    }

    fn stage_direct_table(
        &mut self,
        sample: &raikiri_html::DocumentLayout,
        rows: &mut raikiri_html::TableTextRows<'_>,
        page_limit: u32,
    ) -> std::io::Result<Option<u32>> {
        let count = fixed_table::variable::stage(self, sample, rows, page_limit, true)?;
        #[cfg(test)]
        if count.is_some() {
            DIRECT_TABLES.set(DIRECT_TABLES.get() + 1);
        }
        Ok(count)
    }

    fn stage_variable_table(
        &mut self,
        sample: &raikiri_html::DocumentLayout,
        rows: &mut raikiri_html::TableTextRows<'_>,
        page_limit: u32,
    ) -> std::io::Result<Option<u32>> {
        fixed_table::variable::stage(self, sample, rows, page_limit, false)
    }

    fn stage_table_sample(
        &mut self,
        sample: &raikiri_html::DocumentLayout,
        ending: &raikiri_html::DocumentLayout,
        rows: &mut raikiri_html::TableTextRows<'_>,
    ) -> std::io::Result<Option<u32>> {
        if sample.page(0).is_some_and(|page| {
            page.fragments().any(|fragment| {
                let node = fragment.node();
                page.dom().local_name(node) == Some("table")
                    && page.computed(node).is_some_and(|style| {
                        style.table_layout == raikiri_style::property::TableLayoutValue::Fixed
                    })
            })
        }) {
            return fixed_table::stage(self, sample, ending, rows);
        }
        use raikiri_dom::{Document, StandaloneAlign};
        use raikiri_html::RunSource;
        use rayon::prelude::*;
        let initial = raikiri_html::computed::ComputedValues::initial();
        let fonts = self.resources.inline_engine_fonts();
        let mut queue = std::collections::VecDeque::new();
        let mut consumed = 0usize;
        let mut index = 0u32;
        let last = ending.page(1).unwrap();
        let pages = [sample.page(0).unwrap(), sample.page(1).unwrap(), last];
        // Both table paths must validate the same cell styles before replacing runs.
        let frames = pages
            .each_ref()
            .map(|page| fixed_table::frame(page, &initial));
        let [Some(first), Some(middle), Some(final_page)] = &frames else {
            return Ok(None);
        };
        while consumed < rows.row_count() {
            let (page, frame) = if index == 0 {
                (pages[0], first)
            } else if rows.row_count() - consumed == final_page.count {
                (pages[2], final_page)
            } else {
                (pages[1], middle)
            };
            let count = frame.count;
            let originals = &frame.originals;
            let slots = &frame.slots;
            if count == 0 || count > rows.row_count() - consumed {
                return Ok(None);
            }
            while queue.len() < count {
                let batch = rows.read_batch()?;
                if batch.is_empty() {
                    return Ok(None);
                }
                queue.extend(batch);
            }
            let columns = queue.front().map(Vec::len).unwrap_or(0);
            if columns == 0 || queue.iter().take(count).any(|row| row.len() != columns) {
                return Ok(None);
            }
            let cells: Vec<_> = queue.drain(..count).flatten().collect();
            if cells.iter().any(|cell| {
                let text = cell.text.as_bytes();
                text.is_empty()
                    || text.first() == Some(&b' ')
                    || text.last() == Some(&b' ')
                    || !text.iter().all(|byte| (0x20..=0x7e).contains(byte))
                    || text.windows(2).any(|pair| pair == b"  ")
            }) {
                return Ok(None);
            }
            if slots.len() != cells.len() {
                return Ok(None);
            }
            let shaped: Option<Vec<_>> = cells
                .par_iter()
                .zip(slots)
                .with_min_len(24)
                .map_init(
                    || {
                        let mut doc = Document::new();
                        doc.set_font_collection(fonts.clone());
                        doc
                    },
                    |doc, (cell, slot)| {
                        let shape = doc.shape_standalone_text(
                            &cell.text,
                            &slot.style,
                            Some(slot.width),
                            StandaloneAlign::Start,
                        )?;
                        (shape.lines().len() == 1 && shape.width() <= slot.width).then_some(shape)
                    },
                )
                .collect();
            let Some(shaped) = shaped else {
                return Ok(None);
            };
            let mut runs = originals.clone();
            for (slot, shape) in slots.iter().zip(&shaped) {
                let old = &originals[slot.index];
                let RunSource::Text(node) = old.source else {
                    return Ok(None);
                };
                let mut replacement = Vec::new();
                if !shape.append_cell_runs(
                    (0.0, 0.0),
                    old.color,
                    old.line.root,
                    node,
                    &mut replacement,
                ) || replacement.len() != 1
                {
                    return Ok(None);
                }
                let mut run = replacement.pop().unwrap();
                if run.font.id != old.font.id
                    || run.synthesis != old.synthesis
                    || run.ascent != old.ascent
                    || run.descent != old.descent
                    || run.normalized_coords != old.normalized_coords
                {
                    return Ok(None);
                }
                run.origin = old.origin;
                run.line = old.line;
                runs[slot.index] = run;
            }
            if self.painter.is_none() {
                self.start(Some(&page), self.document_url.clone())
                    .map_err(std::io::Error::other)?;
            }
            let targets = LinkTargets {
                base_url: Some(self.document_url),
                document_url: self.document_url,
                anchors: None,
            };
            let links = self
                .painter
                .as_mut()
                .unwrap()
                .page_with_runs(&page, &[], &targets, &runs)
                .map_err(std::io::Error::other)?;
            self.pages.push(PendingPage {
                page_box: page.geometry().page_box,
                margin_boxes: false,
                internal_links: links,
                space: RootSpace::of_page(&page),
            });
            consumed += count;
            index += 1;
        }
        #[cfg(test)]
        COMPLETED_TABLE_SAMPLES.set(COMPLETED_TABLE_SAMPLES.get() + 1);
        Ok(Some(index))
    }

    fn discard_staged_table_pages(&mut self) {
        self.painter = None;
        self.lang = None;
        self.pages.clear();
        self.outline = self
            .config
            .effective_bookmarks()
            .then(OutlineBuilder::default);
    }

    fn finish(self, summary: StreamSummary) -> std::io::Result<Self::Output> {
        Ok(PdfSink::finish(self, summary))
    }
}

#[cfg(test)]
mod tests;
