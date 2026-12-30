use crate::paint::RootSpace;
use fulgur_core::units::PX_TO_PT;
use raikiri_html::{
    ConsumerPropertyRegistration, DocumentLayout, DomView, FragmentKind, NodeId, Page,
    computed::ComputedVisibility,
};
use raikiri_traits::{
    ConsumerPropertyEvent, ConsumerPropertyObserver, ConsumerPropertyValue, NodeKind,
};
use std::collections::HashMap;
use yuba::geom::Point;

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
}

fn visible(page: &Page<'_>, node: NodeId) -> bool {
    page.computed(node)
        .is_some_and(|style| matches!(style.visibility, ComputedVisibility::Visible))
}

#[cfg(test)]
mod tests;
