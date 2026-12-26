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
use crate::paint::{LinkTargets, RootSpace, document_lang, html_title, margin_boxes};
use crate::{RenderOptions, Source, bookmarks, metadata, page_defaults, with_resources};
use fulgur_core::{Config, Error, Result};
use raikiri_html::{
    LayoutConfig, MarginBox, PageSink, PaintRect, RenderResources, StreamPage, StreamStatus,
    StreamSummary, StreamingLayout,
};
use raikiri_traits::ConsumerPropertyEvent;
use std::cell::Cell;
use std::io::Write;
use std::path::Path;
use std::rc::Rc;

/// Input bytes handed to the layout at a time.
const READ_CHUNK: usize = 64 * 1024;
const FIRST_CHUNK: usize = 1024;

// Cover a 64 KiB prefix arriving in 4 KiB pipe reads. Bound the number
// of additional cascades even if a reader returns one byte at a time.
const PREFIX_READS: usize = READ_CHUNK / 4096;

/// A producer can pause after a long header and a separate body read.
/// Prompt layout on short reads through the first KiB and for a bounded
/// number of further reads within the initial layout chunk. Reserve extra
/// prompts for possible tags after a fragmented comment or inline asset.
/// Only Raikiri decides whether any pages are final.
pub(super) fn feed_reader(mut input: impl std::io::Read, dest: &mut dyn Write) -> Result<()> {
    let mut buf = vec![0; READ_CHUNK];
    let mut received = 0u64;
    let mut prompts = PREFIX_READS;
    let mut tag_prompts = PREFIX_READS;
    let mut saw_open = false;
    loop {
        match input.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                let bytes = buf.get(..n).ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid HTML read count")
                })?;
                dest.write_all(bytes)?;
                let before = received;
                received = received.saturating_add(n as u64);
                // A cascade may copy the growing document. Refill only on
                // doubling to keep total snapshot work linear even for a
                // reader returning a single '>' at a time.
                if received >= READ_CHUNK as u64
                    && received.leading_zeros() != before.leading_zeros()
                {
                    prompts = PREFIX_READS;
                }
                // Exact initial boundaries already trigger layout in Feed.
                if received == FIRST_CHUNK as u64 || received == READ_CHUNK as u64 {
                    continue;
                }
                if before < FIRST_CHUNK as u64 {
                    dest.flush()?;
                } else if prompts > 0 && (before < READ_CHUNK as u64 || bytes.contains(&b'>')) {
                    prompts -= 1;
                    if prompts == 0 && received < READ_CHUNK as u64 {
                        // A tag may start on the last ordinary prompt.
                        saw_open =
                            bytes.iter().rev().find(|&&b| b == b'<' || b == b'>') == Some(&b'<');
                    }
                    dest.flush()?;
                } else if before < READ_CHUNK as u64 && tag_prompts > 0 {
                    // A lone '>' in a comment should not spend the reserve.
                    // A tag may span reads, or the next one may already start
                    // after the last '>'. This only schedules layout.
                    if let Some(end) = bytes.iter().rposition(|&b| b == b'>') {
                        if saw_open || bytes[..end].contains(&b'<') {
                            tag_prompts -= 1;
                            dest.flush()?;
                        }
                        saw_open = bytes[end + 1..].contains(&b'<');
                    } else {
                        saw_open |= bytes.contains(&b'<');
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
}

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
/// no fragment of its own gets no bookmark.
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
        feed_reader(std::fs::File::open(input)?, out)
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
            settings,
            &mut pdf as &mut dyn Write,
            produce,
        )?;
        return Ok(pdf);
    }
    output::render(source, config, renderer, settings, Vec::new(), produce)
}

#[derive(Default)]
struct Delivery {
    first_page: Cell<bool>,
    failure: Cell<Option<Error>>,
}

fn drive<T>(
    resources: &RenderResources<'_>,
    config: &Config,
    renderer: &crate::Renderer<'_>,
    sink: impl PageSink<Output = Result<T>>,
    delivery: Rc<Delivery>,
    produce: impl FnOnce(&mut dyn Write) -> Result<()>,
) -> Result<T> {
    let registrations = if config.effective_bookmarks() {
        bookmarks::registrations()
    } else {
        Vec::new()
    };
    let defaults = page_defaults(config);
    let options = &renderer.options;
    let layout_config = renderer.layout_config(config, LayoutConfig::default());
    let remaining = layout_config.limits.max_input_bytes;
    let mut stream = StreamingLayout::new(resources, defaults, layout_config, sink)
        .consumer_properties(&registrations)
        .svg_rendering(options.svg_rendering)
        .svg_raster_scale(options.svg_raster_scale);
    let mut feed = Feed {
        stream: &mut stream,
        delivery: &delivery,
        error: None,
        pending: Vec::new(),
        forwarded: 0,
        remaining,
    };
    // On failure discard any partial chunk without a second write on drop.
    let result = produce(&mut feed).and_then(|()| feed.forward_pending().map_err(Error::from));
    if let Some(error) = feed.error.take() {
        return Err(delivery
            .failure
            .take()
            .unwrap_or_else(|| layout_error(error)));
    }
    result?;
    match stream.finish() {
        Ok(StreamStatus::Completed(result)) => result,
        Ok(_) => Err(Error::Layout(
            "Raikiri layout was aborted or did not complete".into(),
        )),
        Err(error) => Err(delivery
            .failure
            .take()
            .unwrap_or_else(|| layout_error(error))),
    }
}

/// Coalesce short producer writes, but deliver a complete layout chunk
/// immediately. Waiting for the next write can deadlock a pipe producer
/// that needs the first page before supplying more input.
struct Feed<'s, 'r, 'a, S: PageSink> {
    delivery: &'s Delivery,
    stream: &'s mut StreamingLayout<'r, 'a, S>,
    pending: Vec<u8>,
    forwarded: u64,
    remaining: Option<u64>,
    /// The layout error that failed a write, which the writer can only
    /// report as an IO error.
    error: Option<raikiri_traits::RenderError>,
}

impl<S: PageSink> Write for Feed<'_, '_, '_, S> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(error) = &self.error {
            return Err(std::io::Error::other(error.to_string()));
        }
        // Keep the 64 KiB boundaries even after a small initial feed or
        // explicit flush. A pipe producer may pause at either boundary.
        let boundary = if self.forwarded < FIRST_CHUNK as u64 {
            FIRST_CHUNK
        } else {
            READ_CHUNK
        };
        let size = boundary - (self.forwarded % READ_CHUNK as u64) as usize;
        let mut len = buf.len().min(size - self.pending.len());
        // Forward the first excess byte immediately so Raikiri reports the
        // limit to the producer even when a short write leaves space.
        let excess = self.remaining.as_mut().is_some_and(|left| {
            if *left < len as u64 {
                len = *left as usize + 1;
                true
            } else {
                *left -= len as u64;
                false
            }
        });
        let bytes = if self.pending.is_empty() && (len == size || excess) {
            &buf[..len]
        } else {
            if len == 0 {
                return Ok(0);
            }
            if self.pending.capacity() < size {
                self.pending.reserve_exact(size - self.pending.len());
            }
            self.pending.extend_from_slice(&buf[..len]);
            if self.pending.len() < size && !excess {
                return Ok(len);
            }
            &self.pending
        };
        self.forwarded += bytes.len() as u64;
        let result = self.stream.feed(bytes);
        self.pending.clear();
        self.record(result)?;
        Ok(len)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.forward_pending()?;
        // Only prompt the first page. If the normal checkpoint already
        // delivered it, keep later pages on the usual layout schedule.
        if self.delivery.first_page.get() {
            return Ok(());
        }
        let result = self.stream.flush_pages();
        self.record(result)
    }
}

impl<S: PageSink> Feed<'_, '_, '_, S> {
    fn forward_pending(&mut self) -> std::io::Result<()> {
        if let Some(error) = &self.error {
            return Err(std::io::Error::other(error.to_string()));
        }
        if self.pending.is_empty() {
            return Ok(());
        }
        self.forwarded += self.pending.len() as u64;
        let result = self.stream.feed(&self.pending);
        self.pending.clear();
        self.record(result)
    }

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

type PdfSink<'a, 'u> = output::Sink<'a, 'u, Vec<u8>>;
