use super::*;
use raikiri_html::computed::ComputedLengthPercentage;

fn radius(px: f32) -> ComputedBorderRadius {
    ComputedBorderRadius::all(raikiri_html::computed::ComputedLength(px))
}

#[test]
fn overlapping_radii_scale_by_the_smallest_side_ratio() {
    // 100 x 40 with 30px corners: the vertical sides need 60px but have
    // 40, so f = 40 / 60 and every radius becomes 20px.
    let shape = RoundedRect::border_box(PaintRect::new(0.0, 0.0, 100.0, 40.0), &radius(30.0));
    for corner in shape.radii {
        assert!((corner[0] - 20.0).abs() < 1e-4, "{corner:?}");
        assert!((corner[1] - 20.0).abs() < 1e-4, "{corner:?}");
    }
}

#[test]
fn percentage_radius_refers_to_each_axis_of_the_border_box() {
    let all = ComputedLengthPercentage::Percent(50.0);
    let shape = RoundedRect::border_box(
        PaintRect::new(0.0, 0.0, 80.0, 40.0),
        &ComputedBorderRadius::corners(all, all, all, all),
    );
    assert_eq!(shape.radii[0], [40.0, 20.0]);
}

#[test]
fn inner_radius_subtracts_the_adjacent_border_width() {
    let outer = RoundedRect::border_box(PaintRect::new(0.0, 0.0, 100.0, 100.0), &radius(10.0));
    let inner = outer.inset(Edges {
        top: 4.0,
        right: 12.0,
        bottom: 4.0,
        left: 2.0,
    });
    assert_eq!(
        (inner.x, inner.y, inner.width, inner.height),
        (2.0, 4.0, 86.0, 92.0)
    );
    assert_eq!(inner.radii[0], [8.0, 6.0]);
    // The right border (12px) exceeds the 10px radius: one inner radius
    // is zero, so the corner is square (§4.1), not [0, 6].
    assert_eq!(inner.radii[1], [0.0, 0.0]);
}

#[test]
fn insets_larger_than_the_box_collapse_it_in_proportion() {
    let outer = RoundedRect::rect(0.0, 0.0, 10.0, 6.0);
    // 15px of horizontal and 12px of vertical inset in a 10 x 6 box:
    // each side keeps its share, and the inner box is empty.
    let inner = outer.inset(Edges {
        top: 4.0,
        right: 10.0,
        bottom: 8.0,
        left: 5.0,
    });
    assert!((inner.x - 10.0 / 3.0).abs() < 1e-5, "{inner:?}");
    assert_eq!((inner.y, inner.width, inner.height), (2.0, 0.0, 0.0));
    assert!(inner.is_empty());
    assert!(inner.path().is_none());
    // The ring of an empty inner box is the whole outer box.
    assert!(ring(&outer, &inner).is_some());
}

#[test]
fn paired_axes_survive_asymmetric_insets_and_fragment_slices() {
    use ComputedLengthPercentage::Px;
    let radius = ComputedBorderRadius::elliptical([Px(30.0); 4], [Px(15.0); 4]);
    let outer = RoundedRect::border_box(PaintRect::new(0.0, 0.0, 100.0, 60.0), &radius);
    assert_eq!(outer.radii, [[30.0, 15.0]; 4]);
    let inner = outer.inset(Edges {
        top: 4.0,
        right: 12.0,
        bottom: 8.0,
        left: 2.0,
    });
    assert_eq!(
        inner.radii,
        [[28.0, 11.0], [18.0, 11.0], [18.0, 7.0], [28.0, 7.0]]
    );
    let first = inner.sliced(Slice {
        top: false,
        bottom: true,
        ..Slice::default()
    });
    assert_eq!(
        first.radii,
        [[28.0, 11.0], [18.0, 11.0], [0.0, 0.0], [0.0, 0.0]]
    );
    let last = outer
        .sliced(Slice {
            top: true,
            bottom: false,
            ..Slice::default()
        })
        .inset(Edges {
            top: 4.0,
            ..Edges::default()
        });
    assert_eq!(
        last.radii,
        [[0.0, 0.0], [0.0, 0.0], [30.0, 15.0], [30.0, 15.0]]
    );
}

#[test]
fn unequal_percentages_use_their_own_box_axes() {
    use ComputedLengthPercentage::Percent;
    let radius = ComputedBorderRadius::elliptical([Percent(50.0); 4], [Percent(25.0); 4]);
    let outer = RoundedRect::border_box(PaintRect::new(0.0, 0.0, 80.0, 40.0), &radius);
    assert_eq!(outer.radii, [[40.0, 10.0]; 4]);
}

#[test]
fn opposite_side_inset_preserves_inner_ellipse_axes() {
    use ComputedLengthPercentage::Px;
    let radius = ComputedBorderRadius::elliptical(
        [Px(50.0), Px(0.0), Px(0.0), Px(0.0)],
        [Px(30.0), Px(0.0), Px(0.0), Px(0.0)],
    );
    let outer = RoundedRect::border_box(PaintRect::new(0.0, 0.0, 100.0, 60.0), &radius);
    let inner = outer.inset(Edges {
        right: 80.0,
        ..Edges::default()
    });
    assert_eq!((inner.width, inner.height), (20.0, 60.0));
    assert_eq!(inner.radii[0], [50.0, 30.0]);
}

#[test]
fn entirely_excluded_inner_ellipse_appends_no_partial_subpath() {
    use ComputedLengthPercentage::Px;
    let radius = ComputedBorderRadius::elliptical(
        [Px(100.0), Px(0.0), Px(0.0), Px(0.0)],
        [Px(60.0), Px(0.0), Px(0.0), Px(0.0)],
    );
    let outer = RoundedRect::border_box(PaintRect::new(0.0, 0.0, 100.0, 60.0), &radius);
    let inner = outer.inset(Edges {
        right: 80.0,
        bottom: 45.0,
        ..Edges::default()
    });
    assert!(!inner.is_empty());
    assert!(inner.path().is_none());
    assert!(ring(&outer, &inner).is_some());
    // A further inset must never paint a hole as a standalone shape
    // when the outer curves have no common area.
    let hole = RoundedRect::rect(inner.x, inner.y, 1., 1.);
    assert!(ring(&inner, &hole).is_none());
}

#[test]
fn disjoint_diagonal_inner_ellipses_have_no_common_path() {
    use ComputedLengthPercentage::Px;
    let radius = ComputedBorderRadius::elliptical(
        [Px(100.0), Px(0.0), Px(100.0), Px(0.0)],
        [Px(100.0), Px(0.0), Px(100.0), Px(0.0)],
    );
    let outer = RoundedRect::border_box(PaintRect::new(0.0, 0.0, 100.0, 100.0), &radius);
    let inner = outer.inset(Edges {
        top: 40.0,
        right: 40.0,
        bottom: 40.0,
        left: 40.0,
    });
    assert!(!inner.is_empty());
    assert!(inner.path().is_none());
    assert!(ring(&outer, &inner).is_some());
    // A further inset must never paint a hole as a standalone shape
    // when the outer curves have no common area.
    let hole = RoundedRect::rect(inner.x, inner.y, 1., 1.);
    assert!(ring(&inner, &hole).is_none());
}

/// One box fragment: its slice, how it repeats, and whether it is the first
/// and the last fragment of its node.
type FragmentSlice = (Slice, Option<raikiri_html::RepeatKind>, bool, bool);

/// Fragments of a three-page document with a repeated table header and
/// footer, a fixed box, and a block taller than two pages, laid out with
/// `border-collapse: {collapse}`.
fn repeated_and_split_fragments(collapse: &str) -> Vec<FragmentSlice> {
    use raikiri_html::{LayoutOptions, LayoutStatus, RenderResources};
    let fonts = raikiri_html::FontCollectionBuilder::new()
        .font_bytes(
            "Probe",
            include_bytes!("../../../../../examples/.fonts/NotoSans-Regular.ttf").as_slice(),
        )
        .build()
        .unwrap();
    let resources = RenderResources::new().fonts(fonts);
    let html = format!(
        "<!doctype html><style>@page{{size:200px 150px;margin:10px}}\
         body{{margin:0;font:10px/20px Probe}}\
         table{{border-collapse:{collapse};border-spacing:0;width:100%}}\
         th{{border:4px solid red}}td{{border:1px solid}}\
         .fixed{{position:fixed;top:0;right:0;width:30px;height:20px;border:2px solid}}\
         .tall{{height:300px;border:2px solid blue}}</style>\
         <div class=fixed></div>\
         <table><thead><tr><th>Head</th></tr></thead><tfoot><tr><th>Foot</th></tr></tfoot>\
         <tbody>{}</tbody></table><div class=tall></div>",
        "<tr><td>Row</td></tr>".repeat(8)
    );
    let doc = raikiri_html::parse_html_with_resources(html.as_bytes(), &resources).unwrap();
    let LayoutStatus::Completed(layout) = raikiri_html::layout(
        &doc,
        Default::default(),
        Default::default(),
        LayoutOptions::new().resources(&resources),
    )
    .unwrap() else {
        panic!("expected layout")
    };
    assert!(layout.pages().count() >= 3);
    layout
        .pages()
        .flat_map(|page| {
            page.fragments()
                .filter(|fragment| fragment.kind() == raikiri_html::FragmentKind::Box)
                .map(|fragment| {
                    (
                        Slice::of(&fragment),
                        fragment.repeat(),
                        fragment.is_first_fragment() == Some(true),
                        fragment.is_last_fragment() == Some(true),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn repeated_fragments_are_whole_boxes_and_broken_ones_are_sliced() {
    use raikiri_html::RepeatKind;
    for collapse in ["separate", "collapse"] {
        let fragments = repeated_and_split_fragments(collapse);
        // A repeated header, footer or fixed box is a whole copy of the box
        // on every page, so none of its edges is a break, even on a middle
        // page.
        for kind in [
            RepeatKind::TableHeader,
            RepeatKind::TableFooter,
            RepeatKind::EveryPage,
        ] {
            assert!(
                fragments.iter().any(|f| f.1 == Some(kind) && !f.2 && !f.3),
                "{collapse}: expected a {kind:?} copy on a middle page: {fragments:?}"
            );
        }
        for f in fragments.iter().filter(|f| f.1.is_some()) {
            assert_eq!(f.0, Slice::default(), "{collapse}: {f:?}");
        }
        // A box cut by page breaks still loses the edges at the breaks.
        let sliced = |top, bottom| {
            fragments
                .iter()
                .any(|f| f.1.is_none() && f.0.top == top && f.0.bottom == bottom)
        };
        assert!(sliced(true, true), "{collapse}: {fragments:?}");
        assert!(sliced(false, true), "{collapse}: {fragments:?}");
        assert!(sliced(true, false), "{collapse}: {fragments:?}");
    }
}
