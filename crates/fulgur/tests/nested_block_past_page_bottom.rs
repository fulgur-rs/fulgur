//! Nested blocks that no longer fit the current page must move to the next
//! one instead of being painted below the page.

use fulgur::inspect::inspect;
use fulgur::{Engine, Margin, PageSize};

/// The 50px bottom margin in PDF user space, whose origin is bottom-left.
const CONTENT_BOTTOM_PT: f32 = 37.5;

const STYLE: &str = r#"<style>
@page { size: 400px 400px; margin: 50px; }
body { margin: 0; font-size: 16px; line-height: 20px; }
p { margin: 0; }
</style>"#;

fn assert_blocks_move_to_page_two(block: &str) {
    let blocks: String = (0..4).map(|_| block).collect();
    let html = format!(
        r#"<!DOCTYPE html><html><head>{STYLE}</head><body><div style="height: 290px"></div>{blocks}</body></html>"#
    );
    let pdf = Engine::builder().build().render(&html).expect("render");
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), &pdf).unwrap();

    let inspected = inspect(file.path()).expect("inspect");

    assert_eq!(inspected.pages, 2, "the blocks must open a second page");
    assert_eq!(
        inspected.text_items.len(),
        4,
        "each block must be painted once"
    );
    for item in &inspected.text_items {
        assert!(
            item.page == 2 && item.y >= CONTENT_BOTTOM_PT,
            "text painted outside page 2's content box: page {} y {}",
            item.page,
            item.y
        );
    }
}

#[test]
fn nested_block_past_the_page_bottom_moves_to_the_next_page() {
    assert_blocks_move_to_page_two("<div><p>WORD</p></div>");
}

#[test]
fn inline_block_line_past_the_page_bottom_moves_to_the_next_page() {
    assert_blocks_move_to_page_two(r#"<div><span style="display: inline-block">WORD</span></div>"#);
}

fn red_ops_on_page(pdf: &[u8], page: u32) -> usize {
    let document = lopdf::Document::load_mem(pdf).expect("PDF should parse");
    let page_id = document.get_pages()[&page];
    let content = lopdf::content::Content::decode(&document.get_page_content(page_id))
        .expect("page content stream should decode");
    content
        .operations
        .iter()
        .filter(|op| matches!(op.operator.as_str(), "rg" | "RG"))
        .filter(|op| {
            let rgb: Vec<f32> = op
                .operands
                .iter()
                .filter_map(|o| o.as_float().ok())
                .collect();
            rgb.len() == 3 && rgb[0] > 0.9 && rgb[1] < 0.1 && rgb[2] < 0.1
        })
        .count()
}

#[test]
fn block_moved_whole_paints_its_background_only_on_the_next_page() {
    let html = r#"<!DOCTYPE html><html><body style="margin: 0">
<div style="height: 90px"></div>
<div style="background: rgb(255, 0, 0)"><div style="height: 20px"></div></div>
</body></html>"#;
    // 200x100 CSS px content box (150x75 pt) with no margins.
    let pdf = Engine::builder()
        .page_size(PageSize {
            width: 150.0,
            height: 75.0,
        })
        .margin(Margin::uniform(0.0))
        .build()
        .render(html)
        .expect("render");

    assert_eq!(red_ops_on_page(&pdf, 1), 0, "no background on page 1");
    assert!(
        red_ops_on_page(&pdf, 2) > 0,
        "the background paints on page 2"
    );
}
