use super::*;

mod margins;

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
fn invalid_path_operands_reach_the_render_caller() {
    use raikiri_html::computed::CssColor;
    use yuba::{geom::PathBuilder, paint::FillRule};
    let mut builder = PathBuilder::new();
    builder.move_to(0., 0.);
    builder.line_to(1., -2_147_483_648.);
    builder.close();
    let path = builder.finish().unwrap();
    let rule = FillRule::NonZero;
    for ops in [
        vec![Op::FilledPath(path.clone().into(), rule, CssColor::BLACK)],
        vec![Op::FilledPath(
            path.clone().into(),
            rule,
            CssColor {
                a: 128,
                ..CssColor::BLACK
            },
        )],
        vec![Op::PathClip(path.into(), rule), Op::Pop],
    ] {
        let result = try_test_pages([((100., 100.), ops)]);
        assert!(matches!(result, Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::InvalidData));
    }
}
