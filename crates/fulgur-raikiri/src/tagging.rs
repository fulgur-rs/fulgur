//! Tagged PDF for the Raikiri backend.
//!
//! The logical structure comes from the DOM, classified with the same HTML
//! mapping as the Blitz backend ([`fulgur_core::tagging`]). The painter wraps
//! each draw in marked content: text, images and list markers become content
//! of the structure element their node belongs to, while box decorations,
//! margin boxes and repeated copies (table headers and `position: fixed`
//! boxes after their first page) become artifacts. The content of a
//! `::before` or `::after` with alternative text is grouped in a `Span`
//! carrying it as `/Alt` (a marker's goes on its list label), or is an
//! artifact when that text is empty. Link
//! annotations are added as tagged annotations of their `<a>` element. After
//! the last page the structure tree is assembled in document order.

pub(crate) mod native;
use crate::paint::surface::{Op, Surface};
use fulgur_core::tagging::{ListNumbering, PdfTag, TableHeaderScope, classify_element};
#[cfg(feature = "legacy")]
use krilla::annotation::{Annotation, LinkAnnotation};
#[cfg(feature = "legacy")]
use krilla::page::Page as PdfPage;
#[cfg(feature = "legacy")]
use krilla::tagging::{ContentTag, Identifier, Node, SpanTag, Tag, TagGroup, TagKind, TagTree};
use raikiri_html::computed::ComputedListStyleType;
#[cfg(feature = "legacy")]
use raikiri_html::{
    DocumentLayout,
    computed::{ComputedDisplay, ComputedVisibility},
};
use raikiri_html::{
    DomView, GeneratedImageId, GeneratedKind, NodeId, NodeKind, Page, PageMarginBoxSlot,
    PositionedGlyphRun, RunSource,
};
use std::collections::{HashMap, HashSet};

/// Deepest DOM nesting the structure walk follows.
const MAX_DEPTH: usize = 512;

/// Classification of non-content drawing, independent of the PDF writer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArtifactType {
    Layout,
    Page,
    Header,
    Footer,
    Pagination,
}

/// Deferred boxes are painted in one form. A subtype applies only when
/// every slot in that form has the same classification.
pub(crate) fn margin_group(boxes: &[raikiri_html::MarginBox]) -> ArtifactType {
    let mut kinds = boxes.iter().map(|b| margin_box_artifact(b.slot));
    match kinds.next() {
        Some(kind) if kinds.all(|other| other == kind) => kind,
        _ => ArtifactType::Pagination,
    }
}

/// What a draw is, for the structure tree.
#[derive(Clone, Copy)]
pub(crate) enum Target<'r, 'a> {
    /// A glyph run of the page body.
    Run(&'r PositionedGlyphRun<'a>),
    /// The content of a replaced element (an image or an inline SVG).
    Replaced(NodeId),
    /// The image marker of a list item.
    MarkerImage(NodeId),
    /// An image of `::before` or `::after` content.
    GeneratedImage(GeneratedImageId),
    /// Drawing that is not part of the document's content.
    Artifact(ArtifactType),
}

/// The artifact type of a page-margin box (PDF 1.7 §14.8.2.2.2).
pub(crate) fn margin_box_artifact(slot: PageMarginBoxSlot) -> ArtifactType {
    use PageMarginBoxSlot::*;
    match slot {
        TopLeftCorner | TopLeft | TopCenter | TopRight | TopRightCorner => ArtifactType::Header,
        BottomLeftCorner | BottomLeft | BottomCenter | BottomRight | BottomRightCorner => {
            ArtifactType::Footer
        }
        _ => ArtifactType::Page,
    }
}

/// Marked content and structure for one document; `None` inside when the
/// output is not tagged, which makes every method a plain pass-through.
pub(crate) struct Tags {
    #[cfg(feature = "legacy")]
    batch: Option<Box<Tagger>>,
    pub(crate) native: Option<Box<native::Native>>,
}

impl Tags {
    #[cfg(feature = "legacy")]
    pub(crate) fn new(document: &DocumentLayout, enabled: bool) -> Self {
        Self {
            batch: enabled.then(|| Box::new(Tagger::new(document))),
            native: None,
        }
    }

    /// Whether the output is tagged.
    pub(crate) fn enabled(&self) -> bool {
        #[cfg(feature = "legacy")]
        if self.batch.is_some() {
            return true;
        }
        self.native.is_some()
    }

    /// Untagged output: content drawn inside an artifact, and painting
    /// tests that have no document.
    pub(crate) fn disabled() -> Self {
        Self {
            #[cfg(feature = "legacy")]
            batch: None,
            native: None,
        }
    }

    /// Start a page: record which nodes it repeats.
    pub(crate) fn begin_page(&mut self, page: &Page<'_>) {
        #[cfg(feature = "legacy")]
        if let Some(tagger) = &mut self.batch {
            tagger.begin_page(page);
        }
        if let Some(tags) = &mut self.native {
            tags.begin_page(page);
        }
    }

    /// Finish a page: its repeated nodes count as already shown.
    pub(crate) fn end_page(&mut self) {
        #[cfg(feature = "legacy")]
        if let Some(tagger) = &mut self.batch {
            tagger.seen_repeats.extend(tagger.page_repeats.drain());
        }
        if let Some(tags) = &mut self.native {
            tags.end_page();
        }
    }

    /// Run `draw` inside the marked content for `target`.
    ///
    /// Krilla's marked content does not nest, so callers wrap single draws
    /// and apply clips before calling this, never inside an open sequence.
    pub(crate) fn mark<'s, R>(
        &mut self,
        surface: &mut Surface<'s>,
        page: &Page<'_>,
        target: Target<'_, '_>,
        draw: impl FnOnce(&mut Surface<'s>) -> R,
    ) -> R {
        if let Some(tags) = &mut self.native {
            surface.mark_op(tags.mark(page, target));
            let result = draw(surface);
            surface.mark_op(Op::EndMark);
            return result;
        }
        #[cfg(not(feature = "legacy"))]
        return draw(surface);
        #[cfg(feature = "legacy")]
        {
            let Some(tagger) = &mut self.batch else {
                return draw(surface);
            };
            match tagger.resolve(page, target) {
                Mark::Artifact(kind) => {
                    surface
                        .compatibility()
                        .start_tagged(ContentTag::Artifact(match kind {
                            ArtifactType::Header => krilla::tagging::ArtifactType::Header,
                            ArtifactType::Footer => krilla::tagging::ArtifactType::Footer,
                            ArtifactType::Page => krilla::tagging::ArtifactType::Page,
                            ArtifactType::Layout | ArtifactType::Pagination => {
                                krilla::tagging::ArtifactType::Other
                            }
                        }));
                    let result = draw(surface);
                    surface.compatibility().end_tagged();
                    result
                }
                Mark::Content(element, key) => {
                    let id = surface
                        .compatibility()
                        .start_tagged(ContentTag::Span(SpanTag::empty()));
                    let result = draw(surface);
                    surface.compatibility().end_tagged();
                    tagger.push_content(element, key, id);
                    result
                }
            }
        }
    }

    /// Add a link annotation for the `<a>` element `owner`, as a tagged
    /// annotation of its `Link` structure element when there is one.
    ///
    /// Copies of a repeated link on later pages are tagged as well: their
    /// content is an artifact, but PDF/UA-1 §7.18.1 requires every
    /// annotation to be in the structure tree.
    #[cfg(feature = "legacy")]
    pub(crate) fn annotate(
        &mut self,
        pdf_page: &mut PdfPage<'_>,
        page: &Page<'_>,
        owner: NodeId,
        link: LinkAnnotation,
    ) {
        let Some(tagger) = &mut self.batch else {
            pdf_page.add_annotation(Annotation::new_link(link, None));
            return;
        };
        let dom = page.dom();
        let name = accessible_name(dom, owner, &tagger.structure.ids);
        let annotation = Annotation::new_link(link, name);
        match tagger.structure.by_node.get(&owner) {
            Some(&element) => {
                let id = pdf_page.add_tagged_annotation(annotation);
                tagger.annotations.entry(element).or_default().push(id);
            }
            None => pdf_page.add_annotation(annotation),
        }
    }

    /// Add a link annotation for the `<a>` element `owner` of `page`
    /// without a structure element: a link inside a running element, whose
    /// content is a pagination artifact.
    #[cfg(feature = "legacy")]
    pub(crate) fn annotate_artifact(
        &self,
        pdf_page: &mut PdfPage<'_>,
        page: &Page<'_>,
        owner: NodeId,
        link: LinkAnnotation,
    ) {
        let alt = self
            .batch
            .as_ref()
            .and_then(|tagger| accessible_name(page.dom(), owner, &tagger.structure.ids));
        pdf_page.add_annotation(Annotation::new_link(link, alt));
    }

    /// The structure tree, or `None` when the output is not tagged.
    #[cfg(feature = "legacy")]
    pub(crate) fn finish(self, lang: Option<String>) -> Option<TagTree> {
        self.batch.map(|tagger| tagger.finish(lang))
    }
}

/// An explicit accessible name overrides an otherwise decorative empty alt.
fn is_decorative_image(dom: DomView<'_>, node: NodeId, ids: &Ids) -> bool {
    dom.local_name(node) == Some("img")
        && dom
            .attr(node, "alt")
            .is_some_and(|alt| alt.trim().is_empty())
        && image_name(dom, node, ids).is_none()
}

fn image_name(dom: DomView<'_>, node: NodeId, ids: &Ids) -> Option<String> {
    dom.attr(node, "aria-labelledby")
        .and_then(|list| labelled_by(dom, ids, list))
        .or_else(|| {
            dom.attr(node, "aria-label")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .or_else(|| {
            dom.attr(node, "alt")
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
        })
}

/// The accessible name of the link or heading `node`: the text of the
/// elements its `aria-labelledby` refers to, then its `aria-label`,
/// text, title or the accessible name of a descendant image.
fn accessible_name(dom: DomView<'_>, node: NodeId, ids: &Ids) -> Option<String> {
    let nonempty = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
    dom.attr(node, "aria-labelledby")
        .and_then(|list| labelled_by(dom, ids, list))
        .or_else(|| dom.attr(node, "aria-label").and_then(nonempty))
        .or_else(|| nonempty(&dom.text_content(node)))
        .or_else(|| dom.attr(node, "title").and_then(nonempty))
        .or_else(|| image_alt(dom, node, ids, 0))
}

/// The text of the elements named by the space-separated ID list `ids`,
/// joined with spaces, following accname §2C. IDs that match no element
/// are skipped.
fn labelled_by(dom: DomView<'_>, ids: &Ids, list: &str) -> Option<String> {
    let ids = ids.get_or_init(|| index_ids(dom));
    fulgur_core::tagging::referenced_label(
        list.split_ascii_whitespace()
            .filter_map(|id| ids.get(id).copied()),
        |node| dom.text_content(node),
    )
}

/// Element IDs to the first element in tree order that carries them.
type Ids = std::cell::OnceCell<HashMap<String, NodeId>>;

/// Index the element IDs of the document once, so that resolving
/// `aria-labelledby` does not walk the whole tree for every reference.
fn index_ids(dom: DomView<'_>) -> HashMap<String, NodeId> {
    let mut ids = HashMap::new();
    let mut stack = vec![dom.root()];
    while let Some(node) = stack.pop() {
        if dom.kind(node) == Some(NodeKind::Element)
            && let Some(id) = dom.attr(node, "id")
        {
            ids.entry(id.to_owned()).or_insert(node);
        }
        let start = stack.len();
        stack.extend(dom.children(node));
        stack[start..].reverse();
    }
    ids
}

fn image_alt(dom: DomView<'_>, node: NodeId, ids: &Ids, depth: usize) -> Option<String> {
    if depth >= MAX_DEPTH {
        return None;
    }
    dom.children(node).find_map(|child| {
        if dom.kind(child) != Some(NodeKind::Element) {
            return None;
        }
        if dom.local_name(child) == Some("img")
            && let Some(alt) = image_name(dom, child, ids)
        {
            return Some(if alt.trim().len() == alt.len() {
                alt
            } else {
                alt.trim().to_owned()
            });
        }
        image_alt(dom, child, ids, depth + 1)
    })
}

#[cfg(feature = "legacy")]
enum Mark {
    Artifact(ArtifactType),
    /// Content of a structure element, with its document-order sort key.
    Content(usize, Key),
}

/// Sort key of an item within its structure element: the DOM preorder
/// position of its source, its [`Place`] in the text, then the order in
/// which it was drawn.
#[cfg(feature = "legacy")]
type Key = (u32, Place, u64);

/// Where generated content sits in the text of its pseudo-element: the
/// line index in its paragraph and the UTF-8 offset in that line's
/// processed text. Ordering by it puts the text and images of one `content`
/// list in reading order, while paint draws a line's images before its
/// text. Other content has the default place and keeps its drawing order.
#[cfg(feature = "legacy")]
type Place = (usize, usize);

#[cfg(feature = "legacy")]
struct Element {
    tag: PdfTag,
    alt: Option<String>,
    title: Option<String>,
    order: u32,
    children: Vec<usize>,
    content: Vec<(Key, Identifier)>,
}

/// The logical structure classified from the DOM.
#[cfg(feature = "legacy")]
struct Structure {
    elements: Vec<Element>,
    roots: Vec<usize>,
    /// Classified element node to its structure element.
    by_node: HashMap<NodeId, usize>,
    /// Classified element node to the structure element its descendants'
    /// content belongs to: the element itself, or a list item's `LBody`.
    content_of: HashMap<NodeId, usize>,
    /// List item node to its `Lbl`.
    labels: HashMap<NodeId, usize>,
    /// DOM preorder position of each node, and the last position inside it.
    order: HashMap<NodeId, (u32, u32)>,
    /// Element IDs, for `aria-labelledby`.
    ids: Ids,
}

#[cfg(feature = "legacy")]
impl Structure {
    fn build(document: &DocumentLayout) -> Self {
        let mut structure = Self {
            elements: Vec::new(),
            roots: Vec::new(),
            by_node: HashMap::new(),
            content_of: HashMap::new(),
            labels: HashMap::new(),
            order: HashMap::new(),
            ids: Ids::new(),
        };
        if let Some(page) = document.page(0) {
            let dom = page.dom();
            let mut counter = 0;
            structure.walk(&page, dom, dom.root(), None, 0, &mut counter);
        }
        structure
    }

    fn walk(
        &mut self,
        page: &Page<'_>,
        dom: DomView<'_>,
        node: NodeId,
        parent: Option<usize>,
        depth: usize,
        counter: &mut u32,
    ) {
        if depth >= MAX_DEPTH {
            return;
        }
        let order = *counter;
        *counter += 1;
        let name = (dom.kind(node) == Some(NodeKind::Element))
            .then(|| dom.local_name(node))
            .flatten();
        // `<head>` and its descendants do not take part in the structure.
        if name == Some("head") {
            self.order.insert(node, (order, order));
            return;
        }
        let style = page.computed(node);
        // `display: none` generates no boxes for the element or its
        // descendants, so none of them has content to tag.
        if style.is_some_and(|style| matches!(style.display, ComputedDisplay::None)) {
            self.skip(dom, node, depth, counter);
            self.order.insert(node, (order, *counter - 1));
            return;
        }
        let mut child_parent = parent;
        let visible =
            style.is_none_or(|style| matches!(style.visibility, ComputedVisibility::Visible));
        if let Some(name) = name
            && let Some(tag) = classify(page, dom, node, name, &self.ids)
            // An invisible figure or heading would lack the `/Alt` or title
            // that PDF/UA requires, and has no content of its own to tag.
            && (visible || !matches!(tag, PdfTag::Figure | PdfTag::H { .. }))
        {
            let element = self.push(parent, tag.clone(), order);
            self.by_node.insert(node, element);
            self.content_of.insert(node, element);
            child_parent = Some(element);
            match tag {
                PdfTag::Figure => {
                    self.elements[element].alt = image_name(dom, node, &self.ids);
                }
                PdfTag::H { .. } => {
                    self.elements[element].title = accessible_name(dom, node, &self.ids);
                }
                PdfTag::Li => {
                    // PDF/UA orders a list item's label before its body.
                    let label = self.push(Some(element), PdfTag::Lbl, order);
                    let body = self.push(Some(element), PdfTag::LBody, order);
                    self.labels.insert(node, label);
                    self.content_of.insert(node, body);
                    child_parent = Some(body);
                }
                _ => {}
            }
        }
        for child in dom.children(node) {
            self.walk(page, dom, child, child_parent, depth + 1, counter);
        }
        // The last position belongs to the node alone: `::after` content
        // is keyed there, after every descendant, whatever order the
        // painter draws them in.
        *counter += 1;
        self.order.insert(node, (order, *counter - 1));
    }

    /// Give the descendants of a skipped node their preorder positions.
    fn skip(&mut self, dom: DomView<'_>, node: NodeId, depth: usize, counter: &mut u32) {
        if depth >= MAX_DEPTH {
            return;
        }
        for child in dom.children(node) {
            let order = *counter;
            *counter += 1;
            self.skip(dom, child, depth + 1, counter);
            self.order.insert(child, (order, *counter - 1));
        }
    }

    fn push(&mut self, parent: Option<usize>, tag: PdfTag, order: u32) -> usize {
        let index = self.elements.len();
        self.elements.push(Element {
            tag,
            alt: None,
            title: None,
            order,
            children: Vec::new(),
            content: Vec::new(),
        });
        match parent {
            Some(parent) => self.elements[parent].children.push(index),
            None => self.roots.push(index),
        }
        index
    }

    /// The structure element that content drawn for `node` belongs to: the
    /// nearest classified ancestor-or-self.
    fn container(&self, dom: DomView<'_>, node: NodeId) -> Option<usize> {
        let mut current = Some(node);
        for _ in 0..MAX_DEPTH {
            let node = current?;
            if let Some(&element) = self.content_of.get(&node) {
                return Some(element);
            }
            current = dom.parent(node);
        }
        None
    }
}

/// The HTML mapping of [`classify_element`], refined by the element's
/// attributes and computed style the same way as the Blitz backend, plus
/// `<a href>` as `Link`.
fn classify(
    page: &Page<'_>,
    dom: DomView<'_>,
    node: NodeId,
    name: &str,
    ids: &Ids,
) -> Option<PdfTag> {
    // An unnamed image with an empty `alt` is decorative (HTML §4.8.4.4.4): it is
    // painted as an artifact rather than tagged as a figure.
    if is_decorative_image(dom, node, ids) {
        return None;
    }
    if name == "a" {
        return dom
            .attr(node, "href")
            .is_some_and(|href| !href.trim().is_empty())
            .then_some(PdfTag::Link);
    }
    match classify_element(name)? {
        PdfTag::L { numbering } => Some(PdfTag::L {
            numbering: page
                .computed(node)
                .map_or(numbering, |style| list_numbering(&style.list_style_type)),
        }),
        PdfTag::Th { .. } => Some(PdfTag::Th {
            scope: TableHeaderScope::from_html(dom.attr(node, "scope")),
        }),
        tag => Some(tag),
    }
}

fn list_numbering(style: &ComputedListStyleType) -> ListNumbering {
    match style {
        ComputedListStyleType::Disc => ListNumbering::Disc,
        ComputedListStyleType::Named(name) => match name.as_str() {
            "disc" => ListNumbering::Disc,
            "circle" => ListNumbering::Circle,
            "square" => ListNumbering::Square,
            "decimal" => ListNumbering::Decimal,
            "lower-alpha" | "lower-latin" => ListNumbering::LowerAlpha,
            "upper-alpha" | "upper-latin" => ListNumbering::UpperAlpha,
            "lower-roman" => ListNumbering::LowerRoman,
            "upper-roman" => ListNumbering::UpperRoman,
            _ => ListNumbering::None,
        },
        _ => ListNumbering::None,
    }
}

/// The Krilla structure type of `tag`. Kept in this crate rather than in
/// `fulgur_core` so that the backend can move to another Krilla version on
/// its own.
#[cfg(feature = "legacy")]
fn krilla_tag(tag: &PdfTag, title: Option<String>, alt: Option<String>) -> TagKind {
    use krilla::tagging::{ListNumbering as KN, TableHeaderScope as KS, kind};
    match tag {
        PdfTag::P => Tag::<kind::P>::P.into(),
        PdfTag::H { level } => {
            let level = std::num::NonZeroU16::new(u16::from((*level).clamp(1, 6)))
                .unwrap_or(std::num::NonZeroU16::MIN);
            Tag::Hn(level, title).into()
        }
        PdfTag::Div => Tag::<kind::Div>::Div.into(),
        PdfTag::Span => Tag::<kind::Span>::Span.with_alt_text(alt).into(),
        PdfTag::Figure => Tag::<kind::Figure>::Figure(alt).into(),
        PdfTag::L { numbering } => Tag::L(match numbering {
            ListNumbering::None => KN::None,
            ListNumbering::Disc => KN::Disc,
            ListNumbering::Circle => KN::Circle,
            ListNumbering::Square => KN::Square,
            ListNumbering::Decimal => KN::Decimal,
            ListNumbering::LowerRoman => KN::LowerRoman,
            ListNumbering::UpperRoman => KN::UpperRoman,
            ListNumbering::LowerAlpha => KN::LowerAlpha,
            ListNumbering::UpperAlpha => KN::UpperAlpha,
        })
        .into(),
        PdfTag::Lbl => Tag::<kind::Lbl>::Lbl.with_alt_text(alt).into(),
        PdfTag::LBody => Tag::<kind::LBody>::LBody.into(),
        PdfTag::Li => Tag::<kind::LI>::LI.into(),
        PdfTag::Table => Tag::<kind::Table>::Table.into(),
        PdfTag::THead => Tag::<kind::THead>::THead.into(),
        PdfTag::TBody => Tag::<kind::TBody>::TBody.into(),
        PdfTag::TFoot => Tag::<kind::TFoot>::TFoot.into(),
        PdfTag::Tr => Tag::<kind::TR>::TR.into(),
        PdfTag::Th { scope } => Tag::TH(match scope {
            TableHeaderScope::Row => KS::Row,
            TableHeaderScope::Column => KS::Column,
            TableHeaderScope::Both => KS::Both,
        })
        .into(),
        PdfTag::Td => Tag::<kind::TD>::TD.into(),
        PdfTag::Link => Tag::<kind::Link>::Link.into(),
    }
}

#[cfg(feature = "legacy")]
struct Tagger {
    structure: Structure,
    /// Structure elements created for content outside every classified
    /// element, by the element that holds that content and the classified
    /// root before it, so that a classified sibling splits the paragraph.
    orphans: HashMap<(Option<NodeId>, Option<usize>), usize>,
    /// DOM preorder positions of the classified roots, ascending.
    root_orders: Vec<u32>,
    annotations: HashMap<usize, Vec<Identifier>>,
    /// Nodes with a repeated fragment on the current page.
    page_repeats: HashSet<NodeId>,
    /// Repeated nodes already shown on an earlier page.
    seen_repeats: HashSet<NodeId>,
    /// How the content of each pseudo-element is tagged, by its
    /// alternative text.
    pseudo_alts: HashMap<(NodeId, GeneratedKind), PseudoAlt>,
    sequence: u64,
}

/// How the content of a pseudo-element is tagged, following the
/// alternative text of its `content` (CSS Content 3 §1).
#[derive(Clone, Copy)]
#[cfg(feature = "legacy")]
enum PseudoAlt {
    /// No alternative text: the content belongs to its element.
    None,
    /// An empty alternative text: the content is decorative.
    Decorative,
    /// The content is grouped in this `Span`, or this list label, whose
    /// `/Alt` is the alternative text.
    Span(usize),
}

#[cfg(feature = "legacy")]
impl Tagger {
    fn new(document: &DocumentLayout) -> Self {
        let structure = Structure::build(document);
        let root_orders = structure
            .roots
            .iter()
            .map(|&root| structure.elements[root].order)
            .collect();
        Self {
            structure,
            orphans: HashMap::new(),
            root_orders,
            annotations: HashMap::new(),
            page_repeats: HashSet::new(),
            seen_repeats: HashSet::new(),
            pseudo_alts: HashMap::new(),
            sequence: 0,
        }
    }

    fn begin_page(&mut self, page: &Page<'_>) {
        self.page_repeats = page
            .fragments()
            .filter(|fragment| fragment.repeat().is_some())
            .map(|fragment| fragment.node())
            .collect();
    }

    /// Whether `node` is drawn on this page as a copy of a repeated box
    /// that an earlier page already showed: a repeated table header or a
    /// `position: fixed` box. Only the first copy is content.
    fn is_repeat_copy(&self, dom: DomView<'_>, node: NodeId) -> bool {
        if self.page_repeats.is_empty() {
            return false;
        }
        let mut current = Some(node);
        for _ in 0..MAX_DEPTH {
            let Some(node) = current else { return false };
            if self.page_repeats.contains(&node) {
                return self.seen_repeats.contains(&node);
            }
            current = dom.parent(node);
        }
        false
    }

    fn resolve(&mut self, page: &Page<'_>, target: Target<'_, '_>) -> Mark {
        let dom = page.dom();
        let (source, element) = match target {
            Target::Artifact(kind) => return Mark::Artifact(kind),
            Target::Run(run) => match run.source {
                RunSource::Text(text) => (text, dom.parent(text)),
                RunSource::Generated(owner, kind) => {
                    let place = (run.line.index, run.text_offset);
                    return self.generated(page, owner, kind, place);
                }
                // Ellipses and anything else stand in for content that is
                // already in the structure, or decorate it.
                _ => return Mark::Artifact(ArtifactType::Layout),
            },
            Target::Replaced(node) if is_decorative_image(dom, node, &self.structure.ids) => {
                return Mark::Artifact(ArtifactType::Layout);
            }
            Target::Replaced(node) => (node, Some(node)),
            // Content images sit in their pseudo-element's line like its
            // text. On a line that mixes bidi directions the image has no
            // offset and goes before the line's text, as paint draws it.
            Target::GeneratedImage(image) => {
                let place = page
                    .generated_image_text_position(image)
                    .map(|(line, offset)| (line.index, offset.unwrap_or(0)))
                    .unwrap_or_default();
                return self.generated(page, image.owner, image.kind, place);
            }
            Target::MarkerImage(owner) => {
                if self.is_repeat_copy(dom, owner) {
                    return Mark::Artifact(ArtifactType::Layout);
                }
                return match self.structure.labels.get(&owner) {
                    Some(&label) => {
                        let order = self.order(owner).0;
                        self.content(label, order, Place::default())
                    }
                    None => Mark::Artifact(ArtifactType::Layout),
                };
            }
        };
        if self.is_repeat_copy(dom, source) {
            return Mark::Artifact(ArtifactType::Layout);
        }
        let key = self.order(source).0;
        self.content_at(dom, source, element, key, Place::default())
    }

    /// Content generated for `owner`: a list marker belongs to the item's
    /// label, `::before` content precedes the element's own content and
    /// `::after` content follows it.
    ///
    /// The alternative text of the pseudo-element's `content` decides how
    /// it is tagged: an empty one makes the content an artifact, and any
    /// other is the `/Alt` of the item's label or of a `Span` grouping the
    /// content.
    fn generated(
        &mut self,
        page: &Page<'_>,
        owner: NodeId,
        kind: GeneratedKind,
        place: Place,
    ) -> Mark {
        let dom = page.dom();
        if self.is_repeat_copy(dom, owner) {
            return Mark::Artifact(ArtifactType::Layout);
        }
        let (order, end) = self.order(owner);
        let label = match kind {
            GeneratedKind::Marker => self.structure.labels.get(&owner).copied(),
            _ => None,
        };
        let key = if kind == GeneratedKind::After {
            end
        } else {
            order
        };
        match (self.pseudo_alt(page, owner, kind, label, key), label) {
            (PseudoAlt::Decorative, _) => Mark::Artifact(ArtifactType::Layout),
            // A label holds the marker alone, kept in drawing order like
            // a marker image.
            (_, Some(label)) => self.content(label, order, Place::default()),
            (PseudoAlt::Span(span), None) => self.content(span, key, place),
            (PseudoAlt::None, None) => self.content_at(dom, owner, Some(owner), key, place),
        }
    }

    /// How the content of the `kind` pseudo-element of `owner` is tagged,
    /// decided once from its alternative text. The text of a marker with a
    /// `label` becomes the label's `/Alt`; other content with alternative
    /// text gets a `Span` at the position `key`.
    fn pseudo_alt(
        &mut self,
        page: &Page<'_>,
        owner: NodeId,
        kind: GeneratedKind,
        label: Option<usize>,
        key: u32,
    ) -> PseudoAlt {
        if let Some(&alt) = self.pseudo_alts.get(&(owner, kind)) {
            return alt;
        }
        // Only an empty alternative text marks the content as decorative.
        let alt = match page.generated_alt_text(owner, kind) {
            None => PseudoAlt::None,
            Some(text) if text.is_empty() => PseudoAlt::Decorative,
            Some(text) => {
                let span = match label {
                    Some(label) => label,
                    None => {
                        let container = self.container_at(page.dom(), owner, Some(owner), key);
                        self.structure.push(Some(container), PdfTag::Span, key)
                    }
                };
                self.structure.elements[span].alt = Some(text);
                PseudoAlt::Span(span)
            }
        };
        self.pseudo_alts.insert((owner, kind), alt);
        alt
    }

    fn order(&self, node: NodeId) -> (u32, u32) {
        self.structure
            .order
            .get(&node)
            .copied()
            .unwrap_or((u32::MAX, u32::MAX))
    }

    /// Content drawn for `source`, whose element is `element`.
    fn content_at(
        &mut self,
        dom: DomView<'_>,
        source: NodeId,
        element: Option<NodeId>,
        key: u32,
        place: Place,
    ) -> Mark {
        let container = self.container_at(dom, source, element, key);
        self.content(container, key, place)
    }

    /// The structure element that content drawn for `source`, whose element
    /// is `element`, belongs to at the position `key`.
    fn container_at(
        &mut self,
        dom: DomView<'_>,
        source: NodeId,
        element: Option<NodeId>,
        key: u32,
    ) -> usize {
        match self.structure.container(dom, source) {
            Some(container) => container,
            None => {
                // Text directly inside `<body>` or another unclassified
                // element: give it a paragraph of its own, since content
                // cannot sit at the root of the structure tree.
                let before = self.root_orders.partition_point(|&order| order < key);
                let segment = before.checked_sub(1);
                let order = element.map_or(key, |node| self.order(node).0);
                let order = segment.map_or(order, |root| order.max(self.root_orders[root] + 1));
                *self
                    .orphans
                    .entry((element, segment))
                    .or_insert_with(|| self.structure.push(None, PdfTag::P, order))
            }
        }
    }

    fn content(&mut self, element: usize, key: u32, place: Place) -> Mark {
        self.sequence += 1;
        Mark::Content(element, (key, place, self.sequence))
    }

    fn push_content(&mut self, element: usize, key: Key, id: Identifier) {
        self.structure.elements[element].content.push((key, id));
    }

    fn finish(mut self, lang: Option<String>) -> TagTree {
        let mut tree = TagTree::new().with_lang(lang);
        let mut roots = std::mem::take(&mut self.structure.roots);
        roots.sort_by_key(|&root| self.structure.elements[root].order);
        for root in roots {
            tree.push(Node::Group(self.group(root)));
        }
        tree
    }

    fn group(&mut self, index: usize) -> TagGroup {
        let element = &mut self.structure.elements[index];
        let mut group = TagGroup::new(krilla_tag(
            &element.tag,
            element.title.take(),
            element.alt.take(),
        ));
        let children = std::mem::take(&mut element.children);
        let content = std::mem::take(&mut element.content);
        enum Item {
            Content(Identifier),
            Child(usize),
        }
        // Children sort before content at the same position, so a list
        // item's label precedes its body; equal keys keep their order.
        let mut items: Vec<(Key, Item)> = children
            .into_iter()
            .map(|child| {
                let order = self.structure.elements[child].order;
                ((order, Place::default(), 0), Item::Child(child))
            })
            .collect();
        items.extend(
            content
                .into_iter()
                .map(|(key, id)| (key, Item::Content(id))),
        );
        items.sort_by_key(|(key, _)| *key);
        for (_, item) in items {
            match item {
                Item::Content(id) => group.push(Node::Leaf(id)),
                Item::Child(child) => group.push(Node::Group(self.group(child))),
            }
        }
        // A link's annotations follow its content (PDF/UA-1 §7.18.5).
        for id in self.annotations.remove(&index).unwrap_or_default() {
            group.push(Node::Leaf(id));
        }
        group
    }
}

#[cfg(test)]
mod tests;
