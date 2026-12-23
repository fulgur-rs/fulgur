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

// External actions without a structure parent are final at page delivery.
// Only mixed arrays need slots to keep their original annotation order.
pub(super) fn emit_ready(
    doc: &mut Doc<impl std::io::Write>,
    height: f32,
    mut annotations: yuba::DeferredAnnotations,
    links: Vec<PageLink>,
) -> Result<Option<Box<super::PendingLinks>>> {
    let ready = |link: &PageLink| link.tag.is_none() && matches!(link.href, Href::External(_));
    let mut slots = Vec::new();
    let links = if let Some(last) = links.iter().rposition(ready) {
        let mut pending = Vec::new();
        for (i, link) in links.into_iter().enumerate() {
            if link.areas.is_empty() {
                continue;
            }
            if ready(&link) {
                emit(doc, &mut annotations, height, &link, None, None, None)?;
            } else {
                if i < last {
                    slots.push(annotations.reserve_slot());
                }
                pending.push(link);
            }
        }
        pending
    } else {
        links
    };
    if links.is_empty() {
        doc.finish_annotations(annotations)?;
        Ok(None)
    } else {
        Ok(Some(Box::new(super::PendingLinks {
            links,
            slots: slots.into_boxed_slice(),
            annotations,
        })))
    }
}

pub(super) fn links(
    doc: &mut Doc<impl std::io::Write>,
    pages: &[Record],
    page: &Record,
    super::PendingLinks {
        links,
        slots,
        mut annotations,
    }: super::PendingLinks,
    tags: &crate::tagging::native::Links,
    dests: Destinations<'_>,
) -> Result<()> {
    for (i, link) in links.iter().enumerate() {
        let PageLink {
            href, areas, tag, ..
        } = link;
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
        let parent = tag.and_then(|i| tags.get(&i));
        emit(
            doc,
            &mut annotations,
            page.height(),
            link,
            slots.get(i),
            parent,
            dest,
        )?;
    }
    doc.finish_annotations(annotations)?;
    Ok(())
}

fn emit(
    doc: &mut Doc<impl std::io::Write>,
    annotations: &mut yuba::DeferredAnnotations,
    height: f32,
    link: &PageLink,
    slot: Option<&yuba::AnnotationSlot>,
    parent: Option<&(yuba::TagId, Option<String>)>,
    dest: Option<pdf_writer::Ref>,
) -> Result<()> {
    let PageLink { href, areas, .. } = link;
    let quads = doc.version() >= (1, 6);
    let write_quads = quads && !matches!(areas.as_slice(), [Area::Rect(_)]);
    let (mut l, mut b, mut r, mut t) = (
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    );
    for area in areas {
        for p in area.corners() {
            let y = height - p.y;
            l = l.min(p.x);
            r = r.max(p.x);
            b = b.min(y);
            t = t.max(y);
        }
    }
    let write = |link: &mut pdf_writer::writers::Annotation<'_>| {
        if let Some((_, Some(text))) = parent {
            link.contents(TextStr(text));
        }
        link.subtype(AnnotationType::Link)
            .flags(AnnotationFlags::PRINT)
            .rect(Rect::new(l, b, r, t))
            .border(0., 0., 0., None);
        if write_quads {
            link.quad_points(
                areas
                    .iter()
                    .flat_map(|area| area.corners())
                    .flat_map(|p| [p.x, height - p.y]),
            );
        }
        let mut action = link.action();
        if let Some(dest) = dest {
            action.action_type(ActionType::GoTo).pair(Name(b"D"), dest);
        } else if let Href::External(uri) = href {
            action.action_type(ActionType::Uri).uri(Str(uri.as_bytes()));
        }
    };
    let tag = parent.map(|(id, _)| id);
    if let Some(slot) = slot {
        doc.fill_annotation(annotations, slot, tag, write)?;
    } else {
        doc.add_annotation(annotations, tag, write)?;
    }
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
