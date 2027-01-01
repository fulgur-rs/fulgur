//! Tagged PDF for the Raikiri backend.
//!
//! The logical structure comes from the DOM, using [`fulgur_core::tagging`]
//! with additional inline roles and language overrides. The painter wraps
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
use raikiri_html::computed::ComputedListStyleType;
use raikiri_html::{
    DomView, GeneratedImageId, GeneratedKind, NodeId, NodeKind, Page, PageMarginBoxSlot,
    PositionedGlyphRun, RunSource,
};
use std::collections::{HashMap, HashSet};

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
    pub(crate) native: Option<Box<native::Native>>,
}

impl Tags {
    /// Whether the output is tagged.
    pub(crate) fn enabled(&self) -> bool {
        self.native.is_some()
    }

    /// Untagged output: content drawn inside an artifact, and painting
    /// tests that have no document.
    pub(crate) fn disabled() -> Self {
        Self { native: None }
    }

    /// Start a page: record which nodes it repeats.
    pub(crate) fn begin_page(&mut self, page: &Page<'_>) {
        if let Some(tags) = &mut self.native {
            tags.begin_page(page);
        }
    }

    /// Finish a page: its repeated nodes count as already shown.
    pub(crate) fn end_page(&mut self) {
        if let Some(tags) = &mut self.native {
            tags.end_page();
        }
    }

    /// Run `draw` inside the marked content for `target`.
    ///
    /// Callers wrap single draws to avoid nesting marked content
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

        draw(surface)
    }
}

fn decorative_svg(dom: DomView<'_>, node: NodeId) -> bool {
    dom.local_name(node) == Some("svg")
        && fulgur_core::tagging::decorative_svg(|key| dom.attr(node, key))
}

fn aria_hidden(dom: DomView<'_>, node: NodeId) -> bool {
    dom.attr(node, "aria-hidden")
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))
}

/// An explicit accessible name overrides an otherwise decorative empty alt.
fn is_decorative_image(dom: DomView<'_>, node: NodeId, ids: &Ids) -> bool {
    if dom.local_name(node) != Some("img") {
        return decorative_svg(dom, node);
    }
    aria_hidden(dom, node)
        || (dom
            .attr(node, "alt")
            .is_some_and(|alt| alt.trim().is_empty())
            && !dom.attr(node, "aria-labelledby").is_some_and(|list| {
                ids.names
                    .has_label(ids.targets(dom, list), |node| dom.text_content(node))
            })
            && dom
                .attr(node, "aria-label")
                .is_none_or(|label| label.trim().is_empty()))
}

fn image_name(dom: DomView<'_>, node: NodeId, ids: &Ids) -> Option<String> {
    if decorative_svg(dom, node) {
        return None;
    }
    dom.attr(node, "aria-labelledby")
        .and_then(|list| labelled_by(dom, ids, list))
        .or_else(|| {
            dom.attr(node, "aria-label")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .or_else(|| {
            if dom.local_name(node) == Some("svg") {
                return fulgur_core::tagging::svg_alternative(
                    dom.children(node)
                        .filter_map(|id| Some((dom.local_name(id)?, id))),
                    |id| dom.text_content(id),
                );
            }
            dom.attr(node, "alt")
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
        })
}

/// The accessible name of the link or heading `node`: the text of the
/// elements its `aria-labelledby` refers to, then its `aria-label`,
/// visible content (including image names in DOM order), then title.
fn accessible_name(page: &Page<'_>, node: NodeId, ids: &Ids) -> Option<String> {
    use raikiri_html::computed::{ComputedDisplay, ComputedVisibility};
    let dom = page.dom();
    let nonempty = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
    // A label explicitly referenced by ID may itself be hidden.
    if let Some(label) = dom
        .attr(node, "aria-labelledby")
        .and_then(|list| labelled_by(dom, ids, list))
        .or_else(|| dom.attr(node, "aria-label").and_then(nonempty))
    {
        return Some(label);
    }
    let mut text = fulgur_core::tagging::ContentLabel::default();
    let mut stack = smallvec::SmallVec::<[(_, bool); 4]>::new();
    let root_visible = page
        .computed(node)
        .is_none_or(|s| s.visibility == ComputedVisibility::Visible);
    stack.push((dom.children(node), root_visible));
    while !text.is_full()
        && let Some((children, visible)) = stack.last_mut()
    {
        let Some(child) = children.next() else {
            stack.pop();
            continue;
        };
        if let Some(value) = dom.text(child) {
            if *visible {
                text.push(value);
            }
            continue;
        }
        let Some(tag) = dom.local_name(child) else {
            continue;
        };
        let style = page.computed(child);
        if style.is_some_and(|s| s.display == ComputedDisplay::None) || aria_hidden(dom, child) {
            continue;
        }
        // A descendant can restore visibility even if its parent is hidden.
        let shown = style.map_or(*visible, |s| s.visibility == ComputedVisibility::Visible);
        let block = shown
            && (tag == "br"
                || style.is_some_and(|s| {
                    !s.display.is_inline_level() && s.display != ComputedDisplay::Contents
                }));
        if block {
            text.separate();
        }
        // A block image separates its neighbours even without a name.
        // Skip SVG descendants so drawing labels cannot duplicate the name.
        if matches!(tag, "svg" | "img") {
            if shown && let Some(label) = image_name(dom, child, ids) {
                if tag == "svg" {
                    text.push_svg(&label);
                } else {
                    text.push(&label);
                    if block {
                        text.separate();
                    }
                }
            }
            continue;
        }
        stack.push((dom.children(child), shown));
    }
    text.finish()
        .or_else(|| dom.attr(node, "title").and_then(nonempty))
}

/// The text of the elements named by the space-separated ID list `ids`,
/// joined with spaces, following accname §2C. IDs that match no element
/// are skipped.
fn labelled_by(dom: DomView<'_>, ids: &Ids, list: &str) -> Option<String> {
    ids.names
        .label(ids.targets(dom, list), |node| dom.text_content(node))
}

/// State for resolving `aria-labelledby` in the current layout.
#[derive(Default)]
struct Ids {
    /// Element IDs to the first element in tree order that carries them.
    index: std::cell::OnceCell<HashMap<String, NodeId>>,
    names: fulgur_core::tagging::ReferencedNames<NodeId>,
}

impl Ids {
    fn targets<'a>(&'a self, dom: DomView<'a>, list: &'a str) -> impl Iterator<Item = NodeId> + 'a {
        let index = self.index.get_or_init(|| index_ids(dom));
        list.split_ascii_whitespace()
            .filter_map(|id| index.get(id).copied())
    }

    /// Drop the node ids of a finished layout. The limit on referenced text
    /// covers the whole PDF, so it carries over.
    fn clear(&mut self) {
        self.index = Default::default();
        self.names.clear_targets();
    }
}

/// Index the element IDs of the document once, so that resolving
/// `aria-labelledby` does not walk the whole tree for every reference.
fn index_ids(dom: DomView<'_>) -> HashMap<String, NodeId> {
    #[cfg(test)]
    tests::ID_SCANS.set(tests::ID_SCANS.get() + 1);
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

// Store the vocabulary with the role so unadorned emphasis does not
// require a separate allocation for tag properties.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StructureRole {
    Standard(yuba::Role),
    Pdf2(yuba::Role2),
}

impl From<yuba::Role> for StructureRole {
    fn from(role: yuba::Role) -> Self {
        Self::Standard(role)
    }
}

impl StructureRole {
    fn tag(self) -> yuba::Tag {
        match self {
            Self::Standard(role) => yuba::Tag::new(role),
            Self::Pdf2(role) => yuba::Tag::pdf2(role),
        }
    }
}

fn abbreviation<'a>(
    dom: DomView<'a>,
    node: NodeId,
    name: &str,
    version: (u8, u8),
) -> Option<&'a str> {
    if version < (1, 5) || !matches!(name, "abbr" | "acronym") {
        return None;
    }
    dom.attr(node, "title")
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// The HTML mapping of [`classify_element`], refined by the element's
/// attributes and computed style. Preserve inline code, quotations and
/// language changes even on otherwise transparent text wrappers.
fn classify(
    page: &Page<'_>,
    dom: DomView<'_>,
    node: NodeId,
    name: &str,
    ids: &Ids,
    version: (u8, u8),
    (parent, mode_change): (StructureRole, bool),
) -> Option<(PdfTag, Option<StructureRole>)> {
    if is_decorative_image(dom, node, ids) {
        return None;
    }
    if let Some(heading) = fulgur_core::tagging::heading_tag(name, |key| dom.attr(node, key)) {
        // The shared classification caps headings at H6 for PDF 1.x.
        // Keep it for visibility and title handling, and refine only the
        // emitted role when the PDF 2.0 vocabulary can carry the full level.
        let role = if version >= (2, 0)
            && matches!(heading, PdfTag::H { level: 6 })
            && let Some(level) = dom
                .attr(node, "aria-level")
                .and_then(|s| s.trim().parse::<std::num::NonZeroU16>().ok())
                .filter(|level| level.get() > 6)
        {
            Some(StructureRole::Pdf2(yuba::Role2::Heading(level)))
        } else {
            None
        };
        return Some((heading, role));
    }
    // Keep the shared HTML classification for role overrides such as
    // doc-footnote, even when the PDF has a more specific inline role.
    match name {
        "strong" if version >= (2, 0) => {
            return Some((PdfTag::Span, Some(StructureRole::Pdf2(yuba::Role2::Strong))));
        }
        "em" if version >= (2, 0) => {
            return Some((PdfTag::Span, Some(StructureRole::Pdf2(yuba::Role2::Em))));
        }
        "rt" | "rp"
            if parent == yuba::Role::Ruby.into()
                && dom.parent(node).and_then(|n| dom.local_name(n)) == Some("ruby") =>
        {
            let role = if name == "rt" {
                yuba::Role::RT
            } else {
                yuba::Role::RP
            };
            return Some((PdfTag::Span, Some(role.into())));
        }
        "ruby" if version >= (1, 5) => return Some((PdfTag::Span, Some(yuba::Role::Ruby.into()))),
        "code" => return Some((PdfTag::Span, Some(yuba::Role::Code.into()))),
        "q" => return Some((PdfTag::Span, Some(yuba::Role::Quote.into()))),
        "a" if dom
            .attr(node, "href")
            .is_some_and(|href| !href.trim().is_empty()) =>
        {
            return Some((PdfTag::Link, None));
        }
        "html" => return None, // Its language belongs on the catalog.
        _ => {}
    }
    let kind = match classify_element(name) {
        Some(PdfTag::L { numbering }) => PdfTag::L {
            numbering: page
                .computed(node)
                .map_or(numbering, |style| list_numbering(&style.list_style_type)),
        },
        Some(PdfTag::Th { .. }) => PdfTag::Th {
            scope: TableHeaderScope::from_html(dom.attr(node, "scope")),
        },
        Some(kind) => kind,
        None if abbreviation(dom, node, name, version).is_some() => PdfTag::Span,
        None if mode_change
            || dom
                .attr(node, "lang")
                .is_some_and(|lang| !lang.trim().is_empty()) =>
        {
            if page
                .computed(node)
                .is_some_and(|style| style.display.is_inline_level())
            {
                PdfTag::Span
            } else {
                PdfTag::Div
            }
        }
        None => return None,
    };
    Some((kind, fulgur_pdf::grouping_role(name).map(Into::into)))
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

#[cfg(test)]
mod tests;
