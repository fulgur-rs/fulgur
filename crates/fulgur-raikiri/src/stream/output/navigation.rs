//! Resolve document-wide navigation against the final page list.
use super::{Doc, Record};
use crate::bookmarks::Entry;
use crate::paint::{
    Destinations,
    navigation::{Area, Href, PageLink},
};
use fulgur_core::{Error, Result, units::PX_TO_PT};
use pdf_writer::{
    Name, Rect, Str, TextStr,
    types::{ActionType, AnnotationFlags, AnnotationType},
};

pub(super) fn links(
    doc: &mut Doc<impl std::io::Write>,
    pages: &[Record],
    page: &Record,
    super::PendingLinks {
        links,
        mut annotations,
    }: super::PendingLinks,
    tags: &crate::tagging::native::Links,
    dests: Destinations<'_>,
) -> Result<()> {
    let quads = doc.version() >= (1, 6);
    let mut points = Vec::new();
    for PageLink {
        href, areas, tag, ..
    } in &links
    {
        if areas.is_empty() {
            continue;
        }
        let dest = if let Href::Internal(name) = href {
            let Some((index, (x, y))) = dests.point(name) else {
                continue;
            };
            let target = pages
                .get(index)
                .ok_or_else(|| Error::PdfGeneration("invalid target page".into()))?;
            Some(doc.destination(
                target.id,
                yuba::Destination::Position {
                    x: x * PX_TO_PT,
                    y: target.height() - y * PX_TO_PT,
                    zoom: None,
                },
            )?)
        } else {
            None
        };
        let write_quads = quads && !matches!(areas.as_slice(), [Area::Rect(_)]);
        points.clear();
        let (mut l, mut b, mut r, mut t) = (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        );
        for area in areas {
            for p in area.corners() {
                let y = page.height() - p.y;
                l = l.min(p.x);
                r = r.max(p.x);
                b = b.min(y);
                t = t.max(y);
                if write_quads {
                    points.extend([p.x, y]);
                }
            }
        }
        let parent = tag.and_then(|i| tags.get(&i));
        doc.add_annotation(&mut annotations, parent.map(|(id, _)| id), |link| {
            if let Some((_, Some(text))) = parent {
                link.contents(TextStr(text));
            }
            link.subtype(AnnotationType::Link)
                .flags(AnnotationFlags::PRINT)
                .rect(Rect::new(l, b, r, t))
                .border(0., 0., 0., None);
            if write_quads {
                link.quad_points(points.iter().copied());
            }
            let mut action = link.action();
            if let Some(dest) = dest {
                action.action_type(ActionType::GoTo).pair(Name(b"D"), dest);
            } else if let Href::External(uri) = href {
                action.action_type(ActionType::Uri).uri(Str(uri.as_bytes()));
            }
        })?;
    }
    doc.finish_annotations(annotations)?;
    Ok(())
}

pub(super) fn outline(
    doc: &mut Doc<impl std::io::Write>,
    pages: &[Record],
    entries: Vec<Entry>,
) -> Result<()> {
    for entry in entries {
        let page = pages
            .get(entry.position.0)
            .ok_or_else(|| Error::PdfGeneration("invalid outline page".into()))?;
        let point = entry.position.1;
        doc.bookmark(
            entry.level,
            entry.label,
            entry.closed,
            page.id,
            yuba::Destination::Position {
                x: point.x,
                y: page.height() - point.y,
                zoom: None,
            },
        )?;
    }
    Ok(())
}
