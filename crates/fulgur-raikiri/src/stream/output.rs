//! Append-only delivery. PageSink's default stage methods decline tentative
//! table output; a pipe cannot retract bytes after a late row changes layout.
use super::*;
use crate::paint::surface::Op;
use fulgur_core::units::PX_TO_PT;
use krilla::configure::{PdfVersion, Validator};

pub(crate) fn render(
    source: Source<'_>,
    config: &Config,
    renderer: &crate::Renderer<'_>,
    out: &mut dyn Write,
    produce: impl FnOnce(&mut dyn Write) -> Result<()>,
) -> Result<()> {
    let settings = renderer.pdf_settings(config)?;
    if settings.configuration.validator() != Validator::None {
        return Err(Error::Other(
            "streaming to a writer does not support PDF validators".into(),
        ));
    }
    let version = match settings.configuration.version() {
        PdfVersion::Pdf14 => (1, 4),
        PdfVersion::Pdf15 => (1, 5),
        PdfVersion::Pdf16 => (1, 6),
        PdfVersion::Pdf17 => (1, 7),
        PdfVersion::Pdf20 => (2, 0),
    };
    with_resources(source, config, renderer, |resources, document_url| {
        let failure = Rc::new(RefCell::new(None));
        let mut doc = yuba::Document::with_header(out, version, settings.ascii_compatible)?;
        doc.compress_content(settings.compress_content_streams);
        let sink = Sink {
            resources,
            document_url,
            settings,
            doc,
            failure: failure.clone(),
            count: 0,
        };
        drive(resources, config, &renderer.options, sink, failure, produce)
    })
}
struct Sink<'a, 'u, 'w> {
    resources: &'a RenderResources<'a>,
    document_url: &'u url::Url,
    settings: krilla::SerializeSettings,
    doc: yuba::Document<&'w mut dyn Write>,
    failure: Rc<RefCell<Option<Error>>>,
    count: usize,
}
impl PageSink for Sink<'_, '_, '_> {
    type Output = Result<()>;
    fn page(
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
    fn finish(self, _summary: StreamSummary) -> std::io::Result<Self::Output> {
        Ok(self.doc.finish().map(|_| ()).map_err(Error::from))
    }
}
impl Sink<'_, '_, '_> {
    fn paint(
        &mut self,
        delivered: StreamPage<'_>,
        _events: Vec<ConsumerPropertyEvent>,
    ) -> Result<()> {
        let page = delivered.page();
        let base_url = delivered.base_url();
        let mut painter = Painter::new(
            self.resources,
            self.settings.clone(),
            base_url.unwrap_or(self.document_url).clone(),
            Tags::disabled(),
        );
        painter.capture = Some(Vec::new());
        painter.collect_links = true;
        let targets = LinkTargets {
            base_url,
            document_url: self.document_url,
            anchors: None,
        };
        let boxes = margin_boxes(&page);
        let links = painter.page(&page, &boxes, &targets)?;
        let bounds = page.geometry().page_box;
        let ops = painter
            .capture
            .take()
            .ok_or_else(|| Error::PdfGeneration("complex paint".into()))?;
        if !links.is_empty() {
            return Err(Error::PdfGeneration(
                "links require deferred processing".into(),
            ));
        }
        self.text_page(bounds, ops)?;
        if self.count == 0 {
            self.doc.flush()?;
        }
        self.count += 1;
        Ok(())
    }

    fn text_page(&mut self, bounds: PaintRect, ops: Vec<Op>) -> Result<()> {
        let mut fonts = Vec::new();
        for op in &ops {
            if let Op::Text {
                data, index, axes, ..
            } = op
            {
                fonts.push(self.doc.register_font(data.clone(), *index, axes)?);
            }
        }
        let mut fonts = fonts.into_iter();
        let height = bounds.height * PX_TO_PT;
        let mut page = self.doc.start_page(bounds.width * PX_TO_PT, height)?;
        page.content().transform([1., 0., 0., -1., 0., height]);
        for op in ops {
            match op {
                Op::Transform(t) => {
                    page.content().save_state().transform(t);
                }
                Op::Clip(r) => {
                    page.content()
                        .save_state()
                        .rect(r.x, r.y, r.width, r.height)
                        .clip_nonzero()
                        .end_path();
                }
                Op::Pop => {
                    page.content().restore_state();
                }
                Op::Text {
                    start,
                    color,
                    size,
                    text,
                    glyphs,
                    ..
                } => {
                    let [r, g, b] = color.map(|v| v as f32 / 255.);
                    page.content()
                        .save_state()
                        .set_fill_rgb(r, g, b)
                        .transform([1., 0., 0., -1., 0., 0.]);
                    let mut pen = start.0;
                    let positioned: Vec<_> = glyphs
                        .iter()
                        .map(|g| {
                            let glyph = yuba::Glyph {
                                id: g.glyph_id.to_u32() as u16,
                                x: pen + g.x_offset * size,
                                y: -start.1 + g.y_offset * size,
                                text: &text[g.text_range.clone()],
                            };
                            pen += g.x_advance * size;
                            glyph
                        })
                        .collect();
                    page.draw_glyphs(
                        fonts.next().expect("one font per text run"),
                        size,
                        &positioned,
                    )?;
                    page.content().restore_state();
                }
            }
        }
        page.finish()?;
        Ok(())
    }
}
