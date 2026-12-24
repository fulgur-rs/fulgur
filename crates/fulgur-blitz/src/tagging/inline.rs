//! Parley flattens inline elements into text runs. Keep only the DOM
//! ancestry needed for structure, indexed by source paragraph and byte.
use crate::blitz_adapter::{BaseDocument, get_attr};
use crate::drawables::NodeId;
use std::collections::BTreeMap;
use yuba::Role;

#[derive(Debug, Clone, Default)]
pub(crate) struct InlineTags {
    pub runs: BTreeMap<NodeId, BTreeMap<usize, NodeId>>,
    pub figure_scopes: BTreeMap<NodeId, NodeId>,
    pub nodes: BTreeMap<NodeId, InlineNode>,
}

#[derive(Debug, Clone)]
pub(crate) struct InlineNode {
    pub parent: Option<NodeId>,
    pub role: Role,
    pub language: Option<String>,
}

impl InlineTags {
    pub fn capture(&mut self, doc: &BaseDocument, owner: NodeId, brush: NodeId, start: usize) {
        if let Some(leaf) = self.capture_path(doc, owner, brush) {
            self.runs.entry(owner).or_default().insert(start, leaf);
        }
    }

    // An image has no glyph byte offset. Its own lang belongs on Figure,
    // so start the shared scope path at its DOM parent.
    pub fn capture_figure(
        &mut self,
        doc: &BaseDocument,
        owner: NodeId,
        image: NodeId,
        parent: NodeId,
    ) {
        if let Some(leaf) = self.capture_path(doc, owner, parent) {
            self.figure_scopes.insert(image, leaf);
        }
    }

    fn capture_path(&mut self, doc: &BaseDocument, owner: NodeId, brush: NodeId) -> Option<NodeId> {
        let mut current = Some(brush);
        let mut leaf = None;
        let mut previous = None;
        for _ in 0..crate::MAX_DOM_DEPTH {
            let Some(id) = current else { break };
            if id == owner {
                break;
            }
            let Some(node) = doc.get_node(id) else { break };
            current = node.parent;
            let Some(elem) = node.element_data() else {
                continue;
            };
            let lang = get_attr(elem, "lang").filter(|s| !s.trim().is_empty());
            let role = match elem.name.local.as_ref() {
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
                "q" => Role::Quote,
                "a" if get_attr(elem, "href").is_some_and(|s| !s.trim().is_empty()) => Role::Link,
                _ if lang.is_some() => Role::Span,
                _ => continue,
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
