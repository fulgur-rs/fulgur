//! Resolve HTML table header references independently of layout and painting.
use std::collections::HashMap;
use yuba::{Role, Tag};

/// Keep one copy of each HTML header name per table. A cell can refer to a
/// later row, after the layout window containing the cell has been released.
#[derive(Default)]
pub struct TableLinks {
    names: HashMap<u64, HashMap<String, usize>>,
    targets: Vec<Header>,
    references: Vec<(usize, usize)>,
}

#[derive(Default)]
struct Header {
    element: Option<usize>,
    last_cell: Option<usize>,
    referenced: bool,
}

impl TableLinks {
    /// Record cells once, in DOM traversal order. IDs belong
    /// only to header cells in the nearest containing HTML table.
    pub fn record(&mut self, table: u64, cell: usize, id: Option<&str>, headers: &str) {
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

    /// Resolve forward links and discard source strings.
    pub fn resolve(mut self) -> HeaderRefs {
        drop(self.names);
        // Node numbers can differ from DOM order. Keep token order within
        // each cell, and avoid a sort for sequentially allocated indices.
        if !self.references.is_sorted_by_key(|&(cell, _)| cell) {
            self.references.sort_by_key(|&(cell, _)| cell);
        }
        self.references.retain_mut(|(cell, index)| {
            let Some(header) = self.targets[*index].element.filter(|h| h != cell) else {
                return false;
            };
            self.targets[*index].referenced = true;
            *index = header;
            true
        });
        let mut ids: Vec<_> = self
            .targets
            .into_iter()
            .filter(|t| t.referenced)
            .filter_map(|t| t.element)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        HeaderRefs {
            references: self.references,
            ids,
        }
    }
}

/// Resolve strings only for the element being written. In particular, a
/// long column of ordinary TDs needs no per-cell Properties allocation.
#[derive(Debug, Clone, Default)]
pub struct HeaderRefs {
    references: Vec<(usize, usize)>,
    ids: Vec<usize>,
}

impl HeaderRefs {
    /// Assign document-unique names only to referenced headers.
    pub fn apply(&self, cell: usize, tag: &mut Tag) {
        if self.references.is_empty() || !matches!(tag.role, Role::TH | Role::TD) {
            return;
        }
        if tag.role == Role::TH && self.ids.binary_search(&cell).is_ok() {
            tag.table_headers.get_or_insert_with(Default::default).id = Some(format!("th{cell}"));
        }
        let start = self
            .references
            .partition_point(|&(source, _)| source < cell);
        for &(source, header) in &self.references[start..] {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_local_targets_preserve_token_order_for_nonmonotonic_node_ids() {
        let mut tables = TableLinks::default();
        tables.record(1, 40, None, "b a a missing other");
        tables.record(2, 7, Some("a"), "");
        tables.record(2, 8, Some("other"), "");
        tables.record(2, 9, None, "a b");
        tables.record(1, 12, Some("a"), "a");
        tables.record(1, 11, Some("b"), "");
        tables.record(1, 13, Some("a"), "");
        let refs = tables.resolve();
        for (cell, expected) in [(40, vec!["th11", "th12"]), (9, vec!["th7"])] {
            let mut tag = Tag::new(Role::TD);
            refs.apply(cell, &mut tag);
            assert_eq!(tag.table_headers.unwrap().headers, expected);
        }
        for cell in [7, 11, 12] {
            let mut tag = Tag::new(Role::TH);
            refs.apply(cell, &mut tag);
            let links = tag.table_headers.unwrap();
            assert_eq!(links.id, Some(format!("th{cell}")));
            assert!(links.headers.is_empty());
        }
        for cell in [8, 13] {
            let mut tag = Tag::new(Role::TH);
            refs.apply(cell, &mut tag);
            assert!(tag.table_headers.is_none());
        }
    }
}
