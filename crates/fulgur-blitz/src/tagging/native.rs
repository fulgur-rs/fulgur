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
        let mut children: BTreeMap<Option<NodeId>, Vec<NodeId>> = BTreeMap::new();
        for (&id, entry) in &drawables.semantics {
            children.entry(entry.parent).or_default().push(id);
        }
        let mut stack = vec![(root, children.remove(&None).unwrap_or_default().into_iter())];
        while let Some((parent, remaining)) = stack.last_mut() {
            let Some(node) = remaining.next() else {
                let (id, _) = stack.pop().unwrap();
                doc.close_tag(&id)?;
                continue;
            };
            let semantic = &drawables.semantics[&node];
            let mut tag = fulgur_pdf::structure_tag(&semantic.tag);
            tag.alt = semantic.alt_text.clone();
            let entry = self.nodes.remove(&node).unwrap_or_default();
            tag.title = entry.title;
            if tag.title.is_none() && matches!(semantic.tag, super::PdfTag::H { .. }) {
                tag.title = drawables
                    .paragraphs
                    .get(&node)
                    .and_then(crate::render::heading_title_of);
            }
            let id = doc.tag(Some(parent), tag)?;
            let mut marks = entry.marks.into_iter().peekable();
            while let Some((span, mark)) = marks.next() {
                let Some(ptr) = span else {
                    doc.attach_tag(&id, &mark)?;
                    continue;
                };
                let tag = Tag::new(Role::Link);
                let link = if let Some(reserved) = self.links.remove(&ptr).flatten() {
                    doc.tag_annotations(&id, tag, reserved)?
                } else {
                    doc.tag(Some(&id), tag)?
                };
                doc.attach_tag(&link, &mark)?;
                while let Some((_, mark)) = marks.next_if(|(next, _)| *next == span) {
                    doc.attach_tag(&link, &mark)?;
                }
                doc.close_tag(&link)?;
            }
            stack.push((
                id,
                children.remove(&Some(node)).unwrap_or_default().into_iter(),
            ));
        }
        if !self.nodes.is_empty() || !children.is_empty() {
            return Err(io::Error::other("unreachable tagged layout node"));
        }
        Ok(())
    }
}
