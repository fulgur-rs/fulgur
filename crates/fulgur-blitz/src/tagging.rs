//! HTML semantics shared with Raikiri and structure assembly for Blitz.

pub use fulgur_core::tagging::*;
mod native;
pub(crate) use native::NativeTags;
mod inline;
pub(crate) use inline::InlineTags;
