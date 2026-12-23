//! Capture semantics while each layout window is live. Keep source IDs,
//! structure attributes and Yuba handles, never glyph runs or page DOMs.
use super::{
    ArtifactType, GeneratedKind, HashMap, HashSet, Ids, ListNumbering, NodeId, Page, PdfTag,
    RunSource, TableHeaderScope, Target, accessible_name, classify, image_name,
    is_decorative_image,
};
use crate::paint::surface::Op;
use smallvec::SmallVec;
use std::io::{self, Write};
use yuba::{Document, Role, Tag, TagId};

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

enum Item {
    Element(usize),
    Content(yuba::ContentId),
}
// A paragraph usually has a single marked sequence and no metadata.
// Keep its first child inline, allocating attributes only on demand.
type Items = SmallVec<[(Order, Item); 1]>;
struct Element {
    role: Role,
    items: Items,
    properties: Option<Box<Properties>>,
}
struct Properties {
    tag: Tag,
    link_name: Option<String>,
    reserved: Option<Box<yuba::AnnotationTag>>,
    pending_link: bool,
}
impl Element {
    fn new(role: Role) -> Self {
        Self {
            role,
            items: Items::new(),
            properties: None,
        }
    }
    fn properties(&mut self) -> &mut Properties {
        self.properties.get_or_insert_with(|| {
            Box::new(Properties {
                tag: Tag::new(self.role),
                link_name: None,
                reserved: None,
                pending_link: false,
            })
        })
    }
}

// Keep one copy of each HTML header name per table. A cell can refer to a
// later row, after the layout window containing the cell has been released.
#[derive(Default)]
struct TableLinks {
    names: HashMap<NodeId, HashMap<String, usize>>,
    targets: Vec<Header>,
    references: Vec<(usize, usize)>,
}

#[derive(Default)]
struct Header {
    element: Option<usize>,
    last_cell: Option<usize>,
}

impl TableLinks {
    fn record(&mut self, dom: super::DomView<'_>, node: NodeId, cell: usize, role: Role) {
        let id = (role == Role::TH)
            .then(|| dom.attr(node, "id"))
            .flatten()
            .filter(|id| !id.is_empty());
        let headers = dom.attr(node, "headers").unwrap_or_default();
        if id.is_none() && headers.is_empty() {
            return;
        }
        let Some(table) = std::iter::successors(dom.parent(node), |&n| dom.parent(n))
            .find(|&n| dom.local_name(n) == Some("table"))
        else {
            return;
        };
        let names = self.names.entry(table).or_default();
        let mut intern = |name: &str, targets: &mut Vec<Header>| {
            if let Some(&index) = names.get(name) {
                return index;
            }
            let index = targets.len();
            targets.push(Header::default());
            names.insert(name.to_owned(), index);
            index
        };
        if let Some(name) = id {
            let index = intern(name, &mut self.targets);
            self.targets[index].element.get_or_insert(cell);
        }
        for name in headers.split_ascii_whitespace() {
            let index = intern(name, &mut self.targets);
            if self.targets[index].last_cell.replace(cell) != Some(cell) {
                self.references.push((cell, index));
            }
        }
    }

    fn resolve(mut self, elements: &mut [Element]) -> HeaderRefs {
        drop(self.names);
        // Cell indices are allocated monotonically, independently of the
        // final reading order. Preserve the HTML token order within each cell.
        self.references.retain_mut(|(cell, index)| {
            let Some(header) = self.targets[*index].element.filter(|h| h != cell) else {
                return false;
            };
            *index = header;
            let links = elements[header]
                .properties()
                .tag
                .table_headers
                .get_or_insert_with(Default::default);
            links.id.get_or_insert_with(|| format!("th{header}"));
            true
        });
        HeaderRefs(self.references)
    }
}

// Resolve strings only for the element being written. In particular, a
// long column of ordinary TDs needs no per-cell Properties allocation.
#[derive(Default)]
struct HeaderRefs(Vec<(usize, usize)>);

impl HeaderRefs {
    fn apply(&self, cell: usize, tag: &mut Tag) {
        if self.0.is_empty() || !matches!(tag.role, Role::TH | Role::TD) {
            return;
        }
        let start = self.0.partition_point(|&(source, _)| source < cell);
        for &(source, header) in &self.0[start..] {
            if source != cell {
                break;
            }
            tag.table_headers
                .get_or_insert_with(Default::default)
                .headers
                .push(format!("th{header}"));
        }
    }
}

pub(crate) struct Native {
    root: TagId,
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
    pub(super) fn begin_page(&mut self, page: &Page<'_>) {
        self.ids = Ids::new();
        self.repeats.extend(
            page.fragments()
                .filter(|f| f.repeat().is_some())
                .map(|f| f.node()),
        );
    }
    pub(super) fn end_page(&mut self) {
        self.seen.extend(self.repeats.drain());
        self.ids = Ids::new();
    }
    fn push(&mut self, parent: usize, order: Order, element: Element) -> usize {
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
            if let Some(name) = dom.local_name(node)
                && let Some(kind) = classify(page, dom, node, name, &self.ids)
            {
                let mut element = convert(&kind);
                if let Some(language) = dom.attr(node, "lang").filter(|s| !s.trim().is_empty()) {
                    element.properties().tag.language = Some(language.to_owned());
                }
                if matches!(kind, PdfTag::Figure) {
                    element.properties().tag.alt = image_name(dom, node, &self.ids);
                }
                if matches!(kind, PdfTag::Th { .. } | PdfTag::Td) {
                    if let Some(tables) = &mut self.tables {
                        tables.record(dom, node, self.elements.len(), element.role);
                    }
                    let span = |attr| {
                        dom.attr(node, attr)
                            .and_then(|s| s.parse::<i32>().ok())
                            .filter(|&n| n > 0)
                            .unwrap_or(1)
                    };
                    let (cols, rows) = (span("colspan"), span("rowspan"));
                    if (cols, rows) != (1, 1) {
                        let tag = &mut element.properties().tag;
                        tag.col_span = cols;
                        tag.row_span = rows;
                    }
                }
                if matches!(kind, PdfTag::H { .. } | PdfTag::Link)
                    && let Some(name) = accessible_name(dom, node, &self.ids)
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
                }
            }
            self.containers.insert(node, parent);
        }
        parent
    }
    pub(crate) fn link(&mut self, page: &Page<'_>, owner: NodeId, deferred: bool) -> Option<usize> {
        let index = self.container(page, owner);
        let element = &mut self.elements[index];
        if element.role != Role::Link {
            return None;
        }
        if deferred {
            element.properties().pending_link = true;
        }
        Some(index)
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
            Target::Replaced(node) if is_decorative_image(dom, node, &self.ids) => {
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
            if let Some(alt) = page.generated_alt_text(source, kind) {
                if alt.is_empty() {
                    return decoration();
                }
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
        let mut elements = self.elements;
        let headers = self
            .tables
            .map(|tables| tables.resolve(&mut elements))
            .unwrap_or_default();
        (self.root, elements, headers)
    }
    pub(crate) fn finish(self, doc: &mut Document<impl Write>) -> io::Result<Links> {
        let (root, mut elements, headers) = self.into_tree();
        let mut links = Links::new();
        // Emit depth-first so wide sibling lists do not require a second
        // set of live Yuba elements. Only unresolved links stay open.
        let mut stack = vec![(None, root, ordered(&mut elements[0]))];
        while let Some((_, parent, items)) = stack.last_mut() {
            match items.next() {
                Some((_, Item::Content(content))) => doc.attach_tag(parent, &content)?,
                Some((_, Item::Element(child))) => {
                    let element = &mut elements[child];
                    let Properties {
                        mut tag,
                        link_name,
                        reserved,
                        pending_link,
                    } = match element.properties.take() {
                        Some(p) => *p,
                        None => Properties {
                            tag: Tag::new(element.role),
                            link_name: None,
                            reserved: None,
                            pending_link: false,
                        },
                    };
                    let link = pending_link.then_some((child, link_name));
                    headers.apply(child, &mut tag);
                    let id = if let Some(reserved) = reserved {
                        doc.tag_annotations(parent, tag, *reserved)?
                    } else {
                        doc.tag(Some(parent), tag)?
                    };
                    stack.push((link, id, ordered(element)));
                }
                None => {
                    let (link, id, _) = stack.pop().unwrap();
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

fn ordered(element: &mut Element) -> smallvec::IntoIter<[(Order, Item); 1]> {
    let mut items = std::mem::take(&mut element.items);
    if !items.is_sorted_by_key(|(order, _)| *order) {
        items.sort_by_key(|(order, _)| *order);
    }
    items.into_iter()
}

fn convert(kind: &PdfTag) -> Element {
    let role = match kind {
        PdfTag::P => Role::P,
        PdfTag::H { level } => match level {
            1 => Role::H1,
            2 => Role::H2,
            3 => Role::H3,
            4 => Role::H4,
            5 => Role::H5,
            _ => Role::H6,
        },
        PdfTag::Div => Role::Div,
        PdfTag::Span => Role::Span,
        PdfTag::Figure => Role::Figure,
        PdfTag::L { numbering } => {
            let mut element = Element::new(Role::L);
            element.properties().tag.numbering = Some(match numbering {
                ListNumbering::None => yuba::ListNumbering::None,
                ListNumbering::Disc => yuba::ListNumbering::Disc,
                ListNumbering::Circle => yuba::ListNumbering::Circle,
                ListNumbering::Square => yuba::ListNumbering::Square,
                ListNumbering::Decimal => yuba::ListNumbering::Decimal,
                ListNumbering::LowerRoman => yuba::ListNumbering::LowerRoman,
                ListNumbering::UpperRoman => yuba::ListNumbering::UpperRoman,
                ListNumbering::LowerAlpha => yuba::ListNumbering::LowerAlpha,
                ListNumbering::UpperAlpha => yuba::ListNumbering::UpperAlpha,
            });
            return element;
        }
        PdfTag::Lbl => Role::Lbl,
        PdfTag::LBody => Role::LBody,
        PdfTag::Li => Role::LI,
        PdfTag::Table => Role::Table,
        PdfTag::THead => Role::THead,
        PdfTag::TBody => Role::TBody,
        PdfTag::TFoot => Role::TFoot,
        PdfTag::Tr => Role::TR,
        PdfTag::Th { scope } => {
            let mut element = Element::new(Role::TH);
            element.properties().tag.scope = Some(match scope {
                TableHeaderScope::Row => yuba::TableHeaderScope::Row,
                TableHeaderScope::Column => yuba::TableHeaderScope::Column,
                TableHeaderScope::Both => yuba::TableHeaderScope::Both,
            });
            return element;
        }
        PdfTag::Td => Role::TD,
        PdfTag::Link => Role::Link,
    };
    Element::new(role)
}

#[cfg(test)]
mod storage_tests {
    use super::*;
    #[test]
    fn header_links_leave_data_cells_sparse_until_emission() {
        let mut cells = vec![Element::new(Role::TH)];
        cells.extend((0..10000).map(|_| Element::new(Role::TD)));
        let table = TableLinks {
            targets: vec![Header {
                element: Some(0),
                last_cell: Some(10000),
            }],
            references: (1..cells.len()).map(|index| (index, 0)).collect(),
            ..Default::default()
        };
        let refs = table.resolve(&mut cells);
        assert!(cells[1..].iter().all(|cell| cell.properties.is_none()));
        for index in [10000, 1, 5237] {
            let mut tag = Tag::new(Role::TD);
            refs.apply(index, &mut tag);
            assert_eq!(tag.table_headers.unwrap().headers, ["th0"]);
        }
    }

    #[test]
    fn one_child_and_default_attributes_stay_inline() {
        let mut e = Element::new(Role::P);
        e.items.push(((7, 0, 0, 0), Item::Element(3)));
        assert!(!e.items.spilled());
        assert!(e.properties.is_none());
    }
}
