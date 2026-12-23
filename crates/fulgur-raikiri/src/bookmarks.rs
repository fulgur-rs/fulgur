use crate::paint::RootSpace;
use fulgur_core::units::PX_TO_PT;
#[cfg(feature = "legacy")]
use fulgur_core::{Error, Result};
#[cfg(feature = "legacy")]
use krilla::{
    destination::XyzDestination,
    outline::{Outline, OutlineNode},
};
use raikiri_html::{
    ConsumerPropertyRegistration, DocumentLayout, DomView, FragmentKind, NodeId, Page,
    computed::ComputedVisibility,
};
use raikiri_traits::{
    ConsumerPropertyEvent, ConsumerPropertyObserver, ConsumerPropertyValue, NodeKind,
};
use std::collections::HashMap;
use yuba::geom::Point;

#[cfg(feature = "legacy")]
mod raw;

#[derive(Default)]
struct Heading {
    source_order: u32,
    level: Option<i32>,
    label: Option<String>,
    closed: bool,
}

#[derive(Default)]
pub(super) struct BookmarkCollector {
    headings: HashMap<NodeId, Heading>,
}

impl ConsumerPropertyObserver for BookmarkCollector {
    fn observe_event(&mut self, event: ConsumerPropertyEvent) -> std::io::Result<()> {
        let heading = self.headings.entry(event.node_id).or_default();
        heading.source_order = event.source_order;
        match (event.property_name.as_str(), event.value) {
            ("bookmark-level", ConsumerPropertyValue::Integer(level)) => {
                heading.level = Some(level)
            }
            ("bookmark-level", _) => heading.level = None,
            ("bookmark-label", ConsumerPropertyValue::Text(label)) => heading.label = Some(label),
            ("bookmark-label", _) => heading.label = None,
            ("bookmark-state", ConsumerPropertyValue::Keyword(state)) => {
                heading.closed = state == "closed"
            }
            _ => {}
        }
        Ok(())
    }
}

pub(super) fn registrations() -> Vec<ConsumerPropertyRegistration> {
    vec![
        ConsumerPropertyRegistration::integer_or_none("bookmark-level").non_inherited(),
        ConsumerPropertyRegistration::text("bookmark-label").non_inherited(),
        ConsumerPropertyRegistration::keyword("bookmark-state", &["open", "closed"])
            .non_inherited(),
    ]
}

pub(super) fn heading_stylesheet() -> &'static str {
    "h1,h2,h3,h4,h5,h6 {bookmark-label:content(text)}
     h1 {bookmark-level:1} h2 {bookmark-level:2} h3 {bookmark-level:3}
     h4 {bookmark-level:4} h5 {bookmark-level:5} h6 {bookmark-level:6}"
}

#[derive(Clone)]
pub(crate) struct Position(pub usize, pub Point);

fn first_descendant(
    dom: DomView<'_>,
    node: NodeId,
    positions: &HashMap<NodeId, Position>,
) -> Option<Position> {
    let mut pending: Vec<_> = dom.children(node).collect();
    pending.reverse();
    while let Some(node) = pending.pop() {
        if let Some(position) = positions.get(&node) {
            return Some(position.clone());
        }
        let children: Vec<_> = dom.children(node).collect();
        pending.extend(children.into_iter().rev());
    }
    None
}

/// A PDF outline and the open state of each entry in preorder.
#[derive(Default)]
#[cfg(feature = "legacy")]
pub(super) struct BookmarkOutline {
    pub(super) outline: Outline,
    pub(super) open: Vec<bool>,
}

/// The document outline of a laid-out document.
#[cfg(feature = "legacy")]
pub(super) fn outline(document: &DocumentLayout, collector: BookmarkCollector) -> BookmarkOutline {
    let mut builder = OutlineBuilder::default();
    builder.add_layout(document, collector);
    builder.finish()
}

/// A heading placed in the outline.
pub(crate) struct Entry {
    source_order: u32,
    node: NodeId,
    pub(crate) level: i32,
    pub(crate) label: String,
    pub(crate) position: Position,
    pub(crate) closed: bool,
}

/// Only placed headings survive a streaming page callback. The final
/// source order may differ from page order, for example in columns.
#[derive(Default)]
pub(super) struct OutlineBuilder {
    entries: Vec<Entry>,
}

#[derive(Default)]
struct Positions {
    positions: HashMap<NodeId, Position>,
    boxes: HashMap<NodeId, Position>,
}

#[cfg(test)]
pub(crate) fn indexed_pages() -> usize {
    INDEXED_PAGES.get()
}

#[cfg(test)]
thread_local! {
    static INDEXED_PAGES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Positions {
    /// Record the positions of the visible fragments of `page`.
    fn add_page(&mut self, page: &Page<'_>) {
        #[cfg(test)]
        INDEXED_PAGES.set(INDEXED_PAGES.get() + 1);
        let dom = page.dom();
        let space = RootSpace::of_page(page);
        for fragment in page.fragments() {
            let node = fragment.node();
            let element = if dom.kind(node) == Some(NodeKind::Text) {
                dom.parent(node).unwrap_or(node)
            } else {
                node
            };
            let rect = fragment.rect();
            if !visible(page, element)
                || ![rect.x, rect.y, rect.width, rect.height]
                    .iter()
                    .all(|value| value.is_finite())
                || rect.width <= 0.0
                || rect.height <= 0.0
            {
                continue;
            }
            // The heading is where the painter draws it, after relative
            // offsets and transforms, the root element's included.
            let Some(point) = page
                .paint_transform(node)
                .and_then(|transform| space.apply(transform.apply((rect.x, rect.y))))
                .filter(|point| point.0.is_finite() && point.1.is_finite())
            else {
                continue;
            };
            let position = Position(
                page.index() as usize,
                Point::from_xy(point.0 * PX_TO_PT, point.1 * PX_TO_PT),
            );
            self.positions
                .entry(node)
                .or_insert_with(|| position.clone());
            if fragment.kind() == FragmentKind::Box {
                self.boxes.entry(node).or_insert(position);
            }
        }
    }
}

impl OutlineBuilder {
    pub(super) fn add_layout(&mut self, layout: &DocumentLayout, collector: BookmarkCollector) {
        if let Some(first) = layout.page(0) {
            self.add_headings(&first, collector, |index| {
                for page in layout.pages() {
                    index.add_page(&page);
                }
            });
        }
    }

    /// PageSink supplies all properties with the element's first fragment.
    /// Positions from previous pages cannot belong to these new headings.
    pub(super) fn add_stream_page(
        &mut self,
        page: &Page<'_>,
        events: Vec<ConsumerPropertyEvent>,
    ) -> std::io::Result<()> {
        let mut collector = BookmarkCollector::default();
        for event in events {
            collector.observe_event(event)?;
        }
        self.add_headings(page, collector, |index| index.add_page(page));
        Ok(())
    }

    fn add_headings(
        &mut self,
        page: &Page<'_>,
        collector: BookmarkCollector,
        build: impl FnOnce(&mut Positions),
    ) {
        let index = std::cell::LazyCell::new(|| {
            let mut index = Positions::default();
            build(&mut index);
            index
        });
        let dom = page.dom();
        for (node, heading) in collector.headings {
            let Some(level) = heading.level.filter(|level| *level > 0) else {
                continue;
            };
            let Some(label) = heading.label else {
                continue;
            };
            let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
            if label.is_empty() || !visible(page, node) {
                continue;
            }
            let Some(position) = index
                .boxes
                .get(&node)
                .cloned()
                .or_else(|| first_descendant(dom, node, &index.positions))
            else {
                continue;
            };
            self.entries.push(Entry {
                source_order: heading.source_order,
                node,
                level,
                label,
                position,
                closed: heading.closed,
            });
        }
    }

    pub(crate) fn into_entries(mut self) -> Vec<Entry> {
        self.entries
            .sort_by_key(|entry| (entry.source_order, entry.node));
        self.entries
    }

    /// Nest the placed headings by level, in source order.
    #[cfg(feature = "legacy")]
    pub(super) fn finish(self) -> BookmarkOutline {
        let mut outline = Outline::new();
        let mut open = Vec::new();
        let mut pending: Vec<(i32, OutlineNode)> = Vec::new();
        let attach = |pending: &mut Vec<(i32, OutlineNode)>, outline: &mut Outline| {
            if let Some((_, node)) = pending.pop() {
                if let Some((_, parent)) = pending.last_mut() {
                    parent.push_child(node);
                } else {
                    outline.push_child(node);
                }
            }
        };
        for entry in self.into_entries() {
            while pending
                .last()
                .is_some_and(|(parent_level, _)| *parent_level >= entry.level)
            {
                attach(&mut pending, &mut outline);
            }
            // The initial value of `bookmark-state` is `open` (CSS GCPM 3).
            open.push(!entry.closed);
            pending.push((
                entry.level,
                OutlineNode::new(
                    entry.label,
                    XyzDestination::new(
                        entry.position.0,
                        krilla::geom::Point::from_xy(entry.position.1.x, entry.position.1.y),
                    ),
                ),
            ));
        }
        while !pending.is_empty() {
            attach(&mut pending, &mut outline);
        }
        BookmarkOutline { outline, open }
    }
}

/// Rewrite the outline `/Count` entries of a finished PDF so that entries
/// marked open in `open` (preorder, matching the outline passed to Krilla)
/// start expanded.
///
/// Krilla 0.7 writes every entry closed, with a negative count of its direct
/// children. ISO 32000-2 §12.3.3 defines an open entry's count as its number
/// of visible descendants and a closed entry's as the negated number that
/// would be visible if it were opened; the outline root counts every visible
/// entry. A document with no open parent entry is returned unchanged.
///
/// Only the outline dictionaries are read, through the cross-reference
/// table, and the counts are patched in place (see [`raw`]); the rest of
/// the document is neither parsed nor copied.
#[cfg(feature = "legacy")]
pub(super) fn apply_open_state(pdf: Vec<u8>, open: &[bool]) -> Result<Vec<u8>> {
    if !open.contains(&true) {
        return Ok(pdf);
    }
    let malformed = || Error::PdfGeneration("outline state: unexpected PDF structure".into());
    let (layout, edits) = {
        let raw = raw::RawPdf::new(&pdf).ok_or_else(malformed)?;
        let catalog = raw.dictionary(raw.root).ok_or_else(malformed)?;
        let Some(raw::Value::Reference(root)) = raw::get(&catalog, b"Outlines") else {
            return Err(malformed());
        };
        let root = *root;
        let mut states = open.iter().copied();
        let mut counts = Vec::new();
        let visible =
            visible_descendants(&raw, root, &mut states, &mut counts).ok_or_else(malformed)?;
        counts.push((root, visible));
        let mut edits = Vec::new();
        for (number, count) in counts {
            let dictionary = raw.dictionary(number).ok_or_else(malformed)?;
            let Some(entry) = raw::entry(&dictionary, b"Count") else {
                return Err(malformed());
            };
            if entry.value != raw::Value::Integer(count) {
                edits.push((entry.span.clone(), format!("/Count {count}").into_bytes()));
            }
        }
        (raw.layout(), edits)
    };
    if edits.is_empty() {
        return Ok(pdf);
    }
    raw::patch(pdf, layout, edits).ok_or_else(malformed)
}

/// Count the entries below `parent` that are visible when it is open, and
/// record the `/Count` of every child that has children of its own.
///
/// Running out of `states` means the outline is not the one that was
/// written, which also bounds the walk.
#[cfg(feature = "legacy")]
fn visible_descendants(
    pdf: &raw::RawPdf<'_>,
    parent: u32,
    states: &mut impl Iterator<Item = bool>,
    counts: &mut Vec<(u32, i64)>,
) -> Option<i64> {
    let mut visible = 0;
    let mut next = match raw::get(&pdf.dictionary(parent)?, b"First") {
        Some(raw::Value::Reference(first)) => Some(*first),
        _ => None,
    };
    while let Some(child) = next {
        let open = states.next()?;
        let entry = pdf.dictionary(child)?;
        let below = if raw::get(&entry, b"First").is_some() {
            let below = visible_descendants(pdf, child, states, counts)?;
            counts.push((child, if open { below } else { -below }));
            below
        } else {
            0
        };
        visible += 1 + if open { below } else { 0 };
        next = match raw::get(&entry, b"Next") {
            Some(raw::Value::Reference(next)) => Some(*next),
            _ => None,
        };
    }
    Some(visible)
}

fn visible(page: &Page<'_>, node: NodeId) -> bool {
    page.computed(node)
        .is_some_and(|style| matches!(style.visibility, ComputedVisibility::Visible))
}

#[cfg(test)]
mod tests;
