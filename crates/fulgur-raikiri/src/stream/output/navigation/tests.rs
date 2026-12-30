use super::super::*;
use super::Area;

fn emit_link(html: &str, change: impl FnOnce(&mut PageLink)) -> Result<()> {
    let config = Config::builder().tagged(true).build();
    crate::with_layout(
        crate::Source::Html {
            html,
            base_dir: None,
        },
        &config,
        &crate::Renderer::new(Default::default())?,
        LayoutConfig::default(),
        |status, resources, _, url| {
            let layout = crate::completed(status)?;
            let page = layout.page(0).unwrap();
            let mut sink = Sink::new(
                resources,
                url,
                &config,
                Default::default(),
                None,
                Vec::new(),
                Default::default(),
            )?;
            // Keep the annotation but discard the painter and its structure tree.
            let mut painter = sink.painter(layout.base_url());
            painter.tags.native = sink.tags.take();
            let targets = LinkTargets {
                base_url: layout.base_url(),
                document_url: url,
            };
            let mut links = painter.page(&page, &[], &targets)?;
            assert_eq!(links.len(), 1);
            let mut link = links.pop().unwrap();
            assert!(link.tag.is_some() && !link.areas.is_empty());
            change(&mut link);
            let empty = link.areas.is_empty();
            sink.emit_page(&page, sink.painter(None), vec![link], None, None)?;
            if empty {
                assert!(sink.pages.pending.is_empty());
                assert!(sink.targets.0.is_empty());
                return Ok(());
            }
            let dests = sink
                .targets
                .resolve(&mut sink.doc, &sink.pages, layout.anchors())?;
            let info = sink.pages.get(0).unwrap();
            let pending = sink.pages.pending[0].links.take().unwrap();
            super::links(&mut sink.doc, &info, *pending, &Default::default(), &dests)
        },
    )
}

#[test]
fn external_link_requires_its_tree_at_page_delivery() {
    let result = emit_link("<a href='https://example.org'>Visit</a>", |_| {});
    assert!(
        matches!(result, Err(Error::PdfGeneration(msg)) if msg == "missing link structure tree")
    );
}

const LOCAL: &str = "<a href='#end'>Go</a><p id=end>End</p>";

#[test]
fn invisible_link_needs_neither_a_target_nor_a_tag() {
    emit_link(LOCAL, |link| link.areas.clear()).unwrap();
}

#[test]
fn internal_link_requires_its_structure_element_at_resolution() {
    assert!(
        matches!(emit_link(LOCAL, |_| {}), Err(Error::PdfGeneration(msg)) if msg == "missing internal link structure element")
    );
}

#[test]
fn invalid_link_bounds_propagate_at_resolution() {
    let result = emit_link(LOCAL, |link| {
        link.tag = None;
        link.areas = vec![Area::Rect(
            yuba::geom::Rect::from_xywh(1., 2., 0., 4.).unwrap(),
        )];
    });
    assert!(
        matches!(result, Err(Error::Io(ref err)) if err.kind() == std::io::ErrorKind::InvalidData),
        "{result:?}"
    );
}
