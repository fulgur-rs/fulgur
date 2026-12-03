//! Column order of tables in right-to-left documents.
//!
//! CSS 2.1 §17.5: in a table whose `direction` is `rtl` the first column
//! is on the right. Cells are looked up by `id` through `Engine::layout()`.
//!
//! Run with:
//!   cargo test -p fulgur --test table_direction_test

use fulgur::{Engine, LayoutOutput, Margin, PageSize};

fn layout(html: &str) -> LayoutOutput {
    Engine::builder()
        .page_size(PageSize::custom(120.0, 80.0))
        .margin(Margin::uniform(0.0))
        .build()
        .layout(html)
        .expect("layout should succeed")
}

/// `(page_index, x, width)` of every fragment of the block with this `id`.
fn fragments(layout: &LayoutOutput, dom_id: &str) -> Vec<(u32, f32, f32)> {
    let node_id = layout
        .drawables
        .block_styles
        .iter()
        .find(|(_, b)| b.id.as_deref().map(|s| s.as_str()) == Some(dom_id))
        .map(|(id, _)| *id)
        .unwrap_or_else(|| panic!("no block drawable with id={dom_id}"));
    layout
        .geometry
        .get(&node_id)
        .map(|g| {
            g.fragments
                .iter()
                .map(|f| (f.page_index, f.x.to_f32(), f.width.to_f32()))
                .collect()
        })
        .unwrap_or_default()
}

fn x_of(layout: &LayoutOutput, dom_id: &str) -> f32 {
    fragments(layout, dom_id)
        .first()
        .unwrap_or_else(|| panic!("no fragment for id={dom_id}"))
        .1
}

const STYLE: &str = "<style>
  html, body { margin: 0; padding: 0; }
  table { width: 300px; border-spacing: 0; }
  td, th { padding: 0; background: #eee; }
  #a, #ha { width: 50px; }
  #b, #hb { width: 100px; }
</style>";

fn three_column_table(table_attrs: &str) -> String {
    format!(
        "<!doctype html><html><head>{STYLE}</head><body>\
         <table {table_attrs}><tr><td id=a>1</td><td id=b>2</td><td id=c>3</td></tr></table>\
         </body></html>"
    )
}

#[test]
fn ltr_table_columns_run_left_to_right() {
    let layout = layout(&three_column_table(""));
    assert_eq!(x_of(&layout, "a"), 0.0);
    assert_eq!(x_of(&layout, "b"), 50.0);
    assert_eq!(x_of(&layout, "c"), 150.0);
}

#[test]
fn rtl_table_columns_run_right_to_left() {
    let layout = layout(&three_column_table("dir=rtl"));
    assert_eq!(fragments(&layout, "a"), vec![(0, 250.0, 50.0)]);
    assert_eq!(fragments(&layout, "b"), vec![(0, 150.0, 100.0)]);
    assert_eq!(fragments(&layout, "c"), vec![(0, 0.0, 150.0)]);
}

#[test]
fn rtl_direction_property_mirrors_columns() {
    let layout = layout(&three_column_table("style=\"direction: rtl\""));
    assert_eq!(x_of(&layout, "a"), 250.0);
    assert_eq!(x_of(&layout, "b"), 150.0);
    assert_eq!(x_of(&layout, "c"), 0.0);
}

#[test]
fn rtl_direction_is_inherited_from_the_document() {
    let html = format!(
        "<!doctype html><html dir=rtl><head>{STYLE}</head><body>\
         <table><tr><td id=a>1</td><td id=b>2</td><td id=c>3</td></tr></table>\
         </body></html>"
    );
    let layout = layout(&html);
    assert_eq!(x_of(&layout, "a"), 250.0);
    assert_eq!(x_of(&layout, "c"), 0.0);
}

#[test]
fn ltr_table_inside_rtl_document_keeps_its_order() {
    let html = format!(
        "<!doctype html><html dir=rtl><head>{STYLE}</head><body>\
         <table dir=ltr><tr><td id=a>1</td><td id=b>2</td><td id=c>3</td></tr></table>\
         </body></html>"
    );
    let layout = layout(&html);
    assert_eq!(x_of(&layout, "a"), 0.0);
    assert_eq!(x_of(&layout, "c"), 150.0);
}

#[test]
fn rtl_table_mirrors_within_its_padding_and_border() {
    let html = format!(
        "<!doctype html><html><head>{STYLE}</head><body>\
         <table dir=rtl style=\"padding: 0 30px 0 10px; border-left: 4px solid; box-sizing: border-box\">\
         <tr><td id=a>1</td><td id=b>2</td><td id=c>3</td></tr></table>\
         </body></html>"
    );
    let layout = layout(&html);
    assert_eq!(fragments(&layout, "a"), vec![(0, 220.0, 50.0)]);
    assert_eq!(fragments(&layout, "b"), vec![(0, 120.0, 100.0)]);
    assert_eq!(fragments(&layout, "c"), vec![(0, 14.0, 106.0)]);
}

#[test]
fn rtl_colspan_cell_covers_the_mirrored_columns() {
    let html = format!(
        "<!doctype html><html><head>{STYLE}</head><body>\
         <table dir=rtl><tr><td id=a>1</td><td id=b>2</td><td id=c>3</td></tr>\
         <tr><td id=span colspan=2>12</td><td id=last>3</td></tr></table>\
         </body></html>"
    );
    let layout = layout(&html);
    assert_eq!(fragments(&layout, "span"), vec![(0, 150.0, 150.0)]);
    assert_eq!(fragments(&layout, "last"), vec![(0, 0.0, 150.0)]);
}

#[test]
fn rtl_repeated_header_is_mirrored_on_every_page() {
    let rows: String = (0..30)
        .map(|i| format!("<tr><td style=\"height: 20px\">{i}</td><td>x</td><td>y</td></tr>"))
        .collect();
    let html = format!(
        "<!doctype html><html><head>{STYLE}</head><body>\
         <table dir=rtl><thead><tr><th id=ha>A</th><th id=hb>B</th><th id=hc>C</th></tr></thead>\
         <tbody>{rows}</tbody></table></body></html>"
    );
    let layout = layout(&html);
    let header = fragments(&layout, "ha");
    assert!(header.len() > 1, "header should repeat: {header:?}");
    for (page, x, width) in header {
        assert_eq!((x, width), (250.0, 50.0), "header cell on page {page}");
    }
}

#[test]
fn rtl_relative_cell_offsets_keep_their_physical_direction() {
    let html = format!(
        "<!doctype html><html><head>{STYLE}</head><body>\
         <table dir=rtl><tr><td id=a>1</td>\
         <td id=b style=\"position: relative; left: 10px\">2</td>\
         <td id=c style=\"position: relative; right: 10%\">3</td></tr></table>\
         </body></html>"
    );
    let layout = layout(&html);
    assert_eq!(fragments(&layout, "a"), vec![(0, 250.0, 50.0)]);
    assert_eq!(fragments(&layout, "b"), vec![(0, 160.0, 100.0)]);
    assert_eq!(fragments(&layout, "c"), vec![(0, -15.0, 150.0)]);
}

#[test]
fn ltr_relative_cell_offsets_are_unchanged() {
    let html = format!(
        "<!doctype html><html><head>{STYLE}</head><body>\
         <table><tr><td id=a>1</td>\
         <td id=b style=\"position: relative; left: 10px\">2</td>\
         <td id=c style=\"position: relative; right: 10%\">3</td></tr></table>\
         </body></html>"
    );
    let layout = layout(&html);
    assert_eq!(x_of(&layout, "b"), 60.0);
    assert_eq!(x_of(&layout, "c"), 135.0);
}
