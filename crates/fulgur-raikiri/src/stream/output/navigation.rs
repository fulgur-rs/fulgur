//! Emit external links with each page and resolve local targets after layout.
use super::{Doc, Record};
use crate::bookmarks::Entry;
use crate::paint::{
    Destinations,
    navigation::{Area, Href, PageLink},
};
use fulgur_core::{Error, Result, units::PX_TO_PT};
use pdf_writer::{Name, Rect, Str, types::ActionType};

// External actions are final at page delivery, even before the structure tree.
// Only mixed arrays need slots to keep their original annotation order.
pub(super) fn emit_ready(
    doc: &mut Doc<impl std::io::Write>,
    height: f32,
    mut annotations: yuba::DeferredAnnotations,
    links: Vec<PageLink>,
    mut tags: Option<&mut super::Native>,
) -> Result<Option<Box<super::PendingLinks>>> {
    let ready = |link: &PageLink| matches!(link.href, Href::External(_));
    let mut slots = Vec::new();
    let links = if let Some(last) = links.iter().rposition(ready) {
        let mut pending = Vec::new();
        for (i, link) in links.into_iter().enumerate() {
            if link.areas.is_empty() {
                continue;
            }
            if ready(&link) {
                let (bounds, action) = annotation(height, &link, doc.version() >= (1, 6), None);
                if let Some(index) = link.tag {
                    let tree = tags.as_deref_mut().ok_or_else(|| {
                        Error::PdfGeneration("missing link structure tree".into())
                    })?;
                    let (reserved, text) = tree.annotation_parent(doc, index)?;
                    doc.deferred_link(&mut annotations, None, bounds, text, reserved, action)?;
                } else {
                    doc.deferred_link(&mut annotations, None, bounds, None, None, action)?;
                }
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
        let parent = tag
            .map(|i| {
                tags.get(&i).ok_or_else(|| {
                    Error::PdfGeneration("missing internal link structure element".into())
                })
            })
            .transpose()?;
        let (bounds, action) = annotation(page.height(), link, doc.version() >= (1, 6), dest);
        doc.deferred_link(
            &mut annotations,
            slots.get(i),
            bounds,
            parent.and_then(|(_, name)| name.as_deref()),
            parent.map(|(id, _)| id),
            action,
        )?;
    }
    doc.finish_annotations(annotations)?;
    Ok(())
}

fn annotation<'a>(
    height: f32,
    link: &'a PageLink,
    quads: bool,
    dest: Option<pdf_writer::Ref>,
) -> (
    Rect,
    impl FnOnce(&mut pdf_writer::writers::Annotation<'_>) + 'a,
) {
    let PageLink { href, areas, .. } = link;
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
    (Rect::new(l, b, r, t), move |link| {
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
    })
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
