//! Retain page references for late anchors and bookmarks. Only pages with
//! pending annotations or page-count margins need a finalization pass.
use super::{PX_TO_PT, PaintRect, PendingLinks, Ref, RootSpace};
use fulgur_core::{Error, Result};

#[derive(Default)]
pub(super) struct PageIndex {
    margin_cursor: usize,
    records: Vec<Record>,
    geometry: Vec<Geometry>,
    pub(super) pending: Vec<PendingPage>,
}

struct Record {
    id: Ref,
    geometry: u32,
}

#[derive(Clone, Copy, PartialEq)]
struct Geometry {
    bounds: PaintRect,
    space: RootSpace,
}

pub(super) struct PendingPage {
    pub index: usize,
    pub links: Option<Box<PendingLinks>>,
    pub margin: Option<yuba::DeferredForm>,
}

pub(super) struct PageInfo {
    pub id: Ref,
    pub bounds: PaintRect,
    pub space: RootSpace,
}

impl PageInfo {
    pub fn height(&self) -> f32 {
        self.bounds.height * PX_TO_PT
    }
}

impl PageIndex {
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn get(&self, index: usize) -> Option<PageInfo> {
        let record = self.records.get(index)?;
        let geometry = self.geometry[record.geometry as usize];
        Some(PageInfo {
            id: record.id,
            bounds: geometry.bounds,
            space: geometry.space,
        })
    }

    // The stream can skip pages that only have pending links, or
    // supply margins for pages whose root did not generate a box.
    pub fn take_margin(&mut self, index: usize) -> Option<(usize, yuba::DeferredForm)> {
        while self
            .pending
            .get(self.margin_cursor)
            .is_some_and(|p| p.index < index)
        {
            self.margin_cursor += 1;
        }
        let pos = self.margin_cursor;
        let entry = self.pending.get_mut(pos).filter(|p| p.index == index)?;
        self.margin_cursor += 1;
        Some((pos, entry.margin.take()?))
    }

    pub fn push(
        &mut self,
        id: Ref,
        bounds: PaintRect,
        space: RootSpace,
        links: Option<Box<PendingLinks>>,
        margin: Option<yuba::DeferredForm>,
    ) -> Result<()> {
        // Check the last two entries to share both uniform and alternating
        // left/right page layouts without a hash table or an unbounded scan.
        let layout = Geometry { bounds, space };
        let start = self.geometry.len().saturating_sub(2);
        let slot = match self.geometry[start..].iter().position(|g| *g == layout) {
            Some(i) => start + i,
            None => {
                self.geometry.push(layout);
                self.geometry.len() - 1
            }
        };
        let geometry = u32::try_from(slot)
            .map_err(|_| Error::PdfGeneration("page geometry index overflow".into()))?;
        if links.is_some() || margin.is_some() {
            self.pending.push(PendingPage {
                index: self.records.len(),
                links,
                margin,
            });
        }
        self.records.push(Record { id, geometry });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_margins_keep_original_page_numbers_and_dimensions() {
        let mut doc = yuba::Document::new(std::io::sink()).unwrap();
        let mut pages = PageIndex::default();
        for i in 0..8 {
            let margin = matches!(i, 2 | 6).then(|| doc.reserve_form().unwrap());
            let bounds = PaintRect::new(0., 0., 100., 200. + i as f32);
            pages
                .push(Ref::new(i + 1), bounds, RootSpace::Plain, None, margin)
                .unwrap();
        }
        assert_eq!(pages.pending.len(), 2);
        for (pending, expected) in pages.pending.iter().zip([2, 6]) {
            assert_eq!(pending.index, expected);
            assert!(pending.margin.is_some());
            assert_eq!(
                pages.get(pending.index).unwrap().bounds.height,
                200. + expected as f32
            );
        }
        assert!(pages.take_margin(1).is_none());
        assert_eq!(pages.take_margin(2).unwrap().0, 0);
        assert!(pages.take_margin(3).is_none());
        assert_eq!(pages.take_margin(6).unwrap().0, 1);
        assert!(pages.take_margin(9).is_none());
        assert!(pages.pending.iter().all(|p| p.margin.is_none()));
    }

    #[test]
    fn ordinary_pages_share_alternating_geometry() {
        assert_eq!(size_of::<Record>(), 2 * size_of::<Ref>());
        let mut pages = PageIndex::default();
        let left = PaintRect::new(0., 0., 300., 400.);
        let right = PaintRect::new(0., 0., 400., 300.);
        for n in 0..10_000 {
            let bounds = if n % 2 == 0 { left } else { right };
            pages
                .push(Ref::new(n + 1), bounds, RootSpace::Plain, None, None)
                .unwrap();
        }
        assert_eq!(pages.geometry.len(), 2);
        assert!(pages.pending.is_empty());
        assert_eq!(pages.get(9998).unwrap().bounds, left);
        assert_eq!(pages.get(9999).unwrap().bounds, right);
        assert_eq!(pages.get(9999).unwrap().id, Ref::new(10_000));
        assert!(pages.get(10_000).is_none());
        pages
            .push(Ref::new(10_001), right, RootSpace::Collapsed, None, None)
            .unwrap();
        assert_eq!(pages.get(10_000).unwrap().space, RootSpace::Collapsed);
        assert_eq!(pages.get(9999).unwrap().space, RootSpace::Plain);
    }
}
