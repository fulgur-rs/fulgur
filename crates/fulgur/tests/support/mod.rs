pub mod content_stream;

/// Count reachable pages in completed output. Metadata, attachments and
/// streams can contain arbitrary text, including page dictionary tokens.
#[allow(dead_code)]
pub fn page_count(bytes: &[u8]) -> usize {
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes.to_vec()),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )
    .expect("open output without repairing the cross-reference table");
    let pages = flpdf::pages::page_refs(&mut pdf).expect("walk page tree");
    assert!(!pdf.any_warnings(), "unexpected PDF reader warnings");
    pages.len()
}
