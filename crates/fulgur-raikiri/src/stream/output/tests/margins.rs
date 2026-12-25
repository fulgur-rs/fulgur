use super::*;

enum Fault {
    SkipFirst,
    DropAnnotations,
    ForeignForm,
    ForeignAnnotations,
}

struct Margins<'a> {
    sink: Sink<'a, 'a, &'a mut dyn Write>,
    fault: Fault,
    callbacks: usize,
}

impl PageSink for Margins<'_> {
    type Output = Result<()>;

    fn page(
        &mut self,
        page: StreamPage<'_>,
        events: Vec<ConsumerPropertyEvent>,
    ) -> std::io::Result<()> {
        self.sink.page(page, events)
    }

    fn page_count_margins(
        &mut self,
        page: &raikiri_html::Page<'_>,
        boxes: &[MarginBox],
    ) -> std::io::Result<bool> {
        self.callbacks += 1;
        if self.callbacks == 1 {
            let first = &mut self.sink.pages.pending[0];
            assert_eq!(first.index, page.index() as usize);
            match self.fault {
                // Later callbacks must never consume the omitted form.
                Fault::SkipFirst => return Ok(true),
                Fault::DropAnnotations => {
                    assert!(first.links.take().is_some());
                }
                Fault::ForeignForm => {
                    first.margin = Some(yuba::Document::new(Vec::new())?.reserve_form()?);
                }
                Fault::ForeignAnnotations => {
                    let mut other = yuba::Document::new(Vec::new())?;
                    let mut other_page = other.start_page(100., 100.)?;
                    first.links.as_mut().unwrap().annotations = other_page.defer_annotations()?;
                }
            }
        }
        assert!(self.sink.page_count_margins(page, boxes)?);
        // Replaying a consumed page must leave the next reservation intact.
        self.sink.page_count_margins(page, boxes)
    }

    fn finish(self, summary: StreamSummary) -> std::io::Result<Self::Output> {
        assert!(self.callbacks > 1);
        let mut pending = self
            .sink
            .pages
            .pending
            .iter()
            .filter(|p| p.margin.is_some());
        assert_eq!(pending.next().unwrap().index, 0);
        assert!(pending.next().is_none());
        self.sink.finish(summary)
    }
}

fn margin_failure(fault: Fault) -> Error {
    let resources = crate::images::Resources {
        inner: RenderResources::new(),
        cmyk_profile: None,
        originals: &Default::default(),
    };
    let config = Config::default();
    let url = url::Url::parse("file:///margins.html").unwrap();
    let mut output = Vec::new();
    let failure = Rc::new(RefCell::new(None));
    let sink = Sink::new(
        &resources,
        &url,
        &config,
        Default::default(),
        None,
        &mut output as &mut dyn Write,
        failure.clone(),
    )
    .unwrap();
    let renderer = crate::Renderer::new(Default::default()).unwrap();
    let sink = Margins {
        sink,
        fault,
        callbacks: 0,
    };
    let error = drive(&resources, &config, &renderer, sink, failure, |w| {
        w.write_all(
            b"<style>@page{size:300px 200px;margin:40px;@top-left{content:element(hdr)}@top-right{content:counter(pages)}}
        header{position:running(hdr)} p{break-after:page}</style>
        <header><a href='https://example.com/'>Home</a></header>
        <p>One</p><p>Two</p><p>Three</p><p>Four</p><p>Five</p><p>Six</p><p>Seven</p><p>Eight</p><!--",
        )?;
        w.write_all(&vec![b'x'; 70 * 1024])?;
        w.write_all(b"--><p>End</p>")?;
        Ok(())
    }).unwrap_err();
    assert!(output.windows(9).any(|w| w == b"endstream"));
    assert!(!output.windows(9).any(|w| w == b"startxref"));
    error
}

#[test]
fn lost_margin_callback_prevents_publishing_the_final_index() {
    assert!(matches!(margin_failure(Fault::SkipFirst),
        Error::Layout(message) if message == "missing final page margins"));
}

#[test]
fn lost_annotation_reservation_preserves_the_pdf_error() {
    assert!(matches!(margin_failure(Fault::DropAnnotations),
        Error::PdfGeneration(message) if message == "missing running annotations"));
}

#[test]
fn cross_document_margin_reservations_fail_before_the_index() {
    for (fault, reason) in [
        (Fault::ForeignForm, "foreign form reservation"),
        (Fault::ForeignAnnotations, "foreign annotation array"),
    ] {
        let Error::Io(err) = margin_failure(fault) else {
            panic!("expected a PDF writer error");
        };
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(err.to_string(), reason);
    }
}
