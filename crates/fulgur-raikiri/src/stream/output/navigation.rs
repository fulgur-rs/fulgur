//! Emit external links with each page and resolve local targets after layout.
use super::{Doc, PageIndex, index::PageInfo};
use crate::bookmarks::Entry;
use crate::paint::navigation::{Area, Href, PageLink};
use fulgur_core::{Error, Result, units::PX_TO_PT};
use pdf_writer::Ref;
use pdf_writer::{Name, Rect, Str, types::ActionType};
use std::num::NonZeroUsize;

// Only the final anchor index knows which targets exist and which
// occurrence of a duplicate id wins. Keep each decoded name once.
#[derive(Default)]
pub(super) struct Targets(std::collections::HashMap<String, usize>);

impl Targets {
    fn intern(&mut self, name: String) -> usize {
        let next = self.0.len();
        *self.0.entry(name).or_insert(next)
    }

    pub(super) fn resolve(
        self,
        doc: &mut Doc<impl std::io::Write>,
        pages: &PageIndex,
        anchors: &raikiri_html::AnchorIndex,
    ) -> Result<Vec<Option<Ref>>> {
        // Preserve first-use order regardless of the hash seed.
        let mut ordered = vec![None; self.0.len()];
        for (name, index) in self.0 {
            ordered[index] = anchors.get(&name);
        }
        ordered
            .into_iter()
            .map(|anchor| {
                let Some(anchor) = anchor else {
                    return Ok(None);
                };
                let target = pages
                    .get(anchor.page_index as usize)
                    .ok_or_else(|| Error::PdfGeneration("invalid target page".into()))?;
                let Some((x, y)) = target
                    .space
                    .apply(anchor.point)
                    .filter(|(x, y)| x.is_finite() && y.is_finite())
                else {
                    return Ok(None);
                };
                Ok(Some(doc.destination(
                    target.id,
                    yuba::Destination::Position {
                        x: x * PX_TO_PT,
                        y: target.height() - y * PX_TO_PT,
                        zoom: None,
                    },
                )?))
            })
            .collect()
    }
}

pub(super) struct PendingLink {
    target: usize,
    tag: Option<NonZeroUsize>,
    areas: PendingAreas,
}

// Only rotated or fragmented links need a separate allocation until EOF.
enum PendingAreas {
    Rect(yuba::geom::Rect),
    Regions(Box<[Area]>),
}

impl From<Vec<Area>> for PendingAreas {
    fn from(areas: Vec<Area>) -> Self {
        match areas.as_slice() {
            [Area::Rect(rect)] => Self::Rect(*rect),
            _ => Self::Regions(areas.into_boxed_slice()),
        }
    }
}

enum Action<'a> {
    GoTo(Ref),
    Uri(&'a str),
}

#[cfg(test)]
mod tests;

// Before PDF 1.6, each clickable region needs its own rectangle. A
// single bounding box would cover whitespace between the fragments.
fn regions(areas: &[Area], quads: bool) -> std::slice::Chunks<'_, Area> {
    areas.chunks(if quads { areas.len().max(1) } else { 1 })
}

// Emit external actions as soon as their geometry is final. When a
// running margin may append more actions, reserve every internal link's
// slot now so those actions cannot jump ahead of the body links.
pub(super) fn emit_ready(
    doc: &mut Doc<impl std::io::Write>,
    height: f32,
    list: super::PendingLinks,
    links: Vec<PageLink>,
    targets: &mut Targets,
    mut tags: Option<&mut super::Native>,
    keep_open: bool,
) -> Result<Option<Box<super::PendingLinks>>> {
    let quads = doc.version() >= (1, 6);
    let ready = |link: &PageLink| matches!(link.href, Href::External(_));
    let mut annotations = list.annotations;
    let mut slots = list.slots.into_vec();
    let last = links.iter().rposition(ready);
    let mut pending = list.links.into_vec();
    for (i, link) in links.into_iter().enumerate() {
        if link.areas.is_empty() {
            continue;
        }
        match link.href {
            Href::External(uri) => {
                for areas in regions(&link.areas, quads) {
                    let (bounds, action) = annotation(height, areas, quads, Action::Uri(&uri));
                    if let Some(index) = link.tag {
                        let tree = tags.as_deref_mut().ok_or_else(|| {
                            Error::PdfGeneration("missing link structure tree".into())
                        })?;
                        let (reserved, text) = tree.annotation_parent(doc, index.get())?;
                        doc.deferred_link(&mut annotations, None, bounds, text, reserved, action)?;
                    } else {
                        doc.deferred_link(&mut annotations, None, bounds, None, None, action)?;
                    }
                }
            }
            Href::Internal(name) => {
                if keep_open || last.is_some_and(|last| i < last) {
                    slots.extend(regions(&link.areas, quads).map(|_| annotations.reserve_slot()));
                }
                pending.push(PendingLink {
                    target: targets.intern(name),
                    tag: link.tag,
                    areas: link.areas.into(),
                });
            }
        }
    }
    if pending.is_empty() && !keep_open {
        doc.finish_annotations(annotations)?;
        Ok(None)
    } else {
        Ok(Some(Box::new(super::PendingLinks {
            links: pending.into_boxed_slice(),
            slots: slots.into_boxed_slice(),
            annotations,
        })))
    }
}

pub(super) fn links(
    doc: &mut Doc<impl std::io::Write>,
    page: &PageInfo,
    super::PendingLinks {
        links,
        slots,
        mut annotations,
    }: super::PendingLinks,
    tags: &crate::tagging::native::Links,
    dests: &[Option<Ref>],
) -> Result<()> {
    let quads = doc.version() >= (1, 6);
    let mut slots = slots.iter();
    for link in &links {
        let dest = *dests
            .get(link.target)
            .ok_or_else(|| Error::PdfGeneration("missing internal link destination slot".into()))?;
        let single;
        let areas = match &link.areas {
            PendingAreas::Rect(rect) => {
                single = Area::Rect(*rect);
                std::slice::from_ref(&single)
            }
            PendingAreas::Regions(areas) => areas.as_ref(),
        };
        for areas in regions(areas, quads) {
            // Missing targets still own their slots in the annotation order.
            let slot = slots.next();
            let Some(dest) = dest else {
                continue;
            };
            let parent = link
                .tag
                .map(|i| {
                    tags.get(&i.get()).ok_or_else(|| {
                        Error::PdfGeneration("missing internal link structure element".into())
                    })
                })
                .transpose()?;
            let (bounds, action) = annotation(page.height(), areas, quads, Action::GoTo(dest));
            doc.deferred_link(
                &mut annotations,
                slot,
                bounds,
                parent.and_then(|(_, name)| name.as_deref()),
                parent.map(|(id, _)| id),
                action,
            )?;
        }
    }
    doc.finish_annotations(annotations)?;
    Ok(())
}

fn annotation_bounds(height: f32, areas: &[Area]) -> Rect {
    if let [Area::Rect(rect)] = areas {
        return Rect::new(
            rect.left(),
            height - rect.bottom(),
            rect.right(),
            height - rect.top(),
        );
    }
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
    Rect::new(l, b, r, t)
}

fn annotation<'a>(
    height: f32,
    areas: &'a [Area],
    quads: bool,
    target: Action<'a>,
) -> (
    Rect,
    impl FnOnce(&mut pdf_writer::writers::Annotation<'_>) + 'a,
) {
    let write_quads = quads && !matches!(areas, [Area::Rect(_)]);
    (annotation_bounds(height, areas), move |link| {
        if write_quads {
            link.quad_points(
                areas
                    .iter()
                    .flat_map(|area| area.corners())
                    .flat_map(|p| [p.x, height - p.y]),
            );
        }
        let mut action = link.action();
        match target {
            Action::GoTo(dest) => {
                action.action_type(ActionType::GoTo).pair(Name(b"D"), dest);
            }
            Action::Uri(uri) => {
                action.action_type(ActionType::Uri).uri(Str(uri.as_bytes()));
            }
        }
    })
}

pub(super) fn outline(
    doc: &mut Doc<impl std::io::Write>,
    pages: &PageIndex,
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

#[test]
fn pending_link_storage() {
    let rect = yuba::geom::Rect::from_xywh(1., 2., 3., 4.).unwrap();
    let areas = PendingAreas::from(vec![Area::Rect(rect)]);
    assert!(matches!(areas, PendingAreas::Rect(stored) if stored == rect));
    // Keep the record within the original target, optional tag and slice
    // footprint on 64-bit platforms.
    #[cfg(target_pointer_width = "64")]
    assert!(size_of::<PendingLink>() <= size_of::<(usize, Option<usize>, Box<[Area]>)>());
}

#[test]
fn deferred_links_distinguish_missing_anchors_from_broken_indexes() {
    use super::{PaintRect, PendingLinks, RootSpace};

    fn resolve(dests: &[Option<Ref>]) -> Result<()> {
        let mut doc = Doc::new(Vec::new())?;
        let mut page = doc.start_page(75., 75.)?;
        let annotations = page.defer_annotations()?;
        let info = PageInfo {
            id: page.finish_with(|_| {})?,
            bounds: PaintRect::new(0., 0., 100., 100.),
            space: RootSpace::Plain,
        };
        let pending = PendingLinks {
            annotations,
            slots: Box::default(),
            links: Box::new([PendingLink {
                target: 0,
                tag: NonZeroUsize::new(1),
                areas: PendingAreas::Rect(yuba::geom::Rect::from_xywh(1., 2., 3., 4.).unwrap()),
            }]),
        };
        links(&mut doc, &info, pending, &Default::default(), dests)
    }

    // An absent HTML anchor has an entry but no destination or tag.
    resolve(&[None]).unwrap();
    assert!(
        matches!(resolve(&[Some(Ref::new(1))]), Err(Error::PdfGeneration(msg)) if msg == "missing internal link structure element")
    );
    assert!(
        matches!(resolve(&[]), Err(Error::PdfGeneration(msg)) if msg == "missing internal link destination slot")
    );
}
