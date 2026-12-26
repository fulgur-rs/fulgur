use super::*;
use std::sync::Arc;

#[test]
fn link_target_equality_is_by_value() {
    let a = LinkTarget::External(Arc::new("https://example.com".into()));
    let b = LinkTarget::External(Arc::new("https://example.com".into()));
    assert_eq!(a, b);
    let c = LinkTarget::Internal(Arc::new("section".into()));
    assert_ne!(a, c);
}

#[test]
fn shaped_glyph_run_default_has_no_link() {
    let run = ShapedGlyphRun {
        font_data: Arc::new(Vec::new()),
        font_index: 0,
        font_size: 12.0_f32.as_pt(),
        color: [0, 0, 0, 255],
        decoration: TextDecoration::default(),
        glyphs: Vec::new(),
        text: Arc::from(""),
        x_offset: crate::units::Pt::ZERO,
        link: None,
    };
    assert!(run.link.is_none());
}

// ---------- link_span_ptr ----------

fn make_link_span(url: &str) -> Arc<LinkSpan> {
    Arc::new(LinkSpan {
        target: LinkTarget::External(Arc::new(url.into())),
        alt_text: None,
    })
}

#[test]
fn link_span_ptr_none_returns_none() {
    assert_eq!(link_span_ptr(None), None);
}

#[test]
fn link_span_ptr_same_arc_yields_same_value() {
    let span = make_link_span("https://example.com");
    let p1 = link_span_ptr(Some(&span));
    let p2 = link_span_ptr(Some(&span));
    assert!(p1.is_some());
    assert_eq!(p1, p2);
}

#[test]
fn link_span_ptr_different_arcs_yield_different_values() {
    let a = make_link_span("https://a.example.com");
    let b = make_link_span("https://b.example.com");
    let pa = link_span_ptr(Some(&a));
    let pb = link_span_ptr(Some(&b));
    assert_ne!(
        pa, pb,
        "distinct Arc allocations must produce distinct pointers"
    );
}

#[test]
fn link_span_ptr_clone_arc_yields_same_value() {
    let span = make_link_span("https://example.com");
    let clone = Arc::clone(&span);
    assert_eq!(
        link_span_ptr(Some(&span)),
        link_span_ptr(Some(&clone)),
        "Arc::clone shares the same allocation, so pointers must match",
    );
}
