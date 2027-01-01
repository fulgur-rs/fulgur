use super::*;

#[test]
fn an_item_is_clipped_by_the_fragment_it_lies_in() {
    // Two columns of one box on a page.
    let columns = [
        PaintRect::new(20.0, 20.0, 120.0, 160.0),
        PaintRect::new(160.0, 20.0, 120.0, 160.0),
    ];
    assert_eq!(nearest(&columns, PaintRect::new(30.0, 40.0, 50.0, 20.0)), 0);
    assert_eq!(
        nearest(&columns, PaintRect::new(170.0, 40.0, 50.0, 20.0)),
        1
    );
    // Overflowing below the second column, it still belongs to it.
    assert_eq!(
        nearest(&columns, PaintRect::new(170.0, 190.0, 50.0, 20.0)),
        1
    );
}

#[test]
fn rectangular_clips_emit_one_rectangle_and_invalid_clips_stay_empty() {
    let emit = |shape| {
        let mut content = pdf_writer::Content::new();
        Clip { shape }.emit(&mut content).unwrap();
        String::from_utf8(content.finish().as_slice().to_vec()).unwrap()
    };
    assert_eq!(
        emit(RoundedRect::rect(2., 3., 40., 50.)).trim(),
        "q\n2 3 40 50 re\nW\nn"
    );
    for shape in [
        RoundedRect::rect(2., 3., 0., 50.),
        RoundedRect::rect(f32::INFINITY, 3., 40., 50.),
        RoundedRect::rect(f32::MAX, 3., f32::MAX, 50.),
    ] {
        assert_eq!(emit(shape).trim(), "q\n0 0 0 0 re\nW\nn");
    }
}
