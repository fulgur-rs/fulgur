//! Preserve DOM order independently of fragment paint order. Page content
//! leaves the writer immediately, only its MCID handles wait for this pass.
use crate::drawables::{Drawables, NodeId};
use std::{
    collections::BTreeMap,
    io::{self, Write},
};
use yuba::{AnnotationTag, ContentId, Document, Role, Tag, TagId};

#[derive(Default)]
struct Entry {
    title: Option<String>,
    marks: Vec<(Option<usize>, ContentId)>,
}

#[derive(Default)]
pub(crate) struct NativeTags {
    nodes: BTreeMap<NodeId, Entry>,
    links: BTreeMap<usize, Option<AnnotationTag>>,
    figures: BTreeMap<NodeId, usize>,
    // Text marks are attached before the child Figure nodes. Share their
    // Link until its final image is attached, including across pages.
    image_links: BTreeMap<usize, (usize, Option<TagId>)>,
}

impl NativeTags {
    pub fn record(
        &mut self,
        node: NodeId,
        title: Option<String>,
        span: Option<usize>,
        id: ContentId,
    ) {
        let entry = self.nodes.entry(node).or_default();
        if entry.title.is_none() {
            entry.title = title;
        }
        if let Some(ptr) = span {
            self.links.entry(ptr).or_default();
        }
        entry.marks.push((span, id));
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
    ) -> io::Result<TagId> {
        let pending = self.image_links.get_mut(&ptr);
        if let Some((_, Some(link))) = pending.as_deref() {
            return Ok(link.clone());
        }
        let tag = Tag::new(Role::Link);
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

    pub fn finish(
        mut self,
        doc: &mut Document<impl Write>,
        root: TagId,
        drawables: &Drawables,
    ) -> io::Result<()> {
        // A heap stack keeps deep HTML from consuming the process stack.
        let mut children = drawables.semantic_children();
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
            let semantic = &drawables.semantics[&node];
            let mut tag = fulgur_pdf::structure_tag(&semantic.tag);
            // Inline wrappers may be flattened into the enclosing paragraph.
            // Do not give a contentless wrapper an independent note ID.
            let note = drawables.note_nodes.contains(&node)
                && (self.nodes.contains_key(&node) || children.contains_key(&Some(node)));
            let list_note = note && tag.role == Role::LBody;
            if note && !list_note {
                tag = Tag::new(Role::Note);
            } else if let Some(&role) = drawables.grouping_roles.get(&node) {
                tag = Tag::new(role);
            }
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
            tag.language = drawables.tag_languages.get(&node).cloned();
            tag.alt = semantic.alt_text.clone();
            let entry = self.nodes.remove(&node).unwrap_or_default();
            tag.title = entry.title;
            if tag.title.is_none() && matches!(semantic.tag, super::PdfTag::H { .. }) {
                tag.title = drawables
                    .paragraphs
                    .get(&node)
                    .and_then(crate::render::heading_title_of);
            }
            let id = if let Some(ptr) = self.figures.remove(&node) {
                let link = self.open_link(doc, parent, ptr)?;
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
            let mut marks = entry.marks.into_iter().peekable();
            while let Some((span, mark)) = marks.next() {
                let Some(ptr) = span else {
                    doc.attach_tag(&id, &mark)?;
                    continue;
                };
                let link = self.open_link(doc, &id, ptr)?;
                doc.attach_tag(&link, &mark)?;
                while let Some((_, mark)) = marks.next_if(|(next, _)| *next == span) {
                    doc.attach_tag(&link, &mark)?;
                }
                if !self.image_links.contains_key(&ptr) {
                    doc.close_tag(&link)?;
                }
            }
            stack.push((
                id,
                child_rows,
                children.remove(&Some(node)).unwrap_or_default().into_iter(),
            ));
        }
        if !self.nodes.is_empty() || !self.figures.is_empty() || !children.is_empty() {
            return Err(io::Error::other("unreachable tagged layout node"));
        }
        Ok(())
    }
}
