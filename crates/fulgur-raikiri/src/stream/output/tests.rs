use super::*;

#[test]
fn discarding_staged_pages_allows_repainting_from_page_zero() {
    struct Replay<'a>(PdfSink<'a, 'a>);

    impl PageSink for Replay<'_> {
        type Output = Vec<u8>;

        fn page(
            &mut self,
            page: StreamPage<'_>,
            events: Vec<ConsumerPropertyEvent>,
        ) -> std::io::Result<()> {
            assert!(self.0.stage_table_page(page)?);
            assert_eq!(self.0.pages.len(), 1);
            assert_eq!(self.0.doc.stats().pages, 1);
            assert_eq!(self.0.lang.as_deref(), Some("en"));
            self.0.discard_staged_table_pages();
            assert!(self.0.pages.is_empty());
            assert_eq!(self.0.doc.stats().pages, 0);
            assert_eq!(self.0.doc.stats().fonts, 0);
            assert!(self.0.lang.is_none());
            assert_eq!(
                self.0.outline.is_some(),
                self.0.config.effective_bookmarks()
            );
            self.0.page(page, events)
        }

        fn finish(self, summary: StreamSummary) -> std::io::Result<Vec<u8>> {
            self.0.complete(summary).map_err(std::io::Error::other)
        }
    }

    let resources = crate::images::Resources {
        inner: RenderResources::new(),
        cmyk_profile: None,
        originals: &Default::default(),
    };
    let config = Config::default();
    let url = url::Url::parse("file:///table.html").unwrap();
    let sink = PdfSink::new(
        &resources,
        &url,
        &config,
        Default::default(),
        None,
        Vec::new(),
        Rc::new(RefCell::new(None)),
    )
    .unwrap();
    let mut stream = StreamingLayout::new(
        &resources,
        page_defaults(&config),
        LayoutConfig::default(),
        Replay(sink),
    );
    stream
        .feed(b"<!doctype html><html lang=en><table><tr><td>row</td></tr></table></html>")
        .unwrap();
    let StreamStatus::Completed(bytes) = stream.finish().unwrap() else {
        panic!("expected a PDF")
    };
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(pdf.get_pages().len(), 1);
}

#[test]
fn lost_margin_callback_prevents_publishing_the_final_index() {
    struct SkipFirst<'a>(Sink<'a, 'a, &'a mut dyn Write>, usize);

    impl PageSink for SkipFirst<'_> {
        type Output = Result<()>;

        fn page(
            &mut self,
            page: StreamPage<'_>,
            events: Vec<ConsumerPropertyEvent>,
        ) -> std::io::Result<()> {
            self.0.page(page, events)
        }

        fn page_count_margins(
            &mut self,
            page: &raikiri_html::Page<'_>,
            boxes: &[MarginBox],
        ) -> std::io::Result<bool> {
            self.1 += 1;
            if self.1 == 1 {
                // Simulate a lost callback. A later page must never consume
                // the omitted page's form reservation.
                return Ok(true);
            }
            self.0.page_count_margins(page, boxes)
        }

        fn finish(self, summary: StreamSummary) -> std::io::Result<Self::Output> {
            assert!(self.1 > 1);
            let mut pending = self.0.pages.pending.iter().filter(|p| p.margin.is_some());
            assert_eq!(pending.next().unwrap().index, 0);
            assert!(pending.next().is_none());
            self.0.finish(summary)
        }
    }

    let resources = crate::images::Resources {
        inner: RenderResources::new(),
        cmyk_profile: None,
        originals: &Default::default(),
    };
    let config = Config::default();
    let url = url::Url::parse("file:///margins.html").unwrap();
    let mut output = Vec::new();
    let sink = Sink::new(
        &resources,
        &url,
        &config,
        Default::default(),
        None,
        &mut output as &mut dyn Write,
        Rc::new(RefCell::new(None)),
    )
    .unwrap();
    let mut stream = StreamingLayout::new(
        &resources,
        page_defaults(&config),
        LayoutConfig::default(),
        SkipFirst(sink, 0),
    );
    stream
        .feed(
            b"<style>@page{size:300px 200px;margin:40px;@top-center{content:counter(pages)}}
        p{break-after:page}</style><p>One</p><p>Two</p><p>Three</p><p>Four</p><p>Five</p><p>Six</p><p>Seven</p><p>Eight</p><!--",
        )
        .unwrap();
    stream.feed(&vec![b'x'; 70 * 1024]).unwrap();
    stream.feed(b"--><p>End</p>").unwrap();
    let StreamStatus::Completed(Err(Error::Layout(message))) = stream.finish().unwrap() else {
        panic!("expected incomplete margins to fail finalization");
    };
    assert_eq!(message, "missing final page margins");
    assert!(output.windows(9).any(|w| w == b"endstream"));
    assert!(!output.windows(9).any(|w| w == b"startxref"));
}
