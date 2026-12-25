//! Page rotation for display: the `page-orientation` descriptor of `@page`
//! (CSS Paged Media 3 §3.5).
//!
//! The page is laid out and painted upright; the descriptor only asks the
//! viewer to turn it by a quarter, which PDF expresses with the `/Rotate`
//! entry of the page dictionary (ISO 32000-2 §7.7.3.3).

use raikiri_html::PageRotation;

/// The clockwise `/Rotate` of `rotation`, or `None` when the page stays
/// upright. `rotate-left` turns the page counter-clockwise.
pub(crate) fn degrees(rotation: Option<PageRotation>) -> Option<i64> {
    match rotation? {
        PageRotation::RotateLeft => Some(270),
        PageRotation::RotateRight => Some(90),
        _ => None,
    }
}
