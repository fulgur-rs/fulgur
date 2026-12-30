//! Preserve DOM order independently of fragment paint order. Page content
//! leaves the writer immediately, only its MCID handles wait for this pass.
use crate::drawables::{Drawables, NodeId};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
};
use yuba::{AnnotationTag, ContentId, Document, Role, Tag, TagId};

enum Item {
    Mark(ContentId),
    Child(NodeId),
}

#[derive(Default)]
struct Entry {
    title: Option<String>,
    marks: Vec<(Option<usize>, Option<NodeId>, Item)>,
}

#[derive(Default)]
pub(crate) struct NativeTags {
    pub inline: std::sync::Arc<super::InlineTags>,
    nodes: BTreeMap<NodeId, Entry>,
    links: BTreeMap<usize, Option<AnnotationTag>>,
    // Inline images and spans appear in the run list at their reading position.
    // Skip their duplicate entry in the semantic child list.
    inline_children: BTreeSet<NodeId>,
    figures: BTreeMap<NodeId, usize>,
    // Other figures are attached after their parent’s marks. Share their
    // Link until its final image is attached, including across pages.
    image_links: BTreeMap<usize, (usize, Option<TagId>)>,
}

// Resolve the same semantics for block children and inline leaves.
fn structure_tag(drawables: &Drawables, node: NodeId, has_content: bool) -> (Tag, bool) {
    let mut tag = fulgur_pdf::structure_tag(&drawables.semantics[&node].tag);
    // Inline wrappers may be flattened into the enclosing paragraph.
    // Do not give a contentless wrapper an independent note ID.
    let note = drawables.note_nodes.contains(&node) && has_content;
    let list_note = note && tag.role == Role::LBody;
    if note && !list_note {
        tag = Tag::new(Role::Note);
    } else if let Some(&role) = drawables.grouping_roles.get(&node) {
        tag = Tag::new(role);
    }
    tag.language = drawables.tag_languages.get(&node).cloned();
    tag.alt = drawables.semantics[&node].alt_text.clone();
    (tag, list_note)
}

impl NativeTags {
    pub fn record(
        &mut self,
        node: NodeId,
        title: Option<String>,
        span: Option<usize>,
        scope: Option<NodeId>,
        id: ContentId,
    ) {
        let entry = self.nodes.entry(node).or_default();
        if entry.title.is_none() {
            entry.title = title;
        }
        if let Some(ptr) = span {
            self.links.entry(ptr).or_default();
        }
        entry.marks.push((span, scope, Item::Mark(id)));
    }

    pub fn inline_child(&mut self, parent: NodeId, node: NodeId, span: Option<usize>) {
        if self.inline_children.insert(node) {
            if let Some(ptr) = span {
                self.links.entry(ptr).or_default();
            }
            let scope = self.inline.box_scopes.get(&node).copied();
            self.nodes
                .entry(parent)
                .or_default()
                .marks
                .push((span, scope, Item::Child(node)));
        }
    }

    pub fn link_figure(&mut self, node: NodeId, ptr: usize) {
        if let std::collections::btree_map::Entry::Vacant(entry) = self.figures.entry(node) {
            entry.insert(ptr);
            self.image_links.entry(ptr).or_default().0 += 1;
        }
        self.links.entry(ptr).or_default();
    }

    fn open_link(
        &mut self,
        doc: &mut Document<impl Write>,
        parent: &TagId,
        ptr: usize,
        language: Option<String>,
    ) -> io::Result<TagId> {
        let pending = self.image_links.get_mut(&ptr);
        if let Some((_, Some(link))) = pending.as_deref() {
            return Ok(link.clone());
        }
        let mut tag = Tag::new(Role::Link);
        tag.language = language;
        let link = if let Some(reserved) = self.links.remove(&ptr).flatten() {
            doc.tag_annotations(parent, tag, reserved)?
        } else {
            doc.tag(Some(parent), tag)?
        };
        if let Some((_, slot)) = pending {
            *slot = Some(link.clone());
        }
        Ok(link)
    }

    pub fn annotation(
        &mut self,
        page: &mut yuba::Page<'_, impl Write>,
        ptr: usize,
    ) -> io::Result<Option<&mut AnnotationTag>> {
        let Some(slot) = self.links.get_mut(&ptr) else {
            return Ok(None);
        };
        if slot.is_none() {
            *slot = Some(page.reserve_annotation_tag()?);
        }
        Ok(slot.as_mut())
    }

    fn attach_marks(
        &mut self,
        doc: &mut Document<impl Write>,
        parent: &TagId,
        enclosing_link: Option<usize>,
        marks: Vec<(Option<usize>, Option<NodeId>, Item)>,
        drawables: &Drawables,
    ) -> io::Result<()> {
        // Keep the shared prefix open across changes of font, page or inline role.
        #[derive(Clone, Copy, PartialEq)]
        enum Scope {
            Link(usize),
            Node(NodeId),
        }
        let mut open: Vec<(Scope, TagId)> = Vec::new();
        let mut path = Vec::new();
        for (span, leaf, mark) in marks {
            path.clear();
            // A box and its runs can share an anchor. The enclosing Link
            // already owns the annotation for that anchor.
            let mut link = span.filter(|ptr| Some(*ptr) != enclosing_link);
            let mut next = leaf;
            while let Some(id) = next {
                let node = &self.inline.nodes[&id];
                next = node.parent;
                if node.role == Role::Link {
                    if let Some(ptr) = link.take() {
                        path.push((Scope::Link(ptr), Some(id)));
                    }
                } else {
                    path.push((Scope::Node(id), Some(id)));
                }
            }
            if let Some(ptr) = link {
                path.push((Scope::Link(ptr), None));
            }
            path.reverse();
            let common = open
                .iter()
                .zip(&path)
                .take_while(|(a, b)| a.0 == b.0)
                .count();
            for (scope, id) in open.drain(common..).rev() {
                if !matches!(scope, Scope::Link(ptr) if self.image_links.contains_key(&ptr)) {
                    doc.close_tag(&id)?;
                }
            }
            for &(scope, source) in &path[common..] {
                let owner = open.last().map_or(parent, |x| &x.1);
                let language = source.and_then(|id| self.inline.nodes[&id].language.clone());
                let child = match scope {
                    Scope::Link(ptr) => self.open_link(doc, owner, ptr, language)?,
                    Scope::Node(id) => {
                        let mut tag = Tag::new(self.inline.nodes[&id].role);
                        tag.language = language;
                        doc.tag(Some(owner), tag)?
                    }
                };
                open.push((scope, child));
            }
            let owner = open.last().map_or(parent, |x| &x.1);
            match mark {
                Item::Mark(content) => doc.attach_tag(owner, &content)?,
                Item::Child(node) => {
                    let (tag, _) = structure_tag(drawables, node, self.nodes.contains_key(&node));
                    let child = doc.tag(Some(owner), tag)?;
                    if let Some(entry) = self.nodes.remove(&node) {
                        // Only leaf boxes pass finish's filter, so this call
                        // cannot descend into a second inline child.
                        self.attach_marks(doc, &child, span, entry.marks, drawables)?;
                    }
                    doc.close_tag(&child)?;
                }
            }
        }
        for (scope, id) in open.into_iter().rev() {
            if !matches!(scope, Scope::Link(ptr) if self.image_links.contains_key(&ptr)) {
                doc.close_tag(&id)?;
            }
        }
        Ok(())
    }

    fn fold_inline_children(
        &mut self,
        drawables: &Drawables,
        children: &mut BTreeMap<Option<NodeId>, Vec<NodeId>>,
    ) {
        // Text-only scopes already belong to runs. Count them alongside
        // images so their common wrapper folds once, in reading order.
        self.inline_children
            .extend(self.inline.nodes.keys().copied().filter(|id| {
                !self.nodes.contains_key(id)
                    && !children.contains_key(&Some(*id))
                    && drawables
                        .semantics
                        .get(id)
                        .is_some_and(|entry| self.inline.is_wrapper(*id, &entry.tag))
            }));

        // Never fold a wrapper that still owns independent blocks.
        let mut moved = BTreeMap::<NodeId, usize>::new();
        let mut folded = Vec::new();
        for &child in &self.inline_children {
            let mut parent = drawables.semantics[&child].parent;
            while let Some(id) = parent {
                let wrapper = &drawables.semantics[&id];
                if !self.inline.is_wrapper(id, &wrapper.tag) || self.nodes.contains_key(&id) {
                    break;
                }
                let count = moved.entry(id).or_default();
                *count += 1;
                if *count != children[&Some(id)].len() {
                    break;
                }
                folded.push(id);
                parent = wrapper.parent;
            }
        }
        // Process children before their parents regardless of DOM node IDs.
        for id in folded {
            for child in children.remove(&Some(id)).unwrap() {
                self.inline_children.remove(&child);
            }
            self.inline_children.insert(id);
        }
    }

    pub fn finish(
        mut self,
        doc: &mut Document<impl Write>,
        root: TagId,
        drawables: &Drawables,
    ) -> io::Result<()> {
        // A heap stack keeps deep HTML from consuming the process stack.
        let mut children = drawables.semantic_children();
        // Leaf boxes retain local links and formatting scopes. Keep
        // independent subtrees in their original structure.
        let candidates = self.inline_children.len();
        self.inline_children.retain(|node| {
            !children.contains_key(&Some(*node))
                && self.nodes.get(node).is_none_or(|entry| {
                    entry
                        .marks
                        .iter()
                        .all(|(_, _, item)| matches!(item, Item::Mark(_)))
                })
        });
        if self.inline_children.len() != candidates {
            for entry in self.nodes.values_mut() {
                entry.marks.retain(|(_, _, item)| match item {
                    Item::Child(node) => self.inline_children.contains(node),
                    Item::Mark(_) => true,
                });
            }
        }
        self.fold_inline_children(drawables, &mut children);
        let mut stack = vec![(
            root,
            fulgur_pdf::RowContext::default(),
            children.remove(&None).unwrap_or_default().into_iter(),
        )];
        while let Some((parent, rows, remaining)) = stack.last_mut() {
            let Some(node) = remaining.next() else {
                let (id, _, _) = stack.pop().unwrap();
                doc.close_tag(&id)?;
                continue;
            };
            if self.inline_children.remove(&node) {
                continue;
            }
            let semantic = &drawables.semantics[&node];
            let (mut tag, list_note) = structure_tag(
                drawables,
                node,
                self.nodes.contains_key(&node) || children.contains_key(&Some(node)),
            );
            if matches!(tag.role, Role::TD | Role::TH) {
                if let Some(&(cols, rows)) = drawables.cell_spans.get(&node) {
                    tag.col_span = cols;
                    tag.row_span = rows;
                }
                if doc.version() >= (1, 6) {
                    drawables.table_headers.apply(node, &mut tag);
                }
            }
            let child_rows = rows.child(&mut tag, || {
                remaining
                    .as_slice()
                    .iter()
                    .filter(|id| matches!(drawables.semantics[*id].tag, super::PdfTag::Tr))
                    .count()
            });
            let entry = self.nodes.remove(&node).unwrap_or_default();
            tag.title = entry.title;
            if tag.title.is_none() && matches!(semantic.tag, super::PdfTag::H { .. }) {
                tag.title = drawables
                    .paragraphs
                    .get(&node)
                    .and_then(crate::render::heading_title_of);
            }
            let id = if let Some(ptr) = self.figures.remove(&node) {
                let link = self.open_link(doc, parent, ptr, None)?;
                let figure = doc.tag(Some(&link), tag)?;
                let (remaining, _) = self.image_links.get_mut(&ptr).unwrap();
                *remaining -= 1;
                if *remaining == 0 {
                    self.image_links.remove(&ptr);
                    doc.close_tag(&link)?;
                }
                figure
            } else {
                doc.tag(Some(parent), tag)?
            };
            // Keep the list label outside the note. All marks and semantic
            // children of this LBody belong to its single Note child.
            let id = if list_note {
                let child = doc.tag(Some(&id), Tag::new(Role::Note))?;
                doc.close_tag(&id)?;
                child
            } else {
                id
            };
            self.attach_marks(doc, &id, None, entry.marks, drawables)?;
            stack.push((
                id,
                child_rows,
                children.remove(&Some(node)).unwrap_or_default().into_iter(),
            ));
        }
        if !self.nodes.is_empty()
            || !self.figures.is_empty()
            || !self.inline_children.is_empty()
            || !children.is_empty()
        {
            return Err(io::Error::other("unreachable tagged layout node"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tagging::{PdfTag, SemanticEntry};

    #[test]
    fn folding_an_inline_figure_preserves_its_independent_block_sibling() {
        let mut d = Drawables::new();
        let mut tags = NativeTags::default();
        // A flattened inner span holds the figure. The outer span still
        // owns a separate block and must remain in the structure tree.
        let (paragraph, outer, inner, figure, block) = (1, 2, 3, 4, 5);
        for (id, tag, parent) in [
            (paragraph, PdfTag::P, None),
            (outer, PdfTag::Span, Some(paragraph)),
            (inner, PdfTag::Span, Some(outer)),
            (figure, PdfTag::Figure, Some(inner)),
            (block, PdfTag::Div, Some(outer)),
        ] {
            d.semantics.insert(
                id,
                SemanticEntry {
                    tag,
                    parent,
                    alt_text: None,
                },
            );
        }
        tags.inline_child(paragraph, figure, None);
        let mut children = d.semantic_children();
        tags.fold_inline_children(&d, &mut children);
        assert_eq!(tags.inline_children, BTreeSet::from([inner]));
        assert!(!children.contains_key(&Some(inner)));
        assert_eq!(children[&Some(outer)], [inner, block]);
        assert_eq!(children[&Some(paragraph)], [outer]);
    }
}
