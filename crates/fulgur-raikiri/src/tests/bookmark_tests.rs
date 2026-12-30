use super::*;

fn outline_children<'a>(
    pdf: &'a lopdf::Document,
    parent: &lopdf::Dictionary,
) -> Vec<&'a lopdf::Dictionary> {
    let mut result = Vec::new();
    let mut next = parent
        .get(b"First")
        .ok()
        .map(|object| object.as_reference().unwrap());
    while let Some(id) = next {
        let item = pdf.get_dictionary(id).unwrap();
        result.push(item);
        next = item
            .get(b"Next")
            .ok()
            .map(|object| object.as_reference().unwrap());
    }
    result
}

fn title(item: &lopdf::Dictionary) -> String {
    lopdf::decode_text_string(item.get(b"Title").unwrap()).unwrap()
}

fn outline_root(pdf: &lopdf::Document) -> &lopdf::Dictionary {
    pdf.get_dictionary(
        pdf.catalog()
            .unwrap()
            .get(b"Outlines")
            .unwrap()
            .as_reference()
            .unwrap(),
    )
    .unwrap()
}

fn outline_destination<'a>(
    pdf: &'a lopdf::Document,
    item: &lopdf::Dictionary,
) -> &'a Vec<lopdf::Object> {
    pdf.get_object(item.get(b"Dest").unwrap().as_reference().unwrap())
        .unwrap()
        .as_array()
        .unwrap()
}

const BOOK_CSS: &str = "<style>@page {size:300px 200px;margin:0} body {margin:0} h1,h2 {margin:0;height:20px;font-size:10px;line-height:10px}</style>";

#[test]
fn bookmark_default_heading_hierarchy() {
    let (_dir, path) = input(&format!(
        "{BOOK_CSS}<h1>A</h1><h2>B</h2><h1 style='break-before:page'>C</h1>"
    ));
    let bytes = render(&path, &Config::builder().bookmarks(true).build()).unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let root = outline_root(&pdf);
    let items = outline_children(&pdf, root);
    assert_eq!(
        items.iter().map(|item| title(item)).collect::<Vec<_>>(),
        ["A", "C"]
    );
    let child = outline_children(&pdf, items[0]);
    assert_eq!(child.len(), 1);
    assert_eq!(title(child[0]), "B");
    assert_eq!(count(items[0]), Some(1));
    let dest_a = outline_destination(&pdf, items[0]);
    let dest_b = outline_destination(&pdf, child[0]);
    let dest_c = outline_destination(&pdf, items[1]);
    assert_eq!(dest_a[0].as_reference().unwrap(), pdf.get_pages()[&1]);
    assert_eq!(dest_a[2].as_float().unwrap(), 0.0);
    assert_eq!(dest_a[3].as_float().unwrap(), 150.0);
    assert_eq!(dest_b[3].as_float().unwrap(), 135.0);
    assert_eq!(dest_c[0].as_reference().unwrap(), pdf.get_pages()[&2]);
    assert_eq!(dest_c[3].as_float().unwrap(), 150.0);
}

fn count(item: &lopdf::Dictionary) -> Option<i64> {
    item.get(b"Count").ok().map(|count| count.as_i64().unwrap())
}

#[test]
fn bookmark_state_controls_initial_outline_expansion() {
    let (_dir, path) = input(&format!(
        r#"{BOOK_CSS}<style>:root {{ --state: closed }} .c {{ bookmark-state: closed; bookmark-state: ajar }}</style>
        <h1>A</h1><h2>A1</h2><h3>A1a</h3><h2 style='bookmark-state:closed'>A2</h2>
        <h1 style='bookmark-state:CLOSED'>B</h1><h2>B1</h2><h3>B1a</h3>
        <h1 class=c>C</h1><h2>C1</h2>
        <h1 style='bookmark-state:var(--state)'>D</h1><h2>D1</h2>"#
    ));
    let bytes = render(&path, &Config::builder().bookmarks(true).build()).unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let root = outline_root(&pdf);
    let items = outline_children(&pdf, root);
    assert_eq!(
        items.iter().map(|item| title(item)).collect::<Vec<_>>(),
        ["A", "B", "C", "D"]
    );
    // Open items count their visible descendants; closed items negate the
    // count that reopening them would show (ISO 32000-2 §12.3.3).
    assert_eq!(
        items.iter().map(|item| count(item)).collect::<Vec<_>>(),
        [Some(3), Some(-2), Some(-1), Some(-1)]
    );
    assert_eq!(count(root), Some(7));
    let a = outline_children(&pdf, items[0]);
    assert_eq!(
        a.iter().map(|item| count(item)).collect::<Vec<_>>(),
        [Some(1), None]
    );
    let b = outline_children(&pdf, items[1]);
    assert_eq!(count(b[0]), Some(1));
}

#[test]
fn bookmark_labels_use_counters_and_named_strings() {
    let (_dir, path) = input(&format!(
        r#"{BOOK_CSS}<style>
        body {{ counter-reset: chapter }}
        h1 {{ counter-increment: chapter; string-set: part content(); bookmark-label: counter(chapter) ". " content() }}
        h2 {{ bookmark-label: string(part) " / " content() }}
        </style><h1>Intro</h1><h2>Scope</h2><h1>Usage</h1>"#
    ));
    let bytes = render(&path, &Config::builder().bookmarks(true).build()).unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let items = outline_children(&pdf, outline_root(&pdf));
    assert_eq!(
        items.iter().map(|item| title(item)).collect::<Vec<_>>(),
        ["1. Intro", "2. Usage"]
    );
    assert_eq!(title(outline_children(&pdf, items[0])[0]), "Intro / Scope");
}

#[test]
fn bookmark_author_level_label_and_none() {
    let (_dir, path) = input(&format!(
        r#"{BOOK_CSS}
        <h1 style='bookmark-label:"  Literal   label  "'>A</h1>
        <h2 data-label=' Attribute   label ' style='bookmark-level:1;bookmark-label:attr(data-label)'>B</h2>
        <h1 style='bookmark-label:content(text)'>Content   label</h1>
        <h1 style='bookmark-level:none'>None</h1>
        <h1 style='bookmark-level:0'>Zero</h1>
        <h1 style='bookmark-level:-1'>Negative</h1>
        <h1 style='bookmark-label:""'>Empty</h1>
        <h1 style='display:none'>Display hidden</h1>
        <section hidden><h1>Nested hidden</h1></section>
        <h1 style='visibility:hidden'>Invisible</h1>"#
    ));
    let bytes = render(&path, &Config::builder().bookmarks(true).build()).unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let items = outline_children(&pdf, outline_root(&pdf));
    assert_eq!(
        items.iter().map(|item| title(item)).collect::<Vec<_>>(),
        ["Literal label", "Attribute label", "Content label"]
    );
    assert!(items.iter().all(|item| !item.has(b"First")));
}

#[test]
fn bookmark_empty_box_uses_first_rendered_descendant() {
    let (_dir, path) = input(&format!(
        r#"{BOOK_CSS}<h1 id=heading style='position:relative;width:0;height:0;bookmark-label:"Boxless"'><div style='position:absolute;left:20px;top:40px;width:40px;height:10px'>Child</div></h1>"#
    ));
    let document = completed(&path);
    let page = document.page(0).unwrap();
    let dom = page.dom();
    let heading = find_id(dom, dom.root(), "heading").unwrap();
    assert!(!page.fragments().any(|fragment| fragment.node() == heading
        && fragment.kind() == FragmentKind::Box
        && fragment.rect().width > 0.0
        && fragment.rect().height > 0.0));
    let bytes = render(&path, &Config::builder().bookmarks(true).build()).unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let items = outline_children(&pdf, outline_root(&pdf));
    assert_eq!(items.len(), 1);
    assert_eq!(title(items[0]), "Boxless");
    let dest = outline_destination(&pdf, items[0]);
    assert_eq!(dest[2].as_float().unwrap(), 15.0);
    assert_eq!(dest[3].as_float().unwrap(), 120.0);
}

#[test]
fn bookmark_large_level_uses_existing_hierarchy_only() {
    let (_dir, path) = input(&format!(
        "{BOOK_CSS}<h1 style='bookmark-level:2147483647'>Deep</h1><h1>Top</h1>"
    ));
    let bytes = render(&path, &Config::builder().bookmarks(true).build()).unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let items = outline_children(&pdf, outline_root(&pdf));
    assert_eq!(
        items.iter().map(|item| title(item)).collect::<Vec<_>>(),
        ["Deep", "Top"]
    );
}

#[test]
fn bookmark_disabled_has_no_outline() {
    let (_dir, path) = input("<h1>Heading</h1>");
    let bytes = render(&path, &Config::default()).unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert!(!pdf.catalog().unwrap().has(b"Outlines"));
}

#[test]
fn bookmark_collection_is_discarded_on_abort_or_observer_error() {
    use raikiri_traits::{ConsumerPropertyEvent, ConsumerPropertyObserver};
    for fail_observer in [false, true] {
        let resources = RenderResources::new().stylesheet(bookmarks::heading_stylesheet());
        let document =
            parse_html_with_resources("<h1>A</h1><h2>B</h2>".as_bytes(), &resources).unwrap();
        let registrations = bookmarks::registrations();
        let mut collector = bookmarks::BookmarkCollector::default();
        let controller = AbortController::new();
        let mut events = 0;
        let status = {
            let mut observer = |event: ConsumerPropertyEvent| {
                collector.observe_event(event)?;
                events += 1;
                if fail_observer {
                    return Err(std::io::Error::other("observer failed"));
                }
                controller.abort();
                Ok(())
            };
            layout(
                &document,
                PageDefaults::default(),
                LayoutConfig::builder()
                    .signal(Some(controller.signal.clone()))
                    .build(),
                LayoutOptions::new()
                    .resources(&resources)
                    .consumer_properties(&registrations, &mut observer),
            )
        };
        assert!(events > 0);
        if !fail_observer {
            assert!(matches!(status, Ok(LayoutStatus::Aborted)));
        }
        let result = status
            .map_err(|error| Error::Layout(error.to_string()))
            .and_then(|status| {
                draw(
                    status,
                    &crate::images::Resources {
                        inner: resources,
                        cmyk_profile: None,
                        originals: &Default::default(),
                    },
                    &Config::builder().bookmarks(true).build(),
                    collector,
                    &url::Url::parse("file:///input.html").unwrap(),
                    Default::default(),
                    None,
                )
            });
        assert!(matches!(result, Err(Error::Layout(_))));
    }
}

#[test]
fn bookmark_with_layout_discards_already_aborted_result() {
    let (_dir, path) = input("<h1>A</h1>");
    let controller = AbortController::new();
    controller.abort();
    let config = Config::builder().bookmarks(true).build();
    let result = with_layout(
        Source::File(&path),
        &config,
        &Renderer::new(RenderOptions::default()).unwrap(),
        LayoutConfig::builder()
            .signal(Some(controller.signal.clone()))
            .build(),
        |status, resources, collector, document_url| {
            draw(
                status,
                resources,
                &config,
                collector,
                document_url,
                Default::default(),
                None,
            )
        },
    );
    assert!(matches!(result, Err(Error::Layout(_))));
}

#[test]
fn bookmark_bundle_defaults_yield_to_author_style() {
    let (_dir, path) = input(&format!(
        r#"{BOOK_CSS}<h1 style='bookmark-level:1;bookmark-label:"Author"'>A</h1><h1>B</h1>"#
    ));
    let mut bundle = fulgur_core::AssetBundle::new();
    bundle.add_css("h1 {bookmark-level:2;bookmark-label:'Bundle'}");
    let bytes = render_with_options(
        &path,
        &Config::builder().bookmarks(true).build(),
        &RenderOptions {
            assets: Some(&bundle),
            system_fonts: true,
            ..Default::default()
        },
    )
    .unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let items = outline_children(&pdf, outline_root(&pdf));
    assert_eq!(items.len(), 1);
    assert_eq!(title(items[0]), "Author");
    let children = outline_children(&pdf, items[0]);
    assert_eq!(children.len(), 1);
    assert_eq!(title(children[0]), "Bundle");
}

// A heading moved by a transform is bookmarked where it is drawn.
#[test]
fn bookmark_follows_a_transformed_heading() {
    let (_dir, path) = input(&format!(
        "{BOOK_CSS}<h1 style='transform:translate(10px,20px)'>A</h1>"
    ));
    let bytes = render(&path, &Config::builder().bookmarks(true).build()).unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let items = outline_children(&pdf, outline_root(&pdf));
    let dest = outline_destination(&pdf, items[0]);
    assert_eq!(dest[2].as_float().unwrap(), 7.5);
    assert_eq!(dest[3].as_float().unwrap(), 135.0);
}

// A transform on the root element moves the headings with the rest of the page.
#[test]
fn bookmark_follows_the_root_transform() {
    let (_dir, path) = input(&format!(
        "{BOOK_CSS}<style>html {{transform:translate(10px,20px)}}</style><h1>A</h1>"
    ));
    let bytes = render(&path, &Config::builder().bookmarks(true).build()).unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let items = outline_children(&pdf, outline_root(&pdf));
    let dest = outline_destination(&pdf, items[0]);
    assert_eq!(dest[2].as_float().unwrap(), 7.5);
    assert_eq!(dest[3].as_float().unwrap(), 135.0);
}

#[test]
fn bookmark_open_state_keeps_cross_reference_offsets_valid() {
    let (_dir, path) = input(&format!(
        "{BOOK_CSS}<h1>A</h1><h2>A1</h2><h3>A1a</h3><h2>A2</h2>\
         <h1 style='break-before:page'>B</h1><h2>B1</h2><p>text</p>"
    ));
    let bytes = render(&path, &Config::builder().bookmarks(true).build()).unwrap();

    let tail = &bytes[bytes.len() - 64..];
    let keyword = tail.windows(9).rposition(|w| w == b"startxref").unwrap();
    let table: usize = std::str::from_utf8(&tail[keyword + 9..])
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(!bytes[table..].starts_with(b"xref"));

    let document = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes.clone()),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(document.repair_diagnostics().is_empty());
    let mut checked = 0;
    let mut found_index = false;
    for (id, entry) in document.get_xref_table() {
        if let flpdf::XrefEntry::Uncompressed { offset } = entry {
            let header = format!("{} {} obj", id.number, id.generation);
            assert!(
                bytes[offset as usize..].starts_with(header.as_bytes()),
                "{header} is not at {offset}"
            );
            found_index |= offset as usize == table;
            checked += 1;
        }
    }
    assert!(found_index);
    assert!(checked > 10);

    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let root = outline_root(&pdf);
    assert_eq!(count(root), Some(6));
    let items = outline_children(&pdf, root);
    assert_eq!(
        items.iter().map(|item| count(item)).collect::<Vec<_>>(),
        [Some(3), Some(1)]
    );
}

#[test]
fn hidden_heading_text_stays_out_of_batch_and_streamed_outlines() {
    let (_dir, path) = input(&format!(
        "{BOOK_CSS}<h1>Part<span hidden>Secret</span> One</h1><section hidden><h2>Omitted</h2></section>"
    ));
    let config = Config::builder().bookmarks(true).tagged(true).build();
    for bytes in [
        render(&path, &config).unwrap(),
        render_streaming(&path, &config, &RenderOptions::default()).unwrap(),
    ] {
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        let items = outline_children(&pdf, outline_root(&pdf));
        assert_eq!(items.len(), 1);
        assert_eq!(title(items[0]), "Part One");
        assert!(!items[0].has(b"First"));
    }
}
