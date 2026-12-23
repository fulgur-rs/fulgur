//! Capture semantics while each layout window is live. Keep source IDs,
//! structure attributes and Yuba handles, never glyph runs or page DOMs.
use super::{
    ArtifactType, GeneratedKind, HashMap, HashSet, Ids, ListNumbering, NodeId, Page, PdfTag,
    RunSource, TableHeaderScope, Target, accessible_name, classify, index_ids, is_decorative_image,
};
use crate::paint::surface::Op;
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
struct Element {
    tag: Tag,
    items: Vec<(Order, Item)>,
    link_name: Option<String>,
}
impl Element {
    fn new(tag: Tag) -> Self {
        Self {
            tag,
            items: Vec::new(),
            link_name: None,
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
    ids: Option<Ids>,
}
impl Native {
    pub(crate) fn new(doc: &mut Document<impl Write>) -> io::Result<Self> {
        let root = doc.tag(None, Tag::new(Role::Document))?;
        Ok(Self {
            root,
            elements: vec![Element::new(Tag::new(Role::Document))],
            containers: HashMap::new(),
            labels: HashMap::new(),
            spans: HashMap::new(),
            loose: HashMap::new(),
            repeats: HashSet::new(),
            seen: HashSet::new(),
            ids: None,
        })
    }
    pub(super) fn begin_page(&mut self, page: &Page<'_>) {
        self.ids = None;
        self.repeats.extend(
            page.fragments()
                .filter(|f| f.repeat().is_some())
                .map(|f| f.node()),
        );
    }
    pub(super) fn end_page(&mut self) {
        self.seen.extend(self.repeats.drain());
        self.ids = None;
    }
    fn push(&mut self, parent: usize, order: Order, tag: Tag) -> usize {
        let index = self.elements.len();
        self.elements.push(Element::new(tag));
        self.elements[parent]
            .items
            .push((order, Item::Element(index)));
        index
    }
    fn container(&mut self, page: &Page<'_>, source: NodeId) -> usize {
        let dom = page.dom();
        let mut path = Vec::new();
        let mut cursor = Some(source);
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
                && let Some(kind) = classify(page, dom, node, name)
            {
                let mut tag = convert(&kind);
                tag.language = dom
                    .attr(node, "lang")
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned);
                if matches!(kind, PdfTag::Figure) {
                    tag.alt = dom.attr(node, "alt").map(str::to_owned);
                }
                if matches!(kind, PdfTag::Th { .. } | PdfTag::Td) {
                    let span = |attr| {
                        dom.attr(node, attr)
                            .and_then(|s| s.parse::<i32>().ok())
                            .filter(|&n| n > 0)
                            .unwrap_or(1)
                    };
                    tag.col_span = span("colspan");
                    tag.row_span = span("rowspan");
                }
                let mut link_name = None;
                if matches!(kind, PdfTag::H { .. } | PdfTag::Link) {
                    if dom.attr(node, "aria-labelledby").is_some() && self.ids.is_none() {
                        self.ids = Some(index_ids(dom));
                    }
                    let name = accessible_name(dom, node, self.ids.as_ref().unwrap_or(&Ids::new()));
                    if kind == PdfTag::Link {
                        link_name = name;
                    } else {
                        tag.title = name;
                    }
                }
                parent = self.push(parent, (node.0, 0, 0, 0), tag);
                self.elements[parent].link_name = link_name;
                if kind == PdfTag::Li {
                    let label = self.push(parent, (0, 0, 0, 0), Tag::new(Role::Lbl));
                    self.labels.insert(node, label);
                    parent = self.push(parent, (1, 0, 0, 0), Tag::new(Role::LBody));
                }
            }
            self.containers.insert(node, parent);
        }
        parent
    }
    pub(crate) fn link(&mut self, page: &Page<'_>, owner: NodeId) -> Option<usize> {
        let index = self.container(page, owner);
        (self.elements[index].tag.role == Role::Link).then_some(index)
    }
    pub(super) fn mark(&mut self, page: &Page<'_>, target: Target<'_, '_>) -> Op {
        use yuba::ArtifactType as Artifact;
        let decoration = || Op::Artifact(Artifact::Layout);
        let dom = page.dom();
        let (source, generated, place) = match target {
            Target::Artifact(kind) => {
                return Op::Artifact(match kind {
                    ArtifactType::Header => return Op::Pagination(yuba::ArtifactSubtype::Header),
                    ArtifactType::Footer => return Op::Pagination(yuba::ArtifactSubtype::Footer),
                    ArtifactType::Page => Artifact::Page,
                    ArtifactType::Other => Artifact::Layout,
                });
            }
            Target::Run(run) => match run.source {
                RunSource::Text(node) => (node, None, (0, 0)),
                RunSource::Generated(owner, kind) => {
                    (owner, Some(kind), (run.line.index, run.text_offset))
                }
                _ => return decoration(),
            },
            Target::Replaced(node) if is_decorative_image(dom, node) => return decoration(),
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
                let p = self.push(0, (source.0, 0, 0, 0), Tag::new(Role::P));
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
                        let span = self.push(id, order, Tag::new(Role::Span));
                        self.spans.insert((source, kind), span);
                        span
                    };
                }
                self.elements[id].tag.alt = Some(alt);
            }
        }
        Op::Mark(id, order)
    }
    pub(crate) fn record(&mut self, index: usize, key: Order, content: yuba::ContentId) {
        self.elements[index]
            .items
            .push((key, Item::Content(content)));
    }
    pub(crate) fn finish(self, doc: &mut Document<impl Write>) -> io::Result<Links> {
        let Self {
            root, mut elements, ..
        } = self;
        let mut links = Links::new();
        // Emit depth-first so wide sibling lists do not require a second
        // set of live Yuba elements. Link tags stay open for annotations.
        let mut stack = vec![(0, root, ordered(&mut elements[0]))];
        while let Some((_, parent, items)) = stack.last_mut() {
            match items.next() {
                Some((_, Item::Content(content))) => doc.attach_tag(parent, &content)?,
                Some((_, Item::Element(child))) => {
                    let element = &mut elements[child];
                    let role = element.tag.role;
                    let tag = std::mem::replace(&mut element.tag, Tag::new(role));
                    let id = doc.tag(Some(parent), tag)?;
                    stack.push((child, id, ordered(element)));
                }
                None => {
                    let (i, id, _) = stack.pop().unwrap();
                    if elements[i].tag.role == Role::Link {
                        links.insert(i, (id, elements[i].link_name.take()));
                    } else {
                        doc.close_tag(&id)?;
                    }
                }
            }
        }
        Ok(links)
    }
}

fn ordered(element: &mut Element) -> std::vec::IntoIter<(Order, Item)> {
    let mut items = std::mem::take(&mut element.items);
    if !items.is_sorted_by_key(|(order, _)| *order) {
        items.sort_by_key(|(order, _)| *order);
    }
    items.into_iter()
}

fn convert(kind: &PdfTag) -> Tag {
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
            let mut tag = Tag::new(Role::L);
            tag.numbering = Some(match numbering {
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
            return tag;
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
            let mut tag = Tag::new(Role::TH);
            tag.scope = Some(match scope {
                TableHeaderScope::Row => yuba::TableHeaderScope::Row,
                TableHeaderScope::Column => yuba::TableHeaderScope::Column,
                TableHeaderScope::Both => yuba::TableHeaderScope::Both,
            });
            return tag;
        }
        PdfTag::Td => Role::TD,
        PdfTag::Link => Role::Link,
    };
    Tag::new(role)
}
