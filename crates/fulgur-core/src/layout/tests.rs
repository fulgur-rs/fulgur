use super::*;

fn margin(v: f32) -> Margin {
    Margin {
        top: v,
        right: v,
        bottom: v,
        left: v,
    }
}

#[test]
fn content_size_subtracts_margins() {
    let page = PageGeometry::new(PageSize::A4, margin(72.0));
    let content = page.content_size();
    assert_eq!(content.width, PageSize::A4.width - 144.0);
    assert_eq!(content.height, PageSize::A4.height - 144.0);
}

#[test]
fn content_size_clamps_at_zero() {
    let page = PageGeometry::new(PageSize::A4, margin(10_000.0));
    let content = page.content_size();
    assert_eq!(content.width, 0.0);
    assert_eq!(content.height, 0.0);
}

#[test]
fn page_count_counts_pages() {
    let page = PageGeometry::new(PageSize::A4, margin(0.0));
    assert_eq!(PageLayout::default().page_count(), 0);
    assert_eq!(PageLayout::new(vec![page, page]).page_count(), 2);
}
