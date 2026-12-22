//! Resolve document-wide navigation against the final page list.
use super::{Doc, Record};
use crate::bookmarks::Entry;
use crate::paint::{
    Destinations,
    navigation::{Area, Href, PageLink},
};
use fulgur_core::{Error, Result, units::PX_TO_PT};
use pdf_writer::{
    Name, Rect, Ref, Str, TextStr,
    types::{ActionType, AnnotationType},
};

fn target(
    doc: &mut Doc<impl std::io::Write>,
    pages: &[Record],
    index: usize,
    x: f32,
    y: f32,
) -> Result<Ref> {
    let page = pages
        .get(index)
        .ok_or_else(|| Error::PdfGeneration("invalid target page".into()))?;
    let id = doc.reserve()?;
    doc.object(id, |c| {
        c.destination(id)
            .page(page.id)
            .xyz(x, page.height() - y, None);
    })?;
    Ok(id)
}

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
    quads: bool,
) -> Result<()> {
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
            Some(target(doc, pages, index, x * PX_TO_PT, y * PX_TO_PT)?)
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
            for p in krilla::geom::Quadrilateral::from(*area).0 {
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

#[derive(Default)]
struct Branch {
    children: Vec<usize>,
    visible: i32,
}

/// Compute visible descendant counts bottom up, then emit siblings in order.
pub(super) fn outline(
    doc: &mut Doc<impl std::io::Write>,
    pages: &[Record],
    entries: Vec<Entry>,
) -> Result<Option<Ref>> {
    if entries.is_empty() {
        return Ok(None);
    }
    let root = entries.len();
    let mut nodes: Vec<Branch> = (0..=root).map(|_| Branch::default()).collect();
    let mut stack = Vec::<usize>::new();
    let mut ids = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        while stack
            .last()
            .is_some_and(|&k| entries[k].level >= entry.level)
        {
            stack.pop();
        }
        nodes[stack.last().copied().unwrap_or(root)]
            .children
            .push(i);
        ids.push(doc.reserve()?);
        stack.push(i);
    }
    ids.push(doc.reserve()?);
    for i in (0..root).rev().chain([root]) {
        nodes[i].visible = nodes[i]
            .children
            .iter()
            .map(|&k| {
                1 + if entries[k].closed {
                    0
                } else {
                    nodes[k].visible
                }
            })
            .sum();
    }
    for (parent, node) in nodes.iter().enumerate() {
        for (j, &i) in node.children.iter().enumerate() {
            let entry = &entries[i];
            let point = entry.position.1;
            let dest = target(doc, pages, entry.position.0, point.x, point.y)?;
            doc.object(ids[i], |c| {
                let mut item = c.outline_item(ids[i]);
                item.title(TextStr(&entry.label))
                    .parent(ids[parent])
                    .pair(Name(b"Dest"), dest);
                if j > 0 {
                    item.prev(ids[node.children[j - 1]]);
                }
                if let Some(&next) = node.children.get(j + 1) {
                    item.next(ids[next]);
                }
                let branch = &nodes[i];
                if let (Some(&first), Some(&last)) =
                    (branch.children.first(), branch.children.last())
                {
                    item.first(ids[first])
                        .last(ids[last])
                        .count(if entry.closed {
                            -branch.visible
                        } else {
                            branch.visible
                        });
                }
            })?;
        }
    }
    let branch = &nodes[root];
    doc.object(ids[root], |c| {
        c.outline(ids[root])
            .first(ids[branch.children[0]])
            .last(ids[*branch.children.last().unwrap()])
            .count(branch.visible);
    })?;
    Ok(Some(ids[root]))
}
