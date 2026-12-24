//! Integration: inline-box is actually rendered (non-empty PDF bytes).

use fulgur::engine::Engine;

mod support;
use support::links::{Link, Target, read};

fn only_link(html: &str, uri: &str) -> Link {
    let mut links = read(render(html));
    assert_eq!(links.len(), 1, "{links:?}");
    let link = links.pop().unwrap();
    assert_eq!(link.target, Target::Uri(uri.into()));
    link
}

fn render(html: &str) -> Vec<u8> {
    let engine = Engine::builder().build();
    engine.render(html).expect("render ok")
}

#[test]
fn inline_block_with_background_produces_output() {
    // Same inline-block geometry with vs without a visible `background:red`.
    // The Parley layout is identical between the two, so any byte delta comes
    // from the draw() path actually emitting the background rect. Without the
    // InlineBox draw arm wired up, the two PDFs are byte-for-byte identical.
    // Use a larger box + border so the draw ops (fill rect, stroke rect)
    // outweigh Deflate compression of a few bytes of rgb color.
    let plain = render(
        r#"<!DOCTYPE html><html><body><p>hello <span style="display:inline-block;width:200px;height:100px"></span> world</p></body></html>"#,
    );
    let colored = render(
        r#"<!DOCTYPE html><html><body><p>hello <span style="display:inline-block;width:200px;height:100px;background:red;border:4px solid blue"></span> world</p></body></html>"#,
    );
    assert!(
        colored.len() > plain.len() + 50,
        "inline-block `background:red` should add draw ops to the PDF: plain={}, colored={}",
        plain.len(),
        colored.len()
    );
}

#[test]
fn inline_block_inside_anchor_gets_link_rect() {
    let html = r#"<!DOCTYPE html><html><body><p><a href="https://example.com"><span style="display:inline-block;width:40px;height:20px;background:red"></span></a></p></body></html>"#;
    let link = only_link(html, "https://example.com");
    assert!(link.rect.urx - link.rect.llx >= 29.9);
    assert!(link.rect.ury - link.rect.lly >= 14.9);
}

#[test]
fn inline_block_inside_anchor_does_not_emit_duplicate_links() {
    // Before lifting `LinkCache` onto `ConvertContext`, the recursive
    // extraction path (`extract_paragraph → convert_inline_box_node →
    // convert_node → extract_paragraph`) allocated a fresh `LinkCache` per
    // paragraph. The same `<a href>` would then spawn two separate
    // `Arc<LinkSpan>` — one for the inline-box rect and one for the inner
    // glyph run — defeating `LinkCollector`'s `Arc::ptr_eq`-based dedup and
    // emitting two overlapping annotations.
    let html = r#"<!DOCTYPE html><html><body><p><a href="https://example-unique.invalid"><span style="display:inline-block;width:40px;height:20px;background:red">x</span></a></p></body></html>"#;
    only_link(html, "https://example-unique.invalid");
}

#[test]
fn hidden_inline_block_anchor_does_not_emit_link_rect() {
    // An inline-block with `visibility: hidden` should not render its link
    // rect — the `!ib.visible` guard in `draw_shaped_lines` skips the whole
    // InlineBox arm before link emission. Since `visibility` inherits, the
    // inner anchor is also hidden and should contribute nothing to the PDF.
    let html = r#"<!DOCTYPE html><html><body><p><a href="https://hidden-inline-box-marker.invalid"><span style="visibility:hidden;display:inline-block;width:40px;height:20px;background:red">x</span></a></p></body></html>"#;
    assert!(read(render(html)).is_empty());
}

#[test]
fn inline_block_link_at_horizontal_offset_produces_link_annotation() {
    // Regression: the v2 dispatch path (InlineBoxRenderCtx) must push/pop
    // the offset transform on link_collector in addition to the surface,
    // otherwise the link annotation rect is placed at the body-relative
    // geometry position instead of the inline-flow position (ox, oy).
    // The 200 CSS pixel margin shifts the hit area by 150 PDF points.
    let html = r#"<!DOCTYPE html><html><body><p>
        <span style="display:inline-block;margin-left:200px;width:100px;height:20px;">
            <a href="https://offset-inline-box-link.invalid">click</a>
        </span>
    </p></body></html>"#;
    let uri = "https://offset-inline-box-link.invalid";
    let shifted = only_link(html, uri);
    let original = only_link(&html.replace("margin-left:200px", "margin-left:0"), uri);
    assert!(
        (shifted.rect.llx - original.rect.llx - 150.).abs() < 0.05,
        "{shifted:?} {original:?}"
    );
}

#[test]
fn anchor_does_not_make_horizontal_margins_clickable() {
    let html = r#"<!doctype html><p style="padding:12px;border:2px solid">
      <a href="https://margin.test"><span style="display:inline-block;width:40px;height:20px;margin-left:48px;margin-right:16px;background:red"></span></a></p>"#;
    let placed = only_link(html, "https://margin.test");
    let original = only_link(
        &html.replace("margin-left:48px;margin-right:16px", "margin:0"),
        "https://margin.test",
    );
    assert!(
        (placed.rect.llx - original.rect.llx - 36.).abs() < 0.05,
        "{placed:?} {original:?}"
    );
    assert!(
        (placed.rect.urx - placed.rect.llx - 30.).abs() < 0.05,
        "{placed:?}"
    );
}

#[test]
fn vertical_margins_do_not_enlarge_the_link_around_an_empty_box() {
    let html = r#"<!doctype html><p style="margin:0"><a href="https://margin.test"><span style="display:inline-block;width:40px;height:20px;margin-top:40px;margin-bottom:12px;background:red"></span></a></p>"#;
    let placed = only_link(html, "https://margin.test");
    let original = only_link(
        &html.replace("margin-top:40px;margin-bottom:12px", "margin:0"),
        "https://margin.test",
    );
    assert!(
        (placed.rect.ury - placed.rect.lly - 15.).abs() < 0.05,
        "{placed:?}"
    );
    assert!(
        (original.rect.ury - placed.rect.ury - 30.).abs() < 0.05,
        "{placed:?} {original:?}"
    );
}
