//! Parley flattens inline elements into text runs. Keep only the DOM
//! ancestry needed for structure, indexed by source paragraph and byte.
use crate::blitz_adapter::{BaseDocument, get_attr};
use crate::drawables::NodeId;
use std::collections::BTreeMap;
use style::values::specified::box_::{DisplayInside, DisplayOutside};
use yuba::Role;

#[derive(Debug, Clone, Default)]
pub(crate) struct InlineTags {
    pub runs: BTreeMap<NodeId, BTreeMap<usize, NodeId>>,
    pub box_scopes: BTreeMap<NodeId, NodeId>,
    pub nodes: BTreeMap<NodeId, InlineNode>,
}

#[derive(Debug, Clone)]
pub(crate) struct InlineNode {
    pub parent: Option<NodeId>,
    pub role: Role,
    pub language: Option<String>,
}

fn anonymous(doc: &BaseDocument, node: NodeId) -> bool {
    doc.get_node(node)
        .and_then(|n| n.element_data())
        .is_some_and(|elem| super::classify_element(elem.name.local.as_ref()).is_none())
}

impl InlineTags {
    /// A block division keeps its own structure. Only a figure or caption
    /// captured on a run path can move with the surrounding text.
    pub fn is_wrapper(&self, id: NodeId, tag: &super::PdfTag) -> bool {
        matches!(tag, super::PdfTag::Span)
            || (matches!(tag, super::PdfTag::Div)
                && self.nodes.get(&id).is_some_and(|node| {
                    matches!(node.role, Role::Div | Role::Caption | Role::Note)
                }))
    }

    pub fn capture(&mut self, doc: &BaseDocument, owner: NodeId, brush: NodeId, start: usize) {
        if let Some(leaf) = self.capture_path(doc, owner, brush) {
            self.runs.entry(owner).or_default().insert(start, leaf);
        }
    }

    // Inline boxes have no glyph byte offset. Capture the parent scope
    // before converting their children. A figure keeps its own language.
    pub fn capture_box(
        &mut self,
        doc: &BaseDocument,
        owner: NodeId,
        child: NodeId,
        parent: NodeId,
    ) {
        let start = if anonymous(doc, child) { child } else { parent };
        if let Some(leaf) = self.capture_path(doc, owner, start) {
            self.box_scopes.insert(child, leaf);
        }
    }

    fn capture_path(&mut self, doc: &BaseDocument, owner: NodeId, brush: NodeId) -> Option<NodeId> {
        let mut current = Some(brush);
        let mut leaf = None;
        let mut previous = None;
        for _ in 0..crate::MAX_DOM_DEPTH {
            let Some(id) = current else { break };
            if id == owner {
                // An anonymous box contributes runs to its outer paragraph.
                // Join the local path to the inherited prefix, including
                // direct children for which there is no local path.
                if let Some(&prefix) = self.box_scopes.get(&owner)
                    && anonymous(doc, owner)
                {
                    if let Some(child) = previous {
                        self.nodes.get_mut(&child).unwrap().parent = Some(prefix);
                    }
                    return leaf.or(Some(prefix));
                }
                break;
            }
            let Some(node) = doc.get_node(id) else { break };
            current = node.parent;
            let Some(elem) = node.element_data() else {
                continue;
            };
            let lang = get_attr(elem, "lang").filter(|s| !s.trim().is_empty());
            let name = elem.name.local.as_ref();
            let role = match name {
                // Flattened spans can lose their standalone structure node
                // when all their children move into the paragraph run list.
                "span"
                    if fulgur_pdf::is_document_note(
                        &super::PdfTag::Span,
                        get_attr(elem, "role"),
                    ) =>
                {
                    Role::Note
                }
                "code" => Role::Code,
                name @ ("figure" | "figcaption") => {
                    // An anonymous paragraph can have a block figure as a DOM
                    // ancestor. Only capture groups flattened into this run.
                    if !node.primary_styles().is_some_and(|style| {
                        let display = style.clone_display();
                        display.outside() == DisplayOutside::Inline
                            && display.inside() == DisplayInside::Flow
                    }) {
                        continue;
                    }
                    if fulgur_pdf::is_document_note(&super::PdfTag::Div, get_attr(elem, "role")) {
                        Role::Note
                    } else if name == "figcaption" {
                        Role::Caption
                    } else {
                        Role::Div
                    }
                }
                "q" => Role::Quote,
                "a" if get_attr(elem, "href").is_some_and(|s| !s.trim().is_empty()) => Role::Link,
                _ => {
                    if let Some(heading) = super::heading_tag(name, |key| get_attr(elem, key))
                        && !crate::blitz_adapter::visibility_is_hidden(doc, id)
                    {
                        fulgur_pdf::structure_tag(&heading).role
                    } else if lang.is_some() {
                        Role::Span
                    } else {
                        continue;
                    }
                }
            };
            leaf.get_or_insert(id);
            if let Some(child) = previous {
                self.nodes.get_mut(&child).unwrap().parent = Some(id);
            }
            if self.nodes.contains_key(&id) {
                break;
            }
            self.nodes.insert(
                id,
                InlineNode {
                    parent: None,
                    role,
                    language: lang.map(str::to_owned),
                },
            );
            previous = Some(id);
        }
        leaf
    }
}
