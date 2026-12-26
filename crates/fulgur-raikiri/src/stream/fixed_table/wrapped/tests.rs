use super::*;

#[test]
fn projection_preserves_cell_ranges_and_declines_misaligned_boundaries() {
    let mut worker = Document::new();
    worker.set_font_collection(
        raikiri_html::FontCollectionBuilder::new()
            .system_fonts(false)
            .font_bytes(
                "Noto Sans",
                include_bytes!("../../../../../../examples/.fonts/NotoSans-Regular.ttf").to_vec(),
            )
            .build()
            .unwrap()
            .into_collection(),
    );
    let source = "one two three\nfour";
    let shaped = worker
        .shape_standalone_text(
            source,
            &Default::default(),
            Some(50.0),
            raikiri_dom::StandaloneAlign::Start,
        )
        .unwrap();
    let cells = project_cells(&shaped, source, &["one two three", "four"], true).unwrap();
    assert!(cells[0].lines.len() > 1);
    assert_eq!(cells[0].lines[0].y, 0.0);
    assert!(cells[0].lines[1].y > 0.0);
    assert_eq!(cells[1].lines[0].range, 0..4);
    assert_eq!(cells[1].lines[0].y, 0.0);
    assert_eq!(cells[1].lines[0].data[0].text_range, 0..1);
    assert!(project_cells(&shaped, source, &["one two three"], false).is_none());
    assert!(project_cells(&shaped, source, &["one two thre", "four"], false).is_none());
}
