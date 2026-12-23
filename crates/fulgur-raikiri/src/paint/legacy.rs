//! Document-wide rendering for settings still tied to the old serializer.
use super::*;
use crate::orientation::Rotations;
use krilla::annotation::Annotation;
use krilla::color::rgb;
use krilla::page::PageSettings;
use krilla::paint::Fill;
use krilla::{
    action::{Action, LinkAction},
    annotation::{LinkAnnotation, Target},
    destination::XyzDestination,
    geom::Quadrilateral,
};
use navigation::{Area, Href};
use raikiri_html::DocumentLayout;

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
    let mut painter = LegacyPainter::new(resources, settings, base.clone(), tags);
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

pub(crate) struct LegacyPainter<'a> {
    pdf: krilla::Document,
    pub(super) state: PaintState<'a>,
    tags: Tags,
    rotations: Rotations,
}

fn start_page(pdf: &mut krilla::Document, bounds: PaintRect) -> Result<krilla::page::Page<'_>> {
    let settings = PageSettings::from_wh(bounds.width * PX_TO_PT, bounds.height * PX_TO_PT)
        .ok_or_else(|| Error::PdfGeneration("Invalid page dimensions".into()))?;
    Ok(pdf.start_page_with(settings))
}

impl<'a> LegacyPainter<'a> {
    /// Start a PDF, tagged when `tags` is enabled. Relative image URLs
    /// resolve against `base`.
    pub(crate) fn new(
        resources: &'a raikiri_html::RenderResources<'_>,
        settings: crate::Settings,
        base: url::Url,
        tags: Tags,
    ) -> Self {
        #[cfg(test)]
        COMPAT_DOCUMENTS.set(COMPAT_DOCUMENTS.get() + 1);
        Self {
            pdf: krilla::Document::new_with(settings.into_legacy()),
            state: PaintState::new(resources, base, PdfFonts::default()),
            tags,
            rotations: Rotations::default(),
        }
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
        let mut pdf_page = start_page(&mut self.pdf, page_box)?;
        let surface = Surface::new(pdf_page.surface());
        draw_margins(
            surface,
            margin_boxes,
            &mut self.state.fonts,
            &mut self.state.svg,
            &mut self.state.raster,
        )?;
        for link in links {
            if let Some(annotation) = link.annotation(Some(destinations)) {
                pdf_page.add_annotation(Annotation::new_link(annotation, None));
            }
        }
        pdf_page.finish();
        Ok(())
    }

    pub(crate) fn set_metadata(&mut self, metadata: krilla::metadata::Metadata) {
        self.pdf.set_metadata(metadata);
    }

    pub(crate) fn set_outline(&mut self, outline: krilla::outline::Outline) {
        self.pdf.set_outline(outline);
    }

    pub(crate) fn take_rotations(&mut self) -> Rotations {
        std::mem::take(&mut self.rotations)
    }

    pub(crate) fn finish(mut self, lang: Option<String>) -> Result<Vec<u8>> {
        self.state.check_fonts()?;
        if let Some(tree) = self.tags.finish(lang) {
            self.pdf.set_tag_tree(tree);
        }
        self.pdf
            .finish()
            .map_err(|error| Error::PdfGeneration(format!("{error:?}")))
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

    pub(crate) fn page_with_runs<'p>(
        &mut self,
        page: &Page<'p>,
        margin_boxes: &[MarginBox],
        targets: &LinkTargets<'_>,
        runs: &[PositionedGlyphRun<'p>],
    ) -> Result<Vec<PageLink>> {
        self.rotations.add(page);
        let mut pdf_page = start_page(&mut self.pdf, page.geometry().page_box)?;
        let Painted { links, running } = self.state.draw(
            Surface::new(pdf_page.surface()),
            &mut self.tags,
            page,
            margin_boxes,
            targets,
            runs,
        )?;
        let mut pending = Vec::new();
        for link in links {
            match link.annotation(targets.anchors) {
                Some(annotation) => self
                    .tags
                    .annotate(&mut pdf_page, page, link.owner, annotation),
                None if link.is_pending(targets.anchors) => pending.push(link),
                None => {}
            }
        }
        for (running, border_box) in running {
            let running_page = running.layout.page();
            for link in margin_links(&running_page, running.origin, border_box, targets) {
                match link.annotation(targets.anchors) {
                    Some(annotation) => self.tags.annotate_artifact(
                        &mut pdf_page,
                        &running_page,
                        link.owner,
                        annotation,
                    ),
                    None if link.is_pending(targets.anchors) => pending.push(link),
                    None => {}
                }
            }
        }
        self.tags.end_page();
        pdf_page.finish();
        Ok(pending)
    }
}
impl PageLink {
    /// The link annotation, `None` for an internal link whose destination
    /// `destinations` does not have (or no anchors are known yet).
    pub(crate) fn annotation(
        &self,
        destinations: Option<Destinations<'_>>,
    ) -> Option<LinkAnnotation> {
        let target = match &self.href {
            Href::External(uri) => Target::Action(LinkAction::new(uri.clone()).into()),
            Href::Internal(name) => {
                let (page, point) = destinations?.point(name)?;
                let destination = XyzDestination::new(
                    page,
                    krilla::geom::Point::from_xy(point.0 * PX_TO_PT, point.1 * PX_TO_PT),
                );
                Target::Action(Action::Goto(destination.into()))
            }
        };
        Some(match self.areas.as_slice() {
            [Area::Rect(rect)] => LinkAnnotation::new(
                krilla::geom::Rect::from_ltrb(
                    rect.left(),
                    rect.top(),
                    rect.right(),
                    rect.bottom(),
                )?,
                target,
            ),
            areas => LinkAnnotation::new_with_quad_points(
                areas
                    .iter()
                    .map(|a| {
                        Quadrilateral(a.corners().map(|p| krilla::geom::Point::from_xy(p.x, p.y)))
                    })
                    .collect(),
                target,
            ),
        })
    }

    /// Whether the link waits for anchors that are not known yet.
    pub(crate) fn is_pending(&self, destinations: Option<Destinations<'_>>) -> bool {
        destinations.is_none() && matches!(self.href, Href::Internal(_))
    }
}

pub(super) fn fill(color: CssColor) -> Fill {
    Fill {
        paint: rgb::Color::new(color.r, color.g, color.b).into(),
        opacity: krilla::num::NormalizedF32::new(f32::from(color.a) / 255.0)
            .unwrap_or(krilla::num::NormalizedF32::ONE),
        rule: Default::default(),
    }
}
