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
            assert!(self.0.painter.is_some());
            assert_eq!(self.0.lang.as_deref(), Some("en"));
            self.0.discard_staged_table_pages();
            assert!(self.0.pages.is_empty());
            assert!(self.0.painter.is_none());
            assert!(self.0.lang.is_none());
            assert_eq!(
                self.0.outline.is_some(),
                self.0.config.effective_bookmarks()
            );
            self.0.page(page, events)
        }

        fn finish(self, summary: StreamSummary) -> std::io::Result<Vec<u8>> {
            self.0.finish(summary).map_err(std::io::Error::other)
        }
    }

    let resources = RenderResources::new();
    let config = Config::default();
    let url = url::Url::parse("file:///table.html").unwrap();
    let sink = PdfSink {
        resources: &resources,
        config: &config,
        settings: Default::default(),
        painter: None,
        lang: None,
        document_url: &url,
        outline: config.effective_bookmarks().then(OutlineBuilder::default),
        pages: Vec::new(),
        failure: Rc::new(RefCell::new(None)),
    };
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
