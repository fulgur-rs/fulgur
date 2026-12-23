//! Reference hierarchy for checking the serialized outline.
use crate::draw_primitives::BookmarkEntry;

#[derive(Debug)]
pub(crate) struct TreeNode {
    pub label: String,

    pub level: u8,
    pub page_idx: usize,
    pub y_pt: crate::units::Pt,
    pub children: Vec<TreeNode>,
}

/// Build the nested tree using a stack of currently-open ancestors.
///
/// Bookmarks are nested according to their level: a bookmark with level L becomes
/// a child of the most recent bookmark whose level < L. Orphan levels (e.g. a
/// level-3 bookmark with no preceding level-1/2) nest under the deepest currently-open
/// shallower ancestor; if the stack is empty they become top-level.
pub(crate) fn build_tree(entries: &[BookmarkEntry]) -> Vec<TreeNode> {
    let mut roots: Vec<TreeNode> = Vec::new();
    // Stack of (level, path-from-roots) for currently-open ancestors.
    let mut open: Vec<(u8, Vec<usize>)> = Vec::new();

    for e in entries {
        // Close any ancestors at or deeper than this level.
        while open.last().is_some_and(|(lvl, _)| *lvl >= e.level) {
            open.pop();
        }

        let new_node = TreeNode {
            label: e.label.clone(),
            level: e.level,
            page_idx: e.page_idx,
            y_pt: e.y_pt,
            children: vec![],
        };

        if let Some((_, path)) = open.last() {
            let parent_path = path.clone();
            let parent = walk_mut(&mut roots, &parent_path);
            parent.children.push(new_node);
            let mut new_path = parent_path.clone();
            new_path.push(parent.children.len() - 1);
            open.push((e.level, new_path));
        } else {
            roots.push(new_node);
            open.push((e.level, vec![roots.len() - 1]));
        }
    }

    check_outline(entries, &roots);
    roots
}

fn check_outline(entries: &[BookmarkEntry], roots: &[TreeNode]) {
    fn check_children(pdf: &lopdf::Document, parent: &lopdf::Dictionary, nodes: &[TreeNode]) {
        let mut next = parent.get(b"First").ok();
        for node in nodes {
            let item = pdf
                .get_dictionary(next.unwrap().as_reference().unwrap())
                .unwrap();
            assert_eq!(
                item.get(b"Title").unwrap().as_str().unwrap(),
                node.label.as_bytes()
            );
            let dest = item.get_deref(b"Dest", pdf).unwrap().as_array().unwrap();
            assert_eq!(
                dest[0].as_reference().unwrap(),
                pdf.get_pages()[&(node.page_idx as u32 + 1)]
            );
            assert_eq!(dest[3].as_float().unwrap(), 300. - node.y_pt.to_f32());
            check_children(pdf, item, &node.children);
            next = item.get(b"Next").ok();
        }
        assert!(next.is_none());
    }
    let mut doc = yuba::Document::new(Vec::new()).unwrap();
    for i in 0..=entries.iter().map(|e| e.page_idx).max().unwrap_or(0) {
        let id = doc
            .start_page(200., 300.)
            .unwrap()
            .finish_with(|_| {})
            .unwrap();
        for b in entries.iter().filter(|e| e.page_idx == i) {
            doc.bookmark(
                i32::from(b.level),
                b.label.clone(),
                false,
                id,
                yuba::Destination::Position {
                    x: 0.,
                    y: 300. - b.y_pt.to_f32(),
                    zoom: None,
                },
            )
            .unwrap();
        }
    }
    let pdf = lopdf::Document::load_mem(&doc.finish().unwrap()).unwrap();
    let root = pdf.catalog().unwrap().get(b"Outlines");
    if roots.is_empty() {
        assert!(root.is_err());
    } else {
        check_children(
            &pdf,
            pdf.get_dictionary(root.unwrap().as_reference().unwrap())
                .unwrap(),
            roots,
        );
    }
}

fn walk_mut<'a>(roots: &'a mut [TreeNode], path: &[usize]) -> &'a mut TreeNode {
    let (&first, rest) = path.split_first().expect("non-empty path");
    let mut node = &mut roots[first];
    for &i in rest {
        node = &mut node.children[i];
    }
    node
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::F32Units;

    fn entry(page: usize, y: crate::units::Pt, level: u8, label: &str) -> BookmarkEntry {
        BookmarkEntry {
            page_idx: page,
            y_pt: y,
            level,
            label: label.to_string(),
        }
    }

    #[derive(Debug, PartialEq)]
    struct DebugNode {
        label: String,
        level: u8,
        page: usize,
        children: Vec<DebugNode>,
    }

    fn to_debug(n: &TreeNode) -> DebugNode {
        DebugNode {
            label: n.label.clone(),
            level: n.level,
            page: n.page_idx,
            children: n.children.iter().map(to_debug).collect(),
        }
    }

    #[test]
    fn simple_hierarchy() {
        let entries = vec![
            entry(0, 10.0.as_pt(), 1, "Chapter 1"),
            entry(0, 50.0.as_pt(), 2, "Section 1.1"),
            entry(1, 10.0.as_pt(), 2, "Section 1.2"),
            entry(2, 10.0.as_pt(), 1, "Chapter 2"),
        ];
        let tree = build_tree(&entries);
        let debug: Vec<_> = tree.iter().map(to_debug).collect();
        assert_eq!(
            debug,
            vec![
                DebugNode {
                    label: "Chapter 1".into(),
                    level: 1,
                    page: 0,
                    children: vec![
                        DebugNode {
                            label: "Section 1.1".into(),
                            level: 2,
                            page: 0,
                            children: vec![],
                        },
                        DebugNode {
                            label: "Section 1.2".into(),
                            level: 2,
                            page: 1,
                            children: vec![],
                        },
                    ],
                },
                DebugNode {
                    label: "Chapter 2".into(),
                    level: 1,
                    page: 2,
                    children: vec![],
                },
            ]
        );
    }

    #[test]
    fn orphan_h3_becomes_top_level_when_stack_empty() {
        let entries = vec![entry(0, 10.0.as_pt(), 3, "Stray")];
        let tree = build_tree(&entries);
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].label, "Stray");
        assert_eq!(tree[0].level, 3);
        assert!(tree[0].children.is_empty());
    }

    #[test]
    fn skipped_level_nests_under_nearest_shallower() {
        let entries = vec![
            entry(0, 10.0.as_pt(), 1, "A"),
            entry(0, 50.0.as_pt(), 3, "A.x"),
        ];
        let tree = build_tree(&entries);
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].children.len(), 1);
        assert_eq!(tree[0].children[0].label, "A.x");
    }

    #[test]
    fn empty_entries_produce_empty_outline() {
        let tree = build_tree(&[]);
        assert!(tree.is_empty());
    }

    // Three-level nesting (H1 > H2 > H3): when H3 is added, `walk_mut` is
    // called with a 2-element path [0, 0], causing its for-loop body to execute.
    // The existing tests only use 2-level nesting, where `walk_mut` always
    // receives a 1-element path and the loop body is never entered.
    #[test]
    fn three_level_nesting_exercises_walk_mut_deep_path() {
        let entries = vec![
            entry(0, 10.0.as_pt(), 1, "Chapter"),
            entry(0, 50.0.as_pt(), 2, "Section"),
            entry(0, 90.0.as_pt(), 3, "Subsection"),
        ];
        let tree = build_tree(&entries);
        let debug: Vec<_> = tree.iter().map(to_debug).collect();
        assert_eq!(
            debug,
            vec![DebugNode {
                label: "Chapter".into(),
                level: 1,
                page: 0,
                children: vec![DebugNode {
                    label: "Section".into(),
                    level: 2,
                    page: 0,
                    children: vec![DebugNode {
                        label: "Subsection".into(),
                        level: 3,
                        page: 0,
                        children: vec![],
                    }],
                }],
            }]
        );
    }

    // Two H3 siblings under the same H2: verifies the second grandchild also
    // finds the correct parent via walk_mut after the first grandchild was added.
    #[test]
    fn two_siblings_at_depth_three() {
        let entries = vec![
            entry(0, 10.0.as_pt(), 1, "Chapter"),
            entry(0, 50.0.as_pt(), 2, "Section"),
            entry(0, 90.0.as_pt(), 3, "Sub A"),
            entry(0, 130.0.as_pt(), 3, "Sub B"),
        ];
        let tree = build_tree(&entries);
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].children.len(), 1);
        let section = &tree[0].children[0];
        assert_eq!(section.children.len(), 2);
        assert_eq!(section.children[0].label, "Sub A");
        assert_eq!(section.children[1].label, "Sub B");
    }

    // Exercises walk_mut with non-zero indices at both levels (path [1, 1]).
    // A bug that always returned roots[0].children[0] would fail this test.
    #[test]
    fn deep_path_uses_nonzero_parent_indexes() {
        let entries = vec![
            entry(0, 10.0.as_pt(), 1, "Chapter 1"),
            entry(0, 20.0.as_pt(), 1, "Chapter 2"),
            entry(0, 30.0.as_pt(), 2, "Section 2.1"),
            entry(0, 40.0.as_pt(), 2, "Section 2.2"),
            entry(0, 50.0.as_pt(), 3, "Subsection 2.2.1"),
        ];
        let tree = build_tree(&entries);
        assert_eq!(tree.len(), 2);
        assert!(tree[0].children.is_empty());
        assert_eq!(tree[1].children.len(), 2);
        assert!(tree[1].children[0].children.is_empty());
        assert_eq!(tree[1].children[1].children[0].label, "Subsection 2.2.1");
    }

    #[test]
    fn build_outline_three_levels_does_not_panic() {
        let entries = vec![
            entry(0, 10.0.as_pt(), 1, "Chapter"),
            entry(0, 50.0.as_pt(), 2, "Section"),
            entry(0, 90.0.as_pt(), 3, "Subsection"),
        ];
        build_tree(&entries);
    }
}
