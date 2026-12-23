//! Draw a Raikiri `DocumentLayout` into a PDF with Krilla.
//!
//! The painter reads Raikiri's pages directly: page geometry, the fragments
//! placed on each page, and the computed style of their nodes. Raikiri works
//! in CSS px with the origin at the top-left of the page box and y growing
//! downward, which is also Krilla's orientation, so each page surface is
//! scaled by [`PX_TO_PT`] once and everything below draws in px.

mod border;
mod border_image;
mod box_shadow;
mod canvas;
mod clip;
mod decoration;
mod gradient;
mod margin;
pub(crate) mod navigation;
mod order;
mod raster;
mod shadow;
mod shape;
pub(crate) mod surface;
mod svg;
mod text_clip;
use std::borrow::Cow;
use surface::PlacedGlyph;
mod tiling;
mod transform;

use crate::orientation::Rotations;
use crate::tagging::ArtifactType;
use crate::tagging::{Tags, Target};
pub(crate) use canvas::RootSpace;
use clip::{ClipMap, ClipStack};
use fulgur_core::units::PX_TO_PT;
use fulgur_core::{Error, Result};
use krilla::annotation::Annotation;
use krilla::color::rgb;
use krilla::page::PageSettings;
use krilla::paint::Fill;
use navigation::PageLink;
use raikiri_html::computed::{
    ComputedBackgroundImage, ComputedBackgroundLayer, ComputedDisplay,
    ComputedLengthPercentageOrCalc, ComputedValues, ComputedVisibility, ComputedVisualBox,
    CssColor,
};
use raikiri_html::{
    AnchorIndex, DocumentLayout, FontId, FragmentKind, GeneratedImageId,
    MAX_PAINTED_BACKGROUND_LAYERS, MarginBox, NodeId, NodeKind, Page, PaintEvent, PaintRect,
    PaintTransform, PositionedGlyphRun, RunSource, TextShadow,
};
use shape::{Edges, RoundedRect, Slice};
use std::collections::HashMap;
use surface::Surface;
use yuba::geom::{NormalizedF32, Transform};
use yuba::{geom::Path, paint::FillRule};

/// Draw every page of `document` and return the PDF bytes, with the pages
/// to rotate for display.
pub(crate) fn paint_document(
    document: &DocumentLayout,
    resources: &raikiri_html::RenderResources<'_>,
    config: &fulgur_core::Config,
    outline: Option<krilla::outline::Outline>,
    document_url: &url::Url,
    settings: crate::Settings,
) -> Result<(Vec<u8>, Rotations)> {
    let first_page = document.page(0);
    let lang = document_lang(config, first_page.as_ref());
    if config.pdf_ua && lang.is_none() {
        return Err(Error::PdfGeneration(
            "PDF/UA requires a document language: set Config::lang or <html lang>".into(),
        ));
    }
    let tags = Tags::new(document, config.effective_tagging());
    // Relative `url()` values resolve against the base Raikiri preloaded them
    // with: the document's `<base href>`, else its own URL.
    let base = document.base_url().unwrap_or(document_url);
    let mut painter = Painter::new(resources, settings, base.clone(), tags);
    painter.set_metadata(crate::metadata::build(
        config,
        first_page.as_ref().and_then(html_title),
        lang.clone(),
    )?);
    if let Some(outline) = outline {
        painter.set_outline(outline);
    }
    // An internal link may point to a page that is painted later, so the
    // spaces of all pages are known before the first one is painted.
    let spaces: Vec<RootSpace> = document
        .pages()
        .map(|page| RootSpace::of_page(&page))
        .collect();
    let targets = LinkTargets {
        base_url: document.base_url(),
        document_url,
        anchors: Some(Destinations {
            anchors: document.anchors(),
            spaces: &spaces,
        }),
    };
    for page in document.pages() {
        painter.page(&page, &margin_boxes(&page), &targets)?;
    }
    let rotations = painter.take_rotations();
    Ok((painter.finish(lang)?, rotations))
}

/// The margin boxes of `page`.
///
/// A document whose root element has `display: none` prints as blank paper:
/// browsers draw no margin boxes on its pages either, and the canvas has no
/// background to propagate.
pub(crate) fn margin_boxes(page: &Page<'_>) -> Vec<MarginBox> {
    if canvas::root_generates_no_box(page) {
        return Vec::new();
    }
    page.margin_boxes()
}

/// The document language: the configured one unless blank, else the `lang`
/// of the root `<html>` element of `page`.
pub(crate) fn document_lang(
    config: &fulgur_core::Config,
    page: Option<&Page<'_>>,
) -> Option<String> {
    // A blank configured language counts as unset.
    config
        .lang
        .clone()
        .filter(|lang| !lang.trim().is_empty())
        .or_else(|| page.and_then(html_lang))
}

/// The trimmed text of the `<title>` in the document's `<head>`, if any.
pub(crate) fn html_title(page: &Page<'_>) -> Option<String> {
    let dom = page.dom();
    let element = |node: NodeId, name: &str| {
        dom.kind(node) == Some(NodeKind::Element) && dom.local_name(node) == Some(name)
    };
    let html = dom
        .children(dom.root())
        .find(|&node| element(node, "html"))?;
    let head = dom.children(html).find(|&node| element(node, "head"))?;
    let title = dom.children(head).find(|&node| element(node, "title"))?;
    Some(dom.text_content(title).trim().to_owned()).filter(|text| !text.is_empty())
}

/// The `lang` of the root `<html>` element, if set and non-empty.
fn html_lang(page: &Page<'_>) -> Option<String> {
    let dom = page.dom();
    let html = dom.children(dom.root()).find(|&node| {
        dom.kind(node) == Some(NodeKind::Element) && dom.local_name(node) == Some("html")
    })?;
    Some(dom.attr(html, "lang")?.trim().to_owned()).filter(|lang| !lang.is_empty())
}

/// What the links of a page resolve against.
pub(crate) struct LinkTargets<'u> {
    /// Resolves relative link targets.
    pub(crate) base_url: Option<&'u url::Url>,
    /// A target naming this URL with a fragment is an internal link.
    pub(crate) document_url: &'u url::Url,
    /// Destinations of internal links, `None` while they are not known yet.
    pub(crate) anchors: Option<Destinations<'u>>,
}

/// Where the internal links of a document land: its anchors, and the space
/// each page draws its content in.
#[derive(Clone, Copy)]
pub(crate) struct Destinations<'u> {
    pub(crate) anchors: &'u AnchorIndex,
    /// The space of each page by page index; a page without an entry is
    /// drawn as laid out.
    pub(crate) spaces: &'u [RootSpace],
}

impl Destinations<'_> {
    /// The page index and the point on that page, in CSS px, where the
    /// anchor `name` is drawn. `None` when the document has no such anchor,
    /// its point is not finite, or its page is not rendered.
    pub(crate) fn point(&self, name: &str) -> Option<(usize, (f32, f32))> {
        let anchor = self.anchors.get(name)?;
        let page = anchor.page_index as usize;
        // The anchors follow the transforms of the elements but leave out
        // the root element's, which moves the whole page.
        let space = self.spaces.get(page).copied().unwrap_or(RootSpace::Plain);
        let point = space
            .apply(anchor.point)
            .filter(|point| point.0.is_finite() && point.1.is_finite())?;
        Some((page, point))
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static COMPAT_DOCUMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A native page needs neither a compatibility document nor a font subset.
/// Create the document only when the painter requests an unsupported operation.
struct CompatibilityPdf {
    settings: Option<crate::Settings>,
    document: Option<krilla::Document>,
}
impl CompatibilityPdf {
    fn get(&mut self) -> &mut krilla::Document {
        self.document.get_or_insert_with(|| {
            #[cfg(test)]
            COMPAT_DOCUMENTS.set(COMPAT_DOCUMENTS.get() + 1);
            krilla::Document::new_with(self.settings.take().expect("first use").into_legacy())
        })
    }
    fn finish(mut self) -> fulgur_core::Result<Vec<u8>> {
        self.get();
        self.document
            .unwrap()
            .finish()
            .map_err(|error| Error::PdfGeneration(format!("{error:?}")))
    }
}

/// A PDF being written page by page.
pub(crate) struct Painter<'a> {
    pdf: CompatibilityPdf,
    fonts: FontCache,
    svg: svg::SvgCache,
    raster: raster::RasterCache<'a>,
    pub(crate) tags: Tags,
    rotations: Rotations,
    pub(crate) capture: Option<Vec<surface::Op>>,
    pub(crate) collect_links: bool,
}

impl<'a> Painter<'a> {
    /// Start a PDF, tagged when `tags` is enabled. Relative image URLs
    /// resolve against `base`.
    pub(crate) fn new(
        resources: &'a raikiri_html::RenderResources<'_>,
        settings: crate::Settings,
        base: url::Url,
        tags: Tags,
    ) -> Self {
        let pdf = CompatibilityPdf {
            settings: Some(settings),
            document: None,
        };
        let fonts = FontCache {
            bundled_only: resources
                .font_collection_ref()
                .is_some_and(|fonts| fonts.is_bundled_only()),
            ..Default::default()
        };
        let mut svg = svg::SvgCache::default();
        let mut raster = raster::RasterCache::new(resources.image_pixel_source_ref(), base);
        svg.assets.fonts = fonts.instances.clone();
        raster.scene_assets.fonts = fonts.instances.clone();
        Self {
            pdf,
            fonts,
            svg,
            raster,
            tags,
            rotations: Rotations::default(),
            capture: None,
            collect_links: false,
        }
    }

    pub(crate) fn share_fonts(&mut self, instances: &PdfFonts) {
        self.fonts.instances = instances.clone();
        self.svg.assets.fonts = instances.clone();
        self.raster.scene_assets.fonts = instances.clone();
    }

    pub(crate) fn set_metadata(&mut self, metadata: krilla::metadata::Metadata) {
        self.pdf.get().set_metadata(metadata);
    }

    pub(crate) fn set_outline(&mut self, outline: krilla::outline::Outline) {
        self.pdf.get().set_outline(outline);
    }

    /// The pages drawn so far whose `page-orientation` turns them, to set on
    /// the finished PDF.
    pub(crate) fn take_rotations(&mut self) -> Rotations {
        std::mem::take(&mut self.rotations)
    }

    /// Draw `page` with `margin_boxes` below its body, and add its links.
    ///
    /// Returns the internal links left out because `targets` has no anchors
    /// yet, placed on the page.
    pub(crate) fn page(
        &mut self,
        page: &Page<'_>,
        margin_boxes: &[MarginBox],
        targets: &LinkTargets<'_>,
    ) -> Result<Vec<PageLink>> {
        self.page_with_runs(page, margin_boxes, targets, &page.text_runs())
    }

    // The caller has excluded all box painting, links, decorations and transforms.
    // A sampled node can represent many rows, so preserve the caller's text order.
    pub(crate) fn plain_table_page(
        &mut self,
        page: &Page<'_>,
        runs: &[PositionedGlyphRun<'_>],
    ) -> Result<()> {
        self.rotations.add(page);
        let mut pdf_page = None;
        let surface = page_surface(
            &mut self.pdf,
            &mut pdf_page,
            page.geometry().page_box,
            &mut self.capture,
            &self.fonts.instances,
        )?;
        draw_page(surface, |surface| {
            in_page_area(surface, page, |surface| {
                // The template reuses line IDs across rows. Only adjacent
                // slices of the same cell baseline can belong together.
                let mut slices = Vec::new();
                for line in runs.chunk_by(|a, b| {
                    a.line == b.line && a.source == b.source && a.origin.1 == b.origin.1
                }) {
                    if line.len() > 1 && !self.tags.enabled() {
                        slices.clear();
                        slices.extend(line);
                        if can_join_line(&slices) {
                            let (text, glyphs) = joined_line(&slices);
                            draw_glyphs(surface, &line[0], &mut self.fonts, text.into(), glyphs);
                            continue;
                        }
                    }
                    for run in line {
                        if paints_glyphs(run) {
                            paint_glyph_run(surface, run, &mut self.fonts);
                        }
                    }
                }
                Ok(())
            })
        })
    }

    pub(crate) fn page_with_runs<'p>(
        &mut self,
        page: &Page<'p>,
        margin_boxes: &[MarginBox],
        targets: &LinkTargets<'_>,
        runs: &[PositionedGlyphRun<'p>],
    ) -> Result<Vec<PageLink>> {
        let Self {
            pdf,
            fonts,
            svg,
            raster,
            tags,
            rotations,
            capture,
            collect_links,
        } = self;
        rotations.add(page);
        let mut pdf_page = None;
        let surface = page_surface(
            pdf,
            &mut pdf_page,
            page.geometry().page_box,
            capture,
            &fonts.instances,
        )?;

        tags.begin_page(page);
        // The root's transform moves the page content and the canvas images
        // but not the margin boxes, which belong to the page.
        let root = page.root_box();
        let space = RootSpace::of(root.as_ref());
        let running = draw_page(surface, |surface| {
            // The canvas goes under everything else on the page. A root that
            // fades instead takes the canvas into its group with the page body,
            // so the two fade together, and that group follows the margin boxes
            // like the body does.
            let group = canvas::root_opacity(page);
            let mut canvas_owner = None;
            if group.is_none() {
                canvas_owner =
                    canvas::paint_page(surface, tags, raster, page, root.as_ref(), space)?;
            }
            // The margin boxes are drawn before the page body.
            let running =
                margin::paint(surface, Some(page), margin_boxes, fonts, svg, raster, tags)?;
            if let Some(alpha) = group {
                surface.push_opacity(alpha);
                canvas_owner =
                    canvas::paint_page(surface, tags, raster, page, root.as_ref(), space)?;
            }
            // A singular transform leaves nothing of the root to render.
            let matrix = match space {
                RootSpace::Plain => Some(None),
                RootSpace::Moved(matrix) => Some(Some(matrix)),
                RootSpace::Collapsed => None,
            };
            if let Some(matrix) = matrix {
                in_page_area(surface, page, |surface| {
                    transform::with(surface, matrix, |surface| {
                        paint_body(
                            surface,
                            page,
                            space,
                            fonts,
                            svg,
                            raster,
                            tags,
                            canvas_owner,
                            runs,
                        )
                    })
                })?;
            }
            if group.is_some() {
                surface.pop();
            }
            Ok(running)
        })?;
        let mut pending = Vec::new();
        for mut link in navigation::links(
            page,
            navigation::Placement {
                clip: Some(page_area(page).bounds()),
                ..navigation::Placement::PAGE
            },
            space,
            targets,
        ) {
            if *collect_links {
                link.tag = tags
                    .native
                    .as_mut()
                    .and_then(|tags| tags.link(page, link.owner));
                pending.push(link);
                continue;
            }
            match link.annotation(targets.anchors) {
                Some(annotation) => tags.annotate(
                    pdf_page.as_mut().expect("non-streamed annotations"),
                    page,
                    link.owner,
                    annotation,
                ),
                None if link.is_pending(targets.anchors) => pending.push(link),
                None => {}
            }
        }
        // Links inside the running elements drawn in margin boxes, clipped like
        // their content to the box.
        for (running, border_box) in running {
            let placement = navigation::Placement {
                origin: running.origin,
                clip: Some(border_box),
            };
            let running_page = running.layout.page();
            for link in navigation::links(&running_page, placement, RootSpace::Plain, targets) {
                if *collect_links {
                    pending.push(link);
                    continue;
                }
                match link.annotation(targets.anchors) {
                    Some(annotation) => tags.annotate_artifact(
                        pdf_page.as_mut().expect("non-streamed annotations"),
                        &running_page,
                        link.owner,
                        annotation,
                    ),
                    None if link.is_pending(targets.anchors) => pending.push(link),
                    None => {}
                }
            }
        }
        tags.end_page();
        if let Some(page) = pdf_page {
            page.finish();
        }
        Ok(pending)
    }

    /// Add an untagged page of `page_box` size that holds only `margin_boxes`
    /// and the internal `links` that resolve against `destinations`.
    ///
    /// The boxes are drawn without running elements, which need the page
    /// they belong to, so a box showing one falls back to its text.
    pub(crate) fn margin_page(
        &mut self,
        page_box: PaintRect,
        margin_boxes: &[MarginBox],
        links: &[PageLink],
        destinations: Destinations<'_>,
    ) -> Result<()> {
        let mut pdf_page = None;
        let surface = page_surface(
            &mut self.pdf,
            &mut pdf_page,
            page_box,
            &mut self.capture,
            &self.fonts.instances,
        )?;
        draw_page(surface, |surface| {
            margin::paint(
                surface,
                None,
                margin_boxes,
                &mut self.fonts,
                &mut self.svg,
                &mut self.raster,
                &mut Tags::disabled(),
            )
        })?;
        for link in links {
            if let Some(annotation) = link.annotation(Some(destinations)) {
                pdf_page
                    .as_mut()
                    .expect("compatibility annotations")
                    .add_annotation(Annotation::new_link(annotation, None));
            }
        }
        if let Some(page) = pdf_page {
            page.finish();
        }
        Ok(())
    }

    pub(crate) fn check_fonts(&self) -> Result<()> {
        if self.fonts.missing_face {
            return Err(Error::Asset("text requires a usable font when system fonts are disabled; bundle a matching font".into()));
        }
        Ok(())
    }

    /// Finish the PDF, with the structure tree in `lang` when tagged, and
    /// return its bytes.
    pub(crate) fn finish(mut self, lang: Option<String>) -> Result<Vec<u8>> {
        if self.fonts.missing_face {
            return Err(Error::Asset(
                "text requires a usable font when system fonts are disabled; bundle a matching font".into(),
            ));
        }
        if let Some(tree) = self.tags.finish(lang) {
            self.pdf.get().set_tag_tree(tree);
        }
        self.pdf.finish()
    }
}

fn page_area(page: &Page<'_>) -> RoundedRect {
    let geometry = page.geometry();
    let (page_box, margins) = (geometry.page_box, geometry.margins);
    RoundedRect::rect(
        page_box.x + margins.left,
        page_box.y + margins.top,
        (page_box.width - margins.left - margins.right).max(0.0),
        (page_box.height - margins.top - margins.bottom).max(0.0),
    )
}

// Clip in page coordinates, outside root transforms. Margin boxes and
// canvas painting have their own placement and must stay outside this clip.
fn in_page_area(
    surface: &mut Surface<'_>,
    page: &Page<'_>,
    draw: impl FnOnce(&mut Surface<'_>) -> Result<()>,
) -> Result<()> {
    let area = page_area(page);
    if area.bounds() == page.geometry().page_box {
        return draw(surface);
    }
    if !area.is_empty() {
        surface.push_box_clip(&clip::Clip { shape: area });
        draw(surface)?;
        surface.pop();
    }
    Ok(())
}

/// Draw a page on `surface` with `draw`, in CSS px, then finish the surface.
///
/// When `draw` fails, the pushes it left open are closed first: Krilla panics
/// when a surface with an open push is dropped, which would turn the error
/// into a panic.
fn draw_page<'s, T>(
    mut surface: Surface<'s>,
    draw: impl FnOnce(&mut Surface<'s>) -> Result<T>,
) -> Result<T> {
    surface.push_transform(&Transform::from_scale(PX_TO_PT, PX_TO_PT));
    let drawn = draw(&mut surface);
    if drawn.is_err() {
        surface.unwind();
    } else {
        surface.pop();
    }
    let replay_error = surface.replay_error.take();
    let missing_font = surface.missing_font;
    surface.finish();
    if let Some(error) = replay_error
        && drawn.is_ok()
    {
        return Err(error);
    }
    if missing_font && drawn.is_ok() {
        return Err(Error::Asset("unable to replay captured font".into()));
    }
    drawn
}

fn page_surface<'s, 'p: 's>(
    pdf: &'p mut CompatibilityPdf,
    slot: &'s mut Option<krilla::page::Page<'p>>,
    bounds: PaintRect,
    capture: &'s mut Option<Vec<surface::Op>>,
    fonts: &PdfFonts,
) -> Result<Surface<'s>> {
    let settings = PageSettings::from_wh(bounds.width * PX_TO_PT, bounds.height * PX_TO_PT)
        .ok_or_else(|| Error::PdfGeneration("Invalid page dimensions".into()))?;
    let create = move || slot.insert(pdf.get().start_page_with(settings)).surface();
    if capture.is_some() {
        Ok(Surface::record(create, capture, fonts.clone()))
    } else {
        Ok(Surface::new(create()))
    }
}

pub(crate) fn plain_table_style(style: &ComputedValues) -> bool {
    let edges = border::widths(style);
    style.background_color.a == 0
        && !style.has_background_image()
        && [edges.top, edges.right, edges.bottom, edges.left]
            .into_iter()
            .all(|edge| edge == 0.)
}

/// Draw the boxes, text and replaced content of `page`, without its margin
/// boxes. A running element laid out for a margin box is drawn the same way.
/// `space` is the root element's transform, which the caller has already
/// opened on `surface`. `canvas_owner` is the element whose background was
/// painted as the canvas background, which its own box does not paint again.
#[allow(clippy::too_many_arguments)]
fn paint_body(
    surface: &mut Surface<'_>,
    page: &Page<'_>,
    space: RootSpace,
    fonts: &mut FontCache,
    svg: &mut svg::SvgCache,
    raster: &mut raster::RasterCache<'_>,
    tags: &mut Tags,
    canvas_owner: Option<NodeId>,
    runs: &[PositionedGlyphRun<'_>],
) -> Result<()> {
    let events = page.paint_order_for_text_runs(runs);
    let events = inside_root_transform(&events, space);
    if let Some(text) = order::plan(events, runs, |run| page.text_run_opacity_group(run)) {
        paint_ordered(
            surface,
            page,
            events,
            runs,
            text,
            fonts,
            svg,
            raster,
            tags,
            canvas_owner,
        )
    } else {
        paint_legacy(
            surface,
            page,
            events,
            runs,
            fonts,
            svg,
            raster,
            tags,
            canvas_owner,
        )
    }
}

/// `events` without the transform that encloses all of them, when it is the
/// root element's `space`.
///
/// The text runs, link areas and other positions of a page are placed inside
/// the root's transform, which the caller opens once around the canvas images
/// and the body. The paint order wraps the document in that same transform,
/// which would move the boxes twice and put the text, whose runs are
/// relative to it, back. A paint order without the wrapper is used as it is.
fn inside_root_transform<'e, 'a>(
    events: &'e [PaintEvent<'a>],
    space: RootSpace,
) -> &'e [PaintEvent<'a>] {
    let RootSpace::Moved(matrix) = space else {
        return events;
    };
    let [
        PaintEvent::PushTransform(first),
        inner @ ..,
        PaintEvent::PopTransform,
    ] = events
    else {
        return events;
    };
    // The first transform must close at the end, not before it.
    let mut depth = 0usize;
    let closes_early = inner.iter().any(|event| match event {
        PaintEvent::PushTransform(_) => {
            depth += 1;
            false
        }
        PaintEvent::PopTransform => match depth.checked_sub(1) {
            Some(open) => {
                depth = open;
                false
            }
            None => true,
        },
        _ => false,
    });
    if *first == matrix && !closes_early {
        inner
    } else {
        events
    }
}

/// Whether `page` is painted in its paint order rather than by the legacy
/// whole-page painter.
#[cfg(test)]
pub(crate) fn supports_order(page: &Page<'_>) -> bool {
    let runs = page.text_runs();
    order::supported(&page.paint_order_for_text_runs(&runs), &runs, |run| {
        page.text_run_opacity_group(run)
    })
}

#[allow(clippy::too_many_arguments)]
fn paint_legacy(
    surface: &mut Surface<'_>,
    page: &Page<'_>,
    events: &[PaintEvent<'_>],
    runs: &[PositionedGlyphRun<'_>],
    fonts: &mut FontCache,
    svg: &mut svg::SvgCache,
    raster: &mut raster::RasterCache<'_>,
    tags: &mut Tags,
    canvas_owner: Option<NodeId>,
) -> Result<()> {
    let clips = ClipMap::new(page);
    let mut active = ClipStack::default();
    let dom = page.dom();

    // Keep the existing whole-page rendering when text events cannot map
    // every text run to exactly one draw step.
    let mut boxes: Vec<_> = page
        .fragments()
        .filter(|fragment| fragment.kind() == FragmentKind::Box)
        .collect();
    boxes.sort_by_key(|fragment| (fragment.node(), fragment.fragment_index()));
    for fragment in boxes {
        if let Some(style) = page.computed(fragment.node()) {
            let canvas_style;
            let style = if Some(fragment.node()) == canvas_owner {
                canvas_style = canvas::without_background(style);
                &canvas_style
            } else {
                style
            };
            // A box's own overflow clips its content, not its decorations.
            let chain = clips.chain(page, dom.parent(fragment.node()), fragment.paint_rect());
            active.apply(surface, &clips, &chain);
            let text = || text_clip::outlines(dom, fragment.node(), runs, PaintTransform::IDENTITY);
            tags.mark(
                surface,
                page,
                Target::Artifact(ArtifactType::Layout),
                |surface| {
                    paint_box(
                        surface,
                        raster,
                        fragment.paint_rect(),
                        fragment.content_rect(),
                        Slice::of(&fragment),
                        style,
                        Collapse::of(page, fragment.node(), style),
                        raster::SvgChoice::of(page, fragment.node()),
                        text,
                    )
                },
            )?;
        }
    }
    for fragment in page.fragments() {
        let chain = clips.chain(page, Some(fragment.node()), fragment.paint_rect());
        active.apply(surface, &clips, &chain);
        // This painter has no opacity groups, so the SVG keeps its root opacity.
        paint_replaced(surface, page, &fragment, svg, raster, tags, false)?;
    }
    // Content images are replaced content of their pseudo-element, so they
    // go with the other replaced content, below the text. Like the text,
    // they are drawn where the enclosing transforms put them.
    let mut spaces = vec![PaintTransform::IDENTITY];
    for event in events {
        match event {
            PaintEvent::PushTransform(own) => {
                let space = *spaces.last().unwrap_or(&PaintTransform::IDENTITY);
                spaces.push(space * *own);
            }
            PaintEvent::PopTransform => {
                spaces.pop();
            }
            PaintEvent::GeneratedImage(image) => {
                if let Some(placement) = raster.generated_image(page, *image) {
                    let chain = clips.chain(page, placement.clip_owner, placement.rect);
                    active.apply(surface, &clips, &chain);
                    let space = *spaces.last().unwrap_or(&PaintTransform::IDENTITY);
                    let moved = (space != PaintTransform::IDENTITY).then_some(space);
                    transform::with(surface, moved, |surface| {
                        paint_content_image(surface, page, raster, tags, *image, &placement, false)
                    })?;
                }
            }
            _ => {}
        }
    }
    // Text goes above every block background and border.
    let text: Vec<_> = runs.iter().collect();
    // This painter draws boxes where layout put them, and text where the
    // built-in painter draws it.
    paint_text_batch(
        surface,
        page,
        &clips,
        &mut active,
        &text,
        PaintTransform::IDENTITY,
        fonts,
        tags,
    );
    active.clear(surface);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn paint_ordered(
    surface: &mut Surface<'_>,
    page: &Page<'_>,
    events: &[PaintEvent<'_>],
    runs: &[PositionedGlyphRun<'_>],
    text: order::TextPlan<'_, '_>,
    fonts: &mut FontCache,
    svg: &mut svg::SvgCache,
    raster: &mut raster::RasterCache<'_>,
    tags: &mut Tags,
    canvas_owner: Option<NodeId>,
) -> Result<()> {
    // Ordered painting consumes every producer clip directly. The legacy
    // DOM-based clip lookup would apply the same shape twice and cannot
    // identify repeated column placements.
    let clips = ClipMap::default();
    let mut active = ClipStack::default();
    let dom = page.dom();
    let mut batch = Vec::new();
    let mut event_clips = 0usize;
    // The enclosing transforms composed, outermost first; the last one is
    // the space the current events are drawn in.
    let mut spaces = vec![PaintTransform::IDENTITY];
    let mut text = text.into_iter().peekable();
    for (index, event) in events.iter().enumerate() {
        let space = *spaces.last().unwrap_or(&PaintTransform::IDENTITY);
        if let Some((_, assigned)) = text.next_if(|(step, _)| *step == index) {
            batch.extend(assigned);
            continue;
        }
        // Clip, opacity, transform, box and stacking steps delimit a text
        // paint batch.
        paint_text_batch(
            surface,
            page,
            &clips,
            &mut active,
            &batch,
            space,
            fonts,
            tags,
        );
        batch.clear();
        match event {
            PaintEvent::Box(fragment) => {
                if let Some(style) = page.computed(fragment.node()) {
                    let canvas_style;
                    let style = if Some(fragment.node()) == canvas_owner {
                        canvas_style = canvas::without_background(style);
                        &canvas_style
                    } else {
                        style
                    };
                    let chain =
                        clips.chain(page, dom.parent(fragment.node()), fragment.paint_rect());
                    active.apply(surface, &clips, &chain);
                    let text = || text_clip::outlines(dom, fragment.node(), runs, space);
                    tags.mark(
                        surface,
                        page,
                        Target::Artifact(ArtifactType::Layout),
                        |surface| {
                            paint_box(
                                surface,
                                raster,
                                fragment.paint_rect(),
                                fragment.content_rect(),
                                Slice::of(fragment),
                                style,
                                Collapse::of(page, fragment.node(), style),
                                raster::SvgChoice::of(page, fragment.node()),
                                text,
                            )
                        },
                    )?;
                }
            }
            PaintEvent::GeneratedBox(piece) => {
                let chain = clips.chain(page, Some(piece.clip_owner), piece.rect);
                active.apply(surface, &clips, &chain);
                let text = || text_clip::generated_outlines(piece, runs);
                tags.mark(
                    surface,
                    page,
                    Target::Artifact(ArtifactType::Layout),
                    |surface| {
                        paint_box(
                            surface,
                            raster,
                            piece.rect,
                            None,
                            Slice::generated(piece),
                            piece.style,
                            Collapse::Separate,
                            raster::SvgChoice::of(page, piece.clip_owner),
                            text,
                        )
                    },
                )?;
            }
            // One line's piece of an inline box that a translucent
            // `::first-line` splits, drawn in place of the whole box.
            PaintEvent::LineBox(piece) => {
                let node = piece.fragment.node();
                if let Some(style) = page.computed(node) {
                    let chain = clips.chain(page, dom.parent(node), piece.rect);
                    active.apply(surface, &clips, &chain);
                    let line = runs.iter().filter(|run| run.line == piece.line);
                    let text = || text_clip::outlines(dom, node, line, space);
                    tags.mark(
                        surface,
                        page,
                        Target::Artifact(ArtifactType::Layout),
                        |surface| {
                            paint_box(
                                surface,
                                raster,
                                piece.rect,
                                None,
                                Slice::line_piece(style, piece.has_start_edge, piece.has_end_edge),
                                style,
                                Collapse::Separate,
                                raster::SvgChoice::of(page, node),
                                text,
                            )
                        },
                    )?;
                }
            }
            PaintEvent::Replaced(fragment) => {
                let chain = clips.chain(page, Some(fragment.node()), fragment.paint_rect());
                active.apply(surface, &clips, &chain);
                paint_replaced(surface, page, fragment, svg, raster, tags, true)?;
            }
            PaintEvent::ColumnRule(rule) => {
                active.clear(surface);
                tags.mark(
                    surface,
                    page,
                    Target::Artifact(ArtifactType::Layout),
                    |surface| border::paint_column_rule(surface, rule),
                );
            }
            PaintEvent::MarkerImage(owner) => {
                if let Some(placement) = raster.marker(page, *owner) {
                    let chain = clips.chain(page, placement.clip_owner, placement.rect);
                    active.apply(surface, &clips, &chain);
                    tags.mark(surface, page, Target::MarkerImage(*owner), |surface| {
                        raster.paint_placement(surface, page, &placement, true)
                    })?;
                }
            }
            PaintEvent::GeneratedImage(image) => {
                if let Some(placement) = raster.generated_image(page, *image) {
                    let chain = clips.chain(page, placement.clip_owner, placement.rect);
                    active.apply(surface, &clips, &chain);
                    paint_content_image(surface, page, raster, tags, *image, &placement, true)?;
                }
            }
            PaintEvent::PushClip(shape, _) => {
                // The producer owns column placement and clipping geometry.
                // An open axis extends over the page, wherever the enclosing
                // transforms put it.
                let page_box = page.geometry().page_box;
                let bounds = transform::inverse(space)
                    .map_or(page_box, |inverse| transform::bounds(inverse, page_box));
                let path = clip::clip_path(*shape, bounds);
                active.clear(surface);
                surface.push_box_clip(&path);
                event_clips += 1;
            }
            PaintEvent::PopClip if event_clips > 0 => {
                event_clips -= 1;
                active.clear(surface);
                surface.pop();
            }
            PaintEvent::PushOpacity(alpha) => {
                // Clips and opacity groups share the surface stack. Close clips
                // at each group boundary and reapply them on the next draw.
                active.clear(surface);
                if let Some(alpha) = NormalizedF32::new(*alpha) {
                    surface.push_opacity(alpha);
                }
            }
            PaintEvent::PopOpacity => {
                active.clear(surface);
                surface.pop();
            }
            PaintEvent::PushTransform(own) => {
                // Transforms share the surface stack with clips and groups.
                active.clear(surface);
                surface.push_transform(&transform::matrix(*own));
                spaces.push(space * *own);
            }
            PaintEvent::PopTransform => {
                active.clear(surface);
                surface.pop();
                spaces.pop();
            }
            // Clips are applied lazily before each content draw.
            // Other events have already been rejected by `order::plan`.
            _ => {}
        }
    }
    paint_text_batch(
        surface,
        page,
        &clips,
        &mut active,
        &batch,
        *spaces.last().unwrap_or(&PaintTransform::IDENTITY),
        fonts,
        tags,
    );
    active.clear(surface);
    Ok(())
}

/// An image of `::before` or `::after` content (CSS Content 3 §2.2), at the
/// rectangle layout gave it in its line, marked as its pseudo-element's
/// content. `host_group` tells whether the paint order already drew the
/// owner's opacity group.
fn paint_content_image(
    surface: &mut Surface<'_>,
    page: &Page<'_>,
    raster: &mut raster::RasterCache<'_>,
    tags: &mut Tags,
    image: GeneratedImageId,
    placement: &raikiri_html::PlacedImage,
    host_group: bool,
) -> Result<()> {
    tags.mark(surface, page, Target::GeneratedImage(image), |surface| {
        raster.paint_placement(surface, page, placement, host_group)
    })
}

/// The content of a replaced element, marked as that element's content.
fn paint_replaced(
    surface: &mut Surface<'_>,
    page: &Page<'_>,
    fragment: &raikiri_html::Fragment<'_>,
    svg: &mut svg::SvgCache,
    raster: &mut raster::RasterCache<'_>,
    tags: &mut Tags,
    host_group: bool,
) -> Result<()> {
    let mut draw = |surface: &mut Surface<'_>| {
        svg.paint(surface, page, fragment, host_group)?;
        raster.paint(surface, page, fragment, host_group)
    };
    // Other fragments draw nothing here, so they need no marked content.
    if fragment.kind() != FragmentKind::Replaced {
        return draw(surface);
    }
    tags.mark(surface, page, Target::Replaced(fragment.node()), draw)
}

/// Keep the line's decorations below or above all neighboring glyph ink,
/// and the line's text shadows below both.
///
/// The surface draws in `space`, the enclosing paint transforms; a run
/// whose own transform differs is moved from that space to its own.
#[allow(clippy::too_many_arguments)]
fn paint_text_batch(
    surface: &mut Surface<'_>,
    page: &Page<'_>,
    clips: &ClipMap,
    active: &mut ClipStack,
    runs: &[&PositionedGlyphRun<'_>],
    space: PaintTransform,
    fonts: &mut FontCache,
    tags: &mut Tags,
) {
    let mut indices = HashMap::new();
    let mut lines: Vec<Vec<&PositionedGlyphRun<'_>>> = Vec::new();
    // Consecutive script slices of the same line need only one lookup.
    // Keep the index for lines interrupted by other text events.
    for group in runs.chunk_by(|a, b| a.line == b.line) {
        let index = *indices.entry(group[0].line).or_insert_with(|| {
            lines.push(Vec::with_capacity(group.len()));
            lines.len() - 1
        });
        lines[index].extend_from_slice(group);
    }
    // Reunite color and font slices of each line before painting its three
    // phases, without reordering independent lines that overlap on the page.
    for runs in lines {
        if !tags.enabled() && can_join_line(&runs) {
            let first = runs[0];
            let chain = run_clip_chain(page, clips, first);
            if runs[1..]
                .iter()
                .all(|run| run_clip_chain(page, clips, run) == chain)
            {
                active.apply(surface, clips, &chain);
                transform::with(
                    surface,
                    transform::relative(space, first.transform),
                    |surface| {
                        let (text, glyphs) = joined_line(&runs);
                        draw_glyphs(surface, first, fonts, text.into(), glyphs);
                    },
                );
                continue;
            }
        }
        // The shadows are below the line's decorations and glyphs. Each
        // shadow layer is painted across the whole line before the next
        // one, so a run's first shadow is not covered by the later shadows
        // of the runs after it.
        let layers = runs.iter().map(|run| run.shadows.len()).max().unwrap_or(0);
        for layer in (0..layers).rev() {
            paint_shadow_layer(
                surface,
                page,
                clips,
                active,
                &runs,
                layer,
                space,
                &mut fonts.shadows,
                tags,
            );
        }
        for phase in [
            Some(decoration::Phase::BeforeGlyphs),
            None,
            Some(decoration::Phase::AfterGlyphs),
        ] {
            for run in &runs {
                let chain = run_clip_chain(page, clips, run);
                active.apply(surface, clips, &chain);
                let moved = transform::relative(space, run.transform);
                if let Some(phase) = phase {
                    if !run.decorations.is_empty() {
                        tags.mark(
                            surface,
                            page,
                            Target::Artifact(ArtifactType::Layout),
                            |surface| {
                                transform::with(surface, moved, |surface| {
                                    decoration::paint(surface, &run.decorations, phase)
                                })
                            },
                        );
                    }
                } else if paints_glyphs(run) || (tags.enabled() && has_glyphs(run)) {
                    // Transparent text is still content: tagged output
                    // draws it at zero opacity so that it stays readable.
                    let target = if run.owns_text {
                        Target::Run(run)
                    } else {
                        Target::Artifact(ArtifactType::Layout)
                    };
                    tags.mark(surface, page, target, |surface| {
                        transform::with(surface, moved, |surface| {
                            paint_glyph_run(surface, run, fonts)
                        })
                    });
                }
            }
        }
    }
}

/// The clips that apply to the text of `run`.
fn run_clip_chain(
    page: &Page<'_>,
    clips: &ClipMap,
    run: &PositionedGlyphRun<'_>,
) -> Vec<clip::ClipKey> {
    let dom = page.dom();
    let element = text_clip::run_element(dom, run);
    // Standalone markers precede the item's own overflow clip.
    let clip_owner = if run.is_standalone_marker() {
        element.and_then(|node| dom.parent(node))
    } else {
        element
    };
    clips.chain(page, clip_owner, run_area(run))
}

/// The box a run's glyphs take up, around its baseline.
///
/// Upright glyphs in a vertical run advance down the page from its origin
/// on the central baseline, which runs through the middle of the glyphs.
/// Sideways glyphs sit on their alphabetic baseline instead, as in
/// horizontal text, turned by the run's glyph transform about its origin.
fn run_area(run: &PositionedGlyphRun<'_>) -> PaintRect {
    let extent = run.ascent + run.descent;
    let horizontal = PaintRect::new(run.origin.0, run.origin.1 - run.ascent, run.advance, extent);
    if !run.vertical {
        return horizontal;
    }
    match run.glyph_transform {
        Some(turn) => {
            let placement =
                PaintTransform::new(turn.a, turn.b, turn.c, turn.d, run.origin.0, run.origin.1);
            transform::bounds(
                placement,
                PaintRect::new(0.0, -run.ascent, run.advance, extent),
            )
        }
        None => PaintRect::new(
            run.origin.0 - extent / 2.0,
            run.origin.1,
            extent,
            run.advance,
        ),
    }
}

/// Paint the shadow at `layer` of each run of one line. Neighboring runs
/// with the same shadow and clips are painted as one shape, so a blurred
/// shadow has no seam where a line changes font or color.
#[allow(clippy::too_many_arguments)]
fn paint_shadow_layer(
    surface: &mut Surface<'_>,
    page: &Page<'_>,
    clips: &ClipMap,
    active: &mut ClipStack,
    runs: &[&PositionedGlyphRun<'_>],
    layer: usize,
    space: PaintTransform,
    budget: &mut shadow::Budget,
    tags: &mut Tags,
) {
    type Key = (TextShadow, Vec<clip::ClipKey>, Option<PaintTransform>);
    let mut group: Vec<&PositionedGlyphRun<'_>> = Vec::new();
    let mut current: Option<Key> = None;
    let mut paint = |surface: &mut Surface<'_>,
                     active: &mut ClipStack,
                     (shadow, chain, moved): Key,
                     group: &[&PositionedGlyphRun<'_>]| {
        active.apply(surface, clips, &chain);
        tags.mark(
            surface,
            page,
            Target::Artifact(ArtifactType::Layout),
            |surface| {
                transform::with(surface, moved, |surface| {
                    shadow::paint(surface, group, &shadow, budget)
                })
            },
        );
    };
    for &run in runs {
        let next = run.shadows.get(layer).map(|shadow| {
            (
                *shadow,
                run_clip_chain(page, clips, run),
                transform::relative(space, run.transform),
            )
        });
        if next != current {
            if let Some(key) = current.take() {
                paint(surface, active, key, &group);
            }
            group.clear();
            current = next;
        }
        if current.is_some() {
            group.push(run);
        }
    }
    if let Some(key) = current {
        paint(surface, active, key, &group);
    }
}

/// Shadows, background and borders of one box fragment (`rect` is its border box,
/// `content` the whole element's content box from layout, if known).
///
/// The fragment is drawn as its own box, apart from its broken edges: the
/// corner radii (percentages and the §5.5 scaling) and the background
/// positioning area refer to the fragment, because the fragment API does
/// not give the size of the unbroken box or the fragment's offset in it.
/// `text` gives the outlines of the element's text, for
/// `background-clip: text`.
#[allow(clippy::too_many_arguments)]
fn paint_box(
    surface: &mut Surface<'_>,
    raster: &mut raster::RasterCache<'_>,
    rect: PaintRect,
    content: Option<PaintRect>,
    slice: Slice,
    style: &ComputedValues,
    collapse: Collapse<'_>,
    svg: raster::SvgChoice,
    text: impl FnOnce() -> Option<Path>,
) -> Result<()> {
    if !matches!(style.visibility, ComputedVisibility::Visible) {
        return Ok(());
    }
    let mut border_box = RoundedRect::border_box(rect, &style.border_radius).sliced(slice);
    if !matches!(collapse, Collapse::Separate) {
        // CSS Backgrounds 3 §4 (effect on tables): `border-radius` has no
        // effect on the table and its internal boxes in the collapsing
        // border model.
        border_box.radii = [[0.0; 2]; 4];
    }
    if !matches!(collapse, Collapse::Internal(_)) {
        // §7.1: nor do outer shadows on the internal boxes.
        box_shadow::paint_outer(surface, &border_box, slice, style, &mut raster.box_shadows);
    }
    let padding = padding(style, rect, content);
    paint_background(
        surface,
        raster,
        &border_box,
        padding,
        slice,
        style,
        None,
        svg,
        text,
    )?;
    let padding_box = border_box.inset(slice.edges(border::widths(style)));
    box_shadow::paint_inset(surface, &padding_box, slice, style, &mut raster.box_shadows);
    // CSS Backgrounds 3 §6: `border-image` does not apply to internal table
    // boxes in the collapsing border model.
    let node = match collapse {
        Collapse::Internal(node) => node,
        _ if border_image::paint(surface, raster, rect, slice, style)? => return Ok(()),
        _ => None,
    };
    border::paint_borders(surface, &border_box, style, slice, node);
    Ok(())
}

/// How a box takes part in a table's border model.
#[derive(Clone, Copy)]
enum Collapse<'a> {
    /// Not a table box, or one of a table with separated borders.
    Separate,
    /// A table in the collapsing border model.
    Table,
    /// An internal box (row, group, column or cell) of such a table.
    Internal(Option<&'a raikiri_dom::Node>),
}

impl<'a> Collapse<'a> {
    /// The role of `node`, whose style is `style`. The border model is the
    /// table's: `border-collapse` applies to table boxes only (CSS Tables 3
    /// §11.2), so an internal box reads it from its nearest table ancestor.
    fn of(page: &Page<'a>, node: NodeId, style: &ComputedValues) -> Self {
        let collapses = |style: &ComputedValues| {
            // The keyword type is not named in the computed layer:
            // `separate` is the initial value, so anything else is `collapse`.
            style.border_collapse != ComputedValues::initial().border_collapse
        };
        if is_table(style) {
            return if collapses(style) {
                Self::Table
            } else {
                Self::Separate
            };
        }
        let internal = matches!(
            style.display,
            ComputedDisplay::TableRowGroup
                | ComputedDisplay::TableHeaderGroup
                | ComputedDisplay::TableFooterGroup
                | ComputedDisplay::TableRow
                | ComputedDisplay::TableColumnGroup
                | ComputedDisplay::TableColumn
                | ComputedDisplay::TableCell
        );
        if !internal {
            return Self::Separate;
        }
        let dom = page.dom();
        let mut ancestor = dom.parent(node);
        while let Some(parent) = ancestor {
            if let Some(style) = page.computed(parent)
                && is_table(style)
            {
                return if collapses(style) {
                    let document = page.paint_inputs().0;
                    Self::Internal(
                        document
                            .local_layout_index(node.0 as usize)
                            .and_then(|id| document.get_node(id)),
                    )
                } else {
                    Self::Separate
                };
            }
            ancestor = dom.parent(parent);
        }
        Self::Separate
    }
}

fn is_table(style: &ComputedValues) -> bool {
    matches!(
        style.display,
        ComputedDisplay::Table | ComputedDisplay::InlineTable
    )
}

/// CSS Backgrounds 3 §2: the background color, then the background image
/// layers from the bottom one up, each clipped to its `background-clip` box
/// with its corner curves (§5.3). The color takes the clip of the bottom
/// layer (§2.2). CSS Backgrounds 4 §2.6 adds two painting areas:
/// `border-area` (the area under the border) and `text` (the glyphs of the
/// element's text).
///
/// `positioning` gives the positioning area of a layer when it is not the
/// layer's own `background-origin` box of `border_box`, as for the canvas.
#[allow(clippy::too_many_arguments)]
fn paint_background(
    surface: &mut Surface<'_>,
    raster: &mut raster::RasterCache<'_>,
    border_box: &RoundedRect,
    padding: Edges,
    slice: Slice,
    style: &ComputedValues,
    positioning: Option<&dyn Fn(&ComputedBackgroundLayer) -> RoundedRect>,
    svg: raster::SvgChoice,
    text: impl FnOnce() -> Option<Path>,
) -> Result<()> {
    let borders = slice.edges(border::widths(style));
    let padding = slice.edges(padding);
    let visual_box = |visual: ComputedVisualBox| match visual {
        ComputedVisualBox::PaddingBox => border_box.inset(borders),
        ComputedVisualBox::ContentBox => border_box.inset(borders.add(padding)),
        // `border-box`, and the boxes this painter does not distinguish.
        _ => *border_box,
    };
    let layers = style.background_layers();
    let painted = &layers[..layers.len().min(MAX_PAINTED_BACKGROUND_LAYERS)];
    // The text outlines are built once, and only when something is clipped
    // to them.
    let clipped_to_text = (style.background_color.a > 0
        && style.final_background_clip() == ComputedVisualBox::Text)
        || painted.iter().any(|layer| {
            layer.clip == ComputedVisualBox::Text
                && !matches!(layer.image, ComputedBackgroundImage::None)
        });
    let outlines = if clipped_to_text {
        text().map(std::sync::Arc::new)
    } else {
        None
    };
    if style.background_color.a > 0 {
        let color = style.background_color;
        match style.final_background_clip() {
            ComputedVisualBox::Text => {
                if let Some(path) = &outlines {
                    surface.fill_path(path.clone(), FillRule::NonZero, color);
                }
            }
            ComputedVisualBox::BorderArea => {
                surface.solid_box(*border_box, Some(border_box.inset(borders)), color)
            }
            visual => surface.solid_box(visual_box(visual), None, color),
        }
    }
    let ring = std::cell::OnceCell::new();
    for layer in painted.iter().rev() {
        if matches!(layer.image, ComputedBackgroundImage::None) {
            continue;
        }
        let positioning_area =
            positioning.map_or_else(|| visual_box(layer.origin), |position| position(layer));
        // Tiles cover the clip box; `border-area` and `text` clip inside the
        // border box.
        let painting = match layer.clip {
            ComputedVisualBox::BorderArea | ComputedVisualBox::Text => *border_box,
            visual => visual_box(visual),
        };
        use surface::Area;
        let area = match layer.clip {
            ComputedVisualBox::Text => {
                let Some(path) = &outlines else { continue };
                Area::Outline(path.clone(), FillRule::NonZero)
            }
            ComputedVisualBox::BorderArea => {
                let Some(path) = ring.get_or_init(|| {
                    shape::ring(border_box, &border_box.inset(borders)).map(std::sync::Arc::new)
                }) else {
                    continue;
                };
                Area::Outline(path.clone(), FillRule::EvenOdd)
            }
            _ if painting.is_empty() => continue,
            _ => Area::Box(painting),
        };
        match &layer.image {
            ComputedBackgroundImage::Gradient(gradient) => {
                gradient::paint_layer(
                    surface,
                    gradient,
                    layer,
                    (positioning_area.bounds(), painting.bounds()),
                    style.color,
                    area,
                )?;
            }
            ComputedBackgroundImage::Url(url) => {
                let image = raster::BackgroundLayer {
                    url,
                    size: &layer.size,
                    position: &layer.position,
                    repeat: &layer.repeat,
                    svg,
                };
                raster.paint_background(
                    surface,
                    &image,
                    positioning_area.bounds(),
                    painting.bounds(),
                    area,
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Used padding widths of the box whose border box is `rect`.
///
/// A percentage, alone or in a `calc()`, refers to the containing block's
/// width (CSS Box 4 §4), which the fragment does not carry. The layout's
/// `content` box already subtracts the resolved padding, so such a side is
/// read back as the
/// gap between the border box, less its border, and the content box. The
/// content box covers the whole element before page cuts in the same
/// page-local coordinates as `rect`, so the top and bottom gaps are only
/// meaningful on the fragments that hold those edges; the broken edges are
/// zeroed by the caller's slice anyway. Without a content box (generated
/// pieces, inline boxes split over several lines) the percentage counts as
/// zero.
fn padding(style: &ComputedValues, rect: PaintRect, content: Option<PaintRect>) -> Edges {
    let borders = border::widths(style);
    let used = content.map(|content| Edges {
        top: content.y - rect.y - borders.top,
        right: rect.x + rect.width - borders.right - (content.x + content.width),
        bottom: rect.y + rect.height - borders.bottom - (content.y + content.height),
        left: content.x - rect.x - borders.left,
    });
    let px = |value: &raikiri_style::ComputedPadding, used: Option<f32>| match value {
        raikiri_style::ComputedPadding::Linear(ComputedLengthPercentageOrCalc::Px(px)) => {
            px.max(0.0)
        }
        _ => used.unwrap_or_else(|| value.resolve(0.0)).max(0.0),
    };
    Edges {
        top: px(&style.padding.top, used.map(|edges| edges.top)),
        right: px(&style.padding.right, used.map(|edges| edges.right)),
        bottom: px(&style.padding.bottom, used.map(|edges| edges.bottom)),
        left: px(&style.padding.left, used.map(|edges| edges.left)),
    }
}

pub(crate) fn fill(color: CssColor) -> Fill {
    Fill {
        paint: rgb::Color::new(color.r, color.g, color.b).into(),
        opacity: krilla::num::NormalizedF32::new(f32::from(color.a) / 255.0)
            .unwrap_or(krilla::num::NormalizedF32::ONE),
        rule: Default::default(),
    }
}

/// Krilla fonts by Raikiri face and variation coordinates. `Font::new`
/// parses the font, so each face is created once per document and every run
/// that uses it shares the same PDF font object.
///
/// It also holds the raster budget of the document's blurred text shadows.
#[derive(Default)]
struct FontCache {
    bundled_only: bool,
    missing_face: bool,
    instances: PdfFonts,
    fonts: HashMap<FontKey, (Option<krilla::text::Font>, bool)>,
    shadows: shadow::Budget,
}

/// A face plus its variation coordinates (axis tag, value bits).
type FontKey = (FontId, Vec<([u8; 4], u32)>);

impl FontCache {
    fn font(
        &mut self,
        run: &PositionedGlyphRun<'_>,
        glyphs: &[PlacedGlyph],
    ) -> std::io::Result<Option<krilla::text::Font>> {
        let variations: Vec<([u8; 4], u32)> = run
            .variations
            .iter()
            .map(|variation| (variation.tag.0, variation.value.to_bits()))
            .collect();
        let (font, colr_v1) = self
            .fonts
            .entry((run.font.id, variations))
            .or_insert_with(|| {
                use skrifa::raw::TableProvider;
                let data = run.font.data.to_arc();
                let v1 = skrifa::FontRef::from_index(data.as_ref().as_ref(), run.font.index)
                    .is_ok_and(|face| face.colr().is_ok_and(|table| table.version() == 1));
                let font = self.instances.resolve(
                    data,
                    run.font.index,
                    run.variations.iter().map(|v| (v.tag.0, v.value)),
                );
                (font, v1)
            });
        // A page can already be in compatibility mode before its first text.
        if *colr_v1
            && let Err(error) = self.instances.check_colr(
                &run.font.data.to_arc(),
                run.font.index,
                &run.variations
                    .iter()
                    .map(|v| (v.tag.0, v.value))
                    .collect::<Vec<_>>(),
                glyphs,
                run.color,
            )
            && error.kind() != std::io::ErrorKind::Unsupported
        {
            return Err(error);
        }
        if *colr_v1 {
            self.instances
                .check_replay_clips(&run.font.data.to_arc(), run.font.index, glyphs)?;
        }
        Ok(font.clone())
    }
}

impl PdfFonts {
    // The replay surface requires a concrete clip path for every fill.
    // A composite can instead bound a brush by its other operand. Keep such
    // glyphs on the native path and fail before opening any replay layers.
    fn check_replay_clips(
        &self,
        data: &FontStorage,
        index: u32,
        glyphs: &[PlacedGlyph],
    ) -> std::io::Result<()> {
        use skrifa::{
            GlyphId, MetadataProvider,
            color::{Brush, ColorPainter, CompositeMode, Transform},
            raw::{TableProvider, types::BoundingBox},
        };
        #[derive(Default)]
        struct Clips {
            depth: usize,
            missing: bool,
        }
        impl ColorPainter for Clips {
            fn push_transform(&mut self, _: Transform) {}
            fn pop_transform(&mut self) {}
            fn push_clip_glyph(&mut self, _: GlyphId) {
                self.depth += 1;
            }
            fn push_clip_box(&mut self, _: BoundingBox<f32>) {
                self.depth += 1;
            }
            fn pop_clip(&mut self) {
                self.depth = self.depth.saturating_sub(1);
            }
            fn fill(&mut self, _: Brush<'_>) {
                self.missing |= self.depth == 0;
            }
            fn push_layer(&mut self, _: CompositeMode) {}
        }
        let face = skrifa::FontRef::from_index(data.as_ref().as_ref(), index)
            .map_err(std::io::Error::other)?;
        if !face.colr().is_ok_and(|colr| colr.version() == 1) {
            return Ok(());
        }
        let colors = face.color_glyphs();
        let key = (std::sync::Arc::as_ptr(data).cast::<()>() as usize, index);
        let mut instances = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (_, checked) = instances
            .replay_clips
            .entry(key)
            .or_insert_with(|| (data.clone(), Default::default()));
        for glyph in glyphs {
            if checked.contains(&glyph.id) {
                continue;
            }
            if let Some(color) = colors.get(GlyphId::new(glyph.id)) {
                let mut clips = Clips::default();
                // Variation coordinates change geometry, not the clip stack.
                color
                    .paint(skrifa::instance::LocationRef::default(), &mut clips)
                    .map_err(|_| std::io::Error::other("invalid COLR replay paint"))?;
                if clips.missing {
                    return Err(std::io::Error::other(
                        "page replay requires an explicit COLR clip",
                    ));
                }
            }
            checked.insert(glyph.id);
        }
        Ok(())
    }
}

type FontStorage = std::sync::Arc<dyn AsRef<[u8]> + Send + Sync>;
type InstanceKey = (usize, u32, Vec<([u8; 4], u32)>);
// One value per glyph. None permits any foreground, otherwise remember
// only the last color whose gradient interpolation passed the budget.
#[derive(Default)]
struct CheckedGlyphs(HashMap<u16, Option<[u8; 3]>>);
impl CheckedGlyphs {
    fn needs_check(&self, id: u16, rgb: [u8; 3]) -> bool {
        match self.0.get(&id) {
            Some(None) => false,
            Some(Some(previous)) => *previous != rgb,
            None => true,
        }
    }
    fn record(&mut self, id: u16, rgb: [u8; 3], contextual: bool) {
        if self.needs_check(id, rgb) {
            self.0.insert(id, contextual.then_some(rgb));
        }
    }
}
#[derive(Default)]
struct Instances {
    replay_clips: HashMap<(usize, u32), (FontStorage, std::collections::HashSet<u32>)>,
    faces: HashMap<InstanceKey, (FontStorage, Option<krilla::text::Font>)>,
    checked: HashMap<InstanceKey, (FontStorage, CheckedGlyphs)>,
}

/// One instance per PDF across HTML and both SVG painters. The HTML
/// run cache above avoids locking for repeated uses of a registered face.
#[derive(Clone, Default)]
pub(crate) struct PdfFonts(std::sync::Arc<std::sync::Mutex<Instances>>);

impl PdfFonts {
    // Paints and clip boxes can vary by instance. Keep the Arc so
    // another allocation cannot reuse this identity within the document.
    fn check_colr(
        &self,
        data: &FontStorage,
        index: u32,
        axes: &[([u8; 4], f32)],
        glyphs: &[surface::PlacedGlyph],
        color: CssColor,
    ) -> std::io::Result<()> {
        if glyphs.iter().any(|g| g.id > u32::from(u16::MAX)) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid COLR glyph id",
            ));
        }
        let mut instances = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = (
            std::sync::Arc::as_ptr(data).cast::<()>() as usize,
            index,
            axes.iter().map(|&(tag, v)| (tag, v.to_bits())).collect(),
        );
        let (_, checked) = instances
            .checked
            .entry(key)
            .or_insert_with(|| (data.clone(), Default::default()));
        let rgb = [color.r, color.g, color.b];
        let mut pending = glyphs
            .iter()
            .map(|g| g.id as u16)
            .filter(|gid| checked.needs_check(*gid, rgb))
            .peekable();
        if pending.peek().is_some() {
            let contextual = yuba::ColrLimits::default().check_instance(
                data.as_ref().as_ref(),
                index,
                0,
                axes,
                pending,
                rgb,
            )?;
            for g in glyphs {
                checked.record(g.id as u16, rgb, contextual);
            }
        }
        Ok(())
    }

    fn resolve(
        &self,
        bytes: FontStorage,
        index: u32,
        coords: impl Iterator<Item = ([u8; 4], f32)>,
    ) -> Option<krilla::text::Font> {
        let key = (
            std::sync::Arc::as_ptr(&bytes).cast::<()>() as usize,
            index,
            coords.map(|(tag, v)| (tag, v.to_bits())).collect(),
        );
        // Retain the owner even for a failed parse so this address cannot be recycled.
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .faces
            .entry(key)
            .or_insert_with_key(|key| {
                let coords: Vec<_> = key
                    .2
                    .iter()
                    .map(|(tag, v)| (krilla::text::Tag::new(tag), f32::from_bits(*v)))
                    .collect();
                let font = krilla::text::Font::new_variable(bytes.clone().into(), index, &coords);
                (bytes, font)
            })
            .1
            .clone()
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.0.lock().unwrap().faces.len()
    }
}

/// Whether `run` paints visible glyphs.
fn paints_glyphs(run: &PositionedGlyphRun<'_>) -> bool {
    has_glyphs(run) && run.color.a != 0
}

/// Whether `run` has glyphs to draw, whatever its color.
fn has_glyphs(run: &PositionedGlyphRun<'_>) -> bool {
    !run.glyphs.is_empty() && run.font_size > 0.0
}

// Shaping can split a single text node at script boundaries. Only combine
// visible text whose visual order preserves the source byte ranges.
fn can_join_line(runs: &[&PositionedGlyphRun<'_>]) -> bool {
    if runs.len() < 2 {
        return false;
    }
    let first = runs[0];
    matches!(first.source, RunSource::Text(_))
        && first.color.a > 0
        && runs.iter().all(|run| {
            run.owns_text
                && !run.vertical
                && run.glyph_transform.is_none()
                && run.shadows.is_empty()
                && run.decorations.is_empty()
                && run.source == first.source
                && run.font.id == first.font.id
                && run.font_size == first.font_size
                && run.variations == first.variations
                && run.synthesis == first.synthesis
                && run.normalized_coords == first.normalized_coords
                && run.origin.1 == first.origin.1
                && run.color == first.color
                && run.transform == first.transform
                && has_glyphs(run)
                && run.glyphs.iter().all(|g| g.id != 0)
                && run
                    .glyphs
                    .windows(2)
                    .all(|pair| pair[0].text_range.start <= pair[1].text_range.start)
        })
        && runs.windows(2).all(|pair| {
            pair[0].text_offset + pair[0].text.len() == pair[1].text_offset
                && pair[0].origin.0 <= pair[1].origin.0
        })
}

fn joined_line(runs: &[&PositionedGlyphRun<'_>]) -> (String, Vec<PlacedGlyph>) {
    let mut text = String::with_capacity(runs.iter().map(|r| r.text.len()).sum());
    let mut glyphs: Vec<PlacedGlyph> =
        Vec::with_capacity(runs.iter().map(|r| r.glyphs.len()).sum());
    let mut pen = runs[0].origin.0;
    for run in runs {
        // Each slice starts at an absolute position. Preserve gaps and
        // rounding offsets instead of assuming the advances sum exactly.
        if let Some(last) = glyphs.last_mut() {
            last.x_advance += (run.origin.0 - pen) / run.font_size;
        }
        pen = run.origin.0;
        for glyph in &run.glyphs {
            pen += glyph.advance;
        }
        glyphs.extend(pdf_glyphs(run, text.len()));
        text.push_str(run.text);
    }
    (text, glyphs)
}

fn pdf_glyphs<'a>(
    run: &'a PositionedGlyphRun<'_>,
    base: usize,
) -> impl Iterator<Item = PlacedGlyph> + 'a {
    let size = run.font_size;
    run.glyphs.iter().map(move |glyph| PlacedGlyph {
        id: glyph.id,
        text_range: base + glyph.text_range.start..base + glyph.text_range.end,
        x_advance: glyph.advance / size,
        x_offset: glyph.x_offset / size,
        y_offset: -glyph.y_offset / size,
    })
}

/// Draw one positioned glyph run.
///
/// Raikiri reports glyph advances and offsets in px with y growing downward;
/// Krilla takes them per unit of font size and subtracts `y_offset`, so both
/// are divided by the font size and `y_offset` changes sign.
fn paint_glyph_run(surface: &mut Surface<'_>, run: &PositionedGlyphRun<'_>, fonts: &mut FontCache) {
    if !has_glyphs(run) {
        return;
    }
    if run.vertical {
        let Some((placement, glyphs)) = vertical_pdf_glyphs(run) else {
            return;
        };
        transform::with(surface, Some(placement), |surface| {
            draw_glyphs_at(surface, run, fonts, (0.0, 0.0), run.text.into(), glyphs);
        });
        return;
    }
    let glyphs: Vec<_> = pdf_glyphs(run, 0).collect();
    draw_glyphs(surface, run, fonts, run.text.into(), glyphs);
}

/// The glyphs of a vertical run, and the transform that places them.
///
/// The pen of a vertical run moves down the page and each glyph's outline
/// is drawn from its own origin, turned by the run's glyph transform when
/// it is set sideways. Krilla only advances along the text's x axis, so
/// every glyph is placed by its offset from the first pen position instead,
/// in the coordinates of that transform: the outline origin of glyph `i`
/// on the page is `origin + G(x_offset[i], y_offset[i])` in those
/// coordinates, where `G` is the glyph transform. Returns `None` when the
/// glyph transform is singular, as nothing would be visible.
fn vertical_pdf_glyphs(run: &PositionedGlyphRun<'_>) -> Option<(PaintTransform, Vec<PlacedGlyph>)> {
    let turn = run.glyph_transform.unwrap_or(PaintTransform::IDENTITY);
    let inverse = transform::inverse(PaintTransform::new(
        turn.a, turn.b, turn.c, turn.d, 0.0, 0.0,
    ))?;
    let size = run.font_size;
    let mut pen = 0.0;
    let glyphs = run
        .glyphs
        .iter()
        .map(|glyph| {
            let (x, y) = inverse.apply((glyph.x_offset, pen + glyph.y_offset));
            pen += glyph.advance;
            PlacedGlyph {
                id: glyph.id,
                text_range: glyph.text_range.clone(),
                x_advance: 0.0,
                x_offset: x / size,
                y_offset: -y / size,
            }
        })
        .collect();
    let placement = PaintTransform::new(turn.a, turn.b, turn.c, turn.d, run.origin.0, run.origin.1);
    Some((placement, glyphs))
}

fn draw_glyphs(
    surface: &mut Surface<'_>,
    run: &PositionedGlyphRun<'_>,
    fonts: &mut FontCache,
    text: Cow<'_, str>,
    glyphs: Vec<PlacedGlyph>,
) {
    draw_glyphs_at(surface, run, fonts, run.origin, text, glyphs);
}

fn draw_glyphs_at(
    surface: &mut Surface<'_>,
    run: &PositionedGlyphRun<'_>,
    fonts: &mut FontCache,
    start: (f32, f32),
    text: Cow<'_, str>,
    glyphs: Vec<PlacedGlyph>,
) {
    // Layout can return an empty face for a run with no matching font.
    // Keep valid .notdef outlines, but never try to subset an empty face.
    if glyphs.first().is_some_and(|g| g.id == 0) && glyphs.iter().all(|g| g.id == 0) {
        let data = run.font.data.to_arc();
        if skrifa::FontRef::from_index(data.as_ref().as_ref(), run.font.index)
            .is_ok_and(|face| face.table_directory().table_records().is_empty())
        {
            fonts.missing_face |= fonts.bundled_only;
            return;
        }
    }
    let Some((text, glyphs)) = surface.capture_text(run, start, &fonts.instances, text, glyphs)
    else {
        return;
    };
    // A fontless layout can still produce a run of missing glyphs.
    // Report it after closing the PDF surfaces, including streamed pages.
    let font = match fonts.font(run, &glyphs) {
        Ok(font) => font,
        Err(e) => {
            surface
                .replay_error
                .get_or_insert_with(|| Error::PdfGeneration(e.to_string()));
            return;
        }
    };
    let Some(font) = font else {
        if fonts.bundled_only && run.glyphs.iter().all(|glyph| glyph.id == 0) {
            fonts.missing_face = true;
        }
        return;
    };

    surface.set_fill(Some(fill(run.color)));
    surface.draw_glyphs(
        krilla::geom::Point::from_xy(start.0, start.1),
        &glyphs,
        font,
        &text,
        run.font_size,
        // A split line paints on both pages. Only the owning page emits
        // extractable glyphs, while the other paints their outlines.
        !run.owns_text,
    );
}

#[cfg(test)]
mod tests;
