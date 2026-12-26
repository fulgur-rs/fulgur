//! Engine-neutral page layout summary.
//!
//! Every layout backend can report how a document was paginated: how many
//! pages it produced and the resolved page box of each page, after `@page`
//! rules (including `:first`, `:left` and `:right`) and the configuration
//! have been applied. This is deliberately a summary, not an intermediate
//! representation of the content: backends do not share one.

use crate::config::{Margin, PageSize};

/// The resolved page box of one page, in PDF points.
///
/// `size` matches the PDF media box, including landscape sizing. A viewer
/// applies any PDF rotation separately. `margin` is the resolved page margin.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct PageGeometry {
    /// The PDF media box size in points.
    pub size: PageSize,
    /// The resolved page margins.
    pub margin: Margin,
}

impl PageGeometry {
    /// A page of `size` with `margin`.
    pub fn new(size: PageSize, margin: Margin) -> Self {
        Self { size, margin }
    }

    /// The size of the area inside the margins. A side whose margins exceed
    /// the page size is zero.
    pub fn content_size(&self) -> PageSize {
        PageSize {
            width: (self.size.width - self.margin.left - self.margin.right).max(0.0),
            height: (self.size.height - self.margin.top - self.margin.bottom).max(0.0),
        }
    }
}

/// How a document was paginated: one [`PageGeometry`] per page, in order.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct PageLayout {
    /// The pages in document order.
    pub pages: Vec<PageGeometry>,
}

impl PageLayout {
    /// A layout of `pages`, in document order.
    pub fn new(pages: Vec<PageGeometry>) -> Self {
        Self { pages }
    }

    /// The number of pages.
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }
}

#[cfg(test)]
mod tests;
