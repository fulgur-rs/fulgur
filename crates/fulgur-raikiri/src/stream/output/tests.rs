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
fn ordered_margins_skip_unpainted_pages_and_preserve_later_entries() {
    let entries = vec![(0, vec![]), (2, vec![]), (6, vec![])];
    let mut margins = entries.into_iter();
    assert!(take_margins(&mut margins, 1).is_none());
    assert_eq!(margins.as_slice()[0].0, 2);
    assert!(take_margins(&mut margins, 2).is_some());
    assert!(take_margins(&mut margins, 3).is_none());
    assert!(take_margins(&mut margins, 6).is_some());
    assert!(margins.as_slice().is_empty());
    assert!(take_margins(&mut margins, 9).is_none());
}

#[test]
fn incomplete_running_layouts_reject_the_document() {
    #[derive(Clone, Copy)]
    enum Missing {
        Layout,
        Box,
        Annotations,
    }

    struct Incomplete<'a>(Sink<'a, 'a, &'a mut dyn Write>, Missing);
    impl PageSink for Incomplete<'_> {
        type Output = Result<()>;
        fn page(
            &mut self,
            page: StreamPage<'_>,
            events: Vec<ConsumerPropertyEvent>,
        ) -> std::io::Result<()> {
            self.0.page(page, events)
        }

        fn finish(mut self, mut summary: StreamSummary) -> std::io::Result<Self::Output> {
            let first = summary
                .page_count_running_elements
                .first_mut()
                .expect("deferred running header");
            match self.1 {
                Missing::Layout => first.layout = summary.page_count_running_layouts.len(),
                Missing::Box => first.margin_box = usize::MAX,
                Missing::Annotations => {
                    assert!(self.0.pages.pending[0].links.take().is_some());
                }
            }
            self.0.finish(summary)
        }
    }

    let resources = crate::images::Resources {
        inner: RenderResources::new(),
        cmyk_profile: None,
        originals: &Default::default(),
    };
    let config = Config::builder().tagged(true).build();
    let url = url::Url::parse("file:///index.html").unwrap();
    for (missing, expected) in [
        (Missing::Layout, "missing running layout"),
        (Missing::Box, "missing margin box for running element"),
        (Missing::Annotations, "missing running annotations"),
    ] {
        let mut output = Vec::new();
        let delivery = Rc::default();
        let sink = Sink::new(
            &resources,
            &url,
            &config,
            Default::default(),
            None,
            &mut output as &mut dyn Write,
            Rc::clone(&delivery),
        )
        .unwrap();
        let renderer = crate::Renderer::new(Default::default()).unwrap();
        let sink = Incomplete(sink, missing);
        let error = drive(&resources, &config, &renderer, sink, delivery, |w| {
            w.write_all(
                b"<style>@page{size:300px 200px;margin:40px;
                @top-left{content:element(hdr)} @top-right{content:counter(pages)}}
                header{position:running(hdr)} p{break-after:page}</style>
                <header><a href='https://example.com/'>Home</a></header>",
            )?;
            for _ in 0..8 {
                w.write_all(b"<p>Body</p>")?;
            }
            // Deliver complete pages before the final count is known.
            w.write_all(b"<!--")?;
            w.write_all(&vec![b'x'; 70 * 1024])?;
            w.write_all(b"--><p>End</p>")?;
            Ok(())
        })
        .unwrap_err();
        assert!(output.windows(9).any(|w| w == b"endstream"));
        assert!(!output.windows(9).any(|w| w == b"startxref"));
        match (missing, error) {
            (Missing::Annotations, Error::PdfGeneration(message))
            | (Missing::Layout | Missing::Box, Error::Layout(message)) => {
                assert_eq!(message, expected)
            }
            (_, error) => panic!("unexpected error: {error}"),
        }
    }
}
