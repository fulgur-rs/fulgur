use super::*;

/// Enough input for the streaming layout to deliver pages before the end:
/// `pages` paragraphs, one per page, then a comment that pushes the input
/// past the first layout checkpoint, then one more paragraph.
pub(super) fn long_input(css: &str, pages: usize, body: impl Fn(usize) -> String) -> String {
    let mut html = format!("<html><head>{css}</head><body>");
    for index in 0..pages {
        html.push_str(&body(index));
    }
    html.push_str("<!--");
    html.push_str(&"x".repeat(70 * 1024));
    html.push_str("-->");
    html.push_str(&body(pages));
    html.push_str("</body></html>");
    html
}

const PAGE_CSS: &str = "<style>@page { size: 300px 200px; margin: 40px } \
    body { margin: 0 } p { margin: 0; break-after: page }</style>";

fn both(html: &str, config: &Config) -> (Vec<u8>, Vec<u8>) {
    let (_dir, path) = input(html);
    let batch = render(&path, config).expect("batch PDF");
    let streamed =
        render_streaming(&path, config, &RenderOptions::default()).expect("streamed PDF");
    (batch, streamed)
}

#[test]
fn page_transforms_are_scoped_for_later_content_streams() {
    let html = long_input(PAGE_CSS, 3, |n| format!("<p>Page {n}</p>"));
    let (batch, streamed) = both(&html, &Config::default());
    for bytes in [batch, streamed] {
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        assert_eq!(pdf.get_pages().len(), 4);
        for page in pdf.get_pages().into_values() {
            let mut depth = 0usize;
            for op in pdf.get_and_decode_page_content(page).unwrap().operations {
                match op.operator.as_str() {
                    "q" => depth += 1,
                    "Q" => depth = depth.checked_sub(1).expect("unmatched restore"),
                    "cm" => assert!(depth > 0, "unscoped transform on {page:?}"),
                    _ => {}
                }
            }
            assert_eq!(depth, 0);
        }
    }
}

// lopdf adds trailing spaces for some positioning adjustments in TJ.
// Keep every line break, leading space and internal space in comparisons.
fn page_text(pdf: &lopdf::Document, number: u32) -> String {
    pdf.extract_text(&[number])
        .unwrap()
        .lines()
        .map(|line| line.trim_end_matches(' '))
        .collect::<Vec<_>>()
        .join("\n")
}

fn compare_pages(batch: &[u8], streamed: &[u8]) {
    let pages = |bytes: &[u8]| {
        let pdf = lopdf::Document::load_mem(bytes).unwrap();
        pdf.get_pages()
            .into_iter()
            .map(|(number, id)| {
                let page = pdf.get_dictionary(id).unwrap();
                let bounds = page
                    .get(b"MediaBox")
                    .unwrap()
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_float().unwrap())
                    .collect::<Vec<_>>();
                let links = pdf
                    .get_page_annotations(id)
                    .unwrap()
                    .into_iter()
                    .map(|link| {
                        link.get(b"A")
                            .unwrap()
                            .as_dict()
                            .unwrap()
                            .get(b"URI")
                            .unwrap()
                            .as_str()
                            .unwrap()
                            .to_vec()
                    })
                    .collect::<Vec<_>>();
                (page_text(&pdf, number), bounds, links)
            })
            .collect::<Vec<_>>()
    };
    let expected = pages(batch);
    let actual = pages(streamed);
    assert_eq!(actual.len(), expected.len());
    for (left, right) in actual.iter().zip(expected) {
        assert_eq!(*left, right);
    }
}
/// The text of the form XObject that a merged page draws below its body.
pub(super) fn margin_text(pdf: &lopdf::Document, page_number: u32) -> String {
    let page_id = pdf.get_pages()[&page_number];
    let page = pdf.get_dictionary(page_id).unwrap();
    let resources = match page.get(b"Resources").unwrap() {
        lopdf::Object::Reference(id) => pdf.get_dictionary(*id).unwrap(),
        object => object.as_dict().unwrap(),
    };
    let form_id = resources
        .get(b"XObject")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"FulgurMarginBoxes")
        .unwrap()
        .as_reference()
        .unwrap();
    let form = pdf.get_object(form_id).unwrap().as_stream().unwrap();
    // Show the form as the page's own content so the text extractor reads it.
    let mut copy = pdf.clone();
    let content = copy.add_object(lopdf::Stream::new(
        lopdf::Dictionary::new(),
        form.decompressed_content().unwrap(),
    ));
    let copied = copy.get_dictionary_mut(page_id).unwrap();
    copied.set("Contents", lopdf::Object::Reference(content));
    copied.set("Resources", form.dict.get(b"Resources").unwrap().clone());
    copy.extract_text(&[page_number]).unwrap()
}

#[test]
fn streaming_a_short_document_matches_the_batch_pdf() {
    let html = format!("{PAGE_CSS}<p>one <a href='https://example.com/'>link</a></p><p>two</p>");
    let (batch, streamed) = both(&html, &Config::default());
    compare_pages(&batch, &streamed);
}

#[test]
fn pages_delivered_early_match_the_batch_pdf() {
    let html = long_input(PAGE_CSS, 4, |index| {
        format!("<p>page {index} <a href='https://example.com/{index}'>link</a></p>")
    });
    let (batch, streamed) = both(&html, &Config::default());
    compare_pages(&batch, &streamed);
}

#[test]
fn streamed_margin_uses_the_complete_named_string() {
    // The section spans a layout checkpoint. Its last paragraph contributes
    // to the running title on the first page, too.
    let css = "<style>@page { size:300px 200px; margin:40px;
        @top-center { content:string(topic); font-size:10px } }
        section { string-set:topic content(text) }
        p { margin:0; break-after:page }</style>";
    let html = long_input(css, 8, |index| match index {
        0 => "<section><p>A</p>".into(),
        8 => "<p>TAIL</p></section>".into(),
        _ => "<p>x</p>".into(),
    });
    let (batch, streamed) = both(&html, &Config::default());
    let pdf = lopdf::Document::load_mem(&streamed).unwrap();
    assert_eq!(pdf.get_pages().len(), 9);
    assert!(page_text(&pdf, 1).contains("TAIL"));
    compare_pages(&batch, &streamed);
}

#[test]
fn a_late_split_table_row_discards_tentative_pdf_pages() {
    let html = format!(
        "<!doctype html><style>@page{{size:300px 240px;margin:10px}}body{{margin:0}}table{{width:100%}}tr{{break-inside:avoid}}</style><!--{}--><table>{}<tr><td>{}</td></tr></table>",
        " ".repeat(54 * 1024),
        "<tr><td>short row</td></tr>".repeat(600),
        "long row ".repeat(500)
    );
    let (batch, streamed) = both(&html, &Config::default());
    compare_pages(&batch, &streamed);
}

#[test]
fn a_hidden_row_after_the_table_sample_leaves_no_text_or_link() {
    let row = "<tr><td>Visible row</td><td>Table content</td></tr>";
    let prefix = format!(
        "<!doctype html><style>table{{width:600px;table-layout:fixed;border-spacing:0}}td{{height:24px}}tr{{break-inside:avoid}}</style><table>{}",
        row.repeat(1400)
    );
    let suffix = "<tr><td>Last</td><td>End</td></tr></table>";
    let hidden = "<tr hidden><td>Omitted</td><td><a href='https://example.org'>Link</a></td></tr>";
    let config = Config::default();
    let (_dir, path) = input(&format!("{prefix}{suffix}"));
    let reference = render(&path, &config).unwrap();
    let (batch, streamed) = both(&format!("{prefix}{hidden}{suffix}"), &config);
    compare_pages(&reference, &batch);
    compare_pages(&reference, &streamed);
}

#[test]
fn uniform_table_streaming_preserves_every_row_and_replays_wrapped_cells() {
    let mut assets = fulgur_core::AssetBundle::new();
    assets
        .add_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/.fonts/NotoSans-Regular.ttf"),
        )
        .unwrap();
    let options = RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    };
    for (wrap, spacing) in [
        (false, "letter-spacing:1px"),
        (false, "word-spacing:2px"),
        (false, ""),
        (true, ""),
    ] {
        let mut html = String::from(
            "<!doctype html><style>body{font-family:'Noto Sans';font-size:10px}table{width:100%;border-collapse:collapse}td,th{border:1px solid;padding:2px}</style><table><thead><tr><th>Id</th><th>Item</th></tr></thead><tbody>",
        );
        html.insert_str(html.find("</style>").unwrap(), &format!("td{{{spacing}}}"));
        for i in 0..1800 {
            let extra = if wrap && i == 1600 {
                "long description ".repeat(16)
            } else {
                String::new()
            };
            html.push_str(&format!(
                "<tr><td>{i}</td><td>Item {i} {extra}end</td></tr>"
            ));
        }
        html.push_str("</tbody></table>");
        let (_dir, path) = input(&html);
        let expected = render_with_options(&path, &Default::default(), &options).unwrap();
        let before = crate::stream::COMPLETED_TABLE_SAMPLES.get();
        let actual = render_streaming(&path, &Default::default(), &options).unwrap();
        assert_eq!(
            crate::stream::COMPLETED_TABLE_SAMPLES.get() - before,
            usize::from(!wrap && spacing.is_empty()),
            "wrap={wrap}, spacing={spacing}"
        );
        compare_pages(&expected, &actual);
    }
}

#[test]
fn early_pages_show_the_real_page_count() {
    let css = "<style>@page { size: 300px 200px; margin: 40px; \
        @bottom-center { content: counter(page) ' of ' counter(pages) } } \
        body { margin: 0 } p { margin: 0; break-after: page }</style>";
    let html = long_input(css, 4, |index| format!("<p>page {index}</p>"));
    let (batch, streamed) = both(&html, &Config::default());
    let batch = lopdf::Document::load_mem(&batch).unwrap();
    let pdf = lopdf::Document::load_mem(&streamed).unwrap();
    let page_count = batch.get_pages().len();
    assert_eq!(pdf.get_pages().len(), page_count);
    let mut merged = 0;
    for number in 1..=page_count as u32 {
        let footer = format!("{number} of {page_count}");
        let body = pdf.extract_text(&[number]).unwrap();
        assert!(!body.contains("99999"), "{body:?}");
        if body.contains(&footer) {
            continue;
        }
        merged += 1;
        let text = margin_text(&pdf, number);
        assert_eq!(
            text.split_whitespace().collect::<Vec<_>>().join(" "),
            footer
        );
    }
    assert!(merged > 0, "some pages were delivered early");
    let npages = format!("<xmpTPg:NPages>{page_count}</xmpTPg:NPages>");
    assert!(
        streamed
            .windows(npages.len())
            .any(|window| window == npages.as_bytes()),
        "the metadata counts the merged pages only"
    );
}

/// The pages that the link annotations of page `number` go to.
fn destinations(pdf: &lopdf::Document, number: u32) -> Vec<lopdf::ObjectId> {
    let page = pdf.get_dictionary(pdf.get_pages()[&number]).unwrap();
    let Ok(annotations) = page.get(b"Annots") else {
        return Vec::new();
    };
    pdf.dereference(annotations)
        .unwrap()
        .1
        .as_array()
        .unwrap()
        .iter()
        .map(|annotation| {
            let annotation = pdf
                .get_dictionary(annotation.as_reference().unwrap())
                .unwrap();
            let action = annotation.get(b"A").unwrap().as_dict().unwrap();
            let destination = pdf
                .get_object(action.get(b"D").unwrap().as_reference().unwrap())
                .unwrap()
                .as_array()
                .unwrap();
            destination[0].as_reference().unwrap()
        })
        .collect()
}

#[test]
fn links_to_later_anchors_resolve_on_early_pages() {
    let html = long_input(PAGE_CSS, 4, |index| match index {
        0 => "<p><a href='#end'>to the end</a></p>".to_owned(),
        4 => "<p id=end><a href='#start'>back</a></p>".to_owned(),
        _ => format!(
            "<p id={}>page {index}</p>",
            if index == 1 { "start" } else { "x" }
        ),
    });
    let (batch, streamed) = both(&html, &Config::default());
    let batch = lopdf::Document::load_mem(&batch).unwrap();
    let pdf = lopdf::Document::load_mem(&streamed).unwrap();
    let pages = pdf.get_pages();
    assert_eq!(pages.len(), batch.get_pages().len());
    let last = pages.len() as u32;
    assert_eq!(destinations(&pdf, 1), [pages[&last]]);
    assert_eq!(destinations(&pdf, last), [pages[&2]]);
    // The batch PDF links the same pages.
    let batch_pages = batch.get_pages();
    assert_eq!(destinations(&batch, 1), [batch_pages[&last]]);
}

/// The destination points (x, y in pt) of the link annotations of page `number`.
fn destination_points(pdf: &lopdf::Document, number: u32) -> Vec<(f32, f32)> {
    let page = pdf.get_dictionary(pdf.get_pages()[&number]).unwrap();
    let Ok(annotations) = page.get(b"Annots") else {
        return Vec::new();
    };
    pdf.dereference(annotations)
        .unwrap()
        .1
        .as_array()
        .unwrap()
        .iter()
        .map(|annotation| {
            let annotation = pdf
                .get_dictionary(annotation.as_reference().unwrap())
                .unwrap();
            let action = annotation.get(b"A").unwrap().as_dict().unwrap();
            let destination = pdf
                .get_object(action.get(b"D").unwrap().as_reference().unwrap())
                .unwrap()
                .as_array()
                .unwrap();
            (
                destination[2].as_float().unwrap(),
                destination[3].as_float().unwrap(),
            )
        })
        .collect()
}

// spec: https://www.w3.org/TR/css-transforms-1/#transform-rendering
// A link to an anchor on a page delivered later goes to where the transformed
// root draws that anchor, like the same link in a batch PDF.
#[test]
fn early_links_follow_the_root_transform_of_their_destination_page() {
    let link_to_end = |index: usize| match index {
        0 => "<p><a href='#end'>to the end</a></p>".to_owned(),
        4 => "<p id=end>the end</p>".to_owned(),
        _ => format!("<p>page {index}</p>"),
    };
    let plain = long_input(PAGE_CSS, 4, link_to_end);
    let moved = long_input(
        &format!("{PAGE_CSS}<style>html {{ transform: translate(10px, 20px) }}</style>"),
        4,
        link_to_end,
    );
    let (_, plain) = both(&plain, &Config::default());
    let (batch, streamed) = both(&moved, &Config::default());
    let point = |bytes: &[u8]| {
        let points = destination_points(&lopdf::Document::load_mem(bytes).unwrap(), 1);
        assert_eq!(points.len(), 1);
        points[0]
    };
    let (plain, batch, streamed) = (point(&plain), point(&batch), point(&streamed));
    // The layout that resumes after delivered pages can differ in the last bits.
    assert!(
        (batch.0 - streamed.0).abs() < 1e-3 && (batch.1 - streamed.1).abs() < 1e-3,
        "{batch:?} != {streamed:?}"
    );
    // 10px right and 20px down, in pt on the y-up PDF page.
    assert_eq!((batch.0 - plain.0, batch.1 - plain.1), (7.5, -15.0));
}

#[test]
fn streamed_bookmarks_index_only_pages_with_headings() {
    let config = Config::builder().bookmarks(true).build();
    let html = "<style>@page{size:240px 200px;margin:10px}section{break-before:page}</style><p>Start</p><section><h1>One</h1></section><section>Body</section><section><h2>Two</h2></section><section>End</section>";
    let before = crate::bookmarks::indexed_pages();
    let bytes = via_writer(html, &config, Default::default());
    let indexed = crate::bookmarks::indexed_pages() - before;
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(pdf.get_pages().len(), 5);
    let entries = outline_entries(&pdf);
    assert_eq!(
        entries
            .iter()
            .map(|e| (e.1.as_str(), e.2))
            .collect::<Vec<_>>(),
        [("One", 2), ("Two", 4)]
    );
    assert_eq!(indexed, 2);
}

#[test]
fn streamed_bookmarks_match_the_batch_outline() {
    let html = long_input(PAGE_CSS, 4, |index| {
        format!(
            "<h{} style='break-after: page'>Heading {index}</h{0}>",
            1 + index % 2
        )
    });
    let config = Config::builder().bookmarks(true).build();
    let (batch, streamed) = both(&html, &config);
    let batch = lopdf::Document::load_mem(&batch).unwrap();
    let streamed = lopdf::Document::load_mem(&streamed).unwrap();
    assert_eq!(batch.get_pages().len(), streamed.get_pages().len());
    let batch = outline_entries(&batch);
    let streamed = outline_entries(&streamed);
    assert_eq!(batch.len(), 5);
    assert_eq!(batch.len(), streamed.len());
    // A layout that resumes after delivered pages computes the same
    // positions in another order, so they can differ in the last bits.
    for (batch, streamed) in batch.iter().zip(&streamed) {
        assert_eq!(
            (batch.0, &batch.1, batch.2),
            (streamed.0, &streamed.1, streamed.2)
        );
        assert!(
            (batch.3.0 - streamed.3.0).abs() < 1e-3 && (batch.3.1 - streamed.3.1).abs() < 1e-3,
            "{batch:?} != {streamed:?}"
        );
    }
}

/// The outline entries in order: depth, title, page number and position.
fn outline_entries(pdf: &lopdf::Document) -> Vec<(usize, String, u32, (f32, f32))> {
    let pages: std::collections::HashMap<_, _> = pdf
        .get_pages()
        .into_iter()
        .map(|(number, id)| (id, number))
        .collect();
    let root = pdf
        .catalog()
        .unwrap()
        .get(b"Outlines")
        .unwrap()
        .as_reference()
        .unwrap();
    let mut entries = Vec::new();
    let mut stack = vec![(0, pdf.get_dictionary(root).unwrap().get(b"First").ok())];
    while let Some((depth, next)) = stack.pop() {
        let Some(id) = next else {
            continue;
        };
        let item = pdf.get_dictionary(id.as_reference().unwrap()).unwrap();
        let dest = pdf
            .get_object(item.get(b"Dest").unwrap().as_reference().unwrap())
            .unwrap()
            .as_array()
            .unwrap();
        entries.push((
            depth,
            lopdf::decode_text_string(item.get(b"Title").unwrap()).unwrap(),
            pages[&dest[0].as_reference().unwrap()],
            (dest[2].as_float().unwrap(), dest[3].as_float().unwrap()),
        ));
        stack.push((depth, item.get(b"Next").ok()));
        stack.push((depth + 1, item.get(b"First").ok()));
    }
    entries
}

#[test]
fn streaming_reports_a_missing_input() {
    let dir = tempfile::tempdir().unwrap();
    let result = render_streaming(
        &dir.path().join("missing.html"),
        &Config::default(),
        &RenderOptions::default(),
    );
    assert!(result.is_err());
}

#[test]
fn streaming_rejects_pdf_ua() {
    let (_dir, path) = input("<p>Body</p>");
    let config = Config::builder().pdf_ua(true).build();
    let error = render_streaming(&path, &config, &RenderOptions::default())
        .expect_err("PDF/UA needs the whole document");
    assert!(error.to_string().contains("streaming"), "{error}");
}

#[test]
fn streamed_titles_only_include_text_from_their_own_section() {
    // Only the second section is still open at the layout checkpoint.
    let css = "<style>@page { size: 300px 200px; margin: 40px; \
        @top-center { content: string(topic); font-size: 10px } } \
        section { string-set: topic content(text) } \
        p { margin: 0; break-after: page }</style>";
    let html = long_input(css, 8, |index| match index {
        0 => "<section><p>First</p>".into(),
        4 => "</section><section><p>Second</p>".into(),
        8 => "<p>TAIL</p></section>".into(),
        _ => "<p>x</p>".into(),
    });
    let (batch, streamed) = both(&html, &Config::default());
    for bytes in [batch, streamed] {
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        assert_eq!(pdf.get_pages().len(), 9);
        for page in 1..=9 {
            let title = if page <= 4 {
                "Firstxxx"
            } else {
                "SecondxxxTAIL"
            };
            let text = pdf.extract_text(&[page]).unwrap();
            assert!(
                text.lines().any(|line| line.trim() == title),
                "page {page}: {text:?}"
            );
        }
    }
}

#[test]
fn paginates_alternating_page_sizes_across_a_stream_checkpoint() {
    let css = "<style>@page { size: 400px 240px; margin: 0 } \
        @page :left { size: 320px 200px } body { margin: 0 } \
        section { height: 220px; overflow: clip } \
        section + section { break-before: page }</style>";
    let html = long_input(css, 5, |i| format!("<section>Card{i}</section>"));
    let (batch, streamed) = both(&html, &Config::default());
    // The first card fits. Each subsequent card starts on a shorter left
    // page and continues for 20px on the facing right page.
    let labels = [
        "Card0", "Card1", "", "Card2", "", "Card3", "", "Card4", "", "Card5", "",
    ];
    let right = (300.0, 180.0);
    let left = (240.0, 150.0);
    for bytes in [batch, streamed] {
        let sizes = pdf_page_sizes(&bytes);
        assert_eq!(sizes.len(), labels.len());
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        for (i, label) in labels.into_iter().enumerate() {
            let page = i as u32 + 1;
            assert_eq!(
                sizes[i],
                if i % 2 == 0 { right } else { left },
                "page {page}"
            );
            let text = pdf.extract_text(&[page]).unwrap();
            assert_eq!(text.trim(), label, "page {page}");
        }
    }
}

#[test]
fn links_in_running_elements_to_later_anchors_resolve_on_early_pages() {
    let css = "<style>@page { size: 300px 200px; margin: 40px; \
        @top-center { content: element(hdr) } } \
        body { margin: 0 } p { margin: 0; break-after: page } \
        .hdr { position: running(hdr) } \
        .hdr a { display: block; width: 20px; height: 10px }</style>";
    let html = long_input(css, 3, |index| match index {
        0 => "<div class=hdr><a href='#end'></a></div><p>page 0</p>".to_owned(),
        3 => "<p id=end>end</p>".to_owned(),
        _ => format!("<p>page {index}</p>"),
    });
    let (_dir, path) = input(&html);
    let streamed = render_streaming(&path, &Config::default(), &RenderOptions::default())
        .expect("streamed PDF");
    let pdf = lopdf::Document::load_mem(&streamed).unwrap();
    let pages = pdf.get_pages();
    let last = pages[&(pages.len() as u32)];
    assert_eq!(destinations(&pdf, 1), [last]);
}

#[test]
fn streaming_reports_layout_errors() {
    let deep = "<div>".repeat(300);
    let filler = format!("<!--{}-->", "x".repeat(70 * 1024));
    // Too deep from the start, and too deep only after a checkpoint has
    // passed, so that a later chunk fails while being fed.
    for html in [deep.clone(), format!("{filler}{deep}{filler}{filler}")] {
        let (_dir, path) = input(&html);
        let batch = render(&path, &Config::default()).expect_err("too deep for the batch layout");
        let streamed = render_streaming(&path, &Config::default(), &RenderOptions::default())
            .expect_err("too deep for the streaming layout");
        assert_eq!(streamed.to_string(), batch.to_string());
    }
}

/// The `/Rotate` of each page of `pdf`, 0 when the entry is missing.
fn rotations(pdf: &[u8]) -> Vec<i64> {
    let pdf = lopdf::Document::load_mem(pdf).unwrap();
    pdf.get_pages()
        .values()
        .map(|&page| {
            pdf.get_dictionary(page)
                .unwrap()
                .get(b"Rotate")
                .map_or(0, |value| value.as_i64().unwrap())
        })
        .collect()
}

#[test]
fn page_orientation_rotates_batch_and_streamed_pages() {
    // CSS Paged Media 3 §3.5: the layout stays upright and the viewer turns
    // the page. The streamed pages also get their deferred margin boxes
    // merged in, which must keep the rotation.
    let css = "<style>@page { size: 300px 200px; margin: 40px; \
        @bottom-center { content: counter(page) ' of ' counter(pages) } } \
        @page :first { page-orientation: rotate-left } \
        @page turned { page-orientation: rotate-right } \
        @page upright { page-orientation: upright } \
        body { margin: 0 } p { margin: 0; break-after: page } \
        .turned { page: turned } .upright { page: upright }</style>";
    let html = long_input(css, 4, |index| match index {
        1 => "<p class=turned>page 1</p>".to_owned(),
        2 => "<p class=upright>page 2</p>".to_owned(),
        _ => format!("<p>page {index}</p>"),
    });
    let (batch, streamed) = both(&html, &Config::default());
    assert_eq!(rotations(&batch), [270, 90, 0, 0, 0]);
    assert_eq!(rotations(&streamed), [270, 90, 0, 0, 0]);
}

#[test]
fn a_root_without_a_box_prints_blank_pages_without_margin_boxes() {
    // A root with `display: none` generates no boxes, and browsers print
    // such a document as blank paper: no canvas and no margin boxes, even
    // one that waits for the page count.
    let css = "<style>@page { size: 300px 200px; margin: 40px; \
        background: rgb(0, 0, 255); \
        @top-center { content: 'head'; background: rgb(255, 0, 0) } \
        @bottom-center { content: counter(page) ' of ' counter(pages) } }</style>";
    let html = format!(
        "<html style=\"display: none; background: rgb(0, 128, 0)\"><head>{css}</head>\
         <body><p>body</p></body></html>"
    );
    let (batch, streamed) = both(&html, &Config::default());
    for bytes in [batch, streamed] {
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        assert_eq!(pdf.get_pages().len(), 1);
        let operations = page_operations(&pdf, 1);
        assert!(fill_colors(&operations).is_empty(), "{operations:?}");
        assert_eq!(pdf.extract_text(&[1]).unwrap().trim(), "");
        // The page has no deferred margin boxes to merge in either.
        let forms = pdf.objects.values().filter(|object| {
            object.as_stream().is_ok_and(|stream| {
                stream
                    .dict
                    .get(b"Subtype")
                    .is_ok_and(|subtype| subtype.as_name().is_ok_and(|name| name == b"Form"))
            })
        });
        assert_eq!(forms.count(), 0);
    }
}

#[test]
fn validated_fixed_ranges_preserve_every_row_and_replay_wrapped_cells() {
    let mut assets = fulgur_core::AssetBundle::new();
    assets
        .add_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/.fonts/NotoSans-Regular.ttf"),
        )
        .unwrap();
    let options = RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    };
    for wrap in [false, true] {
        let mut html = String::from(
            "<!doctype html><style>body{font-family:'Noto Sans';font-size:10px}table{width:600px;table-layout:fixed;border-spacing:0}td{height:20px}tr{break-inside:avoid}</style><table><thead><tr><th>Id</th><th>Item</th></tr></thead><tbody>",
        );
        for i in 0..1800 {
            let extra = if wrap && i == 1600 {
                "long description ".repeat(16)
            } else {
                String::new()
            };
            html.push_str(&format!(
                "<tr><td>{i}</td><td>Item {i} {extra}end</td></tr>"
            ));
        }
        html.push_str("</tbody></table>");
        let (_dir, path) = input(&html);
        let expected = render_with_options(&path, &Default::default(), &options).unwrap();

        // Joined shaping splits "Item 1 end" before the digit.
        let direct = crate::stream::DIRECT_TABLES.get();
        let before = crate::stream::COMPLETED_TABLE_SAMPLES.get();
        let actual = render_streaming(&path, &Default::default(), &options).unwrap();
        assert_eq!(crate::stream::DIRECT_TABLES.get(), direct);
        if !wrap {
            assert!(crate::stream::COMPLETED_TABLE_SAMPLES.get() > before);
        }

        compare_pages(&expected, &actual);
    }
}

#[test]
fn fixed_table_reuses_single_lines_across_script_changes() {
    let mut assets = fulgur_core::AssetBundle::new();
    assets
        .add_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/.fonts/NotoSansJP-Regular.otf"),
        )
        .unwrap();
    let options = RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    };
    let mut html = String::from(
        "<!doctype html><meta charset=utf-8><style>body{font-family:'Noto Sans JP';font-size:10px}table{width:600px;table-layout:fixed;border-spacing:0}td{height:20px}tr{break-inside:avoid}</style><table><thead><tr><th>Id</th><th>Item</th></tr></thead><tbody>",
    );
    for i in 0..1500 {
        let label = match i % 3 {
            0 => "かなカナ",
            1 => "商品番号",
            _ => "iiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiii",
        };
        html.push_str(&format!("<tr><td>{i}</td><td>{label} {i}</td></tr>"));
    }
    html.push_str("</tbody></table>");
    let (_dir, path) = input(&html);
    let expected = render_with_options(&path, &Default::default(), &options).unwrap();
    let before = crate::stream::COMPLETED_TABLE_SAMPLES.get();
    let actual = render_streaming(&path, &Default::default(), &options).unwrap();
    assert!(crate::stream::COMPLETED_TABLE_SAMPLES.get() > before);
    compare_pages(&expected, &actual);
}

#[test]
fn fixed_table_validates_wrapping_and_replays_a_late_change() {
    let mut assets = fulgur_core::AssetBundle::new();
    assets
        .add_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/.fonts/NotoSansJP-Regular.otf"),
        )
        .unwrap();
    let options = RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    };
    let html = String::from(
        "<!doctype html><meta charset=utf-8><style>body{font-family:'Noto Sans JP';font-size:10px}table{width:600px;table-layout:fixed;border-spacing:0}td{height:30px}tr{break-inside:avoid}</style><table><thead><tr><th>Id</th><th>Item</th></tr></thead><tbody>",
    );
    // Unseen wide letters fool the advance estimate. The actual shape must
    // reject the range even after earlier pages have been painted.
    for (replacement, expected_ranges) in [
        (None, 1),
        (Some("short".to_string()), 2),
        (Some("WWWWWWWWWW ".repeat(8)), 0),
    ] {
        let mut html = html.clone();
        for i in 0..1500 {
            let label = if let Some(label) = replacement.as_ref().filter(|_| i == 1201) {
                label.clone()
            } else if i % 2 == 0 {
                "item description ".repeat(5)
            } else {
                "日本語の商品説明を折り返します。".repeat(3)
            };
            let label = label.trim_end();
            html.push_str(&format!("<tr><td>{i}</td><td>{label} {i}</td></tr>"));
        }
        html.push_str("</tbody></table>");
        check_fixed_table(&html, &options, expected_ranges);
    }
}

fn check_fixed_table(html: &str, options: &RenderOptions<'_>, expected_ranges: usize) {
    let (_dir, path) = input(html);
    let expected = render_with_options(&path, &Default::default(), options).unwrap();
    let before = crate::stream::COMPLETED_TABLE_SAMPLES.get();
    let actual = render_streaming(&path, &Default::default(), options).unwrap();
    assert_eq!(
        crate::stream::COMPLETED_TABLE_SAMPLES.get() - before,
        expected_ranges
    );
    compare_pages(&expected, &actual);
}

#[test]
fn direct_pagination_accepts_a_late_swap_of_repeated_row_heights() {
    let mut assets = fulgur_core::AssetBundle::new();
    assets
        .add_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/.fonts/NotoSansJP-Regular.otf"),
        )
        .unwrap();
    let options = RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    };
    for mismatch in [false, true] {
        let mut html = String::from(
            "<!doctype html><meta charset=utf-8><style>body{font-family:'Noto Sans JP';font-size:10px}table{width:600px;table-layout:fixed;border-spacing:0}tr{break-inside:avoid}</style><table><thead><tr><th>Id</th><th>Item</th></tr></thead><tbody>",
        );
        for i in 0..1200 {
            // Swap adjacent heights so the total number of lines stays the same.
            let row = if mismatch && (990..=991).contains(&i) {
                1981 - i
            } else {
                i
            };
            let label = "日本語の商品説明を折り返します。".repeat(1 + 2 * (row % 3));
            html.push_str(&format!("<tr><td>{i}</td><td>{label}{i}</td></tr>"));
        }
        html.push_str("</tbody></table>");
        if mismatch {
            let direct = crate::stream::DIRECT_TABLES.get();
            check_fixed_table(&html, &options, 1);
            assert_eq!(crate::stream::DIRECT_TABLES.get(), direct + 1);
        } else {
            rayon::ThreadPoolBuilder::new()
                .num_threads(1)
                .build()
                .unwrap()
                .install(|| check_fixed_table(&html, &options, 1));
        }
    }
}

#[test]
fn variable_fixed_rows_preserve_page_text_and_decline_unsupported_geometry() {
    let mut assets = fulgur_core::AssetBundle::new();
    assets
        .add_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/.fonts/NotoSansJP-Regular.otf"),
        )
        .unwrap();
    let options = RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    };
    for (css, root, late, expected) in [
        ("", "", None, 1),
        ("th{color:transparent}", "", None, 1),
        ("", "<html lang=zh-CN>", None, 0),
        ("td{background:red}", "", None, 0),
        ("td{border:1px solid}", "", None, 0),
        // The sample has one- and three-line cells. An unseen taller cell
        // should only trigger replay when it cannot fit a fresh page.
        ("", "", Some(10), 1),
        ("td{height:32px;padding:3px 2px 5px}", "", Some(10), 1),
        ("", "", Some(120), 0),
    ] {
        let mut html = format!(
            "<!doctype html>{root}<meta charset=utf-8><style>body{{font-family:'Noto Sans JP';font-size:10px}}table{{width:600px;table-layout:fixed;border-spacing:0}}tr{{break-inside:avoid}}{css}</style><table><thead><tr><th>Id</th><th>Item</th><th>Qty</th></tr></thead><tbody>"
        );
        for i in 0..1200 {
            let repeat = if let Some(extra) = late
                && i == 1137
            {
                extra
            } else if i % 43 < 22 {
                1
            } else {
                3
            };
            let label = "日本語の商品説明を折り返します。".repeat(repeat);
            html.push_str(&format!(
                "<tr><td>{i}</td><td>{label}{i}</td><td>1</td></tr>"
            ));
        }
        html.push_str("</tbody></table>");
        if late == Some(10) && css.is_empty() {
            rayon::ThreadPoolBuilder::new()
                .num_threads(1)
                .build()
                .unwrap()
                .install(|| check_fixed_table(&html, &options, expected));
        } else {
            check_fixed_table(&html, &options, expected);
        }
    }
}

#[test]
fn serialization_survives_rotation_and_streamed_margin_boxes() {
    use crate::PdfVersion;
    let css = "<style>@page { page-orientation: rotate-right;
        @bottom-center { content: counter(pages) } }
        p { break-after: page }</style>";
    let html = long_input(css, 4, |index| format!("<p>page {index}</p>"));
    let (_dir, path) = input(&html);
    for compress_content_streams in [false, true] {
        let renderer = Renderer::new(RenderOptions::default())
            .unwrap()
            .with_pdf_settings(PdfSettings {
                version: PdfVersion::V1_4,
                compress_content_streams,
                ..Default::default()
            });
        let config = Config::default();
        for (streaming, bytes) in [
            (false, renderer.render(&path, &config)),
            (true, renderer.render_streaming(&path, &config)),
        ] {
            let bytes = bytes.unwrap();
            assert!(bytes.starts_with(b"%PDF-1.4"), "{:?}", &bytes[..8]);
            let pdf = lopdf::Document::load_mem(&bytes).unwrap();
            let page = pdf.get_pages()[&1];
            assert!(pdf.get_dictionary(page).unwrap().has(b"Rotate"));
            let mut contents = pdf.get_page_contents(page);
            assert_eq!(contents.len(), 1);
            if streaming {
                let resources = pdf.get_dictionary(page).unwrap().get(b"Resources").unwrap();
                let forms = pdf
                    .dereference(resources)
                    .unwrap()
                    .1
                    .as_dict()
                    .unwrap()
                    .get(b"XObject")
                    .unwrap()
                    .as_dict()
                    .unwrap();
                contents.push(
                    forms
                        .get(b"FulgurMarginBoxes")
                        .unwrap()
                        .as_reference()
                        .unwrap(),
                );
            }
            for id in contents {
                let stream = pdf.get_object(id).unwrap().as_stream().unwrap();
                assert_eq!(stream.dict.has(b"Filter"), compress_content_streams);
            }
        }
    }
}

#[test]
fn ascii_output_supports_rotation_and_deferred_margins() {
    let renderer = Renderer::new(RenderOptions::default())
        .unwrap()
        .with_pdf_settings(PdfSettings {
            ascii_compatible: true,
            xmp_metadata: false,
            ..Default::default()
        });
    let config = Config::default();
    let (_dir, path) = input("<p>Hello</p>");
    assert!(renderer.render(&path, &config).unwrap().is_ascii());
    assert!(
        renderer
            .render_streaming(&path, &config)
            .unwrap()
            .is_ascii()
    );

    let (_dir, rotated) =
        input("<style>@page { page-orientation: rotate-right }</style><p>Hello</p>");
    let css = "<style>@page { @bottom-center { content: counter(pages) } }
        p { break-after: page }</style>";
    let html = long_input(css, 4, |index| format!("<p>page {index}</p>"));
    let (_dir, deferred) = input(&html);
    let bytes = renderer.render_streaming(&rotated, &config).unwrap();
    assert!(bytes.is_ascii());
    assert_eq!(rotations(&bytes), [90]);
    let bytes = renderer.render_streaming(&deferred, &config).unwrap();
    assert!(bytes.is_ascii());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(margin_text(&pdf, 1).trim(), "5");
    let batch = renderer.render(&rotated, &config).unwrap();
    assert!(batch.is_ascii());
    assert_eq!(rotations(&batch), [90]);
}

#[test]
fn writer_streams_before_end_of_input() {
    assert_page_before_input_eof(false, false);
}
#[test]
fn tagged_writer_streams_before_end_of_input() {
    assert_page_before_input_eof(true, false);
}
#[test]
fn ascii_streams_before_end_of_input() {
    assert_page_before_input_eof(false, true);
    assert_page_before_input_eof(true, true);
}
#[test]
fn icc_streams_before_end_of_input() {
    check_early_page(false, false, true);
    check_early_page(true, true, true);
}

#[test]
fn icc_streaming_shares_profiles_across_images_and_pages() {
    let html = long_input(PAGE_CSS, 4, |index| {
        format!(
            "<p style='color:blue;background:linear-gradient(red,blue)'>row {index}<img src='dot.png'></p>"
        )
    });
    let (dir, path) = input(&html);
    std::fs::write(dir.path().join("dot.png"), super::assets_tests::dot_png()).unwrap();
    let renderer = Renderer::new(RenderOptions::default())
        .unwrap()
        .with_pdf_settings(PdfSettings {
            no_device_cs: true,
            ..Default::default()
        });
    let bytes = renderer
        .render_streaming(&path, &Config::default())
        .unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(pdf.get_pages().len(), 5);
    let raw = String::from_utf8_lossy(&bytes);
    assert_eq!(raw.matches("/DefaultRGB [/ICCBased ").count(), 5);
    assert_eq!(raw.matches("/DefaultGray [/ICCBased ").count(), 5);
    assert_eq!(raw.matches("acsp").count(), 2);
    assert!(raw.contains("/Subtype /Image"));
    assert!(raw.contains("/ShadingType 2"));
    assert!(!raw.contains("/DeviceRGB"));
}

fn assert_page_before_input_eof(tagged: bool, ascii: bool) {
    check_early_page(tagged, ascii, false);
}
fn check_early_page(tagged: bool, ascii: bool, managed: bool) {
    check_early_settings(
        tagged,
        PdfSettings {
            ascii_compatible: ascii,
            no_device_cs: managed,
            ..Default::default()
        },
    );
}

#[test]
fn native_pdf_settings_deliver_complete_page_content_before_eof() {
    for version in [
        PdfVersion::V1_4,
        PdfVersion::V1_5,
        PdfVersion::V1_6,
        PdfVersion::V1_7,
        PdfVersion::V2_0,
    ] {
        for flags in 0..64 {
            check_early_settings(
                flags & 1 != 0,
                PdfSettings {
                    version,
                    ascii_compatible: flags & 2 != 0,
                    no_device_cs: flags & 4 != 0,
                    compress_content_streams: flags & 8 != 0,
                    xmp_metadata: flags & 16 != 0,
                    compress_fonts: flags & 32 != 0,
                    ..Default::default()
                },
            );
        }
    }
}

fn check_early_settings(tagged: bool, settings: PdfSettings) {
    check_early_input(tagged, settings, false, false);
}

#[test]
fn running_count_body_arrives_before_end_of_input() {
    for tagged in [false, true] {
        check_early_input(tagged, PdfSettings::default(), true, false);
    }
}

#[test]
fn generated_input_flush_delivers_pages_between_automatic_checkpoints() {
    check_early_input(true, PdfSettings::default(), false, true);
}

fn check_early_input(tagged: bool, settings: PdfSettings, running: bool, flush: bool) {
    use std::io::Read;
    let (mut reader, mut pipe) = std::io::pipe().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let consumer = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut buf = [0; 8192];
        let mut ready = false;
        loop {
            let n = reader.read(&mut buf).unwrap();
            if n == 0 {
                return bytes;
            }
            bytes.extend_from_slice(&buf[..n]);
            if !ready
                && bytes.windows(9).any(|s| s == b"endstream")
                && bytes.windows(11).any(|s| s == b"/Type /Page")
            {
                ready = true;
                tx.send(bytes.len()).unwrap();
            }
        }
    });
    let renderer = Renderer::new(RenderOptions::default())
        .unwrap()
        .with_pdf_settings(settings);
    let css = format!(
        "{PAGE_CSS}<style>@page{{@bottom-center{{content:counter(pages)}}}}p{{background:linear-gradient(red,blue);border:2px dashed blue;box-shadow:1px 2px 3px gray}}</style>"
    );
    let mut arrived = 0;
    let mut html = long_input(&css, 8, |i| format!("<p>page {i}</p>"));
    if flush {
        // The automatic 1 KiB checkpoint sees only a comment.
        html.insert_str(0, &format!("<!--{}-->", "x".repeat(1024)));
    }
    if running {
        html = html.replace(
            "</head><body>",
            concat!(
                "<style>@page{@top-center{content:element(h)}} header{position:running(h)} ",
                "header a{display:block;width:30px;height:10px;background:red}</style>",
                "</head><body><header><a href='https://example.org/deferred' ",
                "aria-label='Later'></a></header>"
            ),
        );
    }
    renderer
        .render_generated_streaming_to(
            None,
            &Config::builder().tagged(tagged).build(),
            &mut pipe,
            |input| {
                let pause = if flush { 2048 } else { 1024 };
                input.write_all(&html.as_bytes()[..pause])?;
                if flush {
                    input.flush()?;
                }
                arrived = rx
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .expect("page body before EOF");
                input.write_all(&html.as_bytes()[pause..])?;
                Ok(())
            },
        )
        .unwrap();
    drop(pipe);
    let data = consumer.join().unwrap();
    let (major, minor) = settings.version.numbers();
    assert!(data.starts_with(format!("%PDF-{major}.{minor}").as_bytes()));
    if settings.ascii_compatible {
        assert!(data.is_ascii());
    }
    if settings.no_device_cs {
        let raw = String::from_utf8_lossy(&data);
        assert!(raw.contains("/DefaultRGB [/ICCBased "));
        assert!(raw.contains("/DefaultGray [/ICCBased "));
    }
    let pdf = lopdf::Document::load_mem(&data).unwrap();
    assert_eq!(
        matches!(
            pdf.reference_table.cross_reference_type,
            lopdf::xref::XrefType::CrossReferenceStream
        ),
        settings.compress_content_streams && settings.version >= PdfVersion::V1_5,
        "{settings:?}",
    );
    assert_eq!(pdf.get_pages().len(), 9);
    assert_eq!(pdf.catalog().unwrap().has(b"StructTreeRoot"), tagged);
    if tagged {
        let roles = pdf
            .objects
            .values()
            .filter_map(|o| o.as_dict().ok())
            .filter(|d| d.get(b"S").and_then(lopdf::Object::as_name).ok() == Some(b"P"))
            .count();
        assert_eq!(roles, 9);
        for id in pdf.get_pages().values() {
            let content = pdf.get_page_content(*id);
            let ops = String::from_utf8_lossy(&content);
            assert!(
                ops.contains("/MCID 0") && ops.contains("/Artifact"),
                "{ops}"
            );
        }
    }
    assert!(pdf.extract_text(&[1]).unwrap().contains("page 0"));
    if running {
        let early = &data[..arrived];
        let uri = b"https://example.org/deferred";
        assert!(!early.windows(uri.len()).any(|s| s == uri));
        assert_eq!(
            pdf.get_page_annotations(pdf.get_pages()[&1]).unwrap().len(),
            1
        );
    }
    let ids = pdf.get_page_contents(pdf.get_pages()[&1]);
    assert_streams_arrived(&pdf, ids, &data[..arrived]);
    assert_eq!(margin_text(&pdf, 1).trim(), "9");
}

fn assert_streams_arrived(pdf: &lopdf::Document, ids: Vec<lopdf::ObjectId>, prefix: &[u8]) {
    assert!(!ids.is_empty());
    for id in ids {
        let Some(lopdf::xref::XrefEntry::Normal { offset, .. }) = pdf.reference_table.get(id.0)
        else {
            panic!("missing stream offset")
        };
        let stream = pdf.get_object(id).unwrap().as_stream().unwrap();
        assert!(!stream.content.is_empty());
        let prefix = prefix
            .get(*offset as usize..)
            .expect("content starts before EOF");
        assert!(
            prefix
                .windows(stream.content.len())
                .any(|bytes| bytes == stream.content),
            "incomplete first page content"
        );
    }
}

#[test]
fn writer_stream_stops_on_disconnect() {
    use std::io::{self, Write};
    struct Disconnect;
    impl Write for Disconnect {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.starts_with(b"%PDF") {
                Ok(buf.len())
            } else {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let html = long_input(PAGE_CSS, 8, |i| format!("<p>page {i}</p>"));
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    let mut reached_end = false;
    let result = renderer.render_generated_streaming_to(
        None,
        &Config::default(),
        &mut Disconnect,
        |input| {
            input.write_all(&html.as_bytes()[..65536])?;
            input.flush()?;
            reached_end = true;
            Ok(())
        },
    );
    assert!(!reached_end);
    assert!(result.unwrap_err().to_string().contains("broken pipe"));
}

#[test]
fn writer_stream_does_not_duplicate_tentative_rows() {
    let html = format!(
        "<!doctype html><style>@page{{size:300px 240px;margin:10px}}body{{margin:0}}table{{width:100%}}tr{{break-inside:avoid}}</style><!--{}--><table>{}<tr><td>{}</td></tr></table>",
        " ".repeat(54 * 1024),
        "<tr><td>short row</td></tr>".repeat(600),
        "long row ".repeat(500)
    );
    let (_dir, path) = input(&html);
    let mut bytes = Vec::new();
    Renderer::new(RenderOptions::default())
        .unwrap()
        .render_streaming_to(&path, &Config::default(), &mut bytes)
        .unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let text = pdf
        .extract_text(&pdf.get_pages().keys().copied().collect::<Vec<_>>())
        .unwrap();
    assert_eq!(text.matches("short").count(), 600);
    assert_eq!(text.matches("long").count(), 500);
}

fn via_writer(html: &str, config: &Config, settings: PdfSettings) -> Vec<u8> {
    let (_dir, path) = input(html);
    let mut bytes = Vec::new();
    Renderer::new(RenderOptions::default())
        .unwrap()
        .with_pdf_settings(settings)
        .render_streaming_to(&path, config, &mut bytes)
        .unwrap();
    bytes
}

#[test]
fn pending_link_storage_preserves_mixed_regions()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    use crate::PdfVersion::{V1_4, V1_7};
    let html = r#"<style>
        @page { size: 400px 400px; margin: 0 }
        body { margin: 0; font-size: 12px }
        a { display: block; width: 100px; margin: 20px }
        .turned { transform: rotate(15deg) }
        </style>
        <a href='#end'>plain</a>
        <a href='#missing'>absent</a>
        <a href='https://example.org'>web</a>
        <a class=turned href='#end'>rotated</a>
        <p><a style='display:inline;margin:0' href='#end'>one<br>two</a></p>
        <p id=end style='break-before:page'>target</p>"#;
    for (version, quads) in [(V1_4, false), (V1_7, true)] {
        let bytes = via_writer(
            html,
            &Config::builder().tagged(true).build(),
            PdfSettings {
                version,
                ..Default::default()
            },
        );
        let mut doc = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let pages = flpdf::PageDocumentHelper::new(&mut doc).get_all_pages()?;
        assert_eq!(pages.len(), 2);
        let refs = pages[0]
            .try_get_key(b"/Annots")?
            .try_get_array_as_vector()?;
        assert_eq!(refs.len(), if quads { 4 } else { 5 });
        let tree = doc
            .root_handle()?
            .try_get_key(b"/StructTreeRoot")?
            .try_get_key(b"/ParentTree")?;
        let mut parents = flpdf::NumberTree::new_with_options(tree, false);
        for (i, link) in refs.iter().enumerate() {
            let key = link.try_get_key(b"/StructParent")?.try_get_int_value()?;
            let owner = parents.find_object(&mut doc, key)?.expect("link parent");
            assert_eq!(owner.try_get_key(b"/S")?.try_get_name()?, b"/Link");
            let action = link.try_get_key(b"/A")?;
            if i == 1 {
                assert_eq!(action.try_get_key(b"/S")?.try_get_name()?, b"/URI");
            } else {
                let dest = action.try_get_key(b"/D")?.try_get_array_as_vector()?;
                assert_eq!(dest[0].object_ref(), Some(pages[1].object_ref().unwrap()));
            }
            let coords = link.try_get_key(b"/QuadPoints")?;
            let points = if coords.is_null() {
                None
            } else {
                Some(coords.try_get_array_as_vector()?.len())
            };
            assert_eq!(
                points,
                match (quads, i) {
                    (true, 2) => Some(8),
                    (true, 3) => Some(16),
                    _ => None,
                }
            );
        }
        assert!(!doc.any_warnings());
    }
    Ok(())
}

#[test]
fn writer_stream_navigation() {
    check_writer_navigation("");
}

#[test]
fn writer_stream_navigation_with_inline_svg() {
    check_writer_navigation(SVG_MARK);
}

fn check_writer_navigation(mark: &str) {
    let css = "<title>Report</title><style>@page {size:300px 200px;margin:40px;page-orientation:rotate-right;@bottom-center {content: counter(page) ' of ' counter(pages)}} body,h1,h2,p{margin:0} p{break-after:page}</style>";
    let html = long_input(css, 4, |i| match i {
        0 => "<h1>Start</h1><p><a href='#end'>read</a> <a href='#missing'>missing</a></p>".into(),
        4 => "<h2 id='end'>Later</h2><p>done</p>".into(),
        _ => format!("<p>page {i}</p>"),
    });
    let config = Config::builder().bookmarks(true).build();
    let html = html.replace("missing</a>", &format!("missing</a>{mark}"));
    let bytes = via_writer(&html, &config, Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let pages = pdf.get_pages();
    assert_eq!(pages.len(), 5);
    let page = pdf.get_dictionary(pages[&1]).unwrap();
    assert_eq!(page.get(b"Rotate").unwrap().as_i64().unwrap(), 90);
    let annots = pdf
        .dereference(page.get(b"Annots").unwrap())
        .unwrap()
        .1
        .as_array()
        .unwrap();
    assert_eq!(annots.len(), 1);
    let annotation = pdf.dereference(&annots[0]).unwrap().1.as_dict().unwrap();
    assert_eq!(
        annotation.get(b"P").unwrap().as_reference().unwrap(),
        pages[&1]
    );
    let action = annotation.get(b"A").unwrap().as_dict().unwrap();
    let dest = pdf
        .dereference(action.get(b"D").unwrap())
        .unwrap()
        .1
        .as_array()
        .unwrap();
    assert_eq!(dest[0].as_reference().unwrap(), pages[&5]);
    assert_eq!(dest[1].as_name().unwrap(), b"XYZ");
    assert_eq!(dest[2].as_float().unwrap(), 30.0);
    assert_eq!(dest[3].as_float().unwrap(), 120.0);
    assert_eq!(
        margin_text(&pdf, 1).split_whitespace().collect::<String>(),
        "1of5"
    );
    let items = outline_entries(&pdf);
    assert_eq!(items.len(), 2);
    assert_eq!((items[1].0, items[1].2), (1, 5));
    assert!(String::from_utf8_lossy(&bytes).contains("<xmpTPg:NPages>5</xmpTPg:NPages>"));
}

#[test]
fn writer_stream_complex_graphics() {
    let html = r#"<style>@page{size:300px 200px;margin:10px} div{background:linear-gradient(red,blue);opacity:0.6;border:1px solid black}</style><div>layer<svg width="20" height="20"><circle cx="10" cy="10" r="8"/></svg></div>"#;
    let bytes = via_writer(html, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(pdf.get_pages().len(), 1);
    assert!(
        pdf.objects
            .values()
            .any(|obj| obj.as_dict().is_ok_and(|d| d.has(b"ShadingType")))
    );
}

#[test]
fn writer_stream_settings() {
    use crate::PdfVersion;
    for compress in [true, false] {
        let settings = PdfSettings {
            version: PdfVersion::V1_4,
            compress_content_streams: compress,
            ..Default::default()
        };
        let bytes = via_writer("<p>letters</p>", &Config::default(), settings);
        assert!(bytes.starts_with(b"%PDF-1.4"));
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        for id in pdf.get_page_contents(pdf.get_pages()[&1]) {
            assert_eq!(
                pdf.get_object(id)
                    .unwrap()
                    .as_stream()
                    .unwrap()
                    .dict
                    .has(b"Filter"),
                compress
            );
        }
    }
    let settings = PdfSettings {
        ascii_compatible: true,
        xmp_metadata: false,
        ..Default::default()
    };
    let bytes = via_writer("<p>Hello</p>", &Config::default(), settings);
    assert!(bytes.is_ascii());
}

struct Capture<'a>(&'a std::cell::RefCell<Vec<u8>>);
impl std::io::Write for Capture<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn writer_stream_japanese() {
    japanese_stream_with_font(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/.fonts/NotoSansJP-Regular.otf"),
    );
}

#[test]
#[ignore = "requires the Noto Sans CJK collection"]
fn writer_stream_japanese_collection() {
    let path = std::env::var_os("YUBA_CJK_FONT")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into());
    japanese_stream_with_font(&path);
}

fn japanese_stream_with_font(path: &Path) {
    let mut bundle = fulgur_core::AssetBundle::new();
    bundle.add_font_file(path).unwrap();
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&bundle),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap();
    // The last two characters are unknown when page one reaches the writer.
    let html = long_input(PAGE_CSS, 8, |i| {
        if i == 8 {
            "<p>語末</p>".into()
        } else {
            "<p>日本</p>".into()
        }
    });
    let out = std::cell::RefCell::new(Vec::new());
    let mut arrived = 0;
    renderer
        .render_generated_streaming_to(None, &Default::default(), &mut Capture(&out), |input| {
            let (prefix, tail) = html.as_bytes().split_at(65536);
            input.write_all(prefix)?;
            input.flush()?;
            arrived = out.borrow().len();
            input.write_all(tail)?;
            Ok(())
        })
        .unwrap();
    let bytes = out.into_inner();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let ids = pdf.get_page_contents(pdf.get_pages()[&1]);
    assert_streams_arrived(&pdf, ids, &bytes[..arrived]);
    assert_eq!(pdf.extract_text(&[1]).unwrap().trim(), "日本");
    assert_eq!(pdf.extract_text(&[9]).unwrap().trim(), "語末");
    assert_eq!(bytes.windows(10).filter(|w| *w == b"/FontFile3").count(), 1);
}

#[test]
fn writer_stream_xmp_instance_identifies_output() {
    fn instance(html: &str) -> String {
        let bytes = via_writer(html, &Config::default(), Default::default());
        let xml = String::from_utf8_lossy(&bytes);
        xml.split_once("<xmpMM:InstanceID>")
            .unwrap()
            .1
            .split_once("</xmpMM:InstanceID>")
            .unwrap()
            .0
            .to_owned()
    }
    assert_ne!(instance("<p>alpha</p>"), instance("<p>bravo</p>"));
}

#[test]
fn writer_stream_margin_image_uses_document_base() {
    let html = long_input(
        "<base href='assets/'><style>@page{size:300px 200px;margin:40px;@bottom-center{content:counter(pages);background-image:url(dot.png);background-repeat:no-repeat}}p{break-after:page}</style>",
        3,
        |_| "<p>row</p>".into(),
    );
    let (dir, path) = input(&html);
    std::fs::create_dir(dir.path().join("assets")).unwrap();
    std::fs::write(
        dir.path().join("assets/dot.png"),
        super::assets_tests::dot_png(),
    )
    .unwrap();
    let mut bytes = Vec::new();
    Renderer::new(RenderOptions::default())
        .unwrap()
        .render_streaming_to(&path, &Config::default(), &mut bytes)
        .unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert!(
        pdf.objects
            .values()
            .any(|obj| obj.as_stream().is_ok_and(|s| s
                .dict
                .get(b"Subtype")
                .and_then(lopdf::Object::as_name)
                .is_ok_and(|v| v == b"Image")))
    );
}

#[test]
#[ignore = "requires pdftoppm"]
fn writer_stream_matches_rendered_pixels() {
    // A second SVG after the masked one catches leaked clip and opacity state.
    let html = long_input(
        r#"<style>@page{size:400px 230px;margin:24px;@bottom-center{content:counter(pages);background:green}}div{background:linear-gradient(to right,red,blue);opacity:.7;border:2px dotted black}p{break-after:page;margin:0}</style>"#,
        1,
        |i| {
            if i == 0 {
                r#"<section style="background:teal url(dot.png) repeat 0 0/24px 17px;border-radius:9px;border:4px solid navy">Prefix<img src="dot.png" style="width:30px;height:16px;border-radius:5px"></section><div>Text<img src="dot.png"><svg width="50" height="50"><defs><mask id="mask"><rect width="20" height="20" fill="white"/></mask></defs><circle cx="12" cy="15" r="10" fill="green" mask="url(#mask)"/></svg></div><p>next</p>"#.replace("</svg>", &format!("</svg>{SVG_MARK}"))
            } else {
                "<p style='background:#0080ff url(dot.png) repeat 3px 1px/20px 20px;border:6px double #bf3010;border-radius:12px;padding:12px'><span style='opacity:.6;background:rgba(255,0,0,.5)'>Second page</span><img style='width:55px;height:42px;border-radius:15px' src='dot.png'></p>".into()
            }
        },
    );
    let (dir, path) = input(&html);
    std::fs::write(dir.path().join("dot.png"), super::assets_tests::dot_png()).unwrap();
    let opts = RenderOptions::default();
    let config = Config::default();
    let baseline = render_with_options(&path, &config, &opts).unwrap();
    let mut bytes = Vec::new();
    let renderer = Renderer::new(opts).unwrap();
    renderer
        .render_streaming_to(&path, &config, &mut bytes)
        .unwrap();
    // The final page used to fall back in full just to paint the footer.
    // Render its native body separately to detect any leaked margin state.
    let control_path = dir.path().join("body.html");
    std::fs::write(
        &control_path,
        html.replace(
            "@bottom-center{content:counter(pages);background:green}",
            "",
        ),
    )
    .unwrap();
    let mut control = Vec::new();
    renderer
        .render_streaming_to(&control_path, &config, &mut control)
        .unwrap();
    for (name, data) in [("baseline", baseline), ("writer", bytes), ("body", control)] {
        std::fs::write(dir.path().join("out.pdf"), data).unwrap();
        assert!(
            std::process::Command::new("pdftoppm")
                .current_dir(dir.path())
                .args(["-r", "96", "out.pdf", name])
                .status()
                .unwrap()
                .success()
        );
    }
    for page in 1..=2 {
        let read = |name| std::fs::read(dir.path().join(format!("{name}-{page}.ppm"))).unwrap();
        let a = read("baseline");
        let b = read("writer");
        assert_eq!(a.len(), b.len());
        if page == 1 {
            assert!(a == b);
            continue;
        }
        let control = read("body");
        let footer = a.len() - 400 * 24 * 3;
        assert!(a[footer..] == b[footer..], "page counter and background");
        assert!(control[..footer] == b[..footer], "margin changed the body");
        // Poppler samples a glyph at a different subpixel position and
        // rounds the corner of the double border differently. Bound both
        // the peak channel error and the total area of changed pixels.
        let differences = a[..footer]
            .iter()
            .zip(&b[..footer])
            .map(|(x, y)| x.abs_diff(*y));
        assert!(differences.clone().max().unwrap() <= 20);
        assert!(differences.filter(|&d| d != 0).count() <= 100);
    }
}

#[test]
fn writer_stream_preserves_plain_page_count() {
    let html = long_input(PAGE_CSS, 3, |i| format!("<p>plain {i}</p>"));
    let bytes = via_writer(&html, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(pdf.get_pages().len(), 4);
}

// The two circles have equal radii but distinct centers.
const EQUAL_RADIUS: &str = "<svg width='4' height='4'><defs><radialGradient id='probe' fx='100%' fr='50%' spreadMethod='repeat'><stop stop-color='red'/><stop offset='1' stop-color='blue'/></radialGradient></defs><rect width='4' height='4' fill='url(#probe)'/></svg>";
const DECREASING_RADIUS: &str = "<svg width='4' height='4'><defs><radialGradient id='probe' fx='100%' fr='75%' spreadMethod='repeat'><stop stop-color='red'/><stop offset='1' stop-color='blue'/></radialGradient></defs><rect width='4' height='4' fill='url(#probe)'/></svg>";
const SVG_MARK: &str = "<svg width='4' height='4'><rect width='4' height='4' fill='red'/></svg>";
const COINCIDENT: &str = "<svg width='4' height='4'><defs><radialGradient id='probe' fx='50%' fr='50%' spreadMethod='repeat'><stop stop-color='red'/><stop offset='1' stop-color='blue'/></radialGradient></defs><rect width='4' height='4' fill='url(#probe)'/></svg>";

#[test]
fn ascii_svg_preserves_filters_on_deferred_margins() {
    let html = long_input(
        "<style>@page{size:300px 200px;margin:40px;@bottom-center{content:counter(pages)}}p{margin:0;break-after:page}</style>",
        4,
        |i| format!("<p>page {i}{SVG_MARK}</p>"),
    );
    let bytes = via_writer(
        &html,
        &Config::default(),
        PdfSettings {
            ascii_compatible: true,
            ..Default::default()
        },
    );
    assert!(bytes.is_ascii());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(pdf.get_pages().len(), 5);
    assert_eq!(margin_text(&pdf, 1).trim(), "5");
    assert!(pdf.extract_text(&[1]).unwrap().contains("page 0"));
}

#[test]
fn writer_stream_late_graphics_keep_text_prefix() {
    let html = "<style>@page{size:400px 300px;margin:20px}div{opacity:.5;background:linear-gradient(red,blue);border:2px dotted black}</style><p>before</p><div>inside{SVG_MARK}</div><p>after</p>".replace("{SVG_MARK}", SVG_MARK);
    let bytes = via_writer(&html, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let text = pdf.extract_text(&[1]).unwrap();
    for word in ["before", "after"] {
        assert_eq!(text.matches(word).count(), 1, "{text}");
    }
}

// lopdf adds a space after every TJ array, even halfway through a word.
// Check every character here and exercise word boundaries with Poppler below.
fn check_sample_strings(pdf: &lopdf::Document) {
    let text = pdf.extract_text(&[1]).unwrap();
    assert_eq!(
        text.split_whitespace().collect::<String>(),
        format!("{}tail", "sample".repeat(400))
    );
}

fn sample_html(color: &str) -> String {
    format!(
        "<style>@page{{size:900px 1400px;margin:10px}}p{{font-size:10px;margin:0;color:{color}}}</style><p>{} tail</p>",
        "sample ".repeat(400)
    )
}

#[test]
#[ignore = "requires pdftotext"]
fn writer_stream_segmented_word_boundaries() {
    for color in ["black", "rgba(0,0,255,.4)"] {
        let html = sample_html(color);
        let bytes = via_writer(&html, &Config::default(), Default::default());
        let (dir, _) = input(&html);
        let path = dir.path().join("segments.pdf");
        std::fs::write(&path, bytes).unwrap();
        let out = std::process::Command::new("pdftotext")
            .arg("-raw")
            .arg(path)
            .arg("-")
            .output()
            .unwrap();
        assert!(out.status.success());
        let text = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            text.split_whitespace().collect::<Vec<_>>().join(" "),
            format!("{}tail", "sample ".repeat(400))
        );
    }
}

#[test]
fn writer_stream_segments_large_text_pages() {
    let html = sample_html("black");
    let bytes = via_writer(&html, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let pages = pdf.get_pages();
    assert_eq!(pages.len(), 1);
    assert!(pdf.get_page_contents(pages[&1]).len() >= 2);
    check_sample_strings(&pdf);
}

#[test]
fn writer_stream_paints_rounded_double_borders() {
    let html = "<style>@page{size:400px 300px;margin:20px}div{background:#0080ff;border:6px double #bf3010;border-radius:12px;padding:12px}</style><div>solid</div>";
    let bytes = via_writer(html, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let content = pdf.get_page_content(pdf.get_pages()[&1]);
    let ops = lopdf::content::Content::decode(&content)
        .unwrap()
        .operations;
    assert_eq!(ops.iter().filter(|op| op.operator == "f*").count(), 2);
    assert!(ops.iter().any(|op| op.operator == "c"));
    assert!(pdf.extract_text(&[1]).unwrap().contains("solid"));
}

#[test]
fn writer_stream_reuses_clipped_rasters() {
    let html = long_input(
        "<style>@page{size:300px 200px;margin:10px}p{break-after:page}img{width:60px;height:60px;border-radius:12px}</style>",
        2,
        |_| "<p><img src='dot.png'></p>".into(),
    );
    let (dir, path) = input(&html);
    std::fs::write(dir.path().join("dot.png"), super::assets_tests::dot_png()).unwrap();
    let mut bytes = Vec::new();
    Renderer::new(RenderOptions::default())
        .unwrap()
        .render_streaming_to(&path, &Config::default(), &mut bytes)
        .unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(pdf.get_pages().len(), 3);
    let images = pdf
        .objects
        .values()
        .filter_map(|obj| obj.as_stream().ok())
        .filter(|s| {
            s.dict
                .get(b"Subtype")
                .and_then(lopdf::Object::as_name)
                .is_ok_and(|v| v == b"Image")
                && s.dict
                    .get(b"ColorSpace")
                    .and_then(lopdf::Object::as_name)
                    .is_ok_and(|v| v == b"DeviceRGB")
        })
        .count();
    assert_eq!(images, 1);
    for page in pdf.get_pages().into_values() {
        let content = pdf.get_page_content(page);
        let ops = lopdf::content::Content::decode(&content)
            .unwrap()
            .operations;
        assert!(ops.iter().any(|op| op.operator == "Do"));
        assert!(ops.iter().any(|op| op.operator == "W"));
        assert!(ops.iter().any(|op| op.operator == "c"));
    }
}

#[test]
fn writer_stream_paints_raster_grid() {
    let (dir, path) = input(
        "<style>@page{size:300px 200px;margin:0}body{margin:0}div{width:80px;height:60px;background:url(dot.png) repeat 0 0/20px 20px;border-radius:8px}</style><div></div>",
    );
    std::fs::write(dir.path().join("dot.png"), super::assets_tests::dot_png()).unwrap();
    let mut bytes = Vec::new();
    Renderer::new(RenderOptions::default())
        .unwrap()
        .render_streaming_to(&path, &Config::default(), &mut bytes)
        .unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let content = pdf.get_page_content(pdf.get_pages()[&1]);
    let ops = lopdf::content::Content::decode(&content)
        .unwrap()
        .operations;
    assert_eq!(ops.iter().filter(|op| op.operator == "Do").count(), 12);
    assert!(ops.iter().any(|op| op.operator == "c"));
}

#[test]
fn writer_stream_encodes_large_raster_grids_once() {
    let (dir, path) = input(
        "<style>@page{size:300px 200px;margin:0}body{margin:0}div{width:160px;height:120px;background:url(dot.png) repeat 0 0/4px 4px}</style><div></div>",
    );
    std::fs::write(dir.path().join("dot.png"), super::assets_tests::dot_png()).unwrap();
    let mut bytes = Vec::new();
    Renderer::new(RenderOptions::default())
        .unwrap()
        .render_streaming_to(&path, &Config::default(), &mut bytes)
        .unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let page = pdf.get_pages()[&1];
    assert_eq!(pdf.get_page_contents(page).len(), 1);
    let patterns: Vec<_> = pdf
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| {
            s.dict
                .get(b"PatternType")
                .and_then(lopdf::Object::as_i64)
                .ok()
                == Some(1)
        })
        .collect();
    assert_eq!(patterns.len(), 1);
    let tile = patterns[0]
        .decompressed_content()
        .unwrap_or_else(|_| patterns[0].content.clone());
    assert_eq!(
        lopdf::content::Content::decode(&tile)
            .unwrap()
            .operations
            .iter()
            .filter(|o| o.operator == "Do")
            .count(),
        1
    );
    let content = pdf.get_page_content(page);
    let ops = lopdf::content::Content::decode(&content)
        .unwrap()
        .operations;
    assert_eq!(ops.iter().filter(|op| op.operator == "Do").count(), 0);
    assert_eq!(
        ops.iter().filter(|op| op.operator == "q").count(),
        ops.iter().filter(|op| op.operator == "Q").count()
    );
}

#[test]
fn writer_stream_nested_opacity_uses_groups() {
    let html = "<style>@page{size:300px 200px;margin:10px}section{background:red;opacity:.5;transform:translateX(12px)}div{opacity:.6;background:blue;height:30px}</style><section><div>inner</div></section><p>outside</p>";
    let bytes = via_writer(html, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(pdf.get_pages().len(), 1);
    let groups = pdf
        .objects
        .values()
        .filter_map(|obj| obj.as_stream().ok())
        .filter(|s| s.dict.has(b"Group"))
        .count();
    assert_eq!(groups, 2);
    assert!(pdf.extract_text(&[1]).unwrap().contains("outside"));
}

// Ten full-contrast ramps exceed the fan budget.
const LONG_SWEEP: &str = "<style>@page{size:640px 640px;margin:0}body{margin:0}div{width:640px;height:640px;background:conic-gradient(black,white,black,white,black,white,black,white,black,white,black)}</style><div></div>";

#[test]
fn writer_stream_long_opaque_sweep_uses_masked_mesh() {
    let bytes = via_writer(LONG_SWEEP, &Config::default(), Default::default());
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/ShadingType 6"));
    assert!(text.contains("/S /Alpha"));
    assert!(!text.contains("/Subtype /Image"));
}

#[test]
#[ignore = "requires pdftoppm, qpdf and Ghostscript"]
fn writer_stream_long_opaque_sweep_pixels() {
    let (full, streamed, pdf) = shading_rasters(LONG_SWEEP, 640, 640);
    assert!(full == streamed);
    for pixels in [streamed, gs_raster(&pdf, 640, 640)] {
        // Check each authored stop, allowing for pixel-center rounding.
        for i in 0..10 {
            let angle = std::f32::consts::TAU * i as f32 / 10.;
            let x = (320. + 260. * angle.sin()) as usize;
            let y = (320. - 260. * angle.cos()) as usize;
            let rgb = &pixels[(640 * y + x) * 3..][..3];
            let expected = if i % 2 == 0 { 0 } else { 255 };
            assert!(
                rgb.iter().all(|c| c.abs_diff(expected) < 20),
                "stop {i}: {rgb:?}"
            );
        }
    }
}

#[test]
fn writer_stream_native_gradient_shapes() {
    let html = SHADINGS.replace("40deg,red,blue,red", "40deg,red,rgba(0,0,255,.5),red");
    let bytes = via_writer(&html, &Config::default(), Default::default());
    let text = String::from_utf8_lossy(&bytes);
    for token in [
        "/ShadingType 2",
        "/ShadingType 3",
        "/ShadingType 6",
        "/S /Luminosity",
        "/ca 0.7",
    ] {
        assert!(text.contains(token), "{token}");
    }
}

const SHADINGS: &str = r#"<style>@page{size:400px 400px;margin:0}body{margin:0}div{height:60px;border-radius:10px}#a{background:linear-gradient(to right,red,green,blue);opacity:.7}#b{background:radial-gradient(ellipse,red,blue)}#c{background:conic-gradient(from 40deg,red,blue,red)}#d{background:linear-gradient(transparent,green)}</style><div id="a"></div><div id="b"></div><div id="c"></div><div id="d"></div>"#;

// Adding structure and streaming the layout must leave the pixels unchanged.
fn tagged_rasters(html: &str, width: usize, height: usize) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let (dir, path) = input(html);
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    let plain = renderer.render(&path, &Config::default()).unwrap();
    let mut tagged = Vec::new();
    renderer
        .render_streaming_to(&path, &Config::builder().tagged(true).build(), &mut tagged)
        .unwrap();
    let pdf = lopdf::Document::load_mem(&tagged).unwrap();
    assert!(pdf.catalog().unwrap().has(b"StructTreeRoot"));
    checked_rasters(dir.path(), &plain, tagged, width, height)
}

fn shading_rasters(html: &str, width: usize, height: usize) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    shading_rasters_with_options(html, width, height, RenderOptions::default())
}

fn shading_rasters_with_options(
    html: &str,
    width: usize,
    height: usize,
    options: RenderOptions<'_>,
) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let (dir, path) = input(html);
    let config = Config::default();
    // Compare full layout and incremental layout with the same writer.
    let renderer = Renderer::new(options).unwrap();

    let old = renderer.render(&path, &config).unwrap();
    let mut new = Vec::new();
    Renderer::new(options)
        .unwrap()
        .render_streaming_to(&path, &config, &mut new)
        .unwrap();
    checked_rasters(dir.path(), &old, new, width, height)
}

fn checked_rasters(
    dir: &Path,
    old: &[u8],
    new: Vec<u8>,
    width: usize,
    height: usize,
) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut strict = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(new.clone()),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut strict)
            .get_all_pages()
            .unwrap()
            .len(),
        1
    );
    assert!(!strict.any_warnings());
    let render = |bytes: &[u8]| raster_pdf(dir, bytes, width, height);
    (render(old), render(&new), new)
}

fn gs_raster(native: &[u8], width: usize, height: usize) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("tile.pdf"), native).unwrap();
    let gs = std::process::Command::new("gs")
        .current_dir(dir.path())
        .args([
            "-q",
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-sDEVICE=ppmraw",
            "-r96",
            "-sOutputFile=-",
            "tile.pdf",
        ])
        .output()
        .unwrap();
    assert!(gs.status.success());
    gs.stdout[gs.stdout.len() - width * height * 3..].to_vec()
}

fn raster_pdf(dir: &Path, bytes: &[u8], width: usize, height: usize) -> Vec<u8> {
    std::fs::write(dir.join("shading.pdf"), bytes).unwrap();
    let checked = std::process::Command::new("qpdf")
        .current_dir(dir)
        .args(["--suppress-recovery", "--check", "shading.pdf"])
        .output()
        .unwrap();
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    let out = std::process::Command::new("pdftoppm")
        .current_dir(dir)
        .args(["-singlefile", "-r", "96", "shading.pdf"])
        .output()
        .unwrap();
    assert!(out.status.success());
    out.stdout
        .strip_prefix(format!("P6\n{width} {height}\n255\n").as_bytes())
        .unwrap()
        .to_vec()
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_shading_pixels() {
    let (a, b, _) = shading_rasters(SHADINGS, 400, 400);
    // Compare each band separately so a blank region cannot hide a regression.
    // Mesh subdivision and antialiasing differ near the sweep center and rim.
    let row = 400 * 3;
    for (name, rows) in [
        ("linear", 0..60),
        ("radial", 60..120),
        ("conic", 120..181),
        ("alpha", 181..240),
    ] {
        let range = rows.start * row..rows.end * row;
        let n = range.len();
        let mut max = 0;
        let mut sum = 0usize;
        let mut large = 0;
        for (&old, &new) in a[range.clone()].iter().zip(&b[range]) {
            let delta = old.abs_diff(new);
            max = max.max(delta);
            sum += usize::from(delta);
            large += usize::from(delta > 8);
        }
        if name == "conic" {
            // Mean channel error <= 1.5/255 and at least 98% within 8/255.
            assert!(
                sum * 2 <= 3 * n && large * 50 <= n,
                "{name}: sum={sum}, large={large}, n={n}"
            );
        } else {
            assert!(max <= 2, "{name}: max={max}");
        }
    }
    // The old renderer leaves a faint green edge at the bottom. The new
    // soft mask ends on the box boundary, leaving the next row white.
    assert!(b[240 * row..].iter().all(|&v| v == 255));
    assert!(a[240 * row..241 * row].iter().all(|&v| v >= 251));
    assert!(a[241 * row..] == b[241 * row..]);
}

const TILED_GRADIENTS: &str = r#"<style>
@page{size:240px 200px;margin:0}body{margin:0}
div{height:40px;width:200px;margin-left:10px;background:linear-gradient(to right,red,blue) 4px 3px/25px 20px repeat}
#b{background:linear-gradient(to bottom,green,blue) 0 0/30px 15px space}
#c{transform:translateX(15px);opacity:.65;background:radial-gradient(ellipse,red,blue) 0 0/40px 40px round}
#d{background:linear-gradient(to right,transparent,green) 0 0/100px 40px repeat}
</style><div></div><div id="b"></div><div id="c"></div><div id="d"></div>"#;

#[test]
fn writer_stream_tiled_gradients() {
    let bytes = via_writer(TILED_GRADIENTS, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(pdf.get_pages().len(), 1);
    let patterns = pdf
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| {
            s.dict
                .get(b"PatternType")
                .and_then(lopdf::Object::as_i64)
                .is_ok_and(|v| v == 1)
        })
        .count();
    assert_eq!(patterns, 3);
}

#[test]
#[ignore = "requires pdftoppm, qpdf and Ghostscript"]
fn writer_stream_tiled_pixels() {
    let (a, b, native) = shading_rasters(TILED_GRADIENTS, 240, 200);
    let gs = gs_raster(&native, 240, 200);
    // The two manually positioned tiles should match the original rendering.
    assert!(a[120 * 240 * 3..] == b[120 * 240 * 3..]);
    // Compare the pattern cells to CSS coordinates. The older PDF nests
    // a shading pattern inside a tile, producing different color positions
    // in Poppler. Renderers sample up to half a device pixel apart.
    for (name, rgb) in [("Poppler", b.as_slice()), ("Ghostscript", gs.as_slice())] {
        let check = |x: usize, y: usize, expected: [u8; 3], tolerance: u8| {
            let at = (y * 240 + x) * 3;
            let pixel = &rgb[at..at + 3];
            assert!(
                pixel
                    .iter()
                    .zip(expected)
                    .all(|(v, e)| v.abs_diff(e) <= tolerance),
                "{name} ({x}, {y}) {pixel:?} expected {expected:?}"
            );
        };
        for x in [15, 32, 40, 51, 74, 128] {
            let blue = (((x - 14) % 25) as f32 * 255. / 25.).round() as u8;
            check(x, 14, [255 - blue, 0, blue], 7);
        }
        check(26, 47, [0, 68, 119], 10);
        check(26, 73, [0, 60, 136], 10);
        for (x, y) in [(26, 60), (42, 48), (225, 15), (15, 100)] {
            check(x, y, [255; 3], 0);
        }
        for x in [45, 85, 125] {
            check(x, 100, [255, 89, 89], 6);
        }
        for x in [40, 140] {
            check(x, 140, [179, 217, 179], 2);
        }
    }
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_tiled_tagged_pixels() {
    let html = format!(
        "{TILED_GRADIENTS}<aside style='border:2px dotted red;height:10px'>{SVG_MARK}</aside>"
    );
    let (a, b, _) = tagged_rasters(&html, 240, 200);
    assert!(a == b);
}

const CONIC_RANGES: &str = r#"<style>
@page{size:200px 100px;margin:0}body{margin:0;display:flex}
div{width:100px;height:100px;background:conic-gradient(red 25%,blue 75%)}
#b{background:repeating-conic-gradient(red 0deg,blue 90deg)}
</style><div></div><div id="b"></div>"#;

#[test]
fn writer_stream_conic_ranges() {
    let bytes = via_writer(CONIC_RANGES, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    // The opaque sweep is a vector fan. Only the repeating sweep
    // needs a calculator function.
    let ops = operations_of(&pdf);
    assert!(ops.iter().filter(|op| op.operator == "f").count() >= 128);
    assert!(!String::from_utf8_lossy(&bytes).contains("/Subtype /Image"));
    assert_eq!(
        String::from_utf8_lossy(&bytes)
            .matches("/FunctionType 4")
            .count(),
        1
    );
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_conic_ranges_pixels() {
    let (_, pixels, _) = shading_rasters(CONIC_RANGES, 200, 100);
    for (x, y, blue) in [
        (75, 25, 0u8),
        (25, 25, 255),
        (50, 85, 128),
        (175, 25, 128),
        (175, 75, 128),
        (125, 75, 128),
        (125, 25, 128),
        (160, 10, 40),
        (190, 40, 215),
    ] {
        let at = (200 * y + x) * 3;
        let c = &pixels[at..at + 3];
        assert!(
            c[2].abs_diff(blue) < 10 && c[0].abs_diff(255 - blue) < 10 && c[1] == 0,
            "({x},{y}): {c:?}"
        );
    }
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_conic_ranges_tagged_pixels() {
    let html = format!(
        "{CONIC_RANGES}<aside style='position:absolute;left:0;top:0;width:50px;height:20px;border:2px dotted red'>{SVG_MARK}</aside>"
    );
    let (old, tagged, _) = tagged_rasters(&html, 200, 100);
    assert!(old == tagged);
}

#[test]
fn writer_stream_dense_conic_keeps_the_period()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let html = CONIC_RANGES.replace("90deg", "0.1deg");
    for compress_content_streams in [false, true] {
        let settings = PdfSettings {
            compress_content_streams,
            ..Default::default()
        };
        let bytes = via_writer(&html, &Config::default(), settings);
        assert!(bytes.len() < 20000);
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        assert_eq!(
            flpdf::PageDocumentHelper::new(&mut pdf)
                .get_all_pages()?
                .len(),
            1
        );
        let mut found = false;
        for (id, entry) in pdf.get_xref_table() {
            if !matches!(entry, flpdf::XrefEntry::Uncompressed { .. }) {
                continue;
            }
            let shading = pdf.get_object_handle(id);
            if shading.type_name()? != "dictionary"
                || shading.try_get_key(b"/ShadingType")?.as_integer() != Some(1)
            {
                continue;
            }
            let function = shading.try_get_key(b"/Function")?;
            assert_eq!(
                function
                    .try_get_stream_dict()?
                    .try_get_key(b"/FunctionType")?
                    .as_integer(),
                Some(4)
            );
            let data = function.get_stream_data(flpdf::DecodeLevel::Generalized)?;
            let code = std::str::from_utf8(&data)?;
            if code.split_ascii_whitespace().any(|op| op == "atan") {
                assert!(code.split_ascii_whitespace().any(|op| op == "floor"));
                found = true;
            }
        }
        assert!(found, "missing repeating conic function");
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm, qpdf and Ghostscript"]
fn repeated_sweep_and_radial_cycles_match_css_angles_and_distances() {
    let html = r#"<style>@page{size:300px 340px;margin:0}body{margin:0}
    #wheel{height:300px;background:repeating-conic-gradient(red 0deg,blue 30deg)}
    #rings{height:40px;background:repeating-radial-gradient(circle,red 0px,blue 10px)}
    </style><div id=wheel></div><div id=rings></div>"#;
    let bytes = via_writer(html, &Config::default(), Default::default());
    let dir = tempfile::tempdir().unwrap();
    for (name, pixels) in [
        ("Poppler", raster_pdf(dir.path(), &bytes, 300, 340)),
        ("Ghostscript", gs_raster(&bytes, 300, 340)),
    ] {
        let check = |x: usize, y: usize, blue: u8, tolerance: u8| {
            let c = pixels.as_chunks::<3>().0[300 * y + x];
            assert!(
                c[0].abs_diff(255 - blue) <= tolerance
                    && c[2].abs_diff(blue) <= tolerance
                    && c[1] == 0,
                "{name} ({x},{y}) {c:?} expected blue {blue}"
            );
        };
        // Each 30-degree sector starts red and ends blue.
        for i in 0..12 {
            for (degrees, blue) in [(6., 51), (24., 204)] {
                let a = (i as f32 * 30. + degrees).to_radians();
                check(
                    (150. + 130. * a.sin()).round() as usize,
                    (150. - 130. * a.cos()).round() as usize,
                    blue,
                    12,
                );
            }
        }
        // Allow for the renderers' half-pixel sampling difference.
        for i in 0..15 {
            check(152 + i * 10, 320, 51, 18);
            check(158 + i * 10, 320, 204, 18);
        }
    }
}

const REPEATED_AXES: &str = r#"<style>
@page{size:240px 100px;margin:0}body{margin:0}div{height:50px}
#a{background:repeating-linear-gradient(to right,red -5px,red 5px,blue 5px,blue 15px)}
#b{background:repeating-radial-gradient(ellipse 40px 20px at 100px 25px,red 0%,red 25%,rgba(0,0,255,.5) 25%,rgba(0,0,255,.5) 50%)}
</style><div id=a></div><div id=b></div>"#;

#[test]
fn writer_stream_repeated_axes_store_one_period() {
    let bytes = via_writer(REPEATED_AXES, &Config::default(), Default::default());
    let raw = String::from_utf8_lossy(&bytes);
    assert_eq!(raw.matches("/FunctionType 4").count(), 3);
    assert!(raw.contains("/SMask"));
}

#[test]
#[ignore = "requires pdftoppm, qpdf and Ghostscript"]
fn writer_stream_repeated_axes_preserve_phase_and_cover_the_ellipse() {
    let bytes = via_writer(REPEATED_AXES, &Config::default(), Default::default());
    let dir = tempfile::tempdir().unwrap();
    for (renderer, pixels) in [
        ("Poppler", raster_pdf(dir.path(), &bytes, 240, 100)),
        ("Ghostscript", gs_raster(&bytes, 240, 100)),
    ] {
        for (x, y, expected) in [
            (20, 25, [255, 0, 0]),
            (30, 25, [0, 0, 255]),
            (220, 25, [255, 0, 0]),
            (230, 25, [0, 0, 255]),
            (105, 75, [255, 0, 0]),
            (115, 75, [127, 127, 255]),
            (225, 75, [255, 0, 0]),
            (235, 75, [127, 127, 255]),
        ] {
            let actual = pixels.as_chunks::<3>().0[y * 240 + x];
            assert!(
                actual
                    .into_iter()
                    .zip(expected)
                    .all(|(a, b)| a.abs_diff(b) < 5),
                "{renderer} {x},{y}: {actual:?}"
            );
        }
    }
}

const DENSE_GRADIENTS: &str = "<style>@page{size:200px 200px;margin:0}body{margin:0}div{height:100px;background:repeating-linear-gradient(to right,red -0.01px,blue 0.02px)}#b{background:repeating-radial-gradient(circle,red 0px,rgba(0,0,255,.5) 0.02px)}</style><div></div><div id=b></div>";

#[test]
fn writer_stream_dense_gradients_preserve_color_and_alpha_periods() {
    let bytes = via_writer(DENSE_GRADIENTS, &Config::default(), Default::default());
    let raw = String::from_utf8_lossy(&bytes);
    assert_eq!(raw.matches("/FunctionType 4").count(), 3);
    assert!(raw.contains("/SMask"));
    assert!(bytes.len() < 20000);
}

#[test]
fn tagged_dense_sweep_keeps_the_page_native() {
    let html = format!("{}<p>label</p>", CONIC_RANGES.replace("90deg", "0.1deg"));
    let config = Config::builder().tagged(true).build();
    let bytes = via_writer(&html, &config, Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert!(pdf.catalog().unwrap().has(b"StructTreeRoot"));
    assert!(pdf.extract_text(&[1]).unwrap().contains("label"));
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn dense_gradients_are_renderable() {
    let conic = CONIC_RANGES.replace("90deg", "0.1deg");
    let (_, pixels, _) = shading_rasters(&conic, 200, 100);
    let varies = |rgb: &[[u8; 3]]| {
        let min = rgb.iter().map(|c| c[0]).min().unwrap();
        let max = rgb.iter().map(|c| c[0]).max().unwrap();
        assert!(max - min > 30, "red channel range {min}..{max}");
    };
    let rgb = pixels.as_chunks::<3>().0;
    varies(&rgb[50 * 200 + 100..51 * 200]);
    let (_, pixels, _) = shading_rasters(DENSE_GRADIENTS, 200, 200);
    let rgb = pixels.as_chunks::<3>().0;
    varies(&rgb[..20000]);
    varies(&rgb[20000..]);
}

const LINE_STYLES: &str = r#"<style>
@page{size:320px 240px;margin:0}body{margin:10px}
div{width:260px;height:28px;margin-bottom:4px;border:4px dotted red}
#b{border:5px dashed rgba(0,0,255,.6);border-radius:12px}
#c{border:6px groove blue;border-radius:14px;border-left:8px dashed green;border-right:3px dotted red}
#d{border:0;column-count:2;column-gap:20px;column-rule:3px dotted purple}
p{margin:0;text-decoration:underline wavy blue}
span{text-decoration:line-through dashed red}
</style><div></div><div id=b></div><div id=c></div>
<div id=d>one<br>two</div><p>under <span>strike</span></p>"#;

#[test]
fn writer_stream_line_styles() {
    let bytes = via_writer(LINE_STYLES, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let ops = pdf.get_page_content(pdf.get_pages()[&1]);
    let ops = String::from_utf8_lossy(&ops);
    for op in ["W*", "1 J", "0 J", " d\n", " c\n", "S\n"] {
        assert!(ops.contains(op), "{op}");
    }
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_line_styles_pixels() {
    let (old, native, _) = shading_rasters(LINE_STYLES, 320, 240);
    // Compare text separately: fractional glyph placement can differ between
    // the two PDF text encodings. The decorations must add no new differences.
    let plain = LINE_STYLES
        .replace("underline wavy blue", "none")
        .replace("line-through dashed red", "none");
    let (old_plain, native_plain, _) = shading_rasters(&plain, 320, 240);
    let mut decoration_pixels = 0;
    for (i, (&a, &b)) in old.iter().zip(&native).enumerate() {
        let (x, y) = (i / 3 % 320, i / 3 / 320);
        if y < 136 {
            assert_eq!(a, b, "border ({x},{y})");
        } else if y < 166 {
            // Only the antialiased edge of the 3px column rule lies on a half pixel.
            if a != b {
                assert!(x == 141 && a.abs_diff(b) <= 16, "rule ({x},{y}) {a} {b}");
            }
        } else {
            assert!(
                a.abs_diff(b) <= old_plain[i].abs_diff(native_plain[i]),
                "decoration ({x},{y}) {a} {b}, plain {} {}",
                old_plain[i],
                native_plain[i]
            );
            decoration_pixels += usize::from(b != native_plain[i]);
        }
    }
    assert!(decoration_pixels > 100);
}

const SHADOWS: &str = r#"<style>
@page{size:300px 180px;margin:0}body{margin:20px}
div{width:140px;height:52px;border-radius:12px;background:#ffe;
box-shadow:8px 5px 0 rgba(0,0,255,.4),-3px -2px 6px green,inset 4px 6px red,inset -2px -1px 4px purple}
p{font-size:24px;text-shadow:2px 3px red, -2px -1px 3px blue}
</style><div></div><p>Shadow</p>"#;

#[test]
fn writer_stream_shadows() {
    let bytes = via_writer(SHADOWS, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(pdf.extract_text(&[1]).unwrap().matches("Shadow").count(), 1);
    let images: Vec<_> = pdf
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| s.dict.get(b"SMask").is_ok())
        .collect();
    assert_eq!(images.len(), 3);
    for image in images {
        assert!(
            !image
                .dict
                .get(b"Interpolate")
                .is_ok_and(|obj| matches!(obj, lopdf::Object::Boolean(true)))
        );
    }
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_shadows_pixels() {
    let (a, b, _) = shading_rasters(SHADOWS, 300, 180);
    // The overlapping translucent colors can round to adjacent channel values.
    assert!(a.iter().zip(&b).all(|(x, y)| x.abs_diff(*y) <= 1));
    let html = format!("{SHADOWS}{SVG_MARK}");
    let (a, b, _) = tagged_rasters(&html, 300, 180);
    assert!(a == b);
}

#[test]
fn writer_stream_native_deferred_margins() {
    let css = "<style>@page {size:300px 200px;margin:40px;@bottom-center {content: counter(page) ' of ' counter(pages);background:#cfc;border:1px solid blue;text-decoration:underline}} body,p{margin:0} p{break-after:page}</style>";
    let html = long_input(css, 4, |i| format!("<p>row {i}</p>"));
    let bytes = via_writer(&html, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(pdf.get_pages().len(), 5);
    let mut deferred = 0;
    for number in 1..=5 {
        let expected = format!("{number}of5");
        let body = pdf
            .extract_text(&[number])
            .unwrap()
            .split_whitespace()
            .collect::<String>();
        if !body.contains(&expected) {
            deferred += 1;
            assert_eq!(
                margin_text(&pdf, number)
                    .split_whitespace()
                    .collect::<String>(),
                expected
            );
        }
    }
    assert!(deferred > 0);
    let fonts = pdf
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter(|d| {
            d.get(b"Subtype")
                .and_then(lopdf::Object::as_name)
                .is_ok_and(|n| n == b"Type0")
        })
        .count();
    assert_eq!(fonts, 1);
}

const OUTLINE_BACKGROUNDS: &str = r#"<style>
@page{size:320px 200px;margin:0}body{margin:10px}
p{font:32px sans-serif;line-height:42px;color:transparent;margin:0;background:linear-gradient(to right,red,blue) rgba(0,255,0,.3);background-clip:text}
div{height:44px;width:180px;border:10px solid transparent;border-radius:16px;background:linear-gradient(to right,red,blue);background-origin:border-box;background-clip:border-area}
aside{margin-top:10px;height:40px;width:180px;border:6px solid transparent;background:linear-gradient(to right,green,blue) 0 0/40px 20px repeat;background-clip:border-area}
</style><p>Outline</p><div></div><aside></aside>"#;

#[test]
fn writer_stream_outline_backgrounds() {
    let bytes = via_writer(OUTLINE_BACKGROUNDS, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let content = pdf.get_page_content(pdf.get_pages()[&1]);
    let ops = String::from_utf8_lossy(&content);
    assert!(ops.matches("W*").count() >= 2);
    assert!(ops.matches(" c\n").count() > 20);
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_outline_backgrounds_pixels() {
    let (old, new, _) = shading_rasters(OUTLINE_BACKGROUNDS, 320, 200);
    let row = 320 * 3;
    for (y, lines) in new.chunks(row).enumerate() {
        if y < 116 {
            assert!(
                lines
                    .iter()
                    .zip(&old[y * row..])
                    .all(|(a, b)| a.abs_diff(*b) <= 2),
                "row {y}"
            );
        }
    }
    for (x, y) in [(100, 85), (100, 149), (160, 30), (222, 132)] {
        let at = row * y + 3 * x;
        assert_eq!(&new[at..at + 3], &[255; 3]);
    }
    for (x, y) in [(13, 30), (80, 55), (30, 128), (70, 128)] {
        let at = row * y + 3 * x;
        assert_ne!(&new[at..at + 3], &[255; 3]);
    }
    // With the default padding-box origin the border is covered by
    // neighboring copies. The 180px cell starts at x=20 on the top edge.
    let tiled = OUTLINE_BACKGROUNDS.replace("background-origin:border-box;", "");
    let (_, pixels, _) = shading_rasters(&tiled, 320, 200);
    let at = 55 * row + 80 * 3;
    assert!(
        pixels[at].abs_diff(170) <= 2 && pixels[at + 2].abs_diff(85) <= 2,
        "{:?}",
        &pixels[at..at + 3]
    );
    let tagged = format!("{OUTLINE_BACKGROUNDS}{SVG_MARK}");
    let (a, b, _) = tagged_rasters(&tagged, 320, 200);
    assert!(a == b);
}

#[test]
fn writer_stream_outline_raster_layers() {
    let html = OUTLINE_BACKGROUNDS.replace(
        "linear-gradient(to right,red,blue)",
        "url(dot.png) 0 0/20px 20px repeat",
    );
    let (dir, path) = input(&html);
    std::fs::write(dir.path().join("dot.png"), super::assets_tests::dot_png()).unwrap();
    let mut bytes = Vec::new();
    Renderer::new(RenderOptions::default())
        .unwrap()
        .render_streaming_to(&path, &Config::default(), &mut bytes)
        .unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let content = pdf.get_page_content(pdf.get_pages()[&1]);
    let ops = String::from_utf8_lossy(&content);
    assert!(ops.matches(" Do").count() > 10);
    assert!(ops.matches("W*").count() >= 2);
}

const VERTICAL_TEXT: &str = r#"<meta charset=utf-8><style>
@page{size:320px 300px;margin:0}body{margin:12px;font:24px/36px 'Noto Sans CJK JP',sans-serif}
div{writing-mode:vertical-rl;height:270px;color:rgba(16,80,180,.65)}
</style><div>吾輩は猫 ABC</div>"#;

#[test]
fn vertical_links_exclude_surrounding_text() -> std::result::Result<(), Box<dyn std::error::Error>>
{
    let mut assets = fulgur_core::AssetBundle::new();
    assets.add_font_file(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/.fonts/NotoSansJP-Regular.otf"),
    )?;
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    })?;
    let config = Config::builder().tagged(true).build();
    for (mode, style, nested, expected_bottom) in [
        ("vertical-rl", "", false, 144.),
        ("vertical-lr", "", false, 144.),
        (
            "vertical-rl",
            "padding:4px 0 8px;border:2px solid",
            false,
            132.,
        ),
        ("vertical-lr", "padding:5% 0", false, 123.75),
        ("vertical-rl", "padding:5% 0", true, 123.75),
    ] {
        let mut link = format!("<a href='https://example.org' style='{style}'>日本</a>");
        if nested {
            link = format!("<span>{link}</span>");
        }
        let html = VERTICAL_TEXT
            .replace("vertical-rl", mode)
            .replace("吾輩は猫 ABC", &format!("前前{link}後後"));
        let (_dir, path) = input(&html);
        for bytes in [
            renderer.render(&path, &config)?,
            renderer.render_streaming(&path, &config)?,
        ] {
            let mut doc = flpdf::Pdf::open_with_options(
                std::io::Cursor::new(bytes),
                flpdf::PdfOpenOptions {
                    repair: false,
                    ..Default::default()
                },
            )?;
            let pages = flpdf::PageDocumentHelper::new(&mut doc).get_all_pages()?;
            let links = pages[0]
                .try_get_key(b"/Annots")?
                .try_get_array_as_vector()?;
            assert_eq!(links.len(), 1);
            links[0]
                .try_get_key(b"/StructParent")?
                .try_get_int_value()?;
            let rect = links[0].try_get_key(b"/Rect")?.try_get_array_as_vector()?;
            let bottom = rect[1].try_get_numeric_value()?;
            let top = rect[3].try_get_numeric_value()?;
            // Two 24px characters follow two unlinked ones, below 12px
            // of body margin. Fixed decoration adds 16px. Each percentage
            // edge uses 5% of the 270px vertical inline size.
            assert!(
                (top - 180.).abs() < 0.1 && (bottom - expected_bottom).abs() < 0.1,
                "{mode} {style}: {bottom}..{top}"
            );
            assert!(!doc.any_warnings());
        }
    }
    Ok(())
}

#[test]
fn writer_stream_vertical_and_alpha_text() {
    let mut assets = fulgur_core::AssetBundle::new();
    assets
        .add_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/.fonts/NotoSansJP-Regular.otf"),
        )
        .unwrap();
    let options = RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    };
    let (_dir, path) = input(VERTICAL_TEXT);
    let mut bytes = Vec::new();
    Renderer::new(options)
        .unwrap()
        .render_streaming_to(&path, &Config::default(), &mut bytes)
        .unwrap();
    let raw = String::from_utf8_lossy(&bytes);
    assert!(raw.contains("/Identity-H"));
    assert!(raw.contains("/Identity-V"));
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let contents = pdf.get_page_content(pdf.get_pages()[&1]);
    let ops = String::from_utf8_lossy(&contents);
    assert!(ops.contains(" gs"));
    assert!(ops.contains("0 1 -1 0 "));
    assert_eq!(
        pdf.extract_text(&[1])
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "吾輩は猫ABC"
    );
}

#[test]
#[ignore = "requires Noto Sans CJK JP, pdftoppm, pdftotext and qpdf"]
fn writer_stream_vertical_pixels() {
    let (old, new, pdf) = shading_rasters(VERTICAL_TEXT, 320, 300);
    let (dir, _) = input(VERTICAL_TEXT);
    let path = dir.path().join("v.pdf");
    std::fs::write(&path, pdf).unwrap();
    let o = std::process::Command::new("pdftotext")
        .arg("-raw")
        .arg(path)
        .arg("-")
        .output()
        .unwrap();
    assert!(o.status.success());
    assert_eq!(
        String::from_utf8(o.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "吾輩は猫ABC"
    );
    assert_eq!(old.iter().zip(new).filter(|(x, y)| **x != *y).count(), 0);
}

#[test]
#[ignore = "requires Noto Sans CJK JP and pdftotext"]
fn writer_stream_vertical_columns_follow_source_order() {
    let text = "ある朝に花が咲く。小鳥が庭で歌い、乾いた風が古い町を抜けていく。";
    let html = VERTICAL_TEXT.replace("吾輩は猫 ABC", text);
    let bytes = via_writer(&html, &Config::default(), Default::default());
    let (dir, _) = input(&html);
    let path = dir.path().join("columns.pdf");
    std::fs::write(&path, bytes).unwrap();
    for flags in [&[][..], &["-layout"], &["-raw"]] {
        let output = std::process::Command::new("pdftotext")
            .args(flags)
            .arg(&path)
            .arg("-")
            .output()
            .unwrap();
        assert!(output.status.success());
        let extracted = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            extracted.split_whitespace().collect::<String>(),
            text,
            "{flags:?}"
        );
    }
}

#[test]
fn writer_stream_translucent_text_keeps_segmentation() {
    let html = sample_html("rgba(0,0,255,.4)");
    let bytes = via_writer(&html, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert!(pdf.get_page_contents(pdf.get_pages()[&1]).len() >= 2);
    check_sample_strings(&pdf);
}

#[test]
#[ignore = "requires Noto Sans Devanagari, pdftoppm, pdftotext and qpdf"]
fn writer_stream_clusters() {
    let html = "<meta charset=utf-8><style>@page{size:320px 300px;margin:0}body{margin:10px;font:24px 'Noto Sans Devanagari'}</style>कि हिन्दी";
    let (a, b, pdf) = shading_rasters(html, 320, 300);
    let (dir, _) = input(html);
    let path = dir.path().join("cluster.pdf");
    std::fs::write(&path, &pdf).unwrap();
    let o = std::process::Command::new("pdftotext")
        .arg("-raw")
        .arg(&path)
        .arg("-")
        .output()
        .unwrap();
    assert!(o.status.success());
    assert_eq!(
        String::from_utf8(o.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "किहिन्दी"
    );
    let pdf = lopdf::Document::load_mem(&pdf).unwrap();
    let content = pdf.get_page_content(pdf.get_pages()[&1]);
    assert!(String::from_utf8_lossy(&content).contains("/ActualText"));
    assert_eq!(a.iter().zip(b).filter(|(x, y)| **x != *y).count(), 0);
}

#[test]
#[ignore = "requires Noto Naskh Arabic and pdftotext"]
fn writer_stream_arabic_order() {
    let html = "<meta charset=utf-8><style>@page{size:320px 300px;margin:0}body{margin:10px;font:24px 'Noto Naskh Arabic'}</style><p dir='rtl'>سلام</p>";
    let pdf = via_writer(html, &Config::default(), Default::default());
    let (dir, _) = input(html);
    let path = dir.path().join("ar.pdf");
    std::fs::write(&path, &pdf).unwrap();
    let extract = |flags: &[&str]| {
        let output = std::process::Command::new("pdftotext")
            .args(flags)
            .arg(&path)
            .arg("-")
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    for flags in [&[][..], &["-layout"]] {
        let text = extract(flags);
        assert_eq!(text.trim().trim_matches(['\u{202b}', '\u{202c}']), "سلام");
    }
    // Some Noto Naskh Arabic versions give alef zero advance in lam-alef.
    // Poppler -raw then emits separate RTL embeddings in paint order.
    // Read those runs right to left, keeping the letters within each intact.
    let raw = extract(&["-raw"]);
    let runs = raw.trim().trim_matches(['\u{202b}', '\u{202c}']);
    let logical: String = runs.rsplit("\u{202c}\u{202b}").collect();
    assert_eq!(logical, "سلام", "{raw:?}");
}

const SPLIT_LINE: &str = "<style>@page{size:420px 60px;margin:0}body,p{margin:0;font:120px/140px sans-serif}</style><p>Split</p>";

#[test]
fn writer_stream_split_line_has_one_text_owner() {
    let html = SPLIT_LINE;
    let (_dir, path) = input(html);
    let layout = completed(&path);
    let counts: Vec<_> = (0..layout.page_count())
        .map(|page| {
            let page = layout.page(page).unwrap();
            let runs = page.text_runs();
            (
                runs.iter().filter(|r| r.owns_text).count(),
                runs.iter().filter(|r| !r.owns_text).count(),
            )
        })
        .collect();
    assert!(counts.iter().any(|&(_, n)| n > 0), "{counts:?}");
    let bytes = via_writer(html, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let pages = pdf.get_pages();
    let text = pdf
        .extract_text(&pages.keys().copied().collect::<Vec<_>>())
        .unwrap();
    assert_eq!(text.split_whitespace().collect::<String>(), "Split");
    assert_eq!(counts.len(), pages.len());
    for ((owners, copies), page) in counts.into_iter().zip(pages.values()) {
        let bytes = pdf.get_page_content(*page);
        let ops = String::from_utf8_lossy(&bytes);
        assert_eq!(ops.contains(" Tj") || ops.contains(" TJ"), owners > 0);
        if copies > 0 {
            assert!(ops.contains(" c\n") && ops.contains("\nf\n"));
        }
    }
}

#[test]
#[ignore = "requires qpdf and pdftoppm"]
fn writer_stream_split_line_pixels() {
    let (dir, path) = input(SPLIT_LINE);
    let old = render_with_options(&path, &Config::default(), &RenderOptions::default()).unwrap();
    let new = via_writer(SPLIT_LINE, &Config::default(), Default::default());
    let mut parsed = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(new.clone()),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )
    .unwrap();
    let count = flpdf::PageDocumentHelper::new(&mut parsed)
        .get_all_pages()
        .unwrap()
        .len();
    assert!(!parsed.any_warnings() && count >= 2);
    for (name, pdf) in [("old", &old), ("new", &new)] {
        let path = dir.path().join("split.pdf");
        std::fs::write(&path, pdf).unwrap();
        assert!(
            std::process::Command::new("qpdf")
                .args(["--suppress-recovery", "--check"])
                .arg(&path)
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(
            std::process::Command::new("pdftoppm")
                .current_dir(dir.path())
                .args(["-r", "96", "split.pdf", name])
                .status()
                .unwrap()
                .success()
        );
    }
    for i in 1..=count {
        let read = |name| std::fs::read(dir.path().join(format!("{name}-{i}.ppm"))).unwrap();
        let old = read("old");
        let new = read("new");
        assert_eq!(old.len(), new.len());
        let error = old
            .iter()
            .zip(new)
            .map(|(a, b)| u64::from(a.abs_diff(b)))
            .sum::<u64>();
        assert_eq!(error, 0, "page {i}");
    }
}

const SVG_SOLIDS: &str = r#"<style>@page{size:320px 200px;margin:0}body{margin:12px}</style>
<svg width="160" height="100" viewBox="0 0 80 50">
<defs><clipPath id="window"><rect x="5" y="5" width="60" height="40"/></clipPath></defs>
<g clip-path="url(#window)" transform="translate(2 0)">
<circle cx="20" cy="20" r="25" fill="red"/>
<path fill-rule="evenodd" fill="blue" d="M20 0H80V50H20Z M30 10H40V30H30Z"/>
</g></svg>"#;

#[test]
fn writer_stream_svg_solid_paths() {
    let bytes = via_writer(SVG_SOLIDS, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let content = pdf.get_page_content(pdf.get_pages()[&1]);
    let ops = String::from_utf8_lossy(&content);
    assert!(ops.contains("f*") && ops.contains(" c\n"), "{ops}");
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_svg_solid_pixels() {
    let (old, new, _) = shading_rasters(SVG_SOLIDS, 320, 200);
    assert!(old == new);
    assert!(new.as_chunks::<3>().0.contains(&[255, 0, 0]));
    assert!(new.as_chunks::<3>().0.contains(&[0, 0, 255]));
}

const SVG_STROKES: &str = r#"<style>@page{size:320px 200px;margin:0}body{margin:12px}</style>
<svg width="230" height="140">
<path d="M15 60L50 10L90 60" fill="gold" stroke="blue" stroke-width="8" stroke-linejoin="bevel" stroke-linecap="square"/>
<path d="M115 60L150 10L190 60Z" stroke="green" stroke-width="12" fill="red" paint-order="stroke" stroke-linejoin="round"/>
<path d="M20 90H200" fill="none" stroke="purple" stroke-width="7" stroke-linecap="round" stroke-dasharray="14 12" stroke-dashoffset="4"/>
</svg>"#;

#[test]
fn svg_translucent_stroke_composites_over_even_odd_fill() {
    let html = r#"<svg width="100" height="100"><path d="M5 5H95V95H5Z M20 20H80V80H20Z"
        fill="green" fill-rule="evenodd" fill-opacity=".25" stroke="red" stroke-opacity=".75"/></svg>"#;
    let bytes = via_writer(html, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let content = pdf.get_page_content(pdf.get_pages()[&1]);
    let ops = String::from_utf8_lossy(&content);
    assert!(!ops.lines().any(|op| op == "B*"), "{ops}");
    assert!(
        ops.find("\nf*\n").unwrap() < ops.find("\nS\n").unwrap(),
        "{ops}"
    );
    assert_eq!(ops.lines().filter(|op| *op == "5 5 m").count(), 2, "{ops}");
    assert!(
        pdf.objects
            .values()
            .filter_map(|o| o.as_dict().ok())
            .any(|d| {
                d.get(b"ca").and_then(lopdf::Object::as_float).ok() == Some(0.25)
                    && d.get(b"CA").and_then(lopdf::Object::as_float).ok() == Some(0.75)
            })
    );
}

#[test]
fn writer_stream_svg_strokes() {
    let bytes = via_writer(SVG_STROKES, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let content = pdf.get_page_content(pdf.get_pages()[&1]);
    let ops = String::from_utf8_lossy(&content);
    assert_eq!(ops.lines().filter(|op| *op == "B").count(), 1, "{ops}");
    assert_eq!(ops.lines().filter(|op| *op == "S").count(), 2, "{ops}");
    assert!(
        ops.contains("\nS\n") && ops.find("\nS\n") < ops.find("\nf\n"),
        "{ops}"
    );
    for op in ["2 J", "2 j", "1 j", "1 J", " d\n"] {
        assert!(ops.contains(op), "{op} in {ops}");
    }
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_svg_stroke_pixels() {
    let (old, new, _) = shading_rasters(SVG_STROKES, 320, 200);
    assert!(old == new);
    let tagged = format!("{SVG_STROKES}{SVG_MARK}");
    let (old, new, _) = tagged_rasters(&tagged, 320, 200);
    assert!(old == new);
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_svg_raster_pixels() {
    let html = r#"<style>@page{size:160px 120px;margin:0}body{margin:8px}</style>
    <svg width="100" height="80">
    <defs><mask id="mask"><rect width="40" height="40" fill="white"/></mask></defs>
    <circle cx="40" cy="40" r="30" fill="red" mask="url(#mask)"/></svg>"#;
    let (old, new, _) = shading_rasters(html, 160, 120);
    assert!(old == new);
    let pixels = new.as_chunks::<3>().0;
    assert_eq!(pixels[36 * 160 + 36], [255, 0, 0]);
    assert_eq!(pixels[36 * 160 + 60], [255, 255, 255]);
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_svg_in_gradient_group() {
    let html = r#"<style>@page{size:400px 160px;margin:24px}body{margin:8px}
    div{background:linear-gradient(to right,red,blue);opacity:.7;border:2px dotted black;height:80px}</style>
    <div><svg width="50" height="50"><defs><mask id="mask"><rect width="20" height="20" fill="white"/></mask></defs><circle cx="12" cy="15" r="10" fill="green" mask="url(#mask)"/></svg></div>"#;
    let (_, image, _) = shading_rasters(html, 400, 160);
    // In CSS pixels the padding box spans x=34..366. At 70% opacity
    // on white, each channel retains 30% of the white backdrop.
    for x in 36..365 {
        let t = (x as f32 - 34.) / 332.;
        let rgb = &image[(90 * 400 + x) * 3..][..3];
        for (&actual, component) in rgb.iter().zip([1. - t, 0., t]) {
            let expected = ((0.3 + 0.7 * component) * 255.).round() as u8;
            assert!(
                actual.abs_diff(expected) <= 2,
                "x={x} {rgb:?}, expected {expected}"
            );
        }
    }
}

const SVG_GRADIENTS: &str = r#"<style>@page{size:260px 200px;margin:0}body{margin:0}</style>
<svg width="240" height="180" viewBox="0 0 120 90">
<defs>
<linearGradient id="fade" gradientTransform="translate(.1 0) scale(.8 1)">
<stop offset=".1" stop-color="red"/><stop offset=".9" stop-color="blue" stop-opacity="0"/>
</linearGradient>
<radialGradient id="ring">
<stop stop-color="red"/><stop offset=".5" stop-color="red"/>
<stop offset=".5" stop-color="blue"/><stop offset="1" stop-color="blue"/>
</radialGradient>
</defs>
<g transform="translate(10 5)">
<rect width="100" height="30" fill="url(#fade)" stroke="green" stroke-width="2"/>
<ellipse cx="50" cy="60" rx="50" ry="20" fill="url(#ring)"/>
</g></svg>"#;

#[test]
fn writer_stream_svg_gradient_resources() {
    let bytes = via_writer(SVG_GRADIENTS, &Config::default(), Default::default());
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches("/ShadingType 2").count(), 2);
    assert_eq!(pdf.matches("/ShadingType 3").count(), 1);
    assert!(pdf.contains("/Luminosity"));
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_svg_gradient_pixels() {
    let (_, image, _) = shading_rasters(SVG_GRADIENTS, 260, 200);
    for (x, y, expected) in [
        (25, 40, [255, 0, 0]),
        (120, 40, [191, 128, 191]),
        (210, 40, [255, 255, 255]),
        (120, 130, [255, 0, 0]),
        (180, 130, [0, 0, 255]),
        (120, 155, [0, 0, 255]),
        (120, 175, [255, 255, 255]),
    ] {
        let rgb = image.as_chunks::<3>().0[260 * y + x];
        assert!(
            rgb.iter().zip(expected).all(|(v, e)| v.abs_diff(e) <= 4),
            "{x},{y}: {rgb:?}"
        );
    }
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_svg_gradient_tagged_pixels() {
    let html = format!("{SVG_GRADIENTS}{SVG_MARK}");
    let (old, new, _) = tagged_rasters(&html, 260, 200);
    assert!(old == new);
}

const SVG_GRADIENT_LINES: &str = r#"<style>@page{size:260px 180px;margin:0}body{margin:0}</style>
<svg width="240" height="160" viewBox="0 0 120 80">
<defs>
<linearGradient id="line" gradientUnits="userSpaceOnUse" x1="0" x2="100">
<stop stop-color="red"/><stop offset="1" stop-color="blue"/>
</linearGradient>
<linearGradient id="fade" gradientUnits="userSpaceOnUse" x1="0" x2="100">
<stop stop-color="blue" stop-opacity="0"/><stop offset="1" stop-color="blue"/>
</linearGradient>
</defs>
<g transform="translate(10 10)">
<path d="M0 0H100" stroke-width="8" stroke="url(#line)" fill="none"/>
<g opacity=".5"><path d="M0 20H100" stroke-width="8" stroke="url(#fade)" fill="none"/></g>
<rect x="0" y="40" width="100" height="20" stroke-width="8" stroke="url(#line)" fill="url(#fade)" paint-order="stroke"/>
</g></svg>"#;

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_svg_gradient_lines() {
    let (_, image, pdf) = shading_rasters(SVG_GRADIENT_LINES, 260, 180);
    assert!(String::from_utf8_lossy(&pdf).contains("/PatternType 2"));
    for (x, y, expected) in [
        (40, 20, [230, 0, 26]),
        (120, 20, [128, 0, 128]),
        (200, 20, [26, 0, 230]),
        (120, 35, [255, 255, 255]),
        (120, 60, [191, 191, 255]),
        (120, 94, [128, 0, 128]),
        (120, 120, [128, 128, 255]),
    ] {
        let rgb = image.as_chunks::<3>().0[260 * y + x];
        assert!(
            rgb.iter().zip(expected).all(|(v, e)| v.abs_diff(e) <= 4),
            "{x},{y}: {rgb:?}"
        );
    }
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_svg_gradient_line_tagged_pixels() {
    let html = format!("{SVG_GRADIENT_LINES}{SVG_MARK}");
    let (old, new, _) = tagged_rasters(&html, 260, 180);
    assert!(old == new);
}

const SVG_SPREAD: &str = r#"<style>@page{size:260px 200px;margin:0}body{margin:0}</style>
<svg width="240" height="180" viewBox="0 0 120 90">
<defs>
<linearGradient id="a" x1="25%" x2="50%" spreadMethod="repeat">
<stop stop-color="red"/><stop offset="1" stop-color="blue"/>
</linearGradient>
<linearGradient id="b" gradientUnits="userSpaceOnUse" x1="25" x2="50" spreadMethod="reflect">
<stop stop-color="blue" stop-opacity="0"/><stop offset="1" stop-color="blue"/>
</linearGradient>
<radialGradient id="c" gradientUnits="userSpaceOnUse" cx="50" cy="60" r="15" spreadMethod="repeat">
<stop stop-color="red"/><stop offset="1" stop-color="blue"/>
</radialGradient>
</defs>
<g transform="translate(10 5)">
<rect width="100" height="20" fill="url(#a)"/>
<path d="M0 30H100" fill="none" stroke="url(#b)" stroke-width="12"/>
<rect y="40" width="100" height="40" fill="url(#c)"/>
</g></svg>"#;

#[test]
fn writer_stream_svg_spread_resources() {
    let bytes = via_writer(SVG_SPREAD, &Config::default(), Default::default());
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches("/FunctionType 4").count(), 4);
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_svg_spread_pixels() {
    let (_, image, _) = shading_rasters(SVG_SPREAD, 260, 200);
    for (x, y, expected) in [
        (30, 30, [204, 0, 51]),
        (80, 30, [204, 0, 51]),
        (210, 30, [51, 0, 204]),
        (30, 70, [51, 51, 255]),
        (80, 70, [204, 204, 255]),
        (130, 70, [51, 51, 255]),
        (180, 70, [204, 204, 255]),
        (126, 130, [204, 0, 51]),
        (156, 130, [204, 0, 51]),
        (204, 130, [51, 0, 204]),
    ] {
        let rgb = image.as_chunks::<3>().0[260 * y + x];
        assert!(
            rgb.iter().zip(expected).all(|(v, e)| v.abs_diff(e) <= 6),
            "{x},{y}: {rgb:?}"
        );
    }
    let html = format!("{SVG_SPREAD}{SVG_MARK}");
    let (old, new, _) = tagged_rasters(&html, 260, 200);
    assert!(old == new);
}

const SVG_CLIP_UNION: &str = r#"<style>@page{size:240px 180px;margin:0}body{margin:0}</style>
<svg width="220" height="160" viewBox="0 0 110 80">
<defs>
<clipPath id="union" transform="translate(5 0)">
<rect width="40" height="60"/><rect x="25" width="40" height="60"/>
</clipPath>
<clipPath id="bands"><rect width="100" height="15"/><rect y="25" width="100" height="15"/></clipPath>
</defs>
<g transform="translate(10 10)" clip-path="url(#union)">
<g clip-path="url(#bands)" opacity=".5">
<rect width="100" height="60" fill="red"/><rect x="30" width="70" height="60" fill="blue"/>
</g>
</g>
<rect x="90" y="64" width="10" height="10" fill="black"/></svg>"#;

#[test]
fn writer_stream_svg_clip_union() {
    let pdf = via_writer(SVG_CLIP_UNION, &Config::default(), Default::default());
    assert_eq!(String::from_utf8_lossy(&pdf).matches("/SMask").count(), 2);
}
#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_svg_clip_union_pixels() {
    let (_, image, _) = shading_rasters(SVG_CLIP_UNION, 240, 180);
    for (x, y, expected) in [
        (24, 30, [255, 255, 255]),
        (40, 30, [255, 127, 127]),
        (90, 30, [127, 127, 255]),
        (120, 30, [127, 127, 255]),
        (90, 60, [255, 255, 255]),
        (90, 80, [127, 127, 255]),
        (170, 80, [255, 255, 255]),
        (190, 140, [0, 0, 0]),
    ] {
        let rgb = image.as_chunks::<3>().0[240 * y + x];
        assert!(
            rgb.iter().zip(expected).all(|(v, e)| v.abs_diff(e) <= 1),
            "{x},{y}: {rgb:?}"
        );
    }
    let html = format!("{SVG_CLIP_UNION}{SVG_MARK}");
    let (old, new, _) = tagged_rasters(&html, 240, 180);
    assert!(old == new);
}

const SVG_LABELS: &str = r#"<meta charset="utf-8"><style>@page{size:340px 200px;margin:0}body{margin:0;font-family:'Noto Sans CJK JP',sans-serif}</style>
<svg width="300" height="140"><text x="10" y="36" font-family="Noto Sans CJK JP" font-size="24" fill="navy">日本語</text>
<text x="10" y="80" font-size="24" transform="translate(15 4) rotate(5)" fill="red" fill-opacity=".5">Vector</text></svg>"#;

#[test]
fn writer_stream_svg_positioned_text() {
    let bytes = via_writer(
        "<svg width='200' height='50'><text x='5' y='30' font-size='20'>Vector</text></svg>",
        &Config::default(),
        Default::default(),
    );
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(pdf.extract_text(&[1]).unwrap().trim(), "Vector");
}

#[test]
#[ignore = "requires Noto Sans CJK JP, pdftoppm, pdftotext and qpdf"]
fn writer_stream_svg_label_pixels() {
    let (old, new, bytes) = shading_rasters(SVG_LABELS, 340, 200);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("labels.pdf");
    std::fs::write(&path, bytes).unwrap();
    let out = std::process::Command::new("pdftotext")
        .arg(&path)
        .arg("-")
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("日本語") && text.contains("Vector"), "{text}");
    assert!(
        old == new,
        "{} differing channels",
        old.iter().zip(new).filter(|(a, b)| **a != *b).count()
    );
}

#[test]
fn writer_stream_svg_shares_html_font_across_pages() {
    let html = "<style>body, text{font-family:sans-serif}p{break-after:page}</style><p>Body</p><svg width='200' height='50'><text x='5' y='30' font-size='20'>Vector</text></svg>";
    let bytes = via_writer(html, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(pdf.extract_text(&[1]).unwrap().trim(), "Body");
    assert_eq!(pdf.extract_text(&[2]).unwrap().trim(), "Vector");
    assert_eq!(
        pdf.objects
            .values()
            .filter_map(|o| o.as_dict().ok())
            .filter(|d| d.has(b"FontFile2") || d.has(b"FontFile3"))
            .count(),
        1
    );
}

const SVG_TEXT_LINES: &str = r#"<style>@page{size:320px 200px;margin:0}body{margin:0}</style>
<svg width="310" height="180"><g transform="translate(5 0) scale(1.5)">
<text x="10" y="30" font-size="22" fill="none" stroke="blue" stroke-width="1">Stroke</text>
<text x="10" y="65" font-size="22" fill="red" stroke="navy" stroke-width="1">Both</text>
<text x="10" y="100" font-size="22" fill="black" stroke="red" stroke-width="2" paint-order="stroke">First</text>
</g></svg>"#;

#[test]
fn writer_stream_svg_text_lines() {
    let bytes = via_writer(SVG_TEXT_LINES, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let text = pdf.extract_text(&[1]).unwrap();
    assert_eq!(
        text.split_whitespace().collect::<String>(),
        "StrokeBothFirst"
    );
    let content = pdf.get_page_content(pdf.get_pages()[&1]);
    let ops = String::from_utf8_lossy(&content);
    assert!(ops.contains("1 Tr") && ops.contains("2 Tr"), "{ops}");
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_svg_text_line_pixels() {
    let (old, new, _) = shading_rasters(SVG_TEXT_LINES, 320, 200);
    assert!(
        old == new,
        "{} differing channels",
        old.iter().zip(new).filter(|(a, b)| **a != *b).count()
    );
    let html = format!("{SVG_TEXT_LINES}{SVG_MARK}");
    let (old, new, _) = tagged_rasters(&html, 320, 200);
    assert!(old == new);
}

const SVG_TEXT_INK: &str = r#"<style>@page{size:340px 240px;margin:0}body{margin:0}</style>
<svg width="320" height="220" viewBox="0 0 160 110">
<defs>
<linearGradient id="ink"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient>
<linearGradient id="fade"><stop stop-color="blue"/><stop offset="1" stop-color="blue" stop-opacity=".2"/></linearGradient>
</defs>
<g transform="translate(10 0)">
<text x="5" y="25" font-size="22" fill="url(#ink)">Gradient</text>
<text x="5" y="60" font-size="22" fill="none" stroke="url(#ink)" stroke-width="1">Stroke</text>
<text x="5" y="98" font-size="22" fill="url(#fade)" stroke="url(#ink)" stroke-width="1" paint-order="stroke">Both</text>
</g></svg>"#;

#[test]
fn writer_stream_svg_text_gradient() {
    let bytes = via_writer(SVG_TEXT_INK, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(
        pdf.extract_text(&[1])
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "GradientStrokeBoth"
    );
    let raw = String::from_utf8_lossy(&bytes);
    assert!(raw.contains("/PatternType 2") && raw.contains("/Luminosity"));
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_svg_text_gradient_pixels() {
    let (_, new, _) = shading_rasters(SVG_TEXT_INK, 340, 240);
    let pixels = new.as_chunks::<3>().0;
    for (y0, y1) in [(10, 55), (76, 126), (152, 202)] {
        let row = &pixels[y0 * 340..y1 * 340];
        for red in [true, false] {
            let count = row
                .iter()
                .enumerate()
                .filter(|(i, p)| {
                    if red {
                        i % 340 < 80 && p[0] > 150 && p[2] < 110
                    } else {
                        i % 340 > 100 && p[2] > 150 && p[0] < 110
                    }
                })
                .count();
            assert!(count > 12, "y={y0} red={red} pixels={count}");
        }
    }
    let html = format!("{SVG_TEXT_INK}{SVG_MARK}");
    let (old, tagged, _) = tagged_rasters(&html, 340, 240);
    assert!(old == tagged);
}

#[test]
#[ignore = "requires Noto Sans CJK JP, pdftoppm, pdftotext, gs and qpdf"]
fn writer_stream_svg_gradient_japanese() {
    let html = r#"<meta charset="utf-8"><style>@page{size:320px 200px;margin:0}body{margin:0}</style>
<svg width="300" height="180">
<defs><linearGradient id="fade" gradientUnits="userSpaceOnUse" x1="0" x2="120" spreadMethod="reflect">
<stop stop-color="blue"/><stop offset="1" stop-color="blue" stop-opacity="0"/>
</linearGradient></defs>
<g transform="translate(20 0)" font-size="60" font-family="Noto Sans CJK JP">
<text y="65" fill="url(#fade)">日日日日</text>
<text y="150" stroke-width="2" stroke="url(#fade)" fill="none">月月月月</text>
</g></svg>"#;
    let (_, new, bytes) = shading_rasters(html, 320, 200);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gradient.pdf");
    std::fs::write(&path, bytes).unwrap();
    let out = std::process::Command::new("pdftotext")
        .arg("-raw")
        .arg(&path)
        .arg("-")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "日日日日月月月月"
    );
    let gs = std::process::Command::new("gs")
        .args([
            "-q",
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-dPDFSTOPONERROR",
            "-sDEVICE=ppmraw",
            "-r96",
            "-sOutputFile=-",
        ])
        .arg(&path)
        .output()
        .unwrap();
    assert!(gs.status.success());
    for rgb in [&new[..], &gs.stdout[gs.stdout.len() - 320 * 200 * 3..]] {
        let pixels = rgb.as_chunks::<3>().0;
        for y in [0, 80] {
            let row = &pixels[y * 320..(y + 80) * 320];
            for x in [20, 80, 140, 200] {
                let mut count = 0;
                for (i, p) in row.iter().enumerate() {
                    let col = i % 320;
                    if (x..x + 60).contains(&col) && p[0] < 250 {
                        let t = (120. - (col as f32 - 140.).abs()) / 120.;
                        let expected = (255. * t).round() as u8;
                        assert!(
                            p[0].saturating_add(5) >= expected && p[2] >= 250,
                            "x={col} {p:?} expected {expected}"
                        );
                        if p[0].abs_diff(expected) <= 5 {
                            count += 1;
                        }
                    }
                }
                assert!(count > 30, "x={x} y={y} {count}");
            }
        }
    }
}

const CANVAS_MOVED: &str = r#"<style>@page{size:320px 200px;margin:20px}html{height:160px;transform:translateX(24px);background:linear-gradient(to right,red,blue) no-repeat #008000}body{margin:0}</style><div style="height:10px"></div>"#;

#[test]
fn writer_stream_transformed_canvas() {
    let bytes = via_writer(CANVAS_MOVED, &Config::default(), Default::default());
    assert!(String::from_utf8_lossy(&bytes).contains("/ShadingType 2"));
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_transformed_canvas_pixels() {
    let (_, rgb, _) = shading_rasters(CANVAS_MOVED, 320, 200);
    let pixels = rgb.as_chunks::<3>().0;
    for (x, expected) in [
        (10, [255, 255, 255]),
        (30, [0, 128, 0]),
        (184, [128, 0, 128]),
        (310, [255, 255, 255]),
    ] {
        let actual = pixels[100 * 320 + x];
        assert!(
            actual.iter().zip(expected).all(|(v, e)| v.abs_diff(e) <= 2),
            "{x}: {actual:?}"
        );
    }
}

const BORDER_PAINT: &str = r#"<style>@page{size:320px 240px;margin:0}body{margin:10px}
div{width:240px;height:70px;border:10px solid;border-image:linear-gradient(to right,red,blue) 25% fill stretch}
aside{margin-top:10px;width:240px;height:70px;border:10px solid;border-image:linear-gradient(to bottom,green,transparent) 25% round}
</style><div></div><aside></aside>"#;

#[test]
fn writer_stream_border_paints() {
    let bytes = via_writer(BORDER_PAINT, &Config::default(), Default::default());
    let raw = String::from_utf8_lossy(&bytes);
    assert!(raw.contains("/PatternType 1"));
    assert_eq!(raw.matches("/ShadingType 2").count(), 3);
    assert!(raw.contains("/Luminosity"));
}

#[test]
#[ignore = "requires pdftoppm and qpdf"]
fn writer_stream_border_paint_pixels() {
    let (_, new, _) = shading_rasters(BORDER_PAINT, 320, 240);
    let pixels = new.as_chunks::<3>().0;
    for (x, y, expected) in [
        (5, 50, [255, 255, 255]),
        (140, 50, [128, 0, 128]),
        (140, 150, [255, 255, 255]),
        (280, 60, [255, 255, 255]),
    ] {
        let p = pixels[320 * y + x];
        assert!(
            p.iter().zip(expected).all(|(v, e)| v.abs_diff(e) <= 3),
            "{x},{y} {p:?}"
        );
    }
    for (x, y) in [(12, 50), (268, 50), (140, 112)] {
        assert_ne!(pixels[320 * y + x], [255, 255, 255]);
    }
    let (old, new, _) = tagged_rasters(&format!("{BORDER_PAINT}{SVG_MARK}"), 320, 240);
    assert!(old == new);
}

fn border_image_pdf() -> Vec<u8> {
    let html = "<style>@page{size:300px 200px;margin:0}body{margin:10px}div{width:220px;height:42px;border:8px solid;border-image:url(dot.png) 3 fill round}</style><div></div><div></div>";
    let (dir, path) = input(html);
    let mut pixmap = tiny_skia::Pixmap::new(12, 12).unwrap();
    for (i, p) in pixmap.pixels_mut().iter_mut().enumerate() {
        let (r, g, b, a) = match (i / 12, i % 12) {
            (0..=2, _) => (255, 0, 0, 255),
            (9.., _) => (0, 0, 255, 255),
            (_, 0..=2 | 9..) => (0, 255, 0, 255),
            _ => (0, 0, 0, 128),
        };
        *p = tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, a).unwrap();
    }
    pixmap.save_png(dir.path().join("dot.png")).unwrap();
    let mut bytes = Vec::new();
    Renderer::new(RenderOptions::default())
        .unwrap()
        .render_streaming_to(&path, &Config::default(), &mut bytes)
        .unwrap();
    bytes
}

#[test]
fn writer_stream_border_pixels_shared() {
    let bytes = border_image_pdf();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(
        pdf.objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .filter(|s| s
                .dict
                .get(b"Subtype")
                .and_then(lopdf::Object::as_name)
                .is_ok_and(|n| n == b"Image")
                && s.dict.has(b"SMask"))
            .count(),
        1
    );
    assert!(String::from_utf8_lossy(&bytes).contains("/PatternType 1"));
}

#[test]
#[ignore = "requires pdftoppm"]
fn writer_stream_border_image_orientation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("border.pdf");
    std::fs::write(&path, border_image_pdf()).unwrap();
    let out = std::process::Command::new("pdftoppm")
        .args(["-singlefile", "-r", "96"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(out.status.success());
    let rgb = out
        .stdout
        .strip_prefix(b"P6\n300 200\n255\n")
        .unwrap()
        .as_chunks::<3>()
        .0;
    for y in [10, 68] {
        for (x, dy, expected) in [
            (115, 3, [255, 0, 0]),
            (115, 54, [0, 0, 255]),
            (14, 25, [0, 255, 0]),
            (120, 25, [127, 127, 127]),
            (255, 25, [255, 255, 255]),
        ] {
            let actual = rgb[(y + dy) * 300 + x];
            assert!(
                actual.iter().zip(expected).all(|(v, e)| v.abs_diff(e) <= 2),
                "{x},{y}+{dy} {actual:?}"
            );
        }
    }
}

#[test]
#[ignore = "requires Noto Color Emoji, qpdf and Poppler"]
fn writer_stream_bitmap_emoji() {
    let html = r#"<!doctype html><meta charset="utf-8"><style>@page{size:320px 160px;margin:0}body{margin:10px;font:48px/1.5 'Noto Color Emoji'}</style>😀🦀😀"#;
    let (a, b, pdf) = shading_rasters(html, 320, 160);
    assert!(pdf.windows(6).any(|w| w == b"/Type3"));
    let colored = |pixels: &[u8]| {
        pixels
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|rgb| rgb[0].abs_diff(rgb[2]) > 60)
            .count()
    };
    assert!(colored(&a) > 1500 && colored(&b) > 1500);
    let diff = a
        .iter()
        .zip(&b)
        .filter(|(x, y)| x.abs_diff(**y) > 40)
        .count();
    assert!(diff < 1900, "{diff} different channels");
}

#[test]
#[ignore = "requires Noto Color Emoji and pdftotext"]
fn writer_stream_split_bitmap_emoji() {
    let html = SPLIT_LINE
        .replace("sans-serif", "'Noto Color Emoji'")
        .replace("Split", "😀")
        .replace("<style>", "<meta charset=utf-8><style>");
    let bytes = via_writer(&html, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let pages = pdf.get_pages();
    assert!(pages.len() >= 2);
    assert!(
        pages
            .values()
            .any(|id| String::from_utf8_lossy(&pdf.get_page_content(*id)).contains(" Do"))
    );
    let (dir, _) = input(&html);
    let path = dir.path().join("emoji.pdf");
    std::fs::write(&path, bytes).unwrap();
    let result = std::process::Command::new("pdftotext")
        .arg(path)
        .arg("-")
        .output()
        .unwrap();
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8(result.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "😀"
    );
}

#[test]
fn writer_stream_notdef_stays_native() {
    let html = "<meta charset=utf-8><p>first \u{10fffd} last</p>";
    for tagged in [false, true] {
        let bytes = via_writer(
            html,
            &Config::builder().tagged(tagged).build(),
            Default::default(),
        );
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        let text = page_text(&pdf, 1);
        assert!(text.contains("first") && text.contains("last"), "{text}");
        assert_eq!(pdf.catalog().unwrap().has(b"StructTreeRoot"), tagged);
    }
}

#[test]
fn tangent_focus_is_native_in_tagged_output() {
    let svg = EQUAL_RADIUS.replace(" fr='50%'", "");
    let html = format!("<p>Before{svg}</p>");
    let config = Config::builder().tagged(true).build();
    for bytes in [
        render_html(&html, None, &config).unwrap(),
        via_writer(&html, &config, Default::default()),
    ] {
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        assert!(has_shading(&pdf, 1));
        assert!(pdf.catalog().unwrap().has(b"StructTreeRoot"));
        assert_eq!(page_text(&pdf, 1).trim(), "Before");
    }
}

#[test]
fn exterior_radial_focus_stays_native() {
    let svg = EQUAL_RADIUS.replace("fx='100%' fr='50%'", "fx='200%'");
    let bytes = via_writer(&svg, &Config::default(), Default::default());
    assert!(String::from_utf8_lossy(&bytes).contains("/ShadingType 3"));
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn writer_stream_colr_layers() {
    check_stream_color_font(colr_fixture(false));
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn writer_stream_colr_v1_layers() {
    check_stream_color_font(colr_fixture(true));
}

#[test]
fn writer_stream_invalid_colr_v1_does_not_retry() {
    let mut data = colr_fixture(true);
    let offset = u32::from_be_bytes(data[20..24].try_into().unwrap()) as usize;
    let gid = u16::from_be_bytes(data[offset + 38..offset + 40].try_into().unwrap());
    // PaintColrGlyph refers to its own base glyph.
    data[offset + 44] = 11;
    data[offset + 45..offset + 47].copy_from_slice(&gid.to_be_bytes());
    let mut assets = fulgur_core::AssetBundle::new();
    assets.add_font_bytes(data).unwrap();
    let options = RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    };
    for (prefix, suffix) in [("", ""), ("", SVG_MARK), (SVG_MARK, "")] {
        let (_dir, path) = input(&format!(
            "<style>body{{font:32px 'Noto Sans'}}</style>{prefix}<p>ABA</p>{suffix}"
        ));
        let result = Renderer::new(options).unwrap().render_streaming_to(
            &path,
            &Config::default(),
            &mut Vec::new(),
        );
        assert!(result.is_err(), "{prefix} / {suffix}");
    }
}

fn colr_fixture(v1: bool) -> Vec<u8> {
    use skrifa::MetadataProvider;
    // Reuse the first two table slots of the local fixture for COLR and
    // CPAL, painting the A outline red while leaving B monochrome.
    let mut data = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/.fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let a = skrifa::FontRef::new(&data)
        .unwrap()
        .charmap()
        .map('A')
        .unwrap()
        .to_u32() as u16;
    for (slot, old, tag, values) in [
        (
            12,
            b"GDEF",
            b"COLR",
            if v1 {
                // BaseGlyphList at 34, PaintGlyph at 44, PaintSolid at 50.
                vec![
                    1, 0, 0, 0, 0, 0, 0, 0, 34, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, a, 0, 10, 0x0a00, 6,
                    a, 0x0200, 0x0040, 0,
                ]
            } else {
                vec![0, 1, 0, 14, 0, 20, 1, a, 0, 1, a, 0]
            },
        ),
        (28, b"GPOS", b"CPAL", vec![0, 1, 1, 1, 0, 14, 0, 0, 0xffff]),
    ] {
        let record = &mut data[slot..slot + 16];
        assert_eq!(&record[..4], old);
        record[..4].copy_from_slice(tag);
        let start = u32::from_be_bytes(record[8..12].try_into().unwrap()) as usize;
        let bytes = values
            .into_iter()
            .flat_map(u16::to_be_bytes)
            .collect::<Vec<_>>();
        record[12..].copy_from_slice(&(bytes.len() as u32).to_be_bytes());
        data[start..start + bytes.len()].copy_from_slice(&bytes);
    }
    data
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn writer_stream_sbix() {
    use skrifa::{MetadataProvider, raw::TableProvider};
    let mut data = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/.fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let face = skrifa::FontRef::new(&data).unwrap();
    let a = face.charmap().map('A').unwrap().to_u32();
    let count = u32::from(face.maxp().unwrap().num_glyphs());
    let mut pixmap = tiny_skia::Pixmap::new(8, 8).unwrap();
    pixmap.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 255));
    let png = pixmap.encode_png().unwrap();
    let mut table: Vec<_> = [1u16, 1, 0, 1, 0, 12, 16, 72]
        .into_iter()
        .flat_map(u16::to_be_bytes)
        .collect();
    let start = 4 + 4 * (count + 1);
    let end = start + 8 + png.len() as u32;
    for i in 0..=count {
        table.extend(if i <= a { start } else { end }.to_be_bytes());
    }
    table.extend(b"\0\0\0\0png ");
    table.extend(png);
    // Replace the optional last table with a single PNG strike.
    let offset = data.len().next_multiple_of(4);
    let slot = 12 + 16 * (usize::from(u16::from_be_bytes([data[4], data[5]])) - 1);
    let record = &mut data[slot..slot + 16];
    assert_eq!(&record[..4], b"post");
    record[..4].copy_from_slice(b"sbix");
    record[8..12].copy_from_slice(&(offset as u32).to_be_bytes());
    record[12..].copy_from_slice(&(table.len() as u32).to_be_bytes());
    data.resize(offset, 0);
    data.extend(table);
    check_stream_color_font(data);
}

fn check_stream_color_font(data: Vec<u8>) {
    let mut assets = fulgur_core::AssetBundle::new();
    assets.add_font_bytes(data).unwrap();
    let options = RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    };
    let html = "<style>@page{size:240px 120px;margin:0}body{margin:0;font:72px/1.5 'Noto Sans';color:blue}</style>ABA";
    let (old, new, pdf) = shading_rasters_with_options(html, 240, 120, options);
    let count = |pixels: &[u8], color: [u8; 3]| {
        pixels
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|p| **p == color)
            .count()
    };
    for color in [[255, 0, 0], [0, 0, 255]] {
        let n = count(&new, color);
        assert!(
            n > 250 && n.abs_diff(count(&old, color)) < 150,
            "{color:?}: {n} vs {}",
            count(&old, color)
        );
    }
    // A and B both have yMin = 0. With zero origin offsets the sbix
    // image should sit on the B baseline, without a platform-specific shift.
    let bottom = |color: [u8; 3]| {
        new.as_chunks::<3>()
            .0
            .iter()
            .rposition(|p| *p == color)
            .unwrap()
            / 240
    };
    assert!(bottom([255, 0, 0]).abs_diff(bottom([0, 0, 255])) <= 1);
    // lopdf appends a newline at every ET, even between adjacent glyphs.
    // Check the actual reading order with a layout-aware extractor.
    let (dir, _) = input(html);
    let path = dir.path().join("colr.pdf");
    std::fs::write(&path, pdf).unwrap();
    let out = std::process::Command::new("pdftotext")
        .arg(path)
        .arg("-")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "ABA");
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn writer_stream_mixed_cbdt() {
    use skrifa::MetadataProvider;
    let mut data = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/.fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let a = skrifa::FontRef::new(&data)
        .unwrap()
        .charmap()
        .map('A')
        .unwrap()
        .to_u32() as u16;
    let mut pixmap = tiny_skia::Pixmap::new(8, 8).unwrap();
    pixmap.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 255));
    let png = pixmap.encode_png().unwrap();
    let words = |values: &[u16]| {
        values
            .iter()
            .flat_map(|v| v.to_be_bytes())
            .collect::<Vec<_>>()
    };
    let mut cbdt = words(&[3, 0]);
    cbdt.extend([8, 8, 0, 8, 10]);
    cbdt.extend((png.len() as u32).to_be_bytes());
    cbdt.extend(png);
    let mut cblc = words(&[3, 0, 0, 1, 0, 56, 0, 24, 0, 1]);
    cblc.resize(48, 0);
    cblc.extend(words(&[
        a,
        a,
        0x1010,
        0x2001,
        a,
        a,
        0,
        8,
        1,
        17,
        0,
        4,
        0,
        0,
        0,
        cbdt.len() as u16 - 4,
    ]));
    for (slot, old, tag, bytes) in [(12, b"GDEF", b"CBDT", cbdt), (28, b"GPOS", b"CBLC", cblc)] {
        let record = &mut data[slot..slot + 16];
        assert_eq!(&record[..4], old);
        record[..4].copy_from_slice(tag);
        let start = u32::from_be_bytes(record[8..12].try_into().unwrap()) as usize;
        assert!(bytes.len() <= u32::from_be_bytes(record[12..].try_into().unwrap()) as usize);
        record[12..].copy_from_slice(&(bytes.len() as u32).to_be_bytes());
        data[start..start + bytes.len()].copy_from_slice(&bytes);
    }
    check_stream_color_font(data);
}

#[path = "../../../../tests/fixtures/svg_font.rs"]
mod svg_font;
use svg_font::svg_font_assets;

#[test]
#[ignore = "requires qpdf and Poppler"]
fn writer_stream_svg_glyphs() {
    check_svg_glyph_colors(svg_font_assets());
}

#[test]
#[ignore = "requires qpdf, Poppler and Ghostscript"]
fn writer_stream_svg_glyph_palette() {
    let pdf = check_svg_glyph_colors(svg_font::palette_font_assets());
    assert_glyph_colors(&gs_raster(&pdf, 240, 120));
}

fn check_svg_glyph_colors(assets: fulgur_core::AssetBundle) -> Vec<u8> {
    let options = RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    };
    let html = "<style>@page{size:240px 120px;margin:0}body{margin:0;font:72px/1.5 'Noto Sans';color:blue}span{color:lime}</style>A<span>A</span>";
    let (full, stream, pdf) = shading_rasters_with_options(html, 240, 120, options);
    assert_glyph_colors(&full);
    assert_glyph_colors(&stream);
    let (dir, _) = input(html);
    let path = dir.path().join("glyph.pdf");
    std::fs::write(&path, &pdf).unwrap();
    let out = std::process::Command::new("pdftotext")
        .arg(path)
        .arg("-")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "AA");
    pdf
}

fn assert_glyph_colors(pixels: &[u8]) {
    let pixel = |x: usize| pixels.as_chunks::<3>().0[60 * 240 + x];
    assert_eq!(pixel(8), [255, 0, 0]);
    assert_eq!(pixel(25), [0, 0, 255]);
    assert_eq!(pixel(55), [255, 0, 0]);
    assert_eq!(pixel(72), [0, 255, 0]);
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn writer_stream_colr_v1_foreground_and_opacity() {
    let mut data = colr_fixture(true);
    let start = u32::from_be_bytes(data[20..24].try_into().unwrap()) as usize;
    // PaintLinearGradient across the A outline. Fade the HTML foreground
    // from opaque to half opacity. Keep the template's base glyph record.
    let mut paint = vec![4, 0, 0, 16];
    paint.extend(
        [0u16, 0, 640, 0, 0, 700]
            .into_iter()
            .flat_map(u16::to_be_bytes),
    );
    paint.push(0);
    paint.extend(
        [2u16, 0, 0xffff, 0x4000, 0x4000, 0xffff, 0x2000]
            .into_iter()
            .flat_map(u16::to_be_bytes),
    );
    data[24..28].copy_from_slice(&((50 + paint.len()) as u32).to_be_bytes());
    data[start + 50..start + 50 + paint.len()].copy_from_slice(&paint);
    let mut assets = fulgur_core::AssetBundle::new();
    assets.add_font_bytes(data).unwrap();
    let options = RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    };
    let html = "<style>@page{size:240px 120px;margin:0}body{margin:0;font:72px/1.5 'Noto Sans';color:blue}span{color:lime}</style>A<span>A</span>";
    let (_, pixels, pdf) = shading_rasters_with_options(html, 240, 120, options);
    let colors = pixels.as_chunks::<3>().0;
    assert!(
        colors
            .iter()
            .filter(|[r, g, b]| r == g && *r < 120 && *b == 255)
            .count()
            > 250
    );
    assert!(
        colors
            .iter()
            .filter(|[r, g, b]| r == b && *r < 120 && *g == 255)
            .count()
            > 250
    );
    assert!(String::from_utf8_lossy(&pdf).contains("/Luminosity"));
}

#[test]
fn completed_html_layout_uses_native_pages_and_preserves_late_css() {
    let html = r##"<html lang="ja"><head><title>Native</title></head><body>
        <h1>Start</h1><a href="#target">Jump</a>
        <h2 id="target">Destination</h2><style>
        @page{size:300px 240px;margin:24px;@bottom-center{content:counter(page) '/' counter(pages)}}
        h2 {break-before:page}
        </style></body></html>"##;
    let (_dir, path) = input(html);
    let config = Config::builder().tagged(true).bookmarks(true).build();
    for pdf in [
        render_html(html, None, &config).unwrap(),
        render(&path, &config).unwrap(),
    ] {
        let pdf = lopdf::Document::load_mem(&pdf).unwrap();
        assert_eq!(pdf.get_pages().len(), 2);
        let root = pdf.catalog().unwrap();
        for key in [b"StructTreeRoot".as_slice(), b"Outlines"] {
            assert!(root.has(key));
        }
        let first = pdf.get_dictionary(pdf.get_pages()[&1]).unwrap();
        assert!(first.has(b"Annots"));
        assert!(page_text(&pdf, 1).replace(' ', "").contains("1/2"));
        assert!(page_text(&pdf, 2).replace(' ', "").contains("2/2"));
    }
}

#[test]
fn completed_tagged_layout_preserves_structure_with_inline_svg() {
    let html = format!("<h1>Intro</h1><p style='break-before:page'>Later{SVG_MARK}</p>");
    let config = Config::builder().tagged(true).bookmarks(true).build();
    let bytes = render_html(&html, None, &config).unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(pdf.get_pages().len(), 2);
    assert!(pdf.catalog().unwrap().has(b"StructTreeRoot"));
    assert!(pdf.catalog().unwrap().has(b"Outlines"));
    assert_eq!(page_text(&pdf, 1).trim(), "Intro");
    assert_eq!(page_text(&pdf, 2).trim(), "Later");
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn tangent_focus_pixels_use_the_svg_object_bounds() {
    let html = "<style>@page{size:160px 100px;margin:0}body{margin:0}svg{display:block}</style><svg width='160' height='100'><defs><radialGradient id='ring' fx='100%' spreadMethod='repeat'><stop stop-color='red'/><stop offset='1' stop-color='blue'/></radialGradient></defs><rect width='160' height='100' fill='url(#ring)'/></svg>";
    let (_, pixels, _) = shading_rasters(html, 160, 100);
    // The apex is at the right edge. On the horizontal axis the
    // fraction increases from right to left across the full rectangle.
    for (x, y, blue) in [(120, 50, 64u8), (40, 50, 191), (80, 25, 159)] {
        let [r, g, b] = pixels.as_chunks::<3>().0[y * 160 + x];
        assert!(
            b.abs_diff(blue) < 10 && r.abs_diff(255 - blue) < 10 && g == 0,
            "({x},{y}) {r} {g} {b}"
        );
    }
}

#[test]
fn radial_spread_is_native_in_tagged_output() {
    let config = Config::builder().tagged(true).build();
    for gradient in [EQUAL_RADIUS, DECREASING_RADIUS] {
        for spread in ["repeat", "reflect"] {
            let svg = gradient.replace("repeat", spread);
            let html = format!("<p>Before{svg}After</p>");
            for bytes in [
                via_writer(&html, &config, Default::default()),
                render_html(&html, None, &config).unwrap(),
            ] {
                let pdf = lopdf::Document::load_mem(&bytes).unwrap();
                assert!(has_shading(&pdf, 3));
                assert!(pdf.catalog().unwrap().has(b"StructTreeRoot"));
                let text = page_text(&pdf, 1);
                assert!(text.contains("Before") && text.contains("After"));
            }
        }
    }
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn shrinking_radial_svg_uses_the_later_circle() {
    let svg = DECREASING_RADIUS
        .replace("width='4'", "width='160'")
        .replace("height='4'", "height='100'");
    for (spread, blue) in [("repeat", 191u8), ("reflect", 64)] {
        let html = format!(
            "<style>@page{{size:160px 100px;margin:0}}body{{margin:0}}svg{{display:block}}</style>{}",
            svg.replace("repeat", spread)
        );
        let (_, pixels, _) = shading_rasters(&html, 160, 100);
        // The later intersection on the center line is t=(280-x)/120.
        for (x, expected) in [(70, blue), (130, 255 - blue)] {
            let [r, g, b] = pixels.as_chunks::<3>().0[50 * 160 + x];
            assert!(
                b.abs_diff(expected) < 10 && r.abs_diff(255 - expected) < 10 && g == 0,
                "x={x} {r} {g} {b}"
            );
        }
    }
}

#[test]
fn coincident_svg_circles_skip_only_the_gradient_in_tagged_output() {
    let config = Config::builder().tagged(true).build();
    for spread in ["pad", "repeat", "reflect"] {
        for paint in ["fill", "stroke"] {
            let svg = COINCIDENT.replace("repeat", spread).replace(
                "fill='url",
                &format!(
                    "{}='lime' {paint}='url",
                    if paint == "stroke" { "fill" } else { "stroke" }
                ),
            );
            let html = format!("<p>Before{svg}After</p>");
            for bytes in [
                via_writer(&html, &config, Default::default()),
                render_html(&html, None, &config).unwrap(),
            ] {
                let pdf = lopdf::Document::load_mem(&bytes).unwrap();
                assert!(!has_shading(&pdf, 3));
                assert!(pdf.catalog().unwrap().has(b"StructTreeRoot"));
                let text = page_text(&pdf, 1);
                assert!(text.contains("Before") && text.contains("After"));
            }
        }
    }
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn coincident_svg_gradient_leaves_the_background_and_sibling_pass_intact() {
    let html = r#"<style>@page{size:160px 100px;margin:0}body{margin:0}svg{display:block}</style>
    <svg width='160' height='100'><defs><radialGradient id='g' fr='50%' spreadMethod='repeat'>
    <stop stop-color='red'/><stop offset='1' stop-color='blue'/></radialGradient></defs>
    <rect width='160' height='100' fill='yellow'/>
    <rect x='10' y='10' width='60' height='80' fill='url(#g)' stroke='lime' stroke-width='10'/>
    <rect x='90' y='10' width='60' height='80' fill='lime' stroke='url(#g)' stroke-width='10'/>
    </svg>"#;
    let (batch, stream, _) = shading_rasters(html, 160, 100);
    for raster in [batch, stream] {
        let row = &raster.as_chunks::<3>().0[50 * 160..];
        assert_eq!(row[10], [0, 255, 0]);
        assert_eq!(row[40], [255, 255, 0]);
        assert_eq!(row[87], [255, 255, 0]);
        assert_eq!(row[92], [0, 255, 0]);
    }
}

#[test]
fn coincident_svg_text_preserves_the_visible_pass_once() {
    let html = r#"<svg width="300" height="140">
    <defs><radialGradient id="g" fr="50%" spreadMethod="reflect"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></radialGradient></defs>
    <text x="5" y="25" fill="url(#g)">Hidden</text>
    <text x="5" y="60" fill="url(#g)" stroke="green">Stroke</text>
    <text x="5" y="95" fill="green" stroke="url(#g)" paint-order="stroke">Fill</text>
    </svg>"#;
    let bytes = via_writer(
        html,
        &Config::builder().tagged(true).build(),
        Default::default(),
    );
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert!(!has_shading(&pdf, 3));
    assert_eq!(
        pdf.extract_text(&[1])
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "StrokeFill"
    );
}

#[test]
fn native_navigation_and_pagination_follow_pdf_header() {
    use crate::PdfVersion::*;
    let html = "<style>@page{size:300px 200px;margin:40px;@top-center{content:'Title'}}</style><p><a href='https://example.org'>One<br>Two</a></p>";
    for (version, header, quads, header_tag) in [
        (V1_4, "1.4", false, false),
        (V1_5, "1.5", false, false),
        (V1_6, "1.6", true, false),
        (V1_7, "1.7", true, true),
        (V2_0, "2.0", true, true),
    ] {
        let settings = PdfSettings {
            version,
            compress_content_streams: false,
            ..Default::default()
        };
        let bytes = via_writer(html, &Config::builder().tagged(true).build(), settings);
        let doc = lopdf::Document::load_mem(&bytes).unwrap();
        assert_eq!(doc.version, header);
        let link = doc
            .objects
            .values()
            .filter_map(|o| o.as_dict().ok())
            .find(|d| {
                d.get(b"Subtype")
                    .and_then(lopdf::Object::as_name)
                    .is_ok_and(|v| v == b"Link")
            })
            .unwrap();
        assert_eq!(link.has(b"QuadPoints"), quads, "{header}");
        let pdf = String::from_utf8_lossy(&bytes);
        assert_eq!(pdf.contains("/Subtype /Header"), header_tag, "{header}");
    }
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn writer_stream_colr_v1_composite() {
    let mut data = colr_fixture(true);
    let offset = u32::from_be_bytes(data[20..24].try_into().unwrap()) as usize;
    let paint = data[offset + 44..offset + 55].to_vec();
    let (dir, path) = input(
        "<style>@page{size:240px 120px;margin:0}body{margin:0;font:72px/1.5 'Noto Sans';color:blue}</style>ABA",
    );
    let render = |font| {
        let mut assets = fulgur_core::AssetBundle::new();
        assets.add_font_bytes(font).unwrap();
        let renderer = Renderer::new(RenderOptions {
            assets: Some(&assets),
            system_fonts: false,
            ..Default::default()
        })
        .unwrap();
        let mut pdf = Vec::new();
        renderer
            .render_streaming_to(&path, &Config::default(), &mut pdf)
            .unwrap();
        let doc = lopdf::Document::load_mem(&pdf).unwrap();
        assert_eq!(
            page_text(&doc, 1).split_whitespace().collect::<String>(),
            "ABA"
        );
        raster_pdf(dir.path(), &pdf, 240, 120)
    };
    let reference = render(data.clone());
    assert!(
        reference
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|p| **p == [255, 0, 0])
            .count()
            > 250
    );
    // Offset 8 paints a red A, offset 14 its unbounded red brush.
    // Every combination should preserve the A glyph.
    data[offset + 52..offset + 63].copy_from_slice(&paint);
    data[24..28].copy_from_slice(&63u32.to_be_bytes());
    for (mode, source, backdrop) in [(23, 8, 8), (9, 8, 8), (10, 8, 8), (5, 14, 8), (6, 8, 14)] {
        data[offset + 44..offset + 52].copy_from_slice(&[32, 0, 0, source, mode, 0, 0, backdrop]);
        if mode == 23 {
            check_stream_color_font(data.clone());
            continue;
        }
        let pixels = render(data.clone());
        let changed = pixels
            .as_chunks::<3>()
            .0
            .iter()
            .zip(reference.as_chunks::<3>().0)
            .filter(|(a, b)| a != b)
            .count();
        assert!(changed < 300, "mode {mode} changed {changed} pixels");
    }
}

#[test]
fn writer_stream_rejects_deep_colr() {
    let mut data = colr_fixture(true);
    let offset = u32::from_be_bytes(data[20..24].try_into().unwrap()) as usize;
    let glyph = data[offset + 44..offset + 55].to_vec();
    let mut paint = Vec::new();
    for _ in 0..33 {
        paint.extend([32, 0, 0, 19, 23, 0, 0, 8]);
        paint.extend(&glyph);
    }
    paint.extend(glyph);
    let end = 44 + paint.len();
    data[offset + 44..offset + end].copy_from_slice(&paint);
    data[24..28].copy_from_slice(&(end as u32).to_be_bytes());
    let mut assets = fulgur_core::AssetBundle::new();
    assets.add_font_bytes(data).unwrap();
    let options = RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    };
    let (_dir, path) = input("<style>body{font:32px 'Noto Sans'}</style><p>ABA</p>");
    let error = Renderer::new(options)
        .unwrap()
        .render_streaming_to(&path, &Config::default(), &mut Vec::new())
        .unwrap_err();
    assert!(error.to_string().contains("composite depth"), "{error}");
}

#[test]
fn invalid_colr_sibling_rejects_the_page() {
    let (_dir, path) = input("<style>body{font:32px 'Noto Sans'}</style><p>ABA</p>");
    for mode in [11, 12] {
        let mut data = colr_fixture(true);
        let offset = u32::from_be_bytes(data[20..24].try_into().unwrap()) as usize;
        // The first paint is unbounded. The later PaintGlyph is invalid.
        let paint = [
            32, 0, 0, 8, mode, 0, 0, 14, 10, 0, 0, 6, 255, 255, 2, 0, 0, 0x40, 0,
        ];
        data[offset + 44..offset + 63].copy_from_slice(&paint);
        data[24..28].copy_from_slice(&63u32.to_be_bytes());
        let mut assets = fulgur_core::AssetBundle::new();
        assets.add_font_bytes(data).unwrap();
        let renderer = Renderer::new(RenderOptions {
            assets: Some(&assets),
            system_fonts: false,
            ..Default::default()
        })
        .unwrap();
        for tagged in [false, true] {
            let mut out = Vec::new();
            let error = renderer
                .render_streaming_to(&path, &Config::builder().tagged(tagged).build(), &mut out)
                .unwrap_err();
            assert!(error.to_string().contains("invalid layer glyph"), "{error}");
            assert!(!out.windows(9).any(|bytes| bytes == b"startxref"));
        }
    }
}

#[test]
fn writer_stream_checks_colr_per_variation_instance() {
    let mut data = colr_fixture(true);
    let offset = u32::from_be_bytes(data[20..24].try_into().unwrap()) as usize;
    let gid: u16 = u16::from_be_bytes(data[offset + 38..offset + 40].try_into().unwrap());
    // At weight 900 the left clip edge moves past the right edge.
    let mut colr = data[offset..offset + 55].to_vec();
    colr[22..26].copy_from_slice(&55u32.to_be_bytes());
    colr.extend([1, 0, 0, 0, 1]);
    colr.extend(gid.to_be_bytes());
    colr.extend(gid.to_be_bytes());
    colr.extend([0, 0, 12, 2]);
    let words = |values: &[u16]| {
        values
            .iter()
            .flat_map(|a| a.to_be_bytes())
            .collect::<Vec<_>>()
    };
    colr.extend(words(&[0, 0, 700, 1000, 0, 0]));
    colr[30..34].copy_from_slice(&80u32.to_be_bytes());
    colr.extend(words(&[
        1, 0, 12, 1, 0, 22, 1, 1, 0, 0x4000, 0x4000, 4, 1, 1, 0, 800, 0, 0, 0,
    ]));
    data[offset..offset + colr.len()].copy_from_slice(&colr);
    data[24..28].copy_from_slice(&(colr.len() as u32).to_be_bytes());
    let mut fvar = words(&[1, 0, 16, 2, 1, 20, 0, 8]);
    fvar.extend(b"wght");
    fvar.extend(words(&[100, 0, 400, 0, 900, 0, 0, 256]));
    let start = data.len();
    let (records, _) = data[12..12 + 13 * 16].as_chunks_mut::<16>();
    let record = records.last_mut().unwrap();
    assert_eq!(&record[..4], b"post");
    record[..4].copy_from_slice(b"fvar");
    record[8..12].copy_from_slice(&(start as u32).to_be_bytes());
    record[12..].copy_from_slice(&(fvar.len() as u32).to_be_bytes());
    records.sort_by_key(|r| <[u8; 4]>::try_from(&r[..4]).unwrap());
    data.extend(fvar);
    let mut assets = fulgur_core::AssetBundle::new();
    assets.add_font_bytes(data).unwrap();
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap();
    for (weight, suffix) in [(400, ""), (900, ""), (900, SVG_MARK)] {
        let (_dir, path) = input(&format!(
            "<style>body{{font:32px 'Noto Sans'}}</style><p>A</p><p style='font-weight:{weight};font-variation-settings:&quot;wght&quot; {weight}'>A{suffix}</p>"
        ));
        let result = renderer.render_streaming_to(&path, &Config::default(), &mut Vec::new());
        if weight == 400 {
            result.unwrap();
        } else {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("invalid COLR clip")
            );
        }
        if suffix.is_empty() {}
    }
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn writer_stream_nested_colr_sweep() {
    let mut data = colr_fixture(true);
    let offset = u32::from_be_bytes(data[20..24].try_into().unwrap()) as usize;
    let glyph = &data[offset + 44..offset + 50];
    // Two nested A outlines around a sweep extending beyond one turn.
    let mut paint = glyph.to_vec();
    paint.extend([14, 0, 0, 8, 0, 0, 0, 0]);
    paint.extend_from_slice(glyph);
    paint.extend([8, 0, 0, 12]);
    for word in [300u16, 350, 0xa000, 0x6000] {
        paint.extend(word.to_be_bytes());
    }
    paint.push(0);
    for word in [2u16, 0, 0, 0x4000, 0x4000, 0, 0x4000] {
        paint.extend(word.to_be_bytes());
    }
    data[offset + 44..offset + 44 + paint.len()].copy_from_slice(&paint);
    data[24..28].copy_from_slice(&(44 + paint.len() as u32).to_be_bytes());
    check_stream_color_font(data);
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn writer_stream_styled_color_glyphs() {
    let html = r#"<style>@page{size:240px 320px;margin:0}body{margin:0}</style>
<svg width="230" height="310">
<defs><linearGradient id="g"><stop stop-color="blue"/><stop offset="1" stop-color="green"/></linearGradient></defs>
<g font-family="Noto Sans" font-size="60">
<text x="10" y="60" fill="none" stroke="blue" stroke-width="3">AB</text>
<text x="10" y="120" fill="lime" stroke="blue" stroke-width="3">AB</text>
<text x="10" y="180" fill="lime" stroke="blue" stroke-width="3" paint-order="stroke">AB</text>
<text x="10" y="240" fill="url(#g)" stroke="blue" stroke-width="3">AB</text>
<text x="10" y="300" fill="none" stroke="url(#g)" stroke-width="3">AB</text>
</g></svg>"#;
    let mut colr = fulgur_core::AssetBundle::new();
    colr.add_font_bytes(colr_fixture(true)).unwrap();
    for assets in [&colr, &svg_font_assets()] {
        let options = RenderOptions {
            assets: Some(assets),
            system_fonts: false,
            ..Default::default()
        };
        let (_, new, pdf) = shading_rasters_with_options(html, 240, 320, options);
        let text = lopdf::Document::load_mem(&pdf)
            .unwrap()
            .extract_text(&[1])
            .unwrap();
        assert_eq!(text.split_whitespace().collect::<String>(), "ABABABABAB");
        for row in 0..5 {
            let pixels = &new.as_chunks::<3>().0[row * 60 * 240..(row + 1) * 60 * 240];
            let red = pixels.iter().filter(|p| **p == [255, 0, 0]).count();
            let ink = pixels
                .as_chunks::<240>()
                .0
                .iter()
                .flat_map(|line| &line[50..100])
                .filter(|p| **p != [255; 3])
                .count();
            assert!(red > 250 && ink > 180, "row {row} red {red} ink {ink}");
        }
    }
}

#[test]
#[ignore = "requires Noto Color Emoji, qpdf and Poppler"]
fn writer_stream_styled_bitmap_emoji() {
    let html = r#"<!doctype html><meta charset="utf-8"><style>@page{size:240px 120px;margin:0}body{margin:0}</style>
<svg width="230" height="100"><defs><linearGradient id="g"><stop stop-color="blue"/><stop offset="1" stop-color="green"/></linearGradient></defs>
<g font-family="Noto Color Emoji" font-size="48">
<text x="5" y="65" stroke="blue" fill="none">😀</text>
<text x="80" y="65" stroke="url(#g)" fill="none">😀</text>
<text x="155" y="65" stroke="blue" fill="url(#g)" paint-order="stroke">😀</text>
</g></svg>"#;
    let (_, pixels, pdf) = shading_rasters(html, 240, 120);
    assert!(pdf.windows(6).any(|w| w == b"/Type3"));
    for x in [5, 80, 155] {
        let colored = pixels
            .as_chunks::<3>()
            .0
            .as_chunks::<240>()
            .0
            .iter()
            .flat_map(|line| &line[x..x + 65])
            .filter(|rgb| rgb[0].abs_diff(rgb[2]) > 60)
            .count();
        assert!(colored > 500, "x={x} {colored}");
    }
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn writer_stream_colr_stroke_foreground() {
    for v1 in [false, true] {
        let mut data = colr_fixture(v1);
        let base = u32::from_be_bytes(data[20..24].try_into().unwrap()) as usize;
        let palette = base + if v1 { 51 } else { 22 };
        data[palette..palette + 2].copy_from_slice(&u16::MAX.to_be_bytes());
        let mut assets = fulgur_core::AssetBundle::new();
        assets.add_font_bytes(data).unwrap();
        let html = r#"<style>@page{size:240px 120px;margin:0}body{margin:0}</style>
<svg width="230" height="100"><defs><linearGradient id="g"><stop stop-color="blue"/><stop offset="1" stop-color="lime"/></linearGradient></defs>
<g font-family="Noto Sans" font-size="72">
<text x="5" y="80" fill="none" stroke="url(#g)">A</text>
<text x="95" y="80" fill="none" stroke="blue" stroke-opacity=".5">A</text>
</g></svg>"#;
        let (_, pixels, _) = shading_rasters_with_options(
            html,
            240,
            120,
            RenderOptions {
                assets: Some(&assets),
                system_fonts: false,
                ..Default::default()
            },
        );
        let count = |x: usize, predicate: fn(&[u8; 3]) -> bool| {
            pixels
                .as_chunks::<3>()
                .0
                .as_chunks::<240>()
                .0
                .iter()
                .flat_map(|line| &line[x..x + 60])
                .filter(|p| predicate(p))
                .count()
        };
        let green = count(5, |[r, g, b]| *r < 20 && g > b);
        let blue = count(5, |[r, g, b]| *r < 20 && b > g);
        let half = count(95, |[r, g, b]| r == g && r.abs_diff(127) < 3 && *b == 255);
        assert!(
            green > 100 && blue > 100 && half > 250,
            "{green} {blue} {half}"
        );
    }
}

#[test]
#[ignore = "requires Noto Color Emoji, qpdf and Poppler"]
fn writer_stream_bitmap_notdef_stays_native() {
    use skrifa::MetadataProvider;
    let mut data = std::fs::read(
        std::env::var("YUBA_EMOJI_FONT")
            .unwrap_or_else(|_| "/usr/share/fonts/noto/NotoColorEmoji.ttf".into()),
    )
    .unwrap();
    // Keep a real cmap entry so layout selects the font. Substitute the
    // missing glyph at shaping time, between two visible bitmap glyphs.
    let gid = skrifa::FontRef::new(&data)
        .unwrap()
        .charmap()
        .map('🐶')
        .unwrap()
        .to_u32() as u16;
    let mut table = Vec::new();
    let mut words = |v: &[u16]| table.extend(v.iter().flat_map(|x| x.to_be_bytes()));
    words(&[1, 0, 10, 30, 44]);
    words(&[1, 0x4446, 0x4c54, 8, 4, 0, 0, 0xffff, 1, 0]);
    words(&[1, 0x6363, 0x6d70, 8, 0, 1, 0]);
    words(&[1, 4, 1, 0, 1, 8, 2, 8, 1, 0, 1, 1, gid]);
    let n = u16::from_be_bytes(data[4..6].try_into().unwrap()) as usize;
    let rec = data[12..12 + 16 * n]
        .as_chunks_mut::<16>()
        .0
        .iter_mut()
        .find(|r| &r[..4] == b"GSUB")
        .unwrap();
    let start = u32::from_be_bytes(rec[8..12].try_into().unwrap()) as usize;
    assert!(table.len() <= u32::from_be_bytes(rec[12..16].try_into().unwrap()) as usize);
    rec[12..16].copy_from_slice(&(table.len() as u32).to_be_bytes());
    data[start..start + table.len()].copy_from_slice(&table);
    let mut assets = fulgur_core::AssetBundle::new();
    assets.add_font_bytes(data).unwrap();
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap();
    let html = "<meta charset=utf-8><style>@page{size:320px 120px;margin:0}body{margin:0;font:48px 'Noto Color Emoji'}</style>😀🐶🦀";
    let (dir, path) = input(html);
    for tagged in [false, true] {
        let config = Config::builder().tagged(tagged).build();
        let mut bytes = Vec::new();
        renderer
            .render_streaming_to(&path, &config, &mut bytes)
            .unwrap();
        assert!(bytes.windows(6).any(|w| w == b"/Type3"));
        let parsed = lopdf::Document::load_mem(&bytes).unwrap();
        assert_eq!(parsed.catalog().unwrap().has(b"StructTreeRoot"), tagged);
        // Both neighbors are painted, but the substituted glyph has no PNG.
        assert_eq!(
            parsed
                .objects
                .values()
                .filter_map(|o| o.as_stream().ok().map(|stream| &stream.dict))
                .filter(|d| d
                    .get(b"Subtype")
                    .and_then(lopdf::Object::as_name)
                    .is_ok_and(|name| name == b"Image")
                    && d.has(b"SMask"))
                .count(),
            2
        );
        let pdf = dir.path().join("notdef.pdf");
        std::fs::write(&pdf, bytes).unwrap();
        assert!(
            std::process::Command::new("qpdf")
                .args(["--suppress-recovery", "--check"])
                .arg(&pdf)
                .status()
                .unwrap()
                .success()
        );
        let out = std::process::Command::new("pdftotext")
            .arg(&pdf)
            .arg("-")
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8(out.stdout)
                .unwrap()
                .split_whitespace()
                .collect::<String>(),
            "😀🐶🦀"
        );
    }
}

#[test]
fn writer_stream_rejects_missing_color_tables_without_replay() {
    for table in [b"COLR", b"CBDT"] {
        let mut data = colr_fixture(false);
        data[12..16].copy_from_slice(table);
        // Point the second record away from CPAL. The synthetic CBDT
        // header is readable but no CBLC strike index exists either.
        data[28..32].copy_from_slice(b"CXYZ");
        let mut assets = fulgur_core::AssetBundle::new();
        assets.add_font_bytes(data).unwrap();
        let renderer = Renderer::new(RenderOptions {
            assets: Some(&assets),
            system_fonts: false,
            ..Default::default()
        })
        .unwrap();
        for prefix in ["", SVG_MARK] {
            let (_dir, path) = input(&format!(
                "<style>body{{font:32px 'Noto Sans'}}</style>{prefix}<p>ABA</p>"
            ));
            let result = renderer.render_streaming_to(&path, &Config::default(), &mut Vec::new());
            let message = result.unwrap_err().to_string();
            let expected = if table == b"COLR" { "CPAL" } else { "CBLC" };
            assert!(
                message.contains(expected),
                "{table:?} prefix={prefix:?} {message}"
            );
        }
    }
}

#[test]
fn svg_glyphs_check_palette_indices_after_inline_svg() {
    let mut data = colr_fixture(true);
    let offset = u32::from_be_bytes(data[20..24].try_into().unwrap()) as usize;
    data[offset + 51..offset + 53].copy_from_slice(&1u16.to_be_bytes());
    let mut assets = fulgur_core::AssetBundle::new();
    assets.add_font_bytes(data).unwrap();
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap();
    for prefix in ["", SVG_MARK] {
        let (_dir, path) = input(&format!(
            r#"{prefix}<div><svg width="160" height="80"><text x="10" y="60" font-family="Noto Sans" font-size="48">A</text></svg></div>"#
        ));
        let error = renderer
            .render_streaming_to(&path, &Config::default(), &mut Vec::new())
            .unwrap_err();
        assert!(
            error.to_string().contains("invalid palette entry"),
            "{prefix:?} {error}"
        );
    }
}

#[test]
fn writer_stream_missing_face_keeps_asset_error_after_inline_svg() {
    let renderer = Renderer::new(RenderOptions {
        assets: None,
        system_fonts: false,
        ..Default::default()
    })
    .unwrap();
    for prefix in ["", SVG_MARK] {
        let (_dir, path) = input(&format!("{prefix}<p>Hello</p>"));
        let err = renderer
            .render_streaming_to(&path, &Config::default(), &mut Vec::new())
            .unwrap_err();
        assert!(
            matches!(err, fulgur_core::Error::Asset(_)),
            "{prefix}: {err}"
        );
    }
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn native_svg_glyph_callback_reaches_all_page_writers() {
    let assets = svg_font_assets();
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap()
    .with_svg_glyph_renderer(|glyph, surface| {
        assert!(glyph.xml.contains("currentColor"));
        assert_eq!(glyph.foreground, [0, 0, 255]);
        let rect = yuba::geom::Rect::from_xywh(0., -600., 500., 600.).unwrap();
        surface.set_fill(Some(yuba::paint::Color::Rgb(0, 255, 0).into()));
        surface.draw_path(&yuba::geom::PathBuilder::from_rect(rect))?;
        Ok(Some(rect))
    });
    let (dir, path) = input(
        "<html lang=en><title>Color</title><style>@page{size:240px 120px;margin:0}body{margin:0;font:72px/1.5 'Noto Sans';color:blue}</style><body>ABA</body></html>",
    );
    for tagged in [false, true] {
        let config = Config::builder().tagged(tagged).build();
        let mut stream = Vec::new();
        renderer
            .render_streaming_to(&path, &config, &mut stream)
            .unwrap();
        for bytes in [
            stream,
            renderer.render_streaming(&path, &config).unwrap(),
            renderer.render(&path, &config).unwrap(),
        ] {
            let parsed = lopdf::Document::load_mem(&bytes).unwrap();
            assert_eq!(parsed.catalog().unwrap().has(b"StructTreeRoot"), tagged);
            assert_eq!(
                page_text(&parsed, 1).split_whitespace().collect::<String>(),
                "ABA"
            );
            let pdf = dir.path().join("native-glyph.pdf");
            std::fs::write(&pdf, bytes).unwrap();
            assert!(
                std::process::Command::new("qpdf")
                    .args(["--suppress-recovery", "--check"])
                    .arg(&pdf)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
            let out = std::process::Command::new("pdftoppm")
                .args(["-singlefile", "-r", "96"])
                .arg(&pdf)
                .output()
                .unwrap();
            assert!(out.status.success());
            let pixels = out
                .stdout
                .strip_prefix(b"P6\n240 120\n255\n")
                .unwrap()
                .as_chunks::<3>()
                .0;
            assert_eq!(pixels[60 * 240 + 8], [0, 255, 0]);
            assert_eq!(pixels[60 * 240 + 25], [0, 255, 0]);
        }
    }
}

#[test]
fn native_svg_glyph_errors_propagate_with_adjacent_graphics() {
    let assets = svg_font_assets();
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap()
    .with_svg_glyph_renderer(|_, _| Err(std::io::Error::other("custom glyph failed")));
    for suffix in ["", SVG_MARK] {
        let (_dir, path) = input(&format!(
            "<p style=\"font-family:'Noto Sans'\">A{suffix}</p>"
        ));
        for tagged in [false, true] {
            let config = Config::builder().tagged(tagged).build();
            for error in [
                renderer.render(&path, &config).unwrap_err(),
                renderer.render_streaming(&path, &config).unwrap_err(),
            ] {
                let message = error.to_string();
                assert!(message.contains("custom glyph failed"), "{message}");
            }
        }
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn native_svg_glyph_checked_output() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let assets = svg_font_assets();
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap()
    .with_svg_glyph_renderer(|_, surface| {
        CALLS.fetch_add(1, Ordering::Relaxed);
        let rect = yuba::geom::Rect::from_xywh(0., -700., 600., 700.).unwrap();
        surface.set_fill(Some(yuba::paint::Color::Rgb(0, 0, 255).into()));
        surface.draw_path(&yuba::geom::PathBuilder::from_rect(rect))?;
        Ok(Some(rect))
    });
    let (_dir, path) = input(
        "<html lang=en><title>Glyph</title><style>body{font:32px 'Noto Sans'}</style><body><p>ABA</p></body></html>",
    );
    let verifier =
        validation::VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))
            .unwrap();
    let mut bytes = Vec::new();
    let diagnostics = renderer
        .render_checked_streaming_to(
            &path,
            &Config::builder().pdf_ua(true).tagged(true).build(),
            &mut bytes,
            Validation {
                archive: Some(validation::PdfA::A2a),
                mode: validation::Mode::Report,
                verifier,
                attachments: vec![],
            },
        )
        .unwrap();
    assert_eq!(CALLS.load(Ordering::Relaxed), 1);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let raw = String::from_utf8_lossy(&bytes);
    assert!(raw.contains("pdfuaid:part") && raw.contains("pdfaid:part"));
}

#[test]
fn bounded_colr_next_to_svg_uses_native_composite_bounds() {
    let mut data = colr_fixture(true);
    let offset = u32::from_be_bytes(data[20..24].try_into().unwrap()) as usize;
    data.copy_within(offset + 44..offset + 55, offset + 52);
    data[offset + 44..offset + 52].copy_from_slice(&[32, 0, 0, 14, 5, 0, 0, 8]);
    data[24..28].copy_from_slice(&63u32.to_be_bytes());
    let mut assets = fulgur_core::AssetBundle::new();
    assets.add_font_bytes(data).unwrap();
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap();
    for text in [
        "<span style=\"font-family:'Noto Sans'\">A</span>",
        r#"<svg width="160" height="80"><text x="10" y="60" font-family="Noto Sans" font-size="48">A</text></svg>"#,
    ] {
        for (prefix, suffix) in [(SVG_MARK, ""), ("", SVG_MARK)] {
            let html = format!("{prefix}{text}{suffix}");
            let (_dir, path) = input(&html);
            for tagged in [false, true] {
                let config = Config::builder().tagged(tagged).build();
                let mut out = Vec::new();
                renderer
                    .render_streaming_to(&path, &config, &mut out)
                    .unwrap();
                for bytes in [out, renderer.render(&path, &config).unwrap()] {
                    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
                    assert_eq!(page_text(&pdf, 1).trim(), "A");
                    assert_eq!(pdf.catalog().unwrap().has(b"StructTreeRoot"), tagged);
                }
            }
        }
    }
}

#[test]
fn unknown_colr_version_is_rejected_before_replay() {
    let mut data = colr_fixture(true);
    let offset = u32::from_be_bytes(data[20..24].try_into().unwrap()) as usize;
    data[offset..offset + 2].copy_from_slice(&2u16.to_be_bytes());
    let mut assets = fulgur_core::AssetBundle::new();
    assets.add_font_bytes(data).unwrap();
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap();
    for prefix in ["", SVG_MARK] {
        let (_dir, path) = input(&format!(
            "{prefix}<span style=\"font-family:'Noto Sans'\">A</span>"
        ));
        let err = renderer
            .render_streaming_to(&path, &Config::default(), &mut Vec::new())
            .expect_err("unknown COLR");
        assert!(
            err.to_string().contains("unsupported COLR version"),
            "{err}"
        );
    }
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn gradient_composite_glyphs_stay_native_with_tags() {
    let (dir, path) = input(
        "<html lang=en><title>Report</title><style>@page{size:240px 120px;margin:0}body{margin:0;font:72px/1.5 'Noto Sans';color:blue}</style>ABA</html>",
    );
    for mode in [9, 10, 11, 12] {
        let assets = gradient_composite_font(mode, false);
        let renderer = Renderer::new(RenderOptions {
            assets: Some(&assets),
            system_fonts: false,
            ..Default::default()
        })
        .unwrap();
        for tagged in [false, true] {
            let mut pdf = Vec::new();
            renderer
                .render_streaming_to(&path, &Config::builder().tagged(tagged).build(), &mut pdf)
                .unwrap();
            let parsed = lopdf::Document::load_mem(&pdf).unwrap();
            assert_eq!(parsed.catalog().unwrap().has(b"StructTreeRoot"), tagged);
            assert_eq!(
                page_text(&parsed, 1).split_whitespace().collect::<String>(),
                "ABA"
            );
            let raster = raster_pdf(dir.path(), &pdf, 240, 120);
            let pixels = raster.as_chunks::<3>().0;
            // Atop and Xor keep 1/2 alpha here. Plus sums 1/4 and 1/2.
            let green = if mode == 12 { 64u8 } else { 127u8 };
            let mut red = 0;
            let mut blue = 0;
            for row in pixels.as_chunks::<240>().0 {
                for &[r, g, b] in &row[..45] {
                    if g.abs_diff(green) <= 4 {
                        red += usize::from(r.saturating_sub(b) > 20);
                        blue += usize::from(b.saturating_sub(r) > 10);
                    }
                }
            }
            assert!(red > 30 && blue > 30, "mode {mode}, red {red}, blue {blue}");
        }
    }
}

fn gradient_composite_font(mode: u8, mixed: bool) -> fulgur_core::AssetBundle {
    let mut data = colr_fixture(true);
    let offset = u32::from_be_bytes(data[20..24].try_into().unwrap()) as usize;
    let glyph = data[offset + 44..offset + 50].to_vec();
    let mut paint = vec![32, 0, 0, 8, mode, 0, 0, 19];
    if mode == 10 {
        paint.swap(3, 7);
    }
    // Quarter-red on top of a half-transparent red-to-foreground gradient.
    paint.extend(&glyph);
    paint.extend([2, 0, 0, 0x10, 0]);
    if mixed {
        // Place the gradient over a second red layer with 1/8 opacity.
        paint.extend([32, 0, 0, 19, 3, 0, 0, 8]);
        paint.extend(&glyph);
        paint.extend([2, 0, 0, 0x08, 0]);
    }
    paint.extend(&glyph);
    paint.extend([4, 0, 0, 16]);
    paint.extend(
        // Keep both endpoint colors visible after adding red.
        [160u16, 0, 440, 0, 160, 1000]
            .into_iter()
            .flat_map(u16::to_be_bytes),
    );
    paint.push(0);
    paint.extend(
        [2u16, 0, 0, 0x2000, 0x4000, 0xffff, 0x2000]
            .into_iter()
            .flat_map(u16::to_be_bytes),
    );
    data[offset + 44..offset + 44 + paint.len()].copy_from_slice(&paint);
    data[24..28].copy_from_slice(&((44 + paint.len()) as u32).to_be_bytes());
    let mut assets = fulgur_core::AssetBundle::new();
    assets.add_font_bytes(data).unwrap();
    assets
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF, qpdf and Poppler"]
fn checked_composite_glyphs_keep_structure_and_alpha() {
    let (dir, path) = input(
        "<html lang=en><title>Report</title><style>@page{size:240px 120px;margin:0}body{margin:0;font:72px/1.5 'Noto Sans';color:blue}</style><p style='margin:0'>ABA</p></html>",
    );
    for (mode, green) in [(9, 112), (10, 112), (11, 127), (12, 64)] {
        let assets = gradient_composite_font(mode, mode < 11);
        let renderer = Renderer::new(RenderOptions {
            assets: Some(&assets),
            system_fonts: false,
            ..Default::default()
        })
        .unwrap()
        .with_verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            Some(validation::PdfA::A2u),
        );
        let mut pdf = Vec::new();
        renderer
            .render_streaming_to(&path, &Config::builder().pdf_ua(true).build(), &mut pdf)
            .unwrap();
        let parsed = lopdf::Document::load_mem(&pdf).unwrap();
        assert!(parsed.catalog().unwrap().has(b"StructTreeRoot"));
        assert_eq!(
            page_text(&parsed, 1).split_whitespace().collect::<String>(),
            "ABA"
        );
        let raster = raster_pdf(dir.path(), &pdf, 240, 120);
        let count = raster
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|pixel| pixel[1].abs_diff(green) <= 4)
            .count();
        assert!(count > 300, "mode {mode} matched {count} pixels");
    }
}

#[test]
#[ignore = "requires Poppler and qpdf"]
fn css_hard_edges_keep_native_shading_and_tags() {
    let html = r#"<style>@page{size:200px 160px;margin:0}body{margin:0}div{height:40px}
    #a{background:linear-gradient(to right,red 40%,blue 40%)}
    #b{background:radial-gradient(circle 40px,red 50%,blue 50%)}
    #c{background:conic-gradient(red 50%,blue 50%)}
    #d{background:repeating-linear-gradient(to right,rgba(255,0,0,.5) 0px,rgba(255,0,0,.5) 10px,blue 10px,blue 20px)}</style>
    <div id="a"></div><div id="b"></div><div id="c"></div><div id="d"></div>"#;
    let bytes = via_writer(
        html,
        &Config::builder().tagged(true).build(),
        Default::default(),
    );
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert!(pdf.catalog().unwrap().has(b"StructTreeRoot"));
    let dir = tempfile::tempdir().unwrap();
    let raster = raster_pdf(dir.path(), &bytes, 200, 160);
    for x in [8, 11, 18, 21, 188, 191] {
        let i = (200 * 140 + x) * 3;
        let pixel = &raster[i..i + 3];
        if x % 20 < 10 {
            assert!(
                matches!(pixel, [255, 126..=129, 126..=129]),
                "{x}: {pixel:?}"
            );
        } else {
            assert_eq!(pixel, [0, 0, 255], "{x}");
        }
    }
    for (x, y, red) in [
        (78, 20, true),
        (81, 20, false),
        (118, 60, true),
        (121, 60, false),
        (130, 110, true),
        (70, 110, false),
    ] {
        let i = (200 * y + x) * 3;
        assert_eq!(
            &raster[i..i + 3],
            if red { &[255, 0, 0] } else { &[0, 0, 255] },
            "{x},{y}"
        );
    }
}

#[test]
fn native_pdf_settings_cover_all_versions_and_output_paths() {
    let (_dir, path) = input("<html lang=en><p>Body</p></html>");
    for version in [
        PdfVersion::V1_4,
        PdfVersion::V1_5,
        PdfVersion::V1_6,
        PdfVersion::V1_7,
        PdfVersion::V2_0,
    ] {
        let renderer = Renderer::new(RenderOptions::default())
            .unwrap()
            .with_pdf_settings(PdfSettings {
                version,
                compress_content_streams: false,
                xmp_metadata: false,
                ..Default::default()
            });
        let config = Config::builder().tagged(true).build();
        let mut pipe = Vec::new();
        renderer
            .render_streaming_to(&path, &config, &mut pipe)
            .unwrap();
        for data in [
            pipe,
            renderer.render(&path, &config).unwrap(),
            renderer.render_streaming(&path, &config).unwrap(),
        ] {
            let (major, minor) = version.numbers();
            assert!(data.starts_with(format!("%PDF-{major}.{minor}").as_bytes()));
            let pdf = lopdf::Document::load_mem(&data).unwrap();
            assert_eq!(page_text(&pdf, 1).trim(), "Body");
            assert!(pdf.catalog().unwrap().has(b"StructTreeRoot"));
            assert!(!pdf.catalog().unwrap().has(b"Metadata"));
            let contents = pdf.get_page_contents(pdf.get_pages()[&1]);
            assert!(
                !pdf.get_object(contents[0])
                    .unwrap()
                    .as_stream()
                    .unwrap()
                    .dict
                    .has(b"Filter")
            );
        }
    }
}

#[test]
fn native_pdf_settings_reject_disabled_tagging_before_input() {
    let mut bytes = Vec::new();
    let renderer = Renderer::new(RenderOptions::default())
        .unwrap()
        .with_pdf_settings(PdfSettings {
            enable_tagging: false,
            ..Default::default()
        });
    let error = renderer
        .render_generated_streaming_to(
            None,
            &Config::builder().tagged(true).build(),
            &mut bytes,
            |_| panic!("consumed input"),
        )
        .unwrap_err();
    assert!(error.to_string().contains("tagging"));
    assert!(bytes.is_empty());
}

#[test]
fn unbounded_colr_rejects_without_replaying_the_page() {
    let mut data = colr_fixture(true);
    let offset = u32::from_be_bytes(data[20..24].try_into().unwrap()) as usize;
    data.copy_within(offset + 44..offset + 55, offset + 52);
    data[offset + 44..offset + 52].copy_from_slice(&[32, 0, 0, 8, 11, 0, 0, 14]);
    data[24..28].copy_from_slice(&63u32.to_be_bytes());
    let mut assets = fulgur_core::AssetBundle::new();
    assets.add_font_bytes(data).unwrap();
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap();
    for content in [
        "<span style=\"font-family:'Noto Sans'\">A</span>",
        r#"<svg width="160" height="80"><text x="10" y="60" font-family="Noto Sans" font-size="48">A</text></svg>"#,
    ] {
        let html = format!("<span style=\"font-family:'Noto Sans'\">BBB</span>{content}");
        let (_dir, path) = input(&html);
        for tagged in [false, true] {
            let config = Config::builder().tagged(tagged).build();
            let mut out = Vec::new();
            let err = renderer
                .render_streaming_to(&path, &config, &mut out)
                .unwrap_err();
            assert!(err.to_string().contains("unbounded COLR brush"), "{err}");
            assert!(!out.windows(9).any(|s| s == b"startxref"));
            assert!(renderer.render_html(&html, None, &config).is_err());
        }
    }
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn svg_miter_clip_keeps_the_clipped_join_in_vector_output() {
    let html = r##"<style>@page{size:140px 100px;margin:0}body{margin:0}svg{display:block}</style>
    <svg width="140" height="100">
    <defs><linearGradient id="g"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient></defs>
    <g fill="none" stroke-linejoin="miter-clip" stroke-width="12" stroke-miterlimit="2">
    <path d="M10 85L30 30L50 85" stroke="red"/>
    <path d="M70 85L90 30L110 85" stroke="url(#g)" stroke-opacity=".5"/>
    <path d="M5 95H135" stroke="blue" stroke-width="4" stroke-dasharray="10 10"/>
    <g transform="translate(120 8)" stroke-width="6" stroke="red" fill="blue">
    <path d="M0 0h16v16H0Z"/>
    <path d="M0 24h16v16H0Z" paint-order="stroke fill"/>
    </g></g></svg>"##;
    let (dir, path) = input(html);
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    for tagged in [false, true] {
        let config = Config::builder().tagged(tagged).build();
        let mut out = Vec::new();
        renderer
            .render_streaming_to(&path, &config, &mut out)
            .unwrap();
        for pdf in [out, renderer.render_html(html, None, &config).unwrap()] {
            let doc = lopdf::Document::load_mem(&pdf).unwrap();
            assert!(!doc.objects.values().any(|v| v.as_stream().is_ok_and(|s| {
                s.dict
                    .get(b"Subtype")
                    .is_ok_and(|o| o.as_name().is_ok_and(|name| name == b"Image"))
            })));
            let pixels = raster_pdf(dir.path(), &pdf, 140, 100);
            for (x, y, want) in [
                (30, 16, [255; 3]),
                (30, 21, [255, 0, 0]),
                (30, 60, [255; 3]),
                (90, 21, [191, 127, 191]),
                (10, 95, [0, 0, 255]),
                (20, 95, [255; 3]),
                (121, 16, [255, 0, 0]),
                (121, 40, [0, 0, 255]),
            ] {
                let rgb = pixels.as_chunks::<3>().0[y * 140 + x];
                assert!(
                    rgb.into_iter().zip(want).all(|(v, t)| v.abs_diff(t) < 7),
                    "{x} {y} {rgb:?}"
                );
            }
        }
    }
}

#[test]
fn deferred_margin_artifact_follows_slot_and_pdf_version() {
    for (slots, expected) in [
        ("@top-center{content:counter(pages)}", Some("Header")),
        ("@bottom-center{content:counter(pages)}", Some("Footer")),
        (
            "@top-left{content:'Title'}@top-right{content:counter(pages)}",
            Some("Header"),
        ),
        (
            "@top-center{content:'Title'}@bottom-center{content:counter(pages)}",
            None,
        ),
    ] {
        let html = long_input(
            &format!(
                "<style>@page{{size:300px 200px;margin:40px;{slots}}}p{{break-after:page}}</style>"
            ),
            4,
            |i| format!("<p>Page {i}</p>"),
        );
        let (_dir, path) = input(&html);
        for version in [PdfVersion::V1_6, PdfVersion::V1_7, PdfVersion::V2_0] {
            let renderer = Renderer::new(RenderOptions::default())
                .unwrap()
                .with_pdf_settings(PdfSettings {
                    version,
                    compress_content_streams: false,
                    ..Default::default()
                });
            let mut bytes = Vec::new();
            renderer
                .render_streaming_to(&path, &Config::builder().tagged(true).build(), &mut bytes)
                .unwrap();
            let pdf = lopdf::Document::load_mem(&bytes).unwrap();
            let pages = pdf.get_pages();
            assert_eq!(pages.len(), 5);
            let content = pdf.get_page_content(pages[&1]);
            let text = String::from_utf8_lossy(&content);
            let (prefix, _) = text
                .split_once("/FulgurMarginBoxes Do")
                .unwrap_or_else(|| panic!("{text}"));
            assert!(prefix.contains("/Type /Pagination"), "{prefix}");
            for kind in ["Header", "Footer"] {
                assert_eq!(
                    prefix.contains(&format!("/Subtype /{kind}")),
                    version >= PdfVersion::V1_7 && expected == Some(kind),
                    "{slots} {version:?} {prefix}"
                );
            }
        }
    }
}

#[test]
fn writer_stream_solid_rectangles_use_compound_paths() {
    let html = "<style>@page{size:400px 300px;margin:20px}div{background:#0080ff;border:6px double #bf3010;padding:12px}</style><div>solid</div>";
    let bytes = via_writer(html, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let content = pdf.get_page_content(pdf.get_pages()[&1]);
    let ops = lopdf::content::Content::decode(&content)
        .unwrap()
        .operations;
    let operators: Vec<_> = ops.iter().map(|op| op.operator.as_str()).collect();
    assert_eq!(
        operators
            .windows(3)
            .filter(|w| *w == ["re", "re", "f*"])
            .count(),
        2,
        "{operators:?}"
    );
    assert!(operators.windows(2).any(|w| w == ["re", "f"]));
    assert!(pdf.extract_text(&[1]).unwrap().contains("solid"));
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn svg_text_miter_clip_retains_text_and_paint_order() {
    let (dir, _) = input("");
    for (html, width, height, text) in [
        (SVG_TEXT_LINES, 320, 200, "StrokeBothFirst"),
        (SVG_TEXT_INK, 340, 240, "GradientStrokeBoth"),
    ] {
        let html = html.replace(
            "<text ",
            "<text stroke-linejoin='miter-clip' stroke-miterlimit='1.2' ",
        );
        for tagged in [true, false] {
            let pdf = via_writer(
                &html,
                &Config::builder().tagged(tagged).build(),
                Default::default(),
            );
            let doc = lopdf::Document::load_mem(&pdf).unwrap();
            assert_eq!(
                doc.extract_text(&[1])
                    .unwrap()
                    .split_whitespace()
                    .collect::<String>(),
                text
            );
            let data = doc.get_page_content(doc.get_pages()[&1]);
            let ops = lopdf::content::Content::decode(&data).unwrap().operations;
            assert!(!ops.iter().any(|op| op.operator == "S"
                || (op.operator == "Tr" && matches!(op.operands[0].as_i64(), Ok(1 | 2)))));
            assert!(ops.iter().filter(|op| op.operator == "f").count() >= 6);
            let pixels = raster_pdf(dir.path(), &pdf, width, height);
            let pixels = pixels.as_chunks::<3>().0;
            let rows = if width == 320 {
                [(16, 48), (67, 101), (120, 157)]
            } else {
                [(10, 55), (76, 126), (152, 202)]
            };
            for (y0, y1) in rows {
                let row = &pixels[y0 * width..y1 * width];
                assert!(
                    row.iter()
                        .filter(|rgb| rgb.iter().min().unwrap() < &150)
                        .count()
                        > 50
                );
            }
        }
    }
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn svg_text_miter_clip_paints_in_requested_order() {
    let (dir, _) = input("");
    for (order, expected) in [("fill stroke", ["BT", "f"]), ("stroke fill", ["f", "BT"])] {
        let html = format!(
            r#"<style>@page{{size:140px 120px;margin:0}}body{{margin:0}}</style>
        <svg width="140" height="120"><text x="20" y="90" font-size="80" fill="blue"
         stroke="red" stroke-width="6" stroke-linejoin="miter-clip" stroke-miterlimit="1.1"
         stroke-dasharray="19 4 7" stroke-dashoffset="-5" paint-order="{order}">A</text></svg>"#
        );
        let pdf = via_writer(&html, &Config::default(), Default::default());
        let doc = lopdf::Document::load_mem(&pdf).unwrap();
        let data = doc.get_page_content(doc.get_pages()[&1]);
        let decoded = lopdf::content::Content::decode(&data).unwrap();
        let order: Vec<_> = decoded
            .operations
            .iter()
            .map(|op| op.operator.as_str())
            .filter(|op| matches!(*op, "f" | "BT"))
            .collect();
        assert_eq!(order, expected);
        assert_eq!(doc.extract_text(&[1]).unwrap().trim(), "A");
        let pixels = raster_pdf(dir.path(), &pdf, 140, 120);
        let pixels = pixels.as_chunks::<3>().0;
        for color in [[255, 0, 0], [0, 0, 255]] {
            assert!(pixels.iter().filter(|rgb| **rgb == color).count() > 30);
        }
    }
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn sharp_rectangular_shadows_keep_their_holes_and_offsets() {
    let (dir, _) = input("");
    let html = "<style>@page{size:120px 100px;margin:0}body{margin:20px}div{width:60px;height:50px;box-shadow:10px 8px blue,inset 6px 5px red}</style><div></div>";
    let bytes = via_writer(
        html,
        &Config::builder().tagged(true).build(),
        Default::default(),
    );
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let content = pdf.get_page_content(pdf.get_pages()[&1]);
    let ops = lopdf::content::Content::decode(&content)
        .unwrap()
        .operations;
    assert!(
        ops.windows(3)
            .any(|w| w[0].operator == "re" && w[1].operator == "re" && w[2].operator == "f*")
    );
    let pixels = raster_pdf(dir.path(), &bytes, 120, 100);
    for (x, y, rgb) in [
        (23, 45, [255, 0, 0]),
        (50, 22, [255, 0, 0]),
        (50, 45, [255; 3]),
        (85, 45, [0, 0, 255]),
        (50, 75, [0, 0, 255]),
        (95, 45, [255; 3]),
    ] {
        assert_eq!(pixels.as_chunks::<3>().0[y * 120 + x], rgb, "{x} {y}");
    }
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn dense_svg_patterns_obey_offset_orientation_and_group_clip() {
    let html = "<style>@page{size:200px 160px;margin:0}body{margin:0}div{width:160px;height:120px;background:url(tile.svg) 4px 2px/16px 12px repeat;transform:translate(12px,10px);opacity:.5}</style><div></div>";
    let (dir, path) = input(html);
    std::fs::write(dir.path().join("tile.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="12"><rect width="16" height="6" fill="red"/><rect y="6" width="16" height="6" fill="blue"/></svg>"#).unwrap();
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    for (tagged, mark, raster) in [
        (false, "", false),
        (true, "", false),
        (false, SVG_MARK, false),
        (false, "", true),
    ] {
        let mode = if raster {
            "<style>div{--raikiri-svg-rendering:raster}</style>"
        } else {
            ""
        };
        std::fs::write(&path, format!("{mode}{html}{mark}")).unwrap();
        let config = Config::builder().tagged(tagged).build();
        let mut bytes = Vec::new();
        renderer
            .render_streaming_to(&path, &config, &mut bytes)
            .unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains("/PatternType 1"));
        if mark.is_empty() {
            assert_eq!(
                String::from_utf8_lossy(&bytes).contains("/Subtype /Image"),
                raster
            );
        }
        let pixels = raster_pdf(dir.path(), &bytes, 200, 160);
        for (x, y, want) in [
            (5, 15, [255; 3]),
            (24, 15, [255, 127, 127]),
            (24, 21, [127, 127, 255]),
            (152, 111, [255, 127, 127]),
            (180, 111, [255; 3]),
        ] {
            let rgb = pixels.as_chunks::<3>().0[y * 200 + x];
            assert!(
                rgb.into_iter().zip(want).all(|(v, t)| v.abs_diff(t) < 6),
                "{x} {y} {rgb:?}"
            );
        }
    }
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn vector_tile_keeps_gradient_and_nested_opacity_in_cell_space() {
    let html = "<style>@page{size:240px 200px;margin:0}body{margin:0}div{margin-left:40px;width:180px;height:160px;background:url(tile.svg) 0 0/20px 16px repeat}</style><div></div>";
    let (dir, path) = input(html);
    std::fs::write(dir.path().join("tile.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="16"><defs><linearGradient id="g"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient></defs><g opacity=".5"><rect width="20" height="16" fill="url(#g)"/><rect width="20" height="4" fill="lime"/></g></svg>"#).unwrap();
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    let mut bytes = Vec::new();
    renderer
        .render_streaming_to(&path, &Config::builder().tagged(true).build(), &mut bytes)
        .unwrap();
    let raw = String::from_utf8_lossy(&bytes);
    assert_eq!(raw.matches("/PatternType 1").count(), 1);
    assert_eq!(raw.matches("/ShadingType 2").count(), 1);
    assert!(!raw.contains("/Subtype /Image"));
    let pixels = raster_pdf(dir.path(), &bytes, 240, 200);
    let sample = |x: usize, y: usize| pixels.as_chunks::<3>().0[y * 240 + x];
    assert_eq!(sample(35, 10), [255; 3]);
    for (x, y) in [(40, 0), (180, 128)] {
        let [r, g, b] = sample(x + 10, y + 2);
        assert!(
            r.abs_diff(127) < 5 && g == 255 && b.abs_diff(127) < 5,
            "{r} {g} {b}"
        );
        let left = sample(x + 3, y + 10);
        let right = sample(x + 16, y + 10);
        assert!(
            left[0] > 210 && left[2] < 170 && right[2] > 210 && right[0] < 170,
            "{left:?} {right:?}"
        );
    }
}

#[test]
fn image_cache_exhaustion_aborts_instead_of_omitting_content() {
    struct UnreachableVerifier;
    impl std::io::Write for UnreachableVerifier {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl validation::Verifier for UnreachableVerifier {
        fn verify(self, _: validation::Targets) -> std::io::Result<Vec<validation::Diagnostic>> {
            panic!("an incomplete document must not be validated")
        }
    }
    let dot = super::assets_tests::dot_png();
    let mut assets = fulgur_core::AssetBundle::new();
    for i in 0..=256 {
        assets.add_image(format!("{i}.png"), dot.clone());
    }
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap();
    let config = Config::default();
    for background in [true, false] {
        let body = |i| {
            if background {
                format!("<p style='height:8px;background:url({i}.png) no-repeat'></p>")
            } else {
                format!("<p><img src='{i}.png'></p>")
            }
        };
        let (_dir, path) = input(&long_input(PAGE_CSS, 255, body));
        let mut out = Vec::new();
        renderer
            .render_streaming_to(&path, &config, &mut out)
            .unwrap();
        let pdf = lopdf::Document::load_mem(&out).unwrap();
        let pages = pdf.get_pages();
        assert_eq!(pages.len(), 256);
        for id in pages.into_values() {
            let content = pdf.get_page_content(id);
            let operations = lopdf::content::Content::decode(&content)
                .unwrap()
                .operations;
            assert!(operations.iter().any(|op| op.operator == "Do"));
        }

        std::fs::write(&path, long_input(PAGE_CSS, 256, body)).unwrap();
        out.clear();
        let streamed = renderer.render_streaming_to(&path, &config, &mut out);
        assert!(!out.ends_with(b"%%EOF\n"));
        assert!(out.windows(6).any(|w| w == b"stream"));
        out.clear();
        let checked = renderer.render_checked_streaming_to(
            &path,
            &config,
            &mut out,
            Validation {
                attachments: vec![],
                archive: Some(validation::PdfA::A2b),
                mode: validation::Mode::Report,
                verifier: UnreachableVerifier,
            },
        );
        assert!(!out.ends_with(b"%%EOF\n"));
        let batch = renderer.render(&path, &config);
        for error in [
            streamed.unwrap_err(),
            batch.unwrap_err(),
            checked.unwrap_err(),
        ] {
            assert!(
                error.to_string().contains(if background {
                    "image resource limit"
                } else {
                    "image cache resource limit"
                }),
                "{error}"
            );
        }
    }
}

#[test]
fn external_annotations_arrive_before_eof_in_mixed_reading_order() {
    check_early_annotations(false);
}

#[test]
fn tagged_external_annotations_arrive_before_eof_in_mixed_reading_order() {
    check_early_annotations(true);
}

fn check_early_annotations(tagged: bool) {
    use std::cell::RefCell;
    let html = long_input(PAGE_CSS, 8, |i| match i {
        0 => concat!(
            "<p><a href='#end'>later</a> <a href='https://example.org/early'>web</a> ",
            "<a href='#missing'>skip</a> <a href='https://example.org/last'>last</a> ",
            "<a href='#middle'>mid</a></p>"
        )
        .into(),
        4 => "<p id='middle'>middle</p>".into(),
        8 => "<p id='end'>done</p>".into(),
        _ => format!("<p><a href='https://example.org/page{i}'>page {i}</a></p>"),
    });
    let bytes = RefCell::new(Vec::new());
    Renderer::new(RenderOptions::default())
        .unwrap()
        .render_generated_streaming_to(
            None,
            &Config::builder().tagged(tagged).build(),
            &mut Capture(&bytes),
            |input| {
                // A pipe reader can hand us several short reads and block
                // exactly at the layout checkpoint. No flush or EOF yet.
                for chunk in html.as_bytes()[..65536].chunks(8192) {
                    input.write_all(chunk)?;
                }
                let out = bytes.borrow();
                let early = String::from_utf8_lossy(&out);
                assert!(early.contains("/Type /Page"));
                assert!(early.contains("https://example.org/early"));
                assert!(early.contains("https://example.org/last"));
                if tagged {
                    assert!(early.contains("/StructParent "));
                    assert!(early.contains("/Contents (web)"));
                }
                assert!(!early.contains("/GoTo"));
                drop(out);
                input.write_all(&html.as_bytes()[65536..])?;
                Ok(())
            },
        )
        .unwrap();
    let bytes = bytes.into_inner();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let mut strict = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut strict)
            .get_all_pages()
            .unwrap()
            .len(),
        9
    );
    assert!(!strict.any_warnings());
    let pages = pdf.get_pages();
    let page = pdf.get_dictionary(pages[&1]).unwrap();
    let annotations = pdf
        .dereference(page.get(b"Annots").unwrap())
        .unwrap()
        .1
        .as_array()
        .unwrap();
    assert_eq!(annotations.len(), 4);
    for annotation in annotations {
        let entry = pdf.dereference(annotation).unwrap().1.as_dict().unwrap();
        assert_eq!(entry.has(b"StructParent"), tagged);
    }
    let action = |i: usize| {
        pdf.dereference(&annotations[i])
            .unwrap()
            .1
            .as_dict()
            .unwrap()
            .get(b"A")
            .unwrap()
            .as_dict()
            .unwrap()
    };
    for (i, page) in [(0, 9), (3, 5)] {
        let dest = pdf
            .dereference(action(i).get(b"D").unwrap())
            .unwrap()
            .1
            .as_array()
            .unwrap();
        assert_eq!(dest[0].as_reference().unwrap(), pages[&page]);
    }
    for (i, url) in [
        (1, "https://example.org/early"),
        (2, "https://example.org/last"),
    ] {
        assert_eq!(
            action(i).get(b"URI").unwrap().as_str().unwrap(),
            url.as_bytes()
        );
    }
}

#[test]
fn repeated_internal_targets_share_one_destination() {
    let html = "<style>p{break-after:page}</style><p><a href='#end'>one</a> <a href='#missing'>missing</a> <a href='https://example.org'>outside</a> <a href='#end'>two</a></p><p><a href='#end'>three</a></p><div id='end'>end</div>";
    for tagged in [false, true] {
        let bytes = via_writer(
            html,
            &Config::builder().tagged(tagged).build(),
            Default::default(),
        );
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        let pages = pdf.get_pages();
        let mut targets = Vec::new();
        for (number, kinds) in [(1, &["GoTo", "URI", "GoTo"][..]), (2, &["GoTo"][..])] {
            let page = pdf.get_dictionary(pages[&number]).unwrap();
            let annotations = page.get_deref(b"Annots", &pdf).unwrap().as_array().unwrap();
            assert_eq!(annotations.len(), kinds.len());
            for (annotation, kind) in annotations.iter().zip(kinds) {
                let link = pdf
                    .get_dictionary(annotation.as_reference().unwrap())
                    .unwrap();
                assert_eq!(link.has(b"StructParent"), tagged);
                let action = link.get(b"A").unwrap().as_dict().unwrap();
                assert_eq!(
                    action.get(b"S").unwrap().as_name().unwrap(),
                    kind.as_bytes()
                );
                if *kind == "GoTo" {
                    targets.push(action.get(b"D").unwrap().as_reference().unwrap());
                }
            }
        }
        assert_eq!(targets, [targets[0]; 3]);
        let dest = pdf.get_object(targets[0]).unwrap().as_array().unwrap();
        assert_eq!(dest[0].as_reference().unwrap(), pages[&3]);
    }
}

#[test]
fn writer_stream_omits_outlines_beyond_fractional_page_clips() {
    let html = format!(
        "<style>body{{font:14px/1.4 sans-serif}}p{{margin:0}}p+p{{break-before:page}}</style>{}",
        "<p>Outside</p>".repeat(600)
    );
    let bytes = via_writer(&html, &Config::default(), Default::default());
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    for (number, id) in pdf.get_pages() {
        let content = pdf.get_page_content(id);
        assert!(
            !String::from_utf8_lossy(&content).contains(" c\n"),
            "page {number}"
        );
    }
}

#[test]
fn short_producer_writes_reach_the_parser_at_input_boundaries() {
    let renderer = Renderer::new(RenderOptions::default()).unwrap();
    for (boundary, flush) in [(1024, false), (1024, true), (65536, true)] {
        let mut delivered = false;
        let result = renderer.render_generated_streaming_to(
            None,
            &Config::default(),
            &mut Vec::new(),
            |input| {
                input.write_all(b"<body>")?;
                if flush {
                    input.flush()?;
                }
                input.write_all(&vec![b' '; boundary - 7])?;
                input.write_all(&[0xff])?;
                delivered = true;
                Ok(())
            },
        );
        assert!(
            !delivered,
            "producer continued past invalid UTF-8 at {boundary}"
        );
        assert!(result.is_err());
    }
}

#[test]
fn running_count_omits_suppressed_and_unresolved_links() {
    let html = running_count_input(4).replace(
        "</style>",
        "@page:first { @top-center { content:none } }</style>",
    );
    let config = Config::builder().tagged(true).build();
    for missing in [false, true] {
        let input = if missing {
            html.replace("href='#end'", "href='#missing'")
        } else {
            html.clone()
        };
        let (batch, streamed) = both(&input, &config);
        for data in [batch, streamed] {
            let pdf = lopdf::Document::load_mem(&data).unwrap();
            let pages = pdf.get_pages();
            assert_eq!(pages.len(), 5);
            for (&number, &id) in &pages {
                let links = pdf.get_page_annotations(id).unwrap();
                if number == 1 || missing {
                    assert!(links.is_empty(), "unexpected link on page {number}");
                } else {
                    assert_eq!(links.len(), 1);
                    assert!(links[0].has(b"StructParent"));
                    assert_eq!(destinations(&pdf, number), [pages[&5]]);
                }
            }
        }
    }
}

fn running_count_input(last: usize) -> String {
    long_input(
        "<style>@page { size:300px 200px; margin:40px;
        @top-center { content:element(header) }
        @bottom-center { content:counter(pages) } }
        body,p { margin:0 } p { break-after:page }
        header { position:running(header); background:#ff0000; width:60px; height:20px }
        header a { display:block; background:#008000; width:25px; height:12px }
        </style>",
        last,
        |i| match i {
            0 => "<header><a href='#end' aria-label='Last'></a></header><p>First</p>".into(),
            n if n == last => "<p id=end>Last</p>".into(),
            _ => format!("<p>Page {i}</p>"),
        },
    )
}

#[test]
fn running_count_without_links_needs_no_annotation_arrays() {
    let html = running_count_input(4).replace(
        "<a href='#end' aria-label='Last'></a>",
        "<span><b>Head</b></span>",
    );
    for tagged in [false, true] {
        let config = Config::builder().tagged(tagged).build();
        for body_link in [false, true] {
            let input = if body_link {
                html.replace("<p>First</p>", "<p><a href='#end'>First</a></p>")
            } else {
                html.clone()
            };
            let bytes = via_writer(&input, &config, Default::default());
            let pdf = lopdf::Document::load_mem(&bytes).unwrap();
            let pages = pdf.get_pages();
            assert_eq!(pages.len(), 5);
            assert!(margin_text(&pdf, 1).contains("Head"));
            for (&n, &id) in &pages {
                if body_link && n == 1 {
                    assert_eq!(destinations(&pdf, n), [pages[&5]]);
                } else {
                    assert!(!pdf.get_dictionary(id).unwrap().has(b"Annots"), "page {n}");
                }
            }
        }
    }
}

#[test]
fn running_count_links_skip_the_first_occurrence_page() {
    let html = running_count_input(4).replace(
        "content:element(header)",
        "width:60px; content:element(header, first-except)",
    );
    let bytes = via_writer(
        &html,
        &Config::builder().tagged(true).build(),
        Default::default(),
    );
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let pages = pdf.get_pages();
    assert_eq!(pages.len(), 5);
    assert!(destinations(&pdf, 1).is_empty());
    for n in 2..=5 {
        assert_eq!(destinations(&pdf, n), [pages[&5]]);
        assert!(pdf.get_page_annotations(pages[&n]).unwrap()[0].has(b"StructParent"));
    }
}

#[test]
fn running_count_preserves_links_after_complex_header_content() {
    let prefix = "<span></span>".repeat(80);
    let html = running_count_input(4).replace("<header>", &format!("<header>{prefix}"));
    let bytes = via_writer(
        &html,
        &Config::builder().tagged(true).build(),
        Default::default(),
    );
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let pages = pdf.get_pages();
    assert_eq!(pages.len(), 5);
    for (&n, &id) in &pages {
        assert_eq!(destinations(&pdf, n), [pages[&5]]);
        assert!(pdf.get_page_annotations(id).unwrap()[0].has(b"StructParent"));
    }
}

#[test]
fn running_count_links_follow_final_placement() {
    // The two-digit total shares the header row with the running box.
    let html = running_count_input(11)
        .replace("@bottom-center", "@top-right")
        .replace("></a>", ">Last</a>");
    for tagged in [false, true] {
        let (batch, streamed) = both(&html, &Config::builder().tagged(tagged).build());
        let placements = |bytes: &[u8]| {
            let pdf = lopdf::Document::load_mem(bytes).unwrap();
            let pages = pdf.get_pages();
            assert_eq!(pages.len(), 12);
            pages
                .iter()
                .map(|(&n, &id)| {
                    assert_eq!(destinations(&pdf, n), [pages[&12]], "page {n}");
                    let annotation = pdf.get_page_annotations(id).unwrap()[0];
                    assert_eq!(annotation.has(b"StructParent"), tagged);
                    annotation.get(b"Rect").unwrap().as_array().unwrap().clone()
                })
                .collect::<Vec<_>>()
        };
        let expected = placements(&batch);
        assert_eq!(placements(&streamed), expected);
    }
}

#[test]
#[ignore = "requires pdftoppm"]
fn running_count_pixels_match_batch() {
    let (batch, streamed) = both(&running_count_input(3), &Config::default());
    let dir = tempfile::tempdir().unwrap();
    for (name, data) in [("batch", batch), ("stream", streamed)] {
        std::fs::write(dir.path().join("out.pdf"), data).unwrap();
        assert!(
            std::process::Command::new("pdftoppm")
                .current_dir(dir.path())
                .args(["-r", "96", "out.pdf", name])
                .status()
                .unwrap()
                .success()
        );
    }
    for page in 1..=4 {
        let read = |name| std::fs::read(dir.path().join(format!("{name}-{page}.ppm"))).unwrap();
        let expected = read("batch");
        assert!(expected.windows(3).any(|rgb| rgb == [0, 128, 0]));
        assert!(expected == read("stream"), "page {page}");
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF, qpdf and Poppler"]
fn checked_running_count_keeps_link_structure_and_placement() {
    let html = running_count_input(3).replace(
        "<html><head>",
        "<html lang=en><head><title>Running links</title>",
    );
    let (dir, path) = input(&html);
    let mut pdf = Vec::new();
    Renderer::new(RenderOptions::default())
        .unwrap()
        .with_verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            Some(validation::PdfA::A2u),
        )
        .render_streaming_to(&path, &Config::builder().pdf_ua(true).build(), &mut pdf)
        .unwrap();
    let raster = raster_pdf(dir.path(), &pdf, 300, 200);
    assert!(raster.windows(3).any(|rgb| rgb == [0, 128, 0]));
    let mut strict = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(pdf),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut strict)
            .get_all_pages()
            .unwrap()
            .len(),
        4
    );
    assert!(!strict.any_warnings());
}

#[test]
fn running_count_external_link_follows_body_destinations() {
    let html = running_count_input(3)
        .replace("href='#end'", "href='https://example.org/header'")
        .replace(
            "<p>First</p>",
            "<p><a href='#missing'>Skip</a> <a href='#end'>Next</a></p>",
        );
    let bytes = via_writer(
        &html,
        &Config::builder().tagged(true).build(),
        Default::default(),
    );
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let pages = pdf.get_pages();
    let links = pdf.get_page_annotations(pages[&1]).unwrap();
    assert_eq!(links.len(), 2);
    assert!(links.iter().all(|l| l.has(b"StructParent")));
    let action = |index: usize| links[index].get(b"A").unwrap().as_dict().unwrap();
    let dest = pdf
        .dereference(action(0).get(b"D").unwrap())
        .unwrap()
        .1
        .as_array()
        .unwrap();
    assert_eq!(dest[0].as_reference().unwrap(), pages[&4]);
    assert_eq!(
        action(1).get(b"URI").unwrap().as_str().unwrap(),
        b"https://example.org/header"
    );
}

#[test]
fn resolved_margin_form_precedes_the_tail() {
    let html = long_input(
        "<style>@page{size:300px 200px;margin:40px;@bottom-center{content:counter(page) '/' counter(pages)}}p{margin:0;break-after:page}</style>",
        8,
        |i| format!("<p>Page {i}</p>"),
    );
    let (_dir, path) = input(&html);
    let config = Config::default();
    let owned = render_streaming(&path, &config, &Default::default()).unwrap();
    for data in [owned, via_writer(&html, &config, Default::default())] {
        let pdf = lopdf::Document::load_mem(&data).unwrap();
        let pages = pdf.get_pages();
        assert_eq!(pages.len(), 9);
        let first = pdf.get_dictionary(pages[&1]).unwrap();
        let resources = pdf
            .dereference(first.get(b"Resources").unwrap())
            .unwrap()
            .1
            .as_dict()
            .unwrap();
        let form = resources
            .get(b"XObject")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"FulgurMarginBoxes")
            .unwrap()
            .as_reference()
            .unwrap();
        let offset = |id: lopdf::ObjectId| {
            let Some(lopdf::xref::XrefEntry::Normal { offset, .. }) = pdf.reference_table.get(id.0)
            else {
                panic!("missing stream offset")
            };
            *offset
        };
        assert!(offset(pdf.get_page_contents(pages[&1])[0]) < offset(form));
        assert!(offset(form) < offset(pdf.get_page_contents(pages[&9])[0]));
        assert_eq!(margin_text(&pdf, 1).trim(), "1/9");
    }
}

#[test]
#[ignore = "requires qpdf, Poppler and Ghostscript"]
fn translucent_sweep_applies_opacity_once_at_mesh_boundaries() {
    let html = "<style>@page{size:120px 120px;margin:0}body{margin:0;background:blue}
        div{height:120px;background:conic-gradient(from 90deg,rgba(255,0,0,0),red)}</style><div></div>";
    let (plain, tagged, pdf) = tagged_rasters(html, 120, 120);
    let gs = gs_raster(&pdf, 120, 120);
    for (name, pixels) in [("batch", plain), ("stream", tagged), ("gs", gs)] {
        // The sweep starts at three o'clock and turns clockwise.
        for (x, y, red) in [(60, 90, 64u8), (30, 60, 128), (60, 50, 191)] {
            let i = (120 * y + x) * 3;
            let c = &pixels[i..i + 3];
            assert!(
                c[0].abs_diff(red) <= 9 && c[1] == 0 && c[2].abs_diff(255 - red) <= 9,
                "{name} at ({x},{y}): {c:?}"
            );
        }
    }
}

#[test]
fn reader_stream_preserves_late_read_failure_after_delivery() {
    use std::io::{self, Read};
    struct Disconnect;
    impl Read for Disconnect {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "source disconnected",
            ))
        }
    }
    let html = long_input(PAGE_CSS, 8, |i| format!("<p>page {i}</p>"));
    let prefixed = format!("<!--{}-->{}", "x".repeat(1024), &html[..1024]);
    let delayed = format!("<!--{}-->{}", "x".repeat(256 * 1024), &html[..1024]);
    for head in [&html[..1024], &prefixed, &delayed] {
        let mut bytes = Vec::new();
        let reader = head.as_bytes().chain(Disconnect);
        let err = Renderer::new(RenderOptions::default())
            .unwrap()
            .render_reader_streaming_to(reader, None, &Config::default(), &mut bytes)
            .unwrap_err();
        assert!(err.to_string().contains("source disconnected"), "{err}");
        assert!(bytes.windows(9).any(|w| w == b"endstream"));
        assert!(bytes.windows(11).any(|w| w == b"/Type /Page"));
        assert!(!bytes.windows(9).any(|w| w == b"startxref"));
    }
}

#[test]
fn invalid_html_reader_count_is_an_input_error() {
    struct Invalid;
    impl std::io::Read for Invalid {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            Ok(buf.len() + 1)
        }
    }
    let err = Renderer::new(RenderOptions::default())
        .unwrap()
        .render_reader_streaming_to(Invalid, None, &Config::default(), &mut Vec::new())
        .unwrap_err();
    assert!(err.to_string().contains("invalid HTML read count"), "{err}");
}

#[test]
fn reader_bounds_extra_layout_requests_for_fragmented_input() {
    use std::io::{self, Read, Write};

    struct Fragments {
        left: usize,
        step: usize,
        byte: u8,
    }
    impl Read for Fragments {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.left.min(self.step).min(buf.len());
            self.left -= n;
            buf[..n].fill(self.byte);
            Ok(n)
        }
    }

    #[derive(Default)]
    struct Requests {
        bytes: usize,
        pauses: Vec<usize>,
    }
    impl Write for Requests {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.bytes += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            self.pauses.push(self.bytes);
            Ok(())
        }
    }

    for step in [1, 4096, 65536] {
        let mut requests = Requests::default();
        let reader = Fragments {
            left: 2 * 65536,
            step,
            byte: b'x',
        };
        crate::stream::feed_reader(reader, &mut requests).unwrap();
        assert_eq!(requests.bytes, 2 * 65536);
        let expected: Vec<usize> = match step {
            1 => (1..1024).chain(1025..=1040).collect(),
            4096 => (4096..65536).step_by(4096).collect(),
            _ => vec![],
        };
        assert_eq!(requests.pauses, expected);
    }

    // Split two tags across reads, starting on the last ordinary prompt.
    // A stray closing bracket between them must not spend the reserve.
    let mut requests = Requests::default();
    let reader = Fragments {
        left: 1039,
        step: 1,
        byte: b'x',
    }
    .chain(&b"<"[..])
    .chain(&b">"[..])
    .chain(&b"><"[..])
    .chain(&b">"[..]);
    crate::stream::feed_reader(reader, &mut requests).unwrap();
    assert!(requests.pauses.ends_with(&[1040, 1041, 1044]));

    let mut requests = Requests::default();
    let reader = (0..40).fold(
        Box::new(io::repeat(b'x').take(1024)) as Box<dyn Read>,
        |input, _| Box::new(input.chain(&b"<p>"[..])),
    );
    crate::stream::feed_reader(reader, &mut requests).unwrap();
    assert_eq!(requests.pauses.len(), 32);

    // Preserve the prompt when a short text read crosses the initial boundary.
    let mut crossing = Requests::default();
    let reader = io::repeat(b'x').take(65535).chain(&b"xy"[..]);
    crate::stream::feed_reader(reader, &mut crossing).unwrap();
    assert_eq!(crossing.pauses, [65535, 65537]);

    let mut requests = Requests::default();
    let reader = Fragments {
        left: 4 * 65536 - 1,
        step: 1,
        byte: b'>',
    };
    crate::stream::feed_reader(reader, &mut requests).unwrap();
    assert_eq!(
        requests
            .pauses
            .iter()
            .filter(|&&n| (1025..65536).contains(&n))
            .count(),
        16
    );
    let late: Vec<_> = requests.pauses.into_iter().filter(|&n| n > 65536).collect();
    assert_eq!(
        late,
        (65537..65553).chain(131072..131088).collect::<Vec<_>>()
    );
}

#[test]
fn image_rendering_controls_raster_interpolation() {
    for (html, expected) in [
        (
            "<style>p::before{content:url(dot.png);image-rendering:pixelated}</style><p>B</p>",
            &[false][..],
        ),
        (
            "<style>p{image-rendering:pixelated}p::after{content:url(dot.png)}</style><p>B</p>",
            &[false],
        ),
        (
            "<style>p{image-rendering:pixelated}p::after{content:url(dot.png);image-rendering:auto}</style><p>B</p>",
            &[true],
        ),
        (
            "<style>p::before,p::after{content:url(dot.png)}p::after{image-rendering:crisp-edges}</style><p>B</p>",
            &[false, true],
        ),
        (
            "<div style='image-rendering:pixelated'><img src='dot.png'></div>",
            &[false],
        ),
        (
            "<div style='width:24px;height:24px;background:url(dot.png);image-rendering:crisp-edges'></div>",
            &[false],
        ),
        (
            "<style>p::before{content:'A';background:url(dot.png);image-rendering:pixelated}</style><p>B</p>",
            &[false],
        ),
        (
            "<div style='image-rendering:pixelated'><img src='dot.png'><img style='image-rendering:auto' src='dot.png'></div>",
            &[false, true],
        ),
        (
            "<img style='image-rendering:smooth' src='dot.png'><img style='image-rendering:high-quality' src='dot.png'>",
            &[true],
        ),
    ] {
        let (dir, path) = input(&format!("{PAGE_CSS}{html}"));
        std::fs::write(dir.path().join("dot.png"), super::assets_tests::dot_png()).unwrap();
        let renderer = Renderer::new(RenderOptions::default()).unwrap();
        let config = Config::default();
        let mut streamed = Vec::new();
        renderer
            .render_streaming_to(
                &path,
                &Config::builder().tagged(true).build(),
                &mut streamed,
            )
            .unwrap();
        for data in [
            streamed,
            renderer.render(&path, &config).unwrap(),
            renderer.render_streaming(&path, &config).unwrap(),
        ] {
            let pdf = lopdf::Document::load_mem(&data).unwrap();
            let mut images: Vec<_> = pdf
                .objects
                .values()
                .filter_map(|o| o.as_stream().ok())
                .filter(|s| {
                    s.dict.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(b"Image")
                        && s.dict.get(b"ColorSpace").and_then(|o| o.as_name()).ok()
                            != Some(b"DeviceGray")
                })
                .map(|s| {
                    s.dict
                        .get(b"Interpolate")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                })
                .collect();
            images.sort();
            assert_eq!(images, expected, "{html}");
        }
    }
}

#[test]
fn fragmented_comment_does_not_delay_the_first_page_until_the_next_read() {
    use std::{
        cell::RefCell,
        io::{self, Read},
    };

    struct Fragments<'a>(&'a [u8]);
    impl Read for Fragments<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(64);
            self.0.read(&mut buf[..n])
        }
    }

    let body = long_input(PAGE_CSS, 8, |i| format!("<p>page {i}</p>"));
    for comment in ["x".repeat(4096), format!("{}>", "x".repeat(127)).repeat(32)] {
        let html = format!("<!--{comment}-->{body}");
        let (prefix, tail) = html.as_bytes().split_at(5120);
        let out = RefCell::new(Vec::new());
        let mut arrived = 0;
        Renderer::new(RenderOptions::default())
            .unwrap()
            .render_generated_streaming_to(None, &Config::default(), &mut Capture(&out), |input| {
                crate::stream::feed_reader(Fragments(prefix), input)?;
                arrived = out.borrow().len();
                input.write_all(tail)?;
                Ok(())
            })
            .unwrap();
        let bytes = out.into_inner();
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        assert_eq!(pdf.get_pages().len(), 9);
        assert_eq!(pdf.extract_text(&[1]).unwrap().trim(), "page 0");
        assert_streams_arrived(
            &pdf,
            pdf.get_page_contents(pdf.get_pages()[&1]),
            &bytes[..arrived],
        );
    }
}
