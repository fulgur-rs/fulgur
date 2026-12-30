//! Append-only delivery. PageSink's default stage methods decline tentative
//! table output; a pipe cannot retract bytes after a late row changes layout.
use super::*;
use crate::images::NativeImage;
use crate::tagging::{ArtifactType, margin_group, native::Native};
mod checked;
pub use checked::Validation;
pub(crate) use checked::Verification;
mod navigation;
use pdf_writer::{Rect, Ref};
type Doc<W> = yuba::Document<W>;
mod staging;
#[cfg(test)]
mod tests;

struct MarginForm {
    form: yuba::DeferredForm,
    kind: ArtifactType,
    running_links: bool,
}

// The final page count can change the width of a running box. Test the
// source subtree for anchors instead of relying on preliminary link geometry.
fn may_have_running_links(page: &raikiri_html::Page<'_>, boxes: &[MarginBox]) -> bool {
    let dom = page.dom();
    let mut stack = smallvec::SmallVec::<[_; 16]>::new();
    // Bound speculative work on repeated, complex headers. Falling back to
    // reserving annotations never limits the size of a running element.
    let mut budget = 64;
    for running in boxes.iter().filter_map(|b| b.running.as_ref()) {
        let Some(node) = page.running_element(&running.name, running.fetch) else {
            return true;
        };
        stack.push(node);
        while let Some(node) = stack.pop() {
            if dom.local_name(node) == Some("a") && dom.attr(node, "href").is_some() {
                return true;
            }
            for child in dom.children(node) {
                if budget == 0 {
                    return true;
                }
                budget -= 1;
                stack.push(child);
            }
        }
    }
    false
}

struct PendingLinks {
    links: Box<[navigation::PendingLink]>,
    slots: Box<[yuba::AnnotationSlot]>,
    annotations: yuba::DeferredAnnotations,
}

mod index;
use index::PageIndex;

#[derive(Default, Clone, Copy)]
struct Attributes<'a> {
    rotation: Option<i64>,
    annotations: bool,
    margin: Option<(&'a yuba::DeferredForm, ArtifactType)>,
}
use crate::paint::Painter;
use crate::paint::surface::Op;
use yuba::geom::Transform as Matrix;

struct TileFrame {
    pattern: crate::paint::tiling::TilePattern,
    ctm: Matrix,
    pattern_ctm: Matrix,
    viewport: Rect,
}

enum Frame {
    Tile(Box<TileFrame>),
    Clip(Option<yuba::geom::Rect>),
    Transform(Matrix, Matrix),
    MaskSource(Rect, Matrix),
    Group(yuba::Transparency, Matrix),
}

use crate::PdfSettings;
use fulgur_core::units::PX_TO_PT;

pub(crate) fn render<W: Write, T>(
    source: Source<'_>,
    config: &Config,
    renderer: &crate::Renderer<'_>,
    settings: PdfSettings,
    out: W,
    produce: impl FnOnce(&mut dyn Write) -> Result<()>,
) -> Result<T>
where
    for<'a, 'u> Sink<'a, 'u, W>: PageSink<Output = Result<T>>,
{
    with_resources(source, config, renderer, |resources, document_url| {
        let delivery = Rc::new(Delivery::default());
        let sink = Sink::new(
            resources,
            document_url,
            config,
            settings,
            renderer.glyph_renderer,
            out,
            delivery.clone(),
        )?;
        drive(resources, config, renderer, sink, delivery, produce)
    })
}

/// Completed layouts already know all page counts and running elements.
/// Retain the full HTML/CSS layout semantics while sharing the page writer.
pub(crate) struct LayoutWriter<W> {
    pub settings: PdfSettings,
    pub glyph_renderer: Option<crate::SvgGlyphRenderer>,
    pub out: W,
}

impl<W: Write> LayoutWriter<W> {
    pub(crate) fn paint(
        self,
        layout: &raikiri_html::DocumentLayout,
        resources: &crate::images::Resources<'_>,
        config: &Config,
        mut collector: BookmarkCollector,
        document_url: &url::Url,
    ) -> Result<W> {
        let mut sink = Sink::new(
            resources,
            document_url,
            config,
            self.settings,
            self.glyph_renderer,
            self.out,
            Default::default(),
        )?;
        sink.paint_layout(layout, &mut collector)?;
        sink.finish_document(layout.anchors())
    }
}

impl<'a, 'u, W: Write> Sink<'a, 'u, W> {
    fn new(
        resources: &'a crate::images::Resources<'a>,
        document_url: &'u url::Url,
        config: &'u Config,
        settings: PdfSettings,
        glyph_renderer: Option<crate::SvgGlyphRenderer>,
        out: W,
        delivery: Rc<Delivery>,
    ) -> Result<Self> {
        let doc = settings.start(out)?;
        Self::with_document(
            resources,
            document_url,
            config,
            settings,
            glyph_renderer,
            doc,
            delivery,
        )
    }

    fn with_document(
        resources: &'a crate::images::Resources<'a>,
        document_url: &'u url::Url,
        config: &'u Config,
        settings: PdfSettings,
        glyph_renderer: Option<crate::SvgGlyphRenderer>,
        mut doc: Doc<W>,
        delivery: Rc<Delivery>,
    ) -> Result<Self> {
        // Checked documents derive the header version from their profiles.
        if settings.compress_content_streams && doc.version() >= (1, 5) {
            doc.use_xref_stream()?;
        }
        fulgur_pdf::apply_cmyk(&mut doc, resources.cmyk_profile)?;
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
            delivery,
            original_ids: Default::default(),
            pages: PageIndex::default(),
            targets: Default::default(),
            margin_base: None,
            fonts: Default::default(),
            config,
            outline: config.effective_bookmarks().then(OutlineBuilder::default),
            title: None,
            lang: None,
        })
    }
}
pub(crate) struct Sink<'a, 'u, W: Write> {
    tags: Option<Box<Native>>,
    pub(super) resources: &'a crate::images::Resources<'a>,
    document_url: &'u url::Url,
    settings: PdfSettings,
    glyph_renderer: Option<crate::SvgGlyphRenderer>,
    doc: Doc<W>,
    delivery: Rc<Delivery>,
    original_ids: std::collections::HashMap<(usize, bool), NativeImage>,
    pages: PageIndex,
    targets: navigation::Targets,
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
    fn page_count_margins(
        &mut self,
        page: &raikiri_html::Page<'_>,
        boxes: &[MarginBox],
    ) -> std::io::Result<bool> {
        self.deliver_margins(page, boxes)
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
    ) -> Result<()> {
        for page in layout.pages() {
            self.paint_page(&page, layout.base_url(), None)?;
        }
        // All pages in this layout use the same source DOM.
        if let Some(tags) = &mut self.tags {
            tags.clear_label_index();
        }
        if let Some(outline) = &mut self.outline {
            outline.add_layout(layout, std::mem::take(collector));
        }
        Ok(())
    }

    fn deliver(
        &mut self,
        page: StreamPage<'_>,
        events: Vec<ConsumerPropertyEvent>,
    ) -> std::io::Result<()> {
        self.paint(page, events).map_err(|e| self.delivery_error(e))
    }

    fn delivery_error(&self, err: Error) -> std::io::Error {
        let io = std::io::Error::other(err.to_string());
        self.delivery.failure.set(Some(err));
        io
    }

    fn deliver_margins(
        &mut self,
        page: &raikiri_html::Page<'_>,
        boxes: &[MarginBox],
    ) -> std::io::Result<bool> {
        self.consume_margins(page, boxes)
            .map_err(|e| self.delivery_error(e))?;
        Ok(true)
    }

    fn paint(
        &mut self,
        delivered: StreamPage<'_>,
        events: Vec<ConsumerPropertyEvent>,
    ) -> Result<()> {
        self.paint_page(&delivered.page(), delivered.base_url(), Some(events))?;
        // The next delivery may include IDs that haven't been parsed yet.
        if let Some(tags) = &mut self.tags {
            tags.clear_label_index();
        }
        Ok(())
    }

    fn paint_page(
        &mut self,
        page: &raikiri_html::Page<'_>,
        base_url: Option<&url::Url>,
        events: Option<Vec<ConsumerPropertyEvent>>,
    ) -> Result<()> {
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
        };
        let boxes = margin_boxes(page);
        let deferred = events.is_some() && boxes.iter().any(|b| !b.deferred.is_empty());
        let links = painter.page(page, if deferred { &[] } else { &boxes }, &targets)?;
        self.tags = painter.tags.native.take();
        let rotation = crate::orientation::degrees(page.page_style().page_orientation());
        if let (Some(outline), Some(events)) = (&mut self.outline, events) {
            outline.add_stream_page(page, events)?;
        }
        let margin = if deferred {
            let running_links = may_have_running_links(page, &boxes);
            if running_links && let Some(tags) = &mut self.tags {
                tags.prepare_running_links(page, &boxes)?;
            }
            Some(MarginForm {
                form: self.doc.reserve_form()?,
                kind: margin_group(&boxes),
                running_links,
            })
        } else {
            None
        };
        self.emit_page(page, painter, links, rotation, margin)?;
        Ok(())
    }

    fn emit_page(
        &mut self,
        page: &raikiri_html::Page<'_>,
        painter: Painter<'_>,
        links: Vec<PageLink>,
        rotation: Option<i64>,
        margin: Option<MarginForm>,
    ) -> Result<()> {
        let bounds = page.geometry().page_box;
        let running_links = margin.as_ref().is_some_and(|m| m.running_links);
        let annotations = running_links || !links.is_empty();
        let attrs = Attributes {
            rotation,
            annotations,
            margin: margin.as_ref().map(|m| (&m.form, m.kind)),
        };
        let (id, annotations) = self.write_paint(bounds, painter.into_ops()?, attrs, None)?;
        let pending = match annotations {
            Some(list) => navigation::emit_ready(
                &mut self.doc,
                bounds.height * PX_TO_PT,
                PendingLinks {
                    annotations: list,
                    slots: Box::default(),
                    links: Box::default(),
                },
                links,
                &mut self.targets,
                self.tags.as_deref_mut(),
                running_links,
            )?,
            None => None,
        };
        if self.pages.is_empty() {
            self.doc.flush()?;
            self.delivery.first_page.set(true);
        }
        self.pages.push(
            id,
            bounds,
            RootSpace::of_page(page),
            pending,
            margin.map(|m| m.form),
        )
    }

    fn complete(self, summary: StreamSummary) -> Result<W> {
        crate::images::check_limits(&summary.warnings)?;
        self.finish_document(&summary.anchors)
    }

    fn finish_document(self, anchors: &raikiri_html::AnchorIndex) -> Result<W> {
        let xmp = self.settings.xmp_metadata;
        self.finalize(anchors, |doc, metadata| {
            Ok(doc.finish_with_metadata(metadata, xmp, |_| {})?)
        })
    }

    // The callback and pending list are both in page order. Ignore
    // unpainted pages and leave body annotations for final resolution.
    fn consume_margins(
        &mut self,
        source: &raikiri_html::Page<'_>,
        boxes: &[MarginBox],
    ) -> Result<()> {
        let index = source.index() as usize;
        let Some((pos, form)) = self.pages.take_margin(index) else {
            return Ok(());
        };
        let page = self.pages.get(index).expect("registered deferred page");
        let base_url = self.margin_base.as_ref();
        let mut painter = self.painter(base_url);
        let targets = LinkTargets {
            base_url,
            document_url: self.document_url,
        };
        let mut links = painter.resolved_margin_form(source, boxes, &targets)?;
        self.write_paint(
            page.bounds,
            painter.into_ops()?,
            Attributes::default(),
            Some(form),
        )?;
        if !links.is_empty() {
            let p = &mut self.pages.pending[pos];
            let list = p
                .links
                .take()
                .ok_or_else(|| Error::PdfGeneration("missing running annotations".into()))?;
            if let Some(tags) = &mut self.tags {
                for link in &mut links {
                    link.tag = tags.running_link(
                        link.owner,
                        matches!(link.href, crate::paint::navigation::Href::Internal(_)),
                    );
                }
            }
            p.links = navigation::emit_ready(
                &mut self.doc,
                page.height(),
                *list,
                links,
                &mut self.targets,
                self.tags.as_deref_mut(),
                false,
            )?;
        }
        Ok(())
    }

    fn finalize<T>(
        mut self,
        anchors: &raikiri_html::AnchorIndex,
        finish: impl FnOnce(Doc<W>, &yuba::Metadata<'_>) -> Result<T>,
    ) -> Result<T> {
        let link_tags = self
            .tags
            .take()
            .map(|tags| tags.finish(&mut self.doc))
            .transpose()?
            .unwrap_or_default();
        let destinations =
            std::mem::take(&mut self.targets).resolve(&mut self.doc, &self.pages, anchors)?;
        for p in std::mem::take(&mut self.pages.pending) {
            if p.margin.is_some() {
                return Err(Error::Layout("missing final page margins".into()));
            }
            if let Some(links) = p.links {
                let page = self.pages.get(p.index).expect("registered deferred page");
                navigation::links(&mut self.doc, &page, *links, &link_tags, &destinations)?;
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
        Painter::native(
            self.resources,
            base.unwrap_or(self.document_url).clone(),
            &self.fonts,
        )
    }

    fn write_paint(
        &mut self,
        bounds: PaintRect,
        ops: Vec<Op>,
        attrs: Attributes<'_>,
        form: Option<yuba::DeferredForm>,
    ) -> Result<(Ref, Option<yuba::DeferredAnnotations>)> {
        let mut images = std::collections::HashMap::new();
        // All image Arcs come from the already recorded ops. No new allocation
        // can enter this list and reuse an earlier image's address during replay.
        let mut image = |page: &mut yuba::Page<'_, W>,
                         pixels: &std::sync::Arc<raikiri_traits::DecodedImage>,
                         interpolate: bool|
         -> std::io::Result<NativeImage> {
            let entry = images.entry((std::sync::Arc::as_ptr(pixels), interpolate));
            Ok(match entry {
                std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    let options = yuba::ImageOptions {
                        interpolate,
                        ..Default::default()
                    };
                    // Only original images have allocation identities pinned
                    // by the resolver for the entire document.
                    let key = (std::sync::Arc::as_ptr(pixels) as usize, interpolate);
                    if let Some(id) = self.original_ids.get(&key) {
                        return Ok(*e.insert(*id));
                    }
                    if let Some((bytes, orientation)) = self.resources.originals.get(pixels)? {
                        // Layout may have converted tagged pixels to sRGB. Pair
                        // the source profile only with the original samples.
                        let original = if bytes.starts_with(&[0xff, 0xd8]) {
                            page.register_direct_jpeg(&bytes, Default::default(), options)?
                        } else {
                            Some(page.register_sized_image(&bytes, Default::default(), options)?)
                        };
                        if let Some((id, w, h)) = original {
                            use yuba::ImageOrientation::*;
                            let size = match orientation {
                                Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH => (h, w),
                                _ => (w, h),
                            };
                            if size != (pixels.width, pixels.height) {
                                return Err(std::io::Error::other("inconsistent image dimensions"));
                            }
                            let id = NativeImage { id, orientation };
                            // This shortcut bypasses the writer's content index.
                            // Give it the same per-index bound and reset policy.
                            let limit = self.settings.image_cache_limit;
                            if limit != Some(0) {
                                if limit == Some(self.original_ids.len()) {
                                    self.original_ids.clear();
                                }
                                self.original_ids.insert(key, id);
                            }
                            return Ok(*e.insert(id));
                        }
                    }
                    *e.insert(NativeImage {
                        orientation: yuba::ImageOrientation::NoTransforms,
                        id: page.register_pixels_with_options(
                            pixels.width,
                            pixels.height,
                            yuba::PixelFormat::Rgba,
                            &pixels.rgba,
                            options,
                        )?,
                    })
                }
            })
        };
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
        // PDF concatenates page content streams. Keep the CSS axis flip
        // local so appended content starts in default PDF coordinates.
        page.content()
            .save_state()
            .transform([1., 0., 0., -1., 0., height]);
        if form.is_none() {
            page.stream_text();
        }
        let mut stack = Vec::new();
        let mut ctm = Matrix::identity();
        // A pattern matrix is relative to the beginning of its content
        // stream (page or form), including the page's initial Y flip.
        let mut pattern_ctm = Matrix::from_row(1., 0., 0., -1., 0., height);
        let mut viewport = Rect::new(0., 0., bounds.width * PX_TO_PT, height);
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
                Op::Border(border) => border.emit(&mut page, pattern_ctm, |page, pixels| {
                    image(page, pixels, true)
                })?,
                Op::Gradient(layer) => layer.emit(&mut page, pattern_ctm)?,
                Op::BeginTile(pattern) => {
                    let cell = pattern.bounds();
                    page.begin_group(cell)?;
                    stack.push(Frame::Tile(Box::new(TileFrame {
                        pattern,
                        ctm,
                        pattern_ctm,
                        viewport,
                    })));
                    // Nested masks and opacity groups cover the cell in local
                    // coordinates. Its pattern matrix already carries the page flip.
                    viewport = cell;
                    ctm = Matrix::identity();
                    pattern_ctm = Matrix::identity();
                    groups += 1;
                }
                Op::Opacity(alpha) if alpha.get() == 1. => {
                    stack.push(Frame::Clip(None));
                    page.content().save_state();
                }
                Op::Opacity(_) | Op::BeginMask => {
                    // The page box is in points; the Form BBox must include
                    // the same visible region in the current local coordinates.
                    let bbox = ctm
                        .invert()
                        .and_then(|inverse| {
                            yuba::geom::Rect::from_ltrb(
                                viewport.x1,
                                viewport.y1,
                                viewport.x2,
                                viewport.y2,
                            )?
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
                        yuba::paint::fill_path(page.content(), path.as_ref(), fill)?;
                    } else {
                        page.with_transparency(
                            yuba::Transparency::opacity(f32::from(c.a) / 255.),
                            |p| yuba::paint::fill_path(p.content(), path.as_ref(), fill),
                        )?;
                    }
                }
                Op::FillStroke(path, style) => style.emit(&mut page, &path)?,
                Op::Stroke(path, line) => line.emit(&mut page, path.as_ref())?,
                Op::PathClip(path, rule) => {
                    stack.push(Frame::Clip(None));
                    yuba::paint::clip_path(page.content().save_state(), path.as_ref(), rule)?;
                }
                Op::BoxClip(clip) => {
                    stack.push(Frame::Clip(clip.glyph_bounds()));
                    clip.emit(page.content())?
                }
                Op::Raster {
                    pixels,
                    size,
                    grid,
                    interpolate,
                } => {
                    let id = image(&mut page, &pixels, interpolate)?;
                    grid.emit(
                        &mut page,
                        id,
                        size,
                        pattern_ctm,
                        form.is_none() && groups == 0,
                    )?;
                }
                Op::Solid(shape) if shape.alpha() == 255 => shape.emit(page.content())?,
                Op::Solid(shape) => page.with_transparency(
                    yuba::Transparency::opacity(f32::from(shape.alpha()) / 255.),
                    |p| shape.emit(p.content()),
                )?,
                Op::Pop => {
                    match stack
                        .pop()
                        .ok_or_else(|| Error::PdfGeneration("unmatched graphics pop".into()))?
                    {
                        Frame::Tile(frame) => {
                            ctm = frame.ctm;
                            pattern_ctm = frame.pattern_ctm;
                            viewport = frame.viewport;
                            groups -= 1;
                            frame.pattern.finish(&mut page, pattern_ctm)?;
                        }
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
                        Frame::Clip(_) => {
                            page.content().restore_state();
                        }
                    }
                }
                Op::Text(run) => {
                    // Only an immediately enclosing clip is known to be in
                    // this coordinate system. Never cross a transform or tile.
                    let bounds = match stack.last() {
                        Some(Frame::Clip(bounds)) => *bounds,
                        _ => None,
                    };
                    run.emit(&mut page, pattern_ctm, bounds)?;
                }
            }
        }
        if !stack.is_empty() {
            return Err(Error::PdfGeneration("unclosed graphics state".into()));
        }
        page.content().restore_state();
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

#[cfg(test)]
pub(crate) fn test_page(size: (f32, f32), ops: Vec<Op>) -> Vec<u8> {
    test_pages([(size, ops)])
}

#[cfg(test)]
pub(crate) fn test_pages(pages: impl IntoIterator<Item = ((f32, f32), Vec<Op>)>) -> Vec<u8> {
    try_test_pages(pages).unwrap()
}

#[cfg(test)]
fn try_test_pages(pages: impl IntoIterator<Item = ((f32, f32), Vec<Op>)>) -> Result<Vec<u8>> {
    let resources = crate::images::Resources {
        inner: RenderResources::new(),
        cmyk_profile: None,
        originals: &Default::default(),
    };
    let config = Config::default();
    let url = url::Url::parse("file:///paint.html").unwrap();
    let mut sink = Sink::new(
        &resources,
        &url,
        &config,
        Default::default(),
        None,
        Vec::new(),
        Default::default(),
    )?;
    for ((w, h), ops) in pages {
        let bounds = PaintRect::new(0., 0., w / PX_TO_PT, h / PX_TO_PT);
        sink.write_paint(bounds, ops, Attributes::default(), None)?;
    }
    Ok(sink.doc.finish()?)
}
