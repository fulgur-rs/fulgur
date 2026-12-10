//! Nested blocks that no longer fit the current page must move to the next
//! one instead of being painted below the page.
//!
//! A block whose content is another block (`<div><p>…</p></div>`) or an
//! atomic inline (`<div><span style="display: inline-block">…</span></div>`)
//! used to stay on the current page when it started below the page edge: the
//! walker recursed into it as if the page were empty, and an inline root's
//! atomic children were moved without the line that paints them. The render
//! still succeeded, with the text drawn outside the page.

use fulgur::Engine;
use fulgur::inspect::inspect;

/// Page 400px square, 50px margins: in PDF user space (origin bottom-left)
/// the content box spans y = 37.5pt to y = 262.5pt.
const CONTENT_BOTTOM_PT: f32 = 37.5;

const STYLE: &str = r#"<style>
@page { size: 400px 400px; margin: 50px; }
body { margin: 0; font-size: 16px; line-height: 20px; }
p { margin: 0; }
</style>"#;

/// A 290px filler leaves 10px of the 300px content box, so none of the four
/// 20px blocks fits on page 1 and all of them have to open page 2.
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
