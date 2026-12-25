pub mod content_stream;
#[allow(dead_code)]
pub mod links;

/// Count reachable pages in completed output. Metadata, attachments and
/// streams can contain arbitrary text, including page dictionary tokens.
#[allow(dead_code)]
pub fn page_count(bytes: &[u8]) -> usize {
    let mut pdf = open_pdf(bytes.to_vec());
    let pages = flpdf::PageDocumentHelper::new(&mut pdf)
        .get_all_pages()
        .expect("walk page tree");
    assert!(!pdf.any_warnings(), "unexpected PDF reader warnings");
    pages.len()
}

pub fn open_pdf(bytes: Vec<u8>) -> flpdf::Pdf<std::io::Cursor<Vec<u8>>> {
    flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )
    .expect("open output without repairing the cross-reference table")
}

/// Resolve the outline in reading order, checking every destination against
/// the reachable page tree. Top-level entries have depth one.
#[allow(dead_code)]
pub fn outline_targets(bytes: Vec<u8>) -> Vec<(usize, String, usize)> {
    let mut pdf = open_pdf(bytes);
    let pages: std::collections::HashMap<_, _> = flpdf::PageDocumentHelper::new(&mut pdf)
        .get_all_pages()
        .expect("walk PDF pages")
        .into_iter()
        .enumerate()
        .map(|(index, page)| (page.object_ref().expect("page reference"), index + 1))
        .collect();
    let mut helper = pdf.outline();
    let tree = helper.get_tree().expect("resolve PDF outline");
    let entries = tree
        .preorder()
        .map(|(depth, _, item)| {
            let title = item.get_title(&mut helper).expect("decode bookmark title");
            let page = item
                .get_dest_page(&mut helper)
                .expect("resolve bookmark destination")
                .object_ref()
                .expect("bookmark must point to a page");
            let number = pages
                .get(&page)
                .unwrap_or_else(|| panic!("unreachable destination for {title:?}"));
            (depth, title, *number)
        })
        .collect();
    assert!(!pdf.any_warnings(), "unexpected PDF reader warnings");
    entries
}

#[allow(dead_code)]
pub fn outline_entries(bytes: Vec<u8>) -> Vec<(usize, String)> {
    outline_targets(bytes)
        .into_iter()
        .map(|(depth, title, _)| (depth, title))
        .collect()
}

#[allow(dead_code)]
pub fn outline_titles(bytes: Vec<u8>) -> Vec<String> {
    outline_entries(bytes)
        .into_iter()
        .filter_map(|(depth, title)| (depth == 1).then_some(title))
        .collect()
}

#[allow(dead_code)]
pub mod structure;
