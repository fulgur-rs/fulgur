//! PDF link annotation emission.
//!
//! Bridges fulgur's in-memory `LinkOccurrence` records (captured per-page by
//! `LinkCollector` during `draw`) to PDF annotations. One
//! annotation is emitted per occurrence; multiple rects on the same
//! occurrence (a link broken across lines) become a single annotation with
//! multiple `quad_points`.
//!
//! Internal anchors (`href="#foo"`) are resolved against a
//! `DestinationRegistry` built from the paginated page tree. Unresolved
//! anchors are logged to stderr and skipped — they are a content error, not
//! a rendering error.

use crate::draw_primitives::{DestinationRegistry, LinkOccurrence, Rect};
use crate::paragraph::LinkTarget;

/// Clip each occurrence's quads to `content_area` (in Y-down PDF pt),
/// dropping any quad that falls entirely outside and dropping any
/// occurrence whose quads all disappear.
///
/// This runs on body-collected occurrences before emission. `render_v2`
/// paints `@page` margin boxes AFTER body content, so a body link
/// annotation that extends into a margin-box strip would remain
/// clickable under the margin-box content that visually replaces it —
/// click target and visible text disagree. Clipping to the content
/// area keeps the click target inside the region body content actually
/// owns. Margin-box occurrences are collected via a separate
/// `LinkCollector` and emitted unclipped.
pub(crate) fn clip_body_occurrences_to_content_area(
    occurrences: Vec<LinkOccurrence>,
    content_area: &Rect,
) -> Vec<LinkOccurrence> {
    let mut out = Vec::with_capacity(occurrences.len());
    for mut occ in occurrences {
        occ.quads = occ
            .quads
            .into_iter()
            .filter_map(|q| q.clip_to_rect(content_area))
            .collect();
        if !occ.quads.is_empty() {
            out.push(occ);
        }
    }
    out
}

pub(crate) fn emit_native<W: std::io::Write>(
    page: &mut yuba::Page<'_, W>,
    height: f32,
    version: crate::PdfVersion,
    links: impl Iterator<Item = LinkOccurrence>,
    registry: &DestinationRegistry,
    mut tags: Option<&mut crate::tagging::NativeTags>,
) -> std::io::Result<()> {
    let mut points = Vec::new();
    for occurrence in links {
        let target = match &occurrence.target {
            LinkTarget::External(uri) => yuba::LinkTarget::Uri(uri),
            LinkTarget::Internal(name) if registry.get(name).is_some() => {
                yuba::LinkTarget::Named(name)
            }
            LinkTarget::Internal(_) => continue,
        };
        let description = occurrence.alt_text.as_deref();
        if occurrence.quads.is_empty() {
            continue;
        }
        let mut owner = match tags.as_deref_mut() {
            Some(tags) => tags.annotation(page, occurrence.span_ptr)?,
            None => None,
        };

        points.clear();
        for q in occurrence.quads {
            let [a, b, c, d] = q.points.map(|[x, y]| [x, height - y]);
            let cross = (b[0] - a[0]) * (d[1] - a[1]) - (b[1] - a[1]) * (d[0] - a[0]);
            let quad = if cross < 0. {
                [b, a, d, c]
            } else {
                [a, b, c, d]
            };
            if version >= crate::PdfVersion::V1_6 {
                points.push(quad);
            } else {
                let mut rect = yuba::PageBox::new(a[0], a[1], a[0], a[1]);
                for [x, y] in quad {
                    rect.x1 = rect.x1.min(x);
                    rect.y1 = rect.y1.min(y);
                    rect.x2 = rect.x2.max(x);
                    rect.y2 = rect.y2.max(y);
                }
                page.link(
                    rect,
                    target,
                    description,
                    owner.as_deref_mut().map_or(
                        yuba::AnnotationParent::Untagged,
                        yuba::AnnotationParent::Reserved,
                    ),
                )?;
            }
        }
        if !points.is_empty() {
            page.link_quads(
                &points,
                target,
                description,
                owner.map_or(
                    yuba::AnnotationParent::Untagged,
                    yuba::AnnotationParent::Reserved,
                ),
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::draw_primitives::{LinkOccurrence, Quad};
    use crate::paragraph::LinkTarget;
    use crate::units::F32Units;

    fn ext_occ(url: &str, quads: Vec<Quad>) -> LinkOccurrence {
        LinkOccurrence {
            page_idx: 0,
            target: LinkTarget::External(Arc::new(url.to_string())),
            alt_text: None,
            quads,
            span_ptr: 0,
        }
    }

    #[test]
    fn native_multiline_links_use_per_line_bounds_before_pdf_16() -> std::io::Result<()> {
        use crate::PdfVersion::{V1_4, V1_5, V1_6};
        for version in [V1_4, V1_5, V1_6] {
            let mut doc = yuba::Document::with_version(Vec::new(), version)?;
            let mut page = doc.start_page(100., 100.)?;
            // A skewed line and a reflected line. The first line cannot use the first
            // and third vertices alone to compute the clickable extent.
            let lines = vec![
                Quad {
                    points: [[12., 20.], [52., 20.], [50., 10.], [10., 10.]],
                },
                Quad {
                    points: [[42., 40.], [12., 40.], [10., 30.], [40., 30.]],
                },
            ];
            let mut missing = ext_occ(
                "",
                vec![Quad {
                    points: [[1., 1.], [8., 1.], [8., 4.], [1., 4.]],
                }],
            );
            missing.target = LinkTarget::Internal(Arc::new("missing".into()));
            let links = [
                ext_occ("https://example.com/empty", Vec::new()),
                missing,
                ext_occ("https://example.com/body", lines),
            ];
            super::emit_native(
                &mut page,
                100.,
                version,
                links.into_iter(),
                &super::DestinationRegistry::new(),
                None,
            )?;
            page.finish()?;
            let bytes = doc.finish()?;
            let pdf = String::from_utf8_lossy(&bytes);
            assert!(!pdf.contains("/empty"));
            let annotations = pdf.matches("/Subtype /Link").count();
            if version < V1_6 {
                assert_eq!(annotations, 2);
                assert_eq!(pdf.matches("https://example.com/body").count(), 2);
                assert!(pdf.contains("/Rect [10 80 52 90]"));
                assert!(pdf.contains("/Rect [10 60 42 70]"));
                assert!(!pdf.contains("/QuadPoints"));
            } else {
                assert_eq!(annotations, 1);
                assert!(pdf.contains("/Rect [10 60 52 90]"));
                assert!(
                    pdf.contains("/QuadPoints [12 80 52 80 50 90 10 90 12 60 42 60 40 70 10 70]")
                );
            }
        }
        Ok(())
    }

    // ── content-area clipping (body annotations) ──────────────────────────
    //
    // `render_v2` paints `@page` margin boxes AFTER body content so page
    // headers/footers are not hidden by body backgrounds. Because PDF link
    // annotations are independent interactive objects, a body link that
    // happens to fall inside a margin-box strip stays clickable even
    // though the margin box now paints over it visually — the click
    // target and the visible text disagree. Body occurrences must
    // therefore be clipped to the content area before emission;
    // margin-box occurrences are collected separately and emitted
    // unclipped.

    fn a4_content_area() -> crate::draw_primitives::Rect {
        // A4 595x842pt with 60pt top/bottom, 40pt left/right margins.
        crate::draw_primitives::Rect {
            x: 40.0.as_pt(),
            y: 60.0.as_pt(),
            width: 515.0.as_pt(),
            height: 722.0.as_pt(),
        }
    }

    #[test]
    fn clip_body_drops_occurrence_entirely_in_bottom_margin() {
        // Body anchor positioned exactly where the `@bottom-*` margin
        // box will paint — after clipping there is no residual quad, so
        // the occurrence is dropped and no annotation reaches the PDF.
        let area = a4_content_area();
        let occs = vec![ext_occ(
            "https://example.com/target",
            // y range [800, 820] — below the 782 content-area bottom.
            vec![Quad {
                points: [
                    [100.0, 820.0],
                    [250.0, 820.0],
                    [250.0, 800.0],
                    [100.0, 800.0],
                ],
            }],
        )];
        let clipped = crate::link::clip_body_occurrences_to_content_area(occs, &area);
        assert!(
            clipped.is_empty(),
            "body link fully inside footer strip must be dropped, got {clipped:?}"
        );
    }

    #[test]
    fn clip_body_clamps_straddling_quad_to_content_area() {
        // Body link crossing the bottom boundary (y in [770, 800],
        // area bottom = 782) has its clickable strip clamped to
        // y in [770, 782] so the click target no longer overlaps the
        // margin-box strip.
        let area = a4_content_area();
        let occs = vec![ext_occ(
            "https://body.example",
            vec![Quad {
                points: [
                    [100.0, 800.0],
                    [250.0, 800.0],
                    [250.0, 770.0],
                    [100.0, 770.0],
                ],
            }],
        )];
        let clipped = crate::link::clip_body_occurrences_to_content_area(occs, &area);
        assert_eq!(clipped.len(), 1);
        assert_eq!(clipped[0].quads.len(), 1);
        let ys: Vec<f32> = clipped[0].quads[0].points.iter().map(|p| p[1]).collect();
        let max_y = ys.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        assert!((max_y - 782.0).abs() < 1e-4);
    }

    #[test]
    fn clip_body_preserves_multi_quad_link_with_partial_overlap() {
        // A multi-quad link (e.g. a wrapping <a>) with one quad in the
        // content area and one in the margin strip: keep the first, drop
        // the second, so the visible-and-clickable portion survives.
        let area = a4_content_area();
        let occs = vec![ext_occ(
            "https://wrap.example",
            vec![
                // Inside content area.
                Quad {
                    points: [
                        [100.0, 214.0],
                        [250.0, 214.0],
                        [250.0, 200.0],
                        [100.0, 200.0],
                    ],
                },
                // Bottom margin strip.
                Quad {
                    points: [
                        [100.0, 820.0],
                        [250.0, 820.0],
                        [250.0, 800.0],
                        [100.0, 800.0],
                    ],
                },
            ],
        )];
        let clipped = crate::link::clip_body_occurrences_to_content_area(occs, &area);
        assert_eq!(clipped.len(), 1);
        assert_eq!(
            clipped[0].quads.len(),
            1,
            "second (in-margin) quad must be dropped"
        );
    }

    #[test]
    fn clip_body_preserves_occurrence_entirely_inside() {
        let area = a4_content_area();
        let occs = vec![ext_occ(
            "https://legit.example",
            vec![Quad {
                points: [
                    [100.0, 214.0],
                    [250.0, 214.0],
                    [250.0, 200.0],
                    [100.0, 200.0],
                ],
            }],
        )];
        let before = occs.clone();
        let clipped = crate::link::clip_body_occurrences_to_content_area(occs, &area);
        assert_eq!(clipped.len(), 1);
        assert_eq!(clipped[0].quads, before[0].quads);
    }

    // ── mixed occurrences ─────────────────────────────────────────────────

    // ── wired (tagged) annotation path ───────────────────────────────────
    //
    // These tests exercise the `is_wired = true` branch in
    // `emit_link_annotations` (the `add_tagged_annotation` path) that is
    // never reached by the `None` tests above.
}
