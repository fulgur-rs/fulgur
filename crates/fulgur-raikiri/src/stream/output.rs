//! Append-only delivery. PageSink's default stage methods decline tentative
//! table output; a pipe cannot retract bytes after a late row changes layout.
use super::*;
use crate::tagging::{ArtifactType, margin_group, native::Native};
mod checked;
pub use checked::Validation;
mod import;
mod navigation;
use pdf_writer::{Rect, Ref};
type Doc<W> = yuba::Document<W>;
mod staging;
#[cfg(test)]
mod tests;

struct PendingLinks {
    links: Vec<PageLink>,
    annotations: yuba::DeferredAnnotations,
}

struct Record {
    id: Ref,
    bounds: PaintRect,
    pending: Option<Box<PendingLinks>>,
    margin: Option<yuba::DeferredForm>,
    space: RootSpace,
}
impl Record {
    fn height(&self) -> f32 {
        self.bounds.height * PX_TO_PT
    }
}
#[derive(Default, Clone, Copy)]
struct Attributes<'a> {
    rotation: Option<i64>,
    annotations: bool,
    margin: Option<(&'a yuba::DeferredForm, ArtifactType)>,
}
use crate::paint::surface::Op;
use yuba::geom::Transform as Matrix;
enum PageOutput {
    Written,
    RequiresTaggedReplay,
}

enum Frame {
    Clip,
    Transform(Matrix, Matrix),
    MaskSource(Rect, Matrix),
    Group(yuba::Transparency, Matrix),
}

use crate::Settings;
use fulgur_core::units::PX_TO_PT;

pub(crate) fn render(
    source: Source<'_>,
    config: &Config,
    renderer: &crate::Renderer<'_>,
    out: &mut dyn Write,
    produce: impl FnOnce(&mut dyn Write) -> Result<()>,
) -> Result<()> {
    let settings = renderer.pdf_settings(config)?;
    if settings.requires_validation(config) {
        return Err(Error::Other(
            "streaming to a writer does not support PDF validators".into(),
        ));
    }
    with_resources(source, config, renderer, |resources, document_url| {
        let failure = Rc::new(RefCell::new(None));
        let sink = Sink::new(
            resources,
            document_url,
            config,
            settings,
            renderer.glyph_renderer,
            out,
            failure.clone(),
        )?;
        drive(resources, config, &renderer.options, sink, failure, produce)
    })
}
pub(super) fn render_vec(
    source: Source<'_>,
    config: &Config,
    renderer: &crate::Renderer<'_>,
    settings: Settings,
    produce: impl FnOnce(&mut dyn Write) -> Result<()>,
) -> Result<Vec<u8>> {
    with_resources(source, config, renderer, |resources, document_url| {
        let failure = Rc::new(RefCell::new(None));
        let sink = Sink::new(
            resources,
            document_url,
            config,
            settings,
            renderer.glyph_renderer,
            Vec::new(),
            failure.clone(),
        )?;
        drive(resources, config, &renderer.options, sink, failure, produce)
    })
}

/// Completed layouts already know all page counts and running elements.
/// Retain the full HTML/CSS layout semantics while sharing the page writer.
pub(crate) fn render_layout(
    layout: &raikiri_html::DocumentLayout,
    resources: &RenderResources<'_>,
    config: &Config,
    collector: BookmarkCollector,
    document_url: &url::Url,
    settings: Settings,
    glyph_renderer: Option<crate::SvgGlyphRenderer>,
) -> Result<Vec<u8>> {
    let mut sink = Sink::new(
        resources,
        document_url,
        config,
        settings,
        glyph_renderer,
        Vec::new(),
        Default::default(),
    )?;
    let mut collector = collector;
    if let PageOutput::RequiresTaggedReplay = sink.paint_layout(layout, &mut collector)? {
        // Only completed layouts can restart before publishing any bytes.
        let settings = sink.settings.clone();
        drop(sink);
        return crate::draw_compatibility(
            layout,
            resources,
            config,
            collector,
            document_url,
            settings,
        );
    }
    sink.finish_document(layout.anchors(), BTreeMap::new())
}

fn check_glyph_renderer(settings: &Settings) -> Result<()> {
    if settings.custom_callback() {
        return Err(Error::Other(
            "native streaming cannot use custom SVG glyph callbacks".into(),
        ));
    }
    Ok(())
}

fn document<W: Write>(out: W, settings: &Settings) -> Result<Doc<W>> {
    check_glyph_renderer(settings)?;
    let settings = settings.pdf;
    let mut doc = if settings.ascii_compatible {
        yuba::Document::new_ascii(out, settings.version.numbers())?
    } else {
        yuba::Document::with_version(out, settings.version)?
    };
    if settings.xmp_metadata {
        doc.enable_content_ids()?;
    }
    if settings.no_device_cs {
        doc.use_srgb()?;
    }
    doc.compress_content(settings.compress_content_streams);
    Ok(doc)
}

impl<'a, 'u, W: Write> Sink<'a, 'u, W> {
    fn new(
        resources: &'a RenderResources<'a>,
        document_url: &'u url::Url,
        config: &'u Config,
        settings: Settings,
        glyph_renderer: Option<crate::SvgGlyphRenderer>,
        out: W,
        failure: Rc<RefCell<Option<Error>>>,
    ) -> Result<Self> {
        let doc = document(out, &settings)?;
        Self::with_document(
            resources,
            document_url,
            config,
            settings,
            glyph_renderer,
            doc,
            failure,
        )
    }

    fn with_document(
        resources: &'a RenderResources<'a>,
        document_url: &'u url::Url,
        config: &'u Config,
        settings: Settings,
        glyph_renderer: Option<crate::SvgGlyphRenderer>,
        mut doc: Doc<W>,
        failure: Rc<RefCell<Option<Error>>>,
    ) -> Result<Self> {
        doc.set_svg_glyph_renderer(glyph_renderer);
        let tags = config
            .effective_tagging()
            .then(|| Native::new(&mut doc).map(Box::new))
            .transpose()?;
        Ok(Self {
            tags,
            resources,
            document_url,
            settings,
            glyph_renderer,
            doc,
            failure,
            pages: Vec::new(),
            margin_base: None,
            fonts: Default::default(),
            config,
            outline: config.effective_bookmarks().then(OutlineBuilder::default),
            title: None,
            lang: None,
        })
    }
}
pub(super) struct Sink<'a, 'u, W: Write> {
    tags: Option<Box<Native>>,
    pub(super) resources: &'a RenderResources<'a>,
    document_url: &'u url::Url,
    settings: Settings,
    glyph_renderer: Option<crate::SvgGlyphRenderer>,
    doc: Doc<W>,
    failure: Rc<RefCell<Option<Error>>>,
    pages: Vec<Record>,
    margin_base: Option<url::Url>,
    fonts: crate::paint::PdfFonts,
    config: &'u Config,
    outline: Option<OutlineBuilder>,
    title: Option<String>,
    lang: Option<String>,
}
impl PageSink for Sink<'_, '_, &mut dyn Write> {
    type Output = Result<()>;
    fn page(
        &mut self,
        page: StreamPage<'_>,
        events: Vec<ConsumerPropertyEvent>,
    ) -> std::io::Result<()> {
        self.deliver(page, events)
    }
    fn finish(self, summary: StreamSummary) -> std::io::Result<Self::Output> {
        Ok(self.complete(summary).map(|_| ()))
    }
}
impl<'a, W: Write> Sink<'a, '_, W> {
    fn paint_layout(
        &mut self,
        layout: &raikiri_html::DocumentLayout,
        collector: &mut BookmarkCollector,
    ) -> Result<PageOutput> {
        for page in layout.pages() {
            if let PageOutput::RequiresTaggedReplay =
                self.paint_page(&page, layout.base_url(), None)?
            {
                return Ok(PageOutput::RequiresTaggedReplay);
            }
        }
        if let Some(outline) = &mut self.outline
            && let Some(first) = layout.page(0)
        {
            outline.add_headings(&first, std::mem::take(collector));
        }
        Ok(PageOutput::Written)
    }

    fn deliver(
        &mut self,
        page: StreamPage<'_>,
        events: Vec<ConsumerPropertyEvent>,
    ) -> std::io::Result<()> {
        self.paint(page, events).map_err(|err| {
            let io = std::io::Error::other(err.to_string());
            *self.failure.borrow_mut() = Some(err);
            io
        })
    }

    fn paint(
        &mut self,
        delivered: StreamPage<'_>,
        events: Vec<ConsumerPropertyEvent>,
    ) -> Result<()> {
        match self.paint_page(&delivered.page(), delivered.base_url(), Some(events))? {
            PageOutput::Written => Ok(()),
            PageOutput::RequiresTaggedReplay => Err(Error::PdfGeneration(
                "tagged output requires native page drawing".into(),
            )),
        }
    }

    fn paint_page(
        &mut self,
        page: &raikiri_html::Page<'_>,
        base_url: Option<&url::Url>,
        events: Option<Vec<ConsumerPropertyEvent>>,
    ) -> Result<PageOutput> {
        if self.pages.is_empty() {
            self.lang = document_lang(self.config, Some(page));
            self.title = html_title(page);
            self.margin_base = base_url.cloned();
        }
        let mut painter = self.painter(base_url);
        painter.tags.native = self.tags.take();
        let targets = LinkTargets {
            base_url,
            document_url: self.document_url,
            anchors: None,
        };
        let boxes = margin_boxes(page);
        let deferred = events.is_some() && boxes.iter().any(|b| !b.deferred.is_empty());
        let links = painter.page(page, if deferred { &[] } else { &boxes }, &targets)?;
        self.tags = painter.tags.native.take();
        if self.tags.is_some() && self.glyph_renderer.is_none() && painter.capture.is_none() {
            painter.check_fonts()?;
            return Ok(PageOutput::RequiresTaggedReplay);
        }
        let rotation = crate::orientation::degrees(page.page_style().page_orientation());
        if let Some(outline) = &mut self.outline {
            outline.add_page(page);
            if let Some(events) = events {
                let mut collector = BookmarkCollector::default();
                for event in events {
                    collector.observe_event(event)?;
                }
                outline.add_headings(page, collector);
            }
        }
        let margin = if deferred {
            Some((self.doc.reserve_form()?, margin_group(&boxes)))
        } else {
            None
        };
        self.emit_page(page, painter, links, rotation, margin)?;
        Ok(PageOutput::Written)
    }

    fn emit_page(
        &mut self,
        page: &raikiri_html::Page<'_>,
        painter: Painter<'_>,
        links: Vec<PageLink>,
        rotation: Option<i64>,
        margin: Option<(yuba::DeferredForm, ArtifactType)>,
    ) -> Result<()> {
        let bounds = page.geometry().page_box;
        let annotations = !links.is_empty();
        let attrs = Attributes {
            rotation,
            annotations,
            margin: margin.as_ref().map(|(form, kind)| (form, *kind)),
        };
        let (id, annotations) = self.write_paint(bounds, painter, attrs, None)?;
        if self.pages.is_empty() {
            self.doc.flush()?;
        }
        self.pages.push(Record {
            id,
            bounds,
            pending: annotations.map(|annotations| Box::new(PendingLinks { links, annotations })),
            margin: margin.map(|(form, _)| form),
            space: RootSpace::of_page(page),
        });
        Ok(())
    }

    fn complete(self, summary: StreamSummary) -> Result<W> {
        self.finish_document(
            &summary.anchors,
            summary.page_count_margin_boxes.into_iter().collect(),
        )
    }

    fn finish_document(
        self,
        anchors: &raikiri_html::AnchorIndex,
        margins: BTreeMap<u32, Vec<MarginBox>>,
    ) -> Result<W> {
        let xmp = self.settings.pdf.xmp_metadata;
        self.finalize(anchors, margins, |doc, metadata| {
            Ok(doc.finish_with_metadata(metadata, xmp, |_| {})?)
        })
    }

    fn finalize<T>(
        mut self,
        anchors: &raikiri_html::AnchorIndex,
        mut margins: BTreeMap<u32, Vec<MarginBox>>,
        finish: impl FnOnce(Doc<W>, &yuba::Metadata<'_>) -> Result<T>,
    ) -> Result<T> {
        let link_tags = self
            .tags
            .take()
            .map(|tags| tags.finish(&mut self.doc))
            .transpose()?
            .unwrap_or_default();
        let spaces: Vec<_> = self.pages.iter().map(|r| r.space).collect();
        let destinations = Destinations {
            anchors,
            spaces: &spaces,
        };
        for index in 0..self.pages.len() {
            let pending = self.pages[index].pending.take();
            let margin = self.pages[index].margin.take();
            let page = &self.pages[index];
            if let Some(links) = pending {
                navigation::links(
                    &mut self.doc,
                    &self.pages,
                    page,
                    *links,
                    &link_tags,
                    destinations,
                )?;
            }
            if let Some(form) = margin {
                let bounds = page.bounds;
                let boxes = margins.remove(&(index as u32)).unwrap_or_default();
                let mut painter = self.painter(self.margin_base.as_ref());
                painter.margin_page(bounds, &boxes, &[], destinations)?;
                self.write_paint(bounds, painter, Attributes::default(), Some(form))?;
            }
        }
        if self.pages.is_empty() {
            self.doc.start_page(595., 842.)?.finish()?;
        }
        if let Some(outline) = self.outline {
            navigation::outline(&mut self.doc, &self.pages, outline.into_entries())?;
        }
        let config = self.config;
        let metadata = yuba::Metadata {
            title: config.title.as_deref().or(self.title.as_deref()),
            description: config.description.as_deref(),
            authors: &config.authors,
            keywords: &config.keywords,
            creator: config.creator.as_deref(),
            producer: config.producer.as_deref(),
            language: self.lang.as_deref(),
            created: config
                .creation_date
                .as_deref()
                .map(metadata::timestamp)
                .transpose()?,
            ..Default::default()
        };
        finish(self.doc, &metadata)
    }

    fn painter(&self, base: Option<&url::Url>) -> Painter<'a> {
        let mut settings = self.settings.clone();
        settings.pdf.xmp_metadata = false;
        let mut painter = Painter::new(
            self.resources,
            settings,
            base.unwrap_or(self.document_url).clone(),
            Tags::disabled(),
        );
        painter.capture = Some(Vec::new());
        painter.share_fonts(&self.fonts);
        painter.collect_links = true;
        painter
    }

    fn write_paint(
        &mut self,
        bounds: PaintRect,
        mut painter: Painter<'_>,
        attrs: Attributes<'_>,
        form: Option<yuba::DeferredForm>,
    ) -> Result<(Ref, Option<yuba::DeferredAnnotations>)> {
        painter.check_fonts()?;
        let Some(ops) = painter.capture.take() else {
            if self.glyph_renderer.is_some() {
                return Err(Error::PdfGeneration(
                    "native SVG glyph callback cannot be replayed on a compatibility page".into(),
                ));
            }
            return import::page(&mut self.doc, painter.finish(None)?, attrs, form);
        };
        drop(painter);
        let mut images = std::collections::HashMap::new();
        let mut gradients = Vec::new();
        let mut fonts = Vec::new();
        for op in &ops {
            if let Op::Gradient(layer) = op {
                gradients.push(layer.register(&mut self.doc)?);
            }
            let raster = match op {
                Op::Raster {
                    pixels,
                    interpolate,
                    ..
                } => Some((pixels, *interpolate)),
                Op::Border(border) => {
                    border.register(&mut self.doc, &mut gradients)?;
                    border.pixels().map(|pixels| (pixels, true))
                }
                _ => None,
            };
            if let Some((pixels, interpolate)) = raster {
                // Every Arc stays live through the registration pass.
                if let std::collections::hash_map::Entry::Vacant(entry) =
                    images.entry((std::sync::Arc::as_ptr(pixels), interpolate))
                {
                    entry.insert(self.doc.register_pixels_with_interpolation(
                        pixels.width,
                        pixels.height,
                        yuba::PixelFormat::Rgba,
                        &pixels.rgba,
                        interpolate,
                    )?);
                }
            }
            if let Op::Text(run) = op {
                fonts.push(run.register(&mut self.doc, &mut gradients)?);
            }
        }
        let mut gradients = gradients.into_iter();
        let mut fonts = fonts.into_iter();
        let height = bounds.height * PX_TO_PT;
        let settings = yuba::PageSettings::new(Rect::new(0., 0., bounds.width * PX_TO_PT, height))
            .with_rotation(attrs.rotation);
        let version = self.doc.version();
        let mut page = self.doc.start_page_with(settings)?;
        if let Some((margin, kind)) = attrs.margin {
            if self.tags.is_some() {
                begin_artifact(&mut page, kind, version)?;
            }
            page.draw_deferred_form("FulgurMarginBoxes", margin)?;
            if self.tags.is_some() {
                page.end_mark()?;
            }
        }
        page.content().transform([1., 0., 0., -1., 0., height]);
        if form.is_none() {
            page.stream_text();
        }
        let mut stack = Vec::new();
        let mut ctm = Matrix::identity();
        // A pattern matrix is relative to the beginning of its content
        // stream (page or form), including the page's initial Y flip.
        let mut pattern_ctm = Matrix::from_row(1., 0., 0., -1., 0., height);
        let mut groups = 0usize;
        for op in ops {
            match op {
                Op::Mark(index, order) => {
                    let tags = self
                        .tags
                        .as_mut()
                        .ok_or_else(|| Error::PdfGeneration("missing document structure".into()))?;
                    tags.record(index, order, page.begin_deferred_tag()?);
                }
                Op::Artifact(kind) => begin_artifact(&mut page, kind, version)?,
                Op::EndMark => page.end_mark()?,
                Op::Border(border) => {
                    border.emit(&mut page, pattern_ctm, &mut gradients, |pixels| {
                        images[&(std::sync::Arc::as_ptr(pixels), true)]
                    })?
                }
                Op::Gradient(layer) => layer.emit(
                    &mut page,
                    gradients.next().expect("one resource per gradient"),
                    pattern_ctm,
                )?,
                Op::Opacity(alpha) if alpha.get() == 1. => {
                    stack.push(Frame::Clip);
                    page.content().save_state();
                }
                Op::Opacity(_) | Op::BeginMask => {
                    // The page box is in points; the Form BBox must include
                    // the same visible region in the current local coordinates.
                    let bbox = ctm
                        .invert()
                        .and_then(|inverse| {
                            yuba::geom::Rect::from_xywh(0., 0., bounds.width * PX_TO_PT, height)?
                                .transform(inverse)
                        })
                        .ok_or_else(|| {
                            Error::PdfGeneration("invalid opacity group transform".into())
                        })?;
                    let rect = Rect::new(bbox.left(), bbox.top(), bbox.right(), bbox.bottom());
                    page.begin_group(rect)?;
                    stack.push(if let Op::Opacity(alpha) = op {
                        Frame::Group(yuba::Transparency::opacity(alpha.get()), pattern_ctm)
                    } else {
                        Frame::MaskSource(rect, pattern_ctm)
                    });
                    pattern_ctm = Matrix::identity();
                    groups += 1;
                }
                Op::ApplyMask => {
                    let Some(Frame::MaskSource(rect, previous_pattern)) = stack.pop() else {
                        return Err(Error::PdfGeneration("unmatched mask".into()));
                    };
                    let mask = page.end_group(yuba::GroupOptions::default())?;
                    // Keep the content in a separate group. A nested alpha
                    // mask must intersect the outer clip, never replace it.
                    page.begin_group(rect)?;
                    stack.push(Frame::Group(
                        yuba::Transparency {
                            mask: Some((mask, yuba::MaskType::Alpha)),
                            ..Default::default()
                        },
                        previous_pattern,
                    ));
                }
                Op::Transform(t) => {
                    stack.push(Frame::Transform(ctm, pattern_ctm));
                    ctm = ctm.pre_concat(t);
                    pattern_ctm = pattern_ctm.pre_concat(t);
                    page.content()
                        .save_state()
                        .transform([t.sx, t.ky, t.kx, t.sy, t.tx, t.ty]);
                }
                Op::FilledPath(path, rule, c) => {
                    let fill = yuba::paint::Fill {
                        rule,
                        color: yuba::paint::Color::Rgb(c.r, c.g, c.b),
                    };
                    if c.a == 255 {
                        yuba::paint::fill_path(page.content(), path.as_ref(), fill);
                    } else {
                        page.with_transparency(
                            yuba::Transparency::opacity(f32::from(c.a) / 255.),
                            |p| {
                                yuba::paint::fill_path(p.content(), path.as_ref(), fill);
                                Ok(())
                            },
                        )?;
                    }
                }
                Op::Stroke(path, line) => line.emit(&mut page, path.as_ref())?,
                Op::PathClip(path, rule) => {
                    stack.push(Frame::Clip);
                    yuba::paint::clip_path(page.content().save_state(), path.as_ref(), rule);
                }
                Op::BoxClip(clip) => {
                    stack.push(Frame::Clip);
                    clip.emit(page.content())
                }
                Op::Raster {
                    pixels,
                    size,
                    grid,
                    interpolate,
                } => {
                    let id = images[&(std::sync::Arc::as_ptr(&pixels), interpolate)];
                    for (i, (x, y)) in
                        crate::paint::surface::raster_positions(grid.as_deref()).enumerate()
                    {
                        if i > 0 && i % 1024 == 0 && form.is_none() && groups == 0 {
                            page.flush_content()?;
                        }
                        // The page is top-down, while PDF image space is bottom-up.
                        page.content().save_state().transform([
                            1.,
                            0.,
                            0.,
                            -1.,
                            x,
                            y + size.height(),
                        ]);
                        page.draw_image(id, Rect::new(0., 0., size.width(), size.height()))?;
                        page.content().restore_state();
                    }
                }
                Op::Solid(shape) if shape.alpha() == 255 => shape.emit(page.content()),
                Op::Solid(shape) => page.with_transparency(
                    yuba::Transparency::opacity(f32::from(shape.alpha()) / 255.),
                    |p| {
                        shape.emit(p.content());
                        Ok(())
                    },
                )?,
                Op::Pop => {
                    match stack
                        .pop()
                        .ok_or_else(|| Error::PdfGeneration("unmatched graphics pop".into()))?
                    {
                        Frame::MaskSource(..) => {
                            return Err(Error::PdfGeneration("unfinished mask".into()));
                        }
                        Frame::Group(style, previous_pattern) => {
                            pattern_ctm = previous_pattern;
                            let group = page.end_group(yuba::GroupOptions::default())?;
                            groups -= 1;
                            page.with_transparency(style, |p| p.draw_group(&group))?;
                        }
                        Frame::Transform(previous, previous_pattern) => {
                            pattern_ctm = previous_pattern;
                            ctm = previous;
                            page.content().restore_state();
                        }
                        Frame::Clip => {
                            page.content().restore_state();
                        }
                    }
                }
                Op::Text(run) => run.emit(
                    &mut page,
                    fonts.next().expect("one font per text run"),
                    &mut gradients,
                    pattern_ctm,
                )?,
            }
        }
        if !stack.is_empty() {
            return Err(Error::PdfGeneration("unclosed graphics state".into()));
        }
        if let Some(id) = form {
            Ok((page.finish_deferred_form(id)?, None))
        } else {
            let annotations = attrs
                .annotations
                .then(|| page.defer_annotations())
                .transpose()?;
            Ok((page.finish_with(|_| {})?, annotations))
        }
    }
}

fn begin_artifact<W: Write>(
    page: &mut yuba::Page<'_, W>,
    kind: ArtifactType,
    version: (u8, u8),
) -> std::io::Result<()> {
    use yuba::{ArtifactSubtype, ArtifactType as PdfArtifact};
    match kind {
        ArtifactType::Layout => page.begin_artifact(PdfArtifact::Layout),
        ArtifactType::Page => page.begin_artifact(PdfArtifact::Page),
        ArtifactType::Header if version >= (1, 7) => {
            page.begin_pagination_artifact(ArtifactSubtype::Header)
        }
        ArtifactType::Footer if version >= (1, 7) => {
            page.begin_pagination_artifact(ArtifactSubtype::Footer)
        }
        _ => page.begin_artifact(PdfArtifact::Pagination),
    }
}
