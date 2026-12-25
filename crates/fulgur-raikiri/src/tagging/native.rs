//! Capture semantics while each layout window is live. Keep source IDs,
//! structure attributes and Yuba handles, never glyph runs or page DOMs.
use super::{
    ArtifactType, GeneratedKind, HashMap, HashSet, Ids, NodeId, Page, PdfTag, RunSource,
    StructureRole, Target, accessible_name, classify, image_name, is_decorative_image,
};
use crate::paint::surface::Op;
use std::io::{self, Write};
use yuba::layout::{Layout, WritingMode};
use yuba::{Document, Role, Tag, TagId};

fn writing_mode(page: &Page<'_>, node: NodeId, inherited: WritingMode) -> WritingMode {
    use raikiri_style::property::{Direction, WritingMode as Css};
    let Some(style) = page.computed(node) else {
        return inherited;
    };
    // The renderer-facing field can normalize orthogonal flows to horizontal.
    match (style.cssom_writing_mode, style.direction) {
        (Css::HorizontalTb, Direction::Ltr) => WritingMode::LtrTtb,
        (Css::HorizontalTb, Direction::Rtl) => WritingMode::RtlTtb,
        (Css::VerticalRl | Css::SidewaysRl, Direction::Ltr) => WritingMode::TtbRtl,
        // PDF has no matching mode for left-to-right columns or bottom-up lines.
        _ => inherited,
    }
}

pub(crate) type Links = HashMap<usize, (TagId, Option<String>)>;

// Source IDs survive layout window eviction. Generated content sorts before
// or after the owner's children, and by line and offset within a pseudo.
pub(crate) type Order = (u64, usize, usize, usize);

// Formatting-only wrappers such as <b> share a parent tag with their
// siblings. Their ::after must follow the last descendant, not the whole
// paragraph. Nested closing positions sort from the inside out.
fn closing_position(dom: super::DomView<'_>, mut node: NodeId) -> (u64, usize) {
    let mut depth = 1;
    while let Some(last) = dom.children(node).last() {
        node = last;
        depth += 1;
    }
    (node.0, depth)
}

fn visible(page: &Page<'_>, node: NodeId) -> bool {
    page.computed(node).is_none_or(|style| {
        matches!(
            style.visibility,
            raikiri_html::computed::ComputedVisibility::Visible
        )
    })
}

// Dropped readings leave no mark in the final tree. Inspect the source
// while it is available, without retaining DOM nodes or ordinary ruby text.
fn prepare_ruby(page: &Page<'_>, ruby: NodeId, element: &mut Element) {
    use raikiri_html::computed::ComputedDisplay;
    let dom = page.dom();
    let mut omitted = false;
    let mut rt_count = 0;
    for id in dom
        .children(ruby)
        .filter(|id| dom.local_name(*id) == Some("rt"))
    {
        if !visible(page, id)
            || page
                .computed(id)
                .is_some_and(|s| s.display == ComputedDisplay::None)
            || dom
                .attr(id, "aria-hidden")
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
        {
            as_span(element);
            return;
        }
        rt_count += 1;
        omitted |= dom.children(id).next().is_none();
    }
    if omitted {
        if let Some(reading) = ruby_reading(page, ruby) {
            // Transfer to the final RT once all page windows have closed.
            let props = element.properties();
            props.tag.actual_text = Some(reading);
            props.inferred_rt_count = rt_count;
        } else {
            as_span(element);
        }
    }
}

// An explicitly empty rt reads its base verbatim. Only infer the reading
// for unambiguous text pairs, never from hidden or nested markup.
fn ruby_reading(page: &Page<'_>, ruby: NodeId) -> Option<String> {
    if !visible(page, ruby) {
        return None;
    }
    let dom = page.dom();
    let mut reading = String::new();
    let mut base = String::new();
    for id in dom.children(ruby) {
        if let Some(value) = dom.text(id) {
            base.push_str(value);
            continue;
        }
        match dom.local_name(id) {
            Some("rp") | None => continue,
            Some("rt") => {}
            _ => return None,
        }
        if base.trim().is_empty() {
            return None;
        }
        let mut children = dom.children(id);
        if let Some(child) = children.next() {
            let text = dom.text(child)?.trim();
            if text.is_empty() || children.next().is_some() {
                return None;
            }
            reading.push_str(text);
        } else {
            reading.push_str(base.trim());
        }
        base.clear();
    }
    base.trim().is_empty().then_some(reading)
}

enum Item {
    Element(usize),
    Content(yuba::ContentId),
}
// Splitting one text node into several glyph runs leaves its reading
// position unchanged. Store that key once until another position appears.
#[derive(Default)]
enum Items {
    #[default]
    Empty,
    One(Order, Item),
    Shared(Order, Vec<Item>),
    // Ordinary source nodes need neither a closing depth nor a line and offset.
    ByNode(Vec<(u64, Item)>),
    Mixed(Vec<(Order, Item)>),
}

impl Items {
    fn push(&mut self, (key, item): (Order, Item)) {
        match self {
            Self::Empty => *self = Self::One(key, item),
            Self::One(..) => {
                let Self::One(previous, first) = std::mem::take(self) else {
                    unreachable!()
                };
                *self = if previous == key {
                    Self::Shared(key, vec![first, item])
                } else {
                    Self::distinct(previous, std::iter::once(first), key, item)
                };
            }
            Self::Shared(previous, items) if *previous == key => items.push(item),
            Self::Shared(previous, items) => {
                *self = Self::distinct(*previous, items.drain(..), key, item);
            }
            Self::ByNode(items) => {
                if let (node, 0, 0, 0) = key {
                    items.push((node, item));
                } else {
                    // A generated run can arrive on a later page. Restore every
                    // prefix key exactly before comparing all four components.
                    let mut mixed = Vec::with_capacity(items.len() + 1);
                    mixed.extend(items.drain(..).map(|(node, item)| ((node, 0, 0, 0), item)));
                    mixed.push((key, item));
                    *self = Self::Mixed(mixed);
                }
            }
            Self::Mixed(items) => items.push((key, item)),
        }
    }

    fn distinct(
        previous: Order,
        prefix: impl ExactSizeIterator<Item = Item>,
        key: Order,
        item: Item,
    ) -> Self {
        if let ((first, 0, 0, 0), (node, 0, 0, 0)) = (previous, key) {
            let mut entries = Vec::with_capacity(prefix.len() + 1);
            entries.extend(prefix.map(|item| (first, item)));
            entries.push((node, item));
            Self::ByNode(entries)
        } else {
            let mut entries = Vec::with_capacity(prefix.len() + 1);
            entries.extend(prefix.map(|item| (previous, item)));
            entries.push((key, item));
            Self::Mixed(entries)
        }
    }
}
struct Element {
    mode: WritingMode,
    role: StructureRole,
    items: Items,
    properties: Option<Box<Properties>>,
}
struct Properties {
    mode_change: Option<WritingMode>,
    tag: Tag,
    table_summary: Option<Box<str>>,
    link_name: Option<String>,
    reserved: Option<Box<yuba::AnnotationTag>>,
    pending_link: bool,
    inferred_rt_count: usize,
}
impl Element {
    fn new(role: impl Into<StructureRole>) -> Self {
        Self {
            mode: WritingMode::default(),
            role: role.into(),
            items: Items::default(),
            properties: None,
        }
    }
    fn properties(&mut self) -> &mut Properties {
        self.properties.get_or_insert_with(|| {
            Box::new(Properties {
                mode_change: None,
                tag: self.role.tag(),
                table_summary: None,
                link_name: None,
                reserved: None,
                pending_link: false,
                inferred_rt_count: 0,
            })
        })
    }
}

use fulgur_pdf::{HeaderRefs, TableLinks};

pub(crate) struct Native {
    root: TagId,
    version: (u8, u8),
    elements: Vec<Element>,
    containers: HashMap<NodeId, usize>,
    labels: HashMap<NodeId, usize>,
    spans: HashMap<(NodeId, GeneratedKind), usize>,
    loose: HashMap<NodeId, usize>,
    repeats: HashSet<NodeId>,
    seen: HashSet<NodeId>,
    ids: Ids,
    tables: Option<TableLinks>,
}
impl Native {
    pub(crate) fn new(doc: &mut Document<impl Write>) -> io::Result<Self> {
        let root = doc.tag(None, Tag::new(Role::Document))?;
        Ok(Self {
            root,
            version: doc.version(),
            elements: vec![Element::new(Role::Document)],
            containers: HashMap::new(),
            labels: HashMap::new(),
            spans: HashMap::new(),
            loose: HashMap::new(),
            repeats: HashSet::new(),
            seen: HashSet::new(),
            ids: Ids::new(),
            tables: (doc.version() >= (1, 6)).then(TableLinks::default),
        })
    }
    pub(crate) fn clear_label_index(&mut self) {
        self.ids = Ids::new();
    }

    pub(super) fn begin_page(&mut self, page: &Page<'_>) {
        let dom = page.dom();
        for fragment in page.fragments() {
            let node = fragment.node();
            if fragment.repeat().is_some() {
                self.repeats.insert(node);
            }
            // Empty cells and headings named by attributes may have no
            // paint marks. Capture them before the layout window expires.
            if fragment.kind() == raikiri_html::FragmentKind::Box
                && match dom.local_name(node) {
                    Some("td" | "th") => true,
                    Some(name)
                        if fulgur_core::tagging::heading_tag(name, |key| dom.attr(node, key))
                            .is_some() =>
                    {
                        ["aria-label", "aria-labelledby", "title"]
                            .iter()
                            .any(|attr| {
                                dom.attr(node, attr)
                                    .is_some_and(|value| !value.trim().is_empty())
                            })
                    }
                    _ => false,
                }
                && visible(page, node)
            {
                self.container(page, node);
            }
        }
    }
    pub(super) fn end_page(&mut self) {
        self.seen.extend(self.repeats.drain());
    }
    fn push(&mut self, parent: usize, order: Order, mut element: Element) -> usize {
        let inherited = self.elements[parent].mode;
        element.mode = element
            .properties
            .as_ref()
            .and_then(|p| p.mode_change)
            .unwrap_or(inherited);
        let index = self.elements.len();
        self.elements.push(element);
        self.elements[parent]
            .items
            .push((order, Item::Element(index)));
        index
    }
    fn container(&mut self, page: &Page<'_>, source: NodeId) -> usize {
        let dom = page.dom();
        let mut path = Vec::new();
        // Text leaves share their parent's structure element. Keep their
        // source order on marks without indexing every text node.
        let mut cursor = if dom.kind(source) == Some(super::NodeKind::Text) {
            dom.parent(source)
        } else {
            Some(source)
        };
        let mut parent = 0;
        while let Some(node) = cursor {
            if let Some(&id) = self.containers.get(&node) {
                parent = id;
                break;
            }
            path.push(node);
            cursor = dom.parent(node);
        }
        for node in path.into_iter().rev() {
            let inherited = self.elements[parent].mode;
            let mode = writing_mode(page, node, inherited);
            if let Some(name) = dom.local_name(node)
                && let Some((kind, role)) = classify(
                    page,
                    dom,
                    node,
                    name,
                    &self.ids,
                    self.version,
                    (self.elements[parent].role, mode != inherited),
                )
                && (!matches!(kind, PdfTag::Figure | PdfTag::H { .. }) || visible(page, node))
            {
                let note = fulgur_pdf::is_document_note(&kind, dom.attr(node, "role"));
                let mut element = if note && kind != PdfTag::Li {
                    Element::new(Role::Note)
                } else if let Some(role) = role {
                    Element::new(role)
                } else {
                    convert(&kind)
                };
                if mode != inherited {
                    element.properties().mode_change = Some(mode);
                }
                if let Some(language) = dom.attr(node, "lang").filter(|s| !s.trim().is_empty()) {
                    element.properties().tag.language = Some(language.to_owned());
                }
                if name == "table"
                    && element.role == Role::Table.into()
                    && self.version >= (1, 7)
                    && let Some(summary) = dom
                        .attr(node, "summary")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                {
                    element.properties().table_summary = Some(summary.into());
                }
                if kind == PdfTag::Span
                    && let Some(expanded) = super::abbreviation(dom, node, name, self.version)
                {
                    element.properties().tag.expanded = Some(expanded.to_owned());
                }
                if matches!(kind, PdfTag::Figure) {
                    element.properties().tag.alt = image_name(dom, node, &self.ids);
                }
                if element.role == Role::Ruby.into() {
                    prepare_ruby(page, node, &mut element);
                }
                if matches!(kind, PdfTag::Th { .. } | PdfTag::Td) {
                    if let Some(tables) = &mut self.tables {
                        let id = (element.role == Role::TH.into())
                            .then(|| dom.attr(node, "id"))
                            .flatten()
                            .filter(|s| !s.is_empty());
                        let headers = dom.attr(node, "headers").unwrap_or_default();
                        if (id.is_some() || !headers.is_empty())
                            && let Some(table) =
                                std::iter::successors(dom.parent(node), |&n| dom.parent(n))
                                    .find(|&n| dom.local_name(n) == Some("table"))
                        {
                            tables.record(table.0, self.elements.len(), id, headers);
                        }
                    }
                    let (cols, rows) = fulgur_pdf::cell_spans(
                        dom.attr(node, "colspan"),
                        dom.attr(node, "rowspan"),
                    );
                    if (cols, rows) != (1, 1) {
                        let tag = &mut element.properties().tag;
                        tag.col_span = cols;
                        tag.row_span = rows;
                    }
                }
                if matches!(kind, PdfTag::H { .. } | PdfTag::Link)
                    && let Some(name) = accessible_name(page, node, &self.ids)
                {
                    if kind == PdfTag::Link {
                        element.properties().link_name = Some(name);
                    } else {
                        element.properties().tag.title = Some(name);
                    }
                }
                parent = self.push(parent, (node.0, 0, 0, 0), element);
                if kind == PdfTag::Li {
                    let label = self.push(parent, (0, 0, 0, 0), Element::new(Role::Lbl));
                    self.labels.insert(node, label);
                    parent = self.push(parent, (1, 0, 0, 0), Element::new(Role::LBody));
                    if note {
                        parent = self.push(parent, (0, 0, 0, 0), Element::new(Role::Note));
                    }
                }
            }
            self.containers.insert(node, parent);
        }
        parent
    }
    pub(crate) fn link(
        &mut self,
        page: &Page<'_>,
        owner: NodeId,
        deferred: bool,
    ) -> Option<std::num::NonZeroUsize> {
        let index = self.container(page, owner);
        self.link_index(index, deferred)
    }

    // Keep the structure identity while the source DOM is live. No
    // placeholder geometry is retained for the rebuilt margin box.
    pub(crate) fn prepare_running_links(
        &mut self,
        page: &Page<'_>,
        boxes: &[raikiri_html::MarginBox],
    ) -> fulgur_core::Result<()> {
        for b in boxes {
            if let Some(running) = page
                .margin_box_running_element(b)
                .map_err(|e| fulgur_core::Error::Layout(e.to_string()))?
            {
                for link in running.layout.page().links() {
                    if let Some(owner) = running.layout.source_node(link.owner) {
                        self.container(page, owner);
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn running_link(
        &mut self,
        owner: NodeId,
        deferred: bool,
    ) -> Option<std::num::NonZeroUsize> {
        let index = *self.containers.get(&owner)?;
        self.link_index(index, deferred)
    }

    fn link_index(&mut self, index: usize, deferred: bool) -> Option<std::num::NonZeroUsize> {
        let element = &mut self.elements[index];
        if element.role != Role::Link.into() {
            return None;
        }
        if deferred {
            element.properties().pending_link = true;
        }
        // Index zero is always the Document root.
        std::num::NonZeroUsize::new(index)
    }

    // All fragments of a link share one future structure element.
    pub(crate) fn annotation_parent(
        &mut self,
        doc: &mut Document<impl Write>,
        index: usize,
    ) -> io::Result<(&mut yuba::AnnotationTag, Option<&str>)> {
        let properties = self.elements[index].properties();
        if properties.reserved.is_none() {
            properties.reserved = Some(Box::new(doc.reserve_annotation_tag()?));
        }
        Ok((
            properties.reserved.as_deref_mut().unwrap(),
            properties.link_name.as_deref(),
        ))
    }
    pub(super) fn mark(&mut self, page: &Page<'_>, target: Target<'_, '_>) -> Op {
        let decoration = || Op::Artifact(ArtifactType::Layout);
        let dom = page.dom();
        let (source, generated, place) = match target {
            Target::Artifact(kind) => return Op::Artifact(kind),
            Target::Run(run) => match run.source {
                RunSource::Text(node) => (node, None, (0, 0)),
                RunSource::Generated(owner, kind) => {
                    (owner, Some(kind), (run.line.index, run.text_offset))
                }
                _ => return decoration(),
            },
            Target::Replaced(node)
                if !visible(page, node) || is_decorative_image(dom, node, &self.ids) =>
            {
                return decoration();
            }
            Target::Replaced(node) => (node, None, (0, 0)),
            Target::MarkerImage(owner) => (owner, Some(GeneratedKind::Marker), (0, 0)),
            Target::GeneratedImage(image) => {
                let place = page
                    .generated_image_text_position(image)
                    .map(|(line, offset)| (line.index, offset.unwrap_or(0)))
                    .unwrap_or_default();
                (image.owner, Some(image.kind), place)
            }
        };
        if !self.repeats.is_empty() {
            let mut current = Some(source);
            while let Some(node) = current {
                if self.repeats.contains(&node) && self.seen.contains(&node) {
                    return decoration();
                }
                current = dom.parent(node);
            }
        }
        let mut id = self.container(page, source);
        if id == 0 {
            id = if let Some(&p) = self.loose.get(&source) {
                p
            } else {
                let p = self.push(0, (source.0, 0, 0, 0), Element::new(Role::P));
                self.loose.insert(source, p);
                p
            };
        }
        let mut order = (source.0, 0, place.0, place.1);
        if let Some(kind) = generated {
            let label = (kind == GeneratedKind::Marker)
                .then(|| self.labels.get(&source).copied())
                .flatten();
            if let Some(index) = label {
                id = index;
            }
            if kind == GeneratedKind::After {
                (order.0, order.1) = closing_position(dom, source);
            }
            let alt = page.generated_alt_text(source, kind);
            if alt.as_deref() == Some("") {
                return decoration();
            }
            // A DOM-only reading cannot include CSS-generated text. Keep
            // the actual RT marks instead of replacing them with the base.
            if self.elements[id].role == Role::RT.into()
                && let Some(ruby) = dom
                    .parent(source)
                    .and_then(|node| self.containers.get(&node))
                && let Some(properties) = &mut self.elements[*ruby].properties
            {
                properties.tag.actual_text = None;
            }
            if let Some(alt) = alt {
                if label.is_none() {
                    id = if let Some(&span) = self.spans.get(&(source, kind)) {
                        span
                    } else {
                        let span = self.push(id, order, Element::new(Role::Span));
                        self.spans.insert((source, kind), span);
                        span
                    };
                }
                self.elements[id].properties().tag.alt = Some(alt);
            }
        }
        Op::Mark(id, order)
    }
    pub(crate) fn record(&mut self, index: usize, key: Order, content: yuba::ContentId) {
        self.elements[index]
            .items
            .push((key, Item::Content(content)));
    }
    // Drop all DOM lookup tables before allocating the PDF structure tree.
    fn into_tree(self) -> (TagId, Vec<Element>, HeaderRefs) {
        let elements = self.elements;
        let headers = self.tables.map(TableLinks::resolve).unwrap_or_default();
        (self.root, elements, headers)
    }
    pub(crate) fn finish(self, doc: &mut Document<impl Write>) -> io::Result<Links> {
        let (root, mut elements, headers) = self.into_tree();
        let mut links = Links::new();
        // At most one indirect dictionary per representable writing mode.
        let mut layouts = [None, None, None];
        // Emit depth-first so wide sibling lists do not require a second
        // set of live Yuba elements. Only unresolved links stay open.
        let mut stack = vec![(
            None,
            root,
            fulgur_pdf::RowContext::default(),
            ordered(&mut elements[0]),
            elements.len(),
        )];
        while let Some((_, parent, rows, items, _)) = stack.last_mut() {
            match items.next() {
                Some(Item::Content(content)) => doc.attach_tag(parent, &content)?,
                Some(Item::Element(child)) => {
                    // Synthesized RB and RT nodes live only for this subtree.
                    let saved_len = elements.len();
                    if elements[child].role == Role::Ruby.into() {
                        group_ruby(&mut elements, child);
                    }
                    let element = &mut elements[child];
                    let Properties {
                        mode_change,
                        mut tag,
                        table_summary,
                        link_name,
                        reserved,
                        pending_link,
                        inferred_rt_count: _,
                    } = match element.properties.take() {
                        Some(p) => *p,
                        None => Properties {
                            mode_change: None,
                            tag: element.role.tag(),
                            table_summary: None,
                            link_name: None,
                            reserved: None,
                            pending_link: false,
                            inferred_rt_count: 0,
                        },
                    };
                    let link = pending_link.then_some((child, link_name));
                    headers.apply(child, &mut tag);
                    let child_rows = rows.child(&mut tag, || items.remaining_rows(&elements));
                    let id = if let Some(reserved) = reserved {
                        doc.tag_annotations(parent, tag, *reserved)?
                    } else {
                        doc.tag(Some(parent), tag)?
                    };
                    if let Some(summary) = table_summary {
                        doc.set_table_summary(&id, &summary)?;
                    }
                    if let Some(mode) = mode_change {
                        let index = match mode {
                            WritingMode::LtrTtb => 0,
                            WritingMode::RtlTtb => 1,
                            WritingMode::TtbRtl => 2,
                        };
                        if let Some(layout) = &layouts[index] {
                            doc.reuse_tag_layout(&id, layout)?;
                        } else {
                            layouts[index] = Some(doc.set_tag_layout(
                                &id,
                                &Layout {
                                    writing_mode: Some(mode),
                                    ..Default::default()
                                },
                            )?);
                        }
                    }
                    stack.push((
                        link,
                        id,
                        child_rows,
                        ordered(&mut elements[child]),
                        saved_len,
                    ));
                }
                None => {
                    let (link, id, _, _, saved_len) = stack.pop().unwrap();
                    elements.truncate(saved_len);
                    if let Some((index, name)) = link {
                        links.insert(index, (id, name));
                    } else {
                        doc.close_tag(&id)?;
                    }
                }
            }
        }
        Ok(links)
    }
}

fn as_span(element: &mut Element) {
    element.role = Role::Span.into();
    if let Some(p) = &mut element.properties {
        p.tag.role = Role::Span;
    }
}

// A ruby word can have a separate reading for each character. Collect
// all base text in one RB and all readings in one RT after paint order
// has been resolved. Keep existing indices for links and nested tags.
fn group_ruby(elements: &mut Vec<Element>, ruby: usize) {
    let children: Vec<_> = ordered(&mut elements[ruby]).collect();
    let mut pending_base = false;
    let mut readings = 0;
    let mut punctuation = [None; 2];
    let mut valid = true;
    for child in &children {
        match child {
            Item::Element(i) if elements[*i].role == Role::RT.into() => {
                valid &= pending_base;
                pending_base = false;
                readings += 1;
            }
            Item::Element(i) if elements[*i].role == Role::RP.into() => {
                let slot = &mut punctuation[usize::from(readings != 0)];
                valid &= slot.replace(*i).is_none();
            }
            _ => pending_base = true,
        }
    }
    let key = (0, 0, 0, 0);
    let reading = elements[ruby].properties.as_mut().and_then(|p| {
        let reading = p.tag.actual_text.take();
        // Generated content invalidates the DOM-only reading. Group the
        // painted RTs only if they still account for every source pair.
        if reading.is_none() && p.inferred_rt_count != 0 {
            valid &= readings == p.inferred_rt_count;
        }
        reading
    });
    valid &= punctuation[0].is_some() == punctuation[1].is_some();
    // Only an explicit empty rt with a reconstructed reading can account
    // for a final base that has no visible RT of its own.
    if !valid || readings == 0 || (pending_base && reading.is_none()) {
        // Incomplete or hidden pairs still have readable content. Avoid
        // orphan RT and RP roles and preserve the original reading order.
        as_span(&mut elements[ruby]);
        for child in children {
            if let Item::Element(i) = child
                && (elements[i].role == Role::RT.into() || elements[i].role == Role::RP.into())
            {
                as_span(&mut elements[i]);
            }
            elements[ruby].items.push((key, child));
        }
        return;
    }
    let mut base = Element::new(Role::RB);
    let mut text = Element::new(Role::RT);
    let mut single = None;
    for child in children {
        match child {
            Item::Element(i) if elements[i].role == Role::RT.into() => {
                if readings == 1 {
                    single = Some(i);
                } else if elements[i].properties.is_some() {
                    as_span(&mut elements[i]);
                    text.items.push((key, child));
                } else {
                    for item in ordered(&mut elements[i]) {
                        text.items.push((key, item));
                    }
                }
            }
            Item::Element(i) if elements[i].role == Role::RP.into() => {}
            _ => base.items.push((key, child)),
        }
    }
    let rb = elements.len();
    elements.push(base);
    let rt = single.unwrap_or_else(|| {
        elements.push(text);
        elements.len() - 1
    });
    if let Some(reading) = reading {
        elements[rt].properties().tag.actual_text = Some(reading);
    }
    for index in [Some(rb), punctuation[0], Some(rt), punctuation[1]]
        .into_iter()
        .flatten()
    {
        elements[ruby].items.push((key, Item::Element(index)));
    }
}

enum Ordered {
    One(Option<Item>),
    Shared(std::vec::IntoIter<Item>),
    ByNode(std::vec::IntoIter<(u64, Item)>),
    Mixed(std::vec::IntoIter<(Order, Item)>),
}

impl Ordered {
    fn remaining_rows(&self, elements: &[Element]) -> usize {
        let row =
            |item: &Item| matches!(item, Item::Element(i) if elements[*i].role == Role::TR.into());
        match self {
            Self::One(items) => usize::from(items.as_ref().is_some_and(row)),
            Self::Shared(items) => items.as_slice().iter().filter(|item| row(item)).count(),
            Self::ByNode(items) => items
                .as_slice()
                .iter()
                .filter(|(_, item)| row(item))
                .count(),
            Self::Mixed(items) => items
                .as_slice()
                .iter()
                .filter(|(_, item)| row(item))
                .count(),
        }
    }
}

impl Iterator for Ordered {
    type Item = Item;
    fn next(&mut self) -> Option<Item> {
        match self {
            Self::One(items) => items.take(),
            Self::Shared(items) => items.next(),
            Self::ByNode(items) => items.next().map(|(_, item)| item),
            Self::Mixed(items) => items.next().map(|(_, item)| item),
        }
    }
}

fn in_order<K: Ord + Copy>(mut items: Vec<(K, Item)>) -> std::vec::IntoIter<(K, Item)> {
    if !items.is_sorted_by_key(|(order, _)| *order) {
        items.sort_by_key(|(order, _)| *order);
    }
    items.into_iter()
}

fn ordered(element: &mut Element) -> Ordered {
    match std::mem::take(&mut element.items) {
        Items::Empty => Ordered::One(None),
        Items::One(_, item) => Ordered::One(Some(item)),
        Items::Shared(_, items) => Ordered::Shared(items.into_iter()),
        Items::ByNode(items) => Ordered::ByNode(in_order(items)),
        Items::Mixed(items) => Ordered::Mixed(in_order(items)),
    }
}

fn convert(kind: &PdfTag) -> Element {
    let tag = fulgur_pdf::structure_tag(kind);
    let mut element = Element::new(tag.role);
    if tag.numbering.is_some() || tag.scope.is_some() {
        element.properties().tag = tag;
    }
    element
}

#[cfg(test)]
mod storage_tests {
    use super::*;
    #[test]
    fn header_links_leave_data_cells_sparse_until_emission() {
        let mut cells = vec![Element::new(Role::TH)];
        cells.extend((0..10000).map(|_| Element::new(Role::TD)));
        let mut table = TableLinks::default();
        table.record(1, 0, Some("key"), "");
        for i in 1..cells.len() {
            table.record(1, i, None, "key");
        }
        let refs = table.resolve();
        let mut header = Tag::new(Role::TH);
        refs.apply(0, &mut header);
        assert_eq!(header.table_headers.unwrap().id.as_deref(), Some("th0"));
        assert!(cells[1..].iter().all(|cell| cell.properties.is_none()));
        for index in [10000, 1, 5237] {
            let mut tag = Tag::new(Role::TD);
            refs.apply(index, &mut tag);
            assert_eq!(tag.table_headers.unwrap().headers, ["th0"]);
        }
    }

    #[test]
    fn one_child_and_default_attributes_stay_inline() {
        for role in [
            Role::P.into(),
            StructureRole::Pdf2(yuba::Role2::Strong),
            StructureRole::Pdf2(yuba::Role2::Em),
        ] {
            let mut e = Element::new(role);
            e.items.push(((7, 0, 0, 0), Item::Element(3)));
            assert!(matches!(e.items, Items::One(..)));
            assert!(e.properties.is_none());
        }
    }

    fn assert_element_order(element: &mut Element, expected: impl IntoIterator<Item = usize>) {
        let mut items = ordered(element);
        for index in expected {
            assert!(matches!(items.next(), Some(Item::Element(i)) if i == index));
        }
        assert!(items.next().is_none());
    }

    #[test]
    fn late_generated_caption_preserves_remaining_row_counts() {
        let children = [Role::TR, Role::Caption, Role::TR].map(Element::new);
        let mut table = Element::new(Role::Table);
        for i in [2, 0] {
            table.items.push(((i as u64, 0, 0, 0), Item::Element(i)));
        }
        table.items.push(((0, 0, 1, 0), Item::Element(1)));
        let mut items = ordered(&mut table);
        assert_eq!(items.remaining_rows(&children), 2);
        for (index, count) in [1, 1, 0].into_iter().enumerate() {
            assert!(matches!(items.next(), Some(Item::Element(i)) if i == index));
            assert_eq!(items.remaining_rows(&children), count);
        }
    }

    #[test]
    fn ordinary_nodes_keep_only_the_source_id_and_sort_stably() {
        let mut e = Element::new(Role::P);
        for i in 0..1024 {
            let node = u64::MAX - (i % 4) as u64;
            e.items.push(((node, 0, 0, 0), Item::Element(i)));
        }
        assert!(matches!(&e.items, Items::ByNode(entries) if entries.len() == 1024));
        assert_element_order(&mut e, (0..4).rev().flat_map(|i| (i..1024).step_by(4)));
    }

    #[test]
    fn late_generated_positions_preserve_preceding_runs() {
        let mut e = Element::new(Role::P);
        let keys = [
            (9, 0, 0, 0),
            (9, 0, 0, 0),
            (8, 0, 0, 0),
            (9, 0, 0, 0),
            (8, usize::MAX, 0, 0),
            (8, 0, 0, usize::MAX),
            (8, 0, 1, 0),
            (8, 0, 0, 0),
        ];
        for (i, key) in keys.into_iter().enumerate() {
            e.items.push((key, Item::Element(i)));
        }
        assert_element_order(&mut e, [2, 7, 5, 6, 4, 0, 1, 3]);
    }

    #[test]
    fn row_spans_count_only_unvisited_rows_in_reading_order() {
        let children = [
            Element::new(Role::TR),
            Element::new(Role::Caption),
            Element::new(Role::TR),
            Element::new(Role::TR),
        ];
        // Cover inline storage, tied positions, and a late earlier sibling.
        // A caption must never extend the span of a row-group header.
        for (positions, expected) in [
            (&[1][..], &[0][..]),
            (&[1, 1, 1, 1], &[0, 1, 2, 3]),
            (&[2, 1, 2, 0], &[3, 1, 0, 2]),
            (&[2, 2, 2, 1], &[3, 0, 1, 2]),
        ] {
            let mut table = Element::new(Role::Table);
            for (i, &key) in positions.iter().enumerate() {
                table.items.push(((key, 0, 0, 0), Item::Element(i)));
            }
            let mut ordered = ordered(&mut table);
            for (i, &index) in expected.iter().enumerate() {
                let remaining = expected[i..].iter().filter(|&&id| id != 1).count();
                assert_eq!(ordered.remaining_rows(&children), remaining);
                assert!(matches!(ordered.next(), Some(Item::Element(id)) if id == index));
            }
            assert_eq!(ordered.remaining_rows(&children), 0);
            assert!(ordered.next().is_none());
        }
    }

    #[test]
    fn equal_keys_share_storage_and_keep_stable_order_after_a_late_insert() {
        let mut e = Element::new(Role::P);
        for i in 0..1024 {
            e.items.push(((7, 0, 0, 0), Item::Element(i)));
        }
        assert!(matches!(
            &e.items,
            Items::Shared(_, items) if items.len() == 1024 && items.capacity() == 1024
        ));
        e.items.push(((7, 1, 2, 5), Item::Element(1024)));
        e.items.push(((6, 0, 0, 0), Item::Element(1025)));
        e.items.push(((7, 0, 0, 0), Item::Element(1026)));
        assert_element_order(
            &mut e,
            [1025].into_iter().chain(0..1024).chain([1026, 1024]),
        );
    }
}
