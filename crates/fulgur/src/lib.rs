//! HTML/CSS to PDF conversion.
//!
//! This crate is a facade over the layout backend (currently `fulgur-blitz`)
//! and the backend-independent `fulgur-core`. Its public paths
//! (`fulgur::Engine`, `fulgur::asset::AssetBundle`, ...) are kept stable
//! while the implementation lives in those crates.
//!
//! With the `raikiri` feature the facade can also render through the Raikiri
//! backend. See [`Backend`], [`EngineExt::render_html_with`] and
//! [`EngineExt::render_streaming_with`]. For forward-only input and output,
//! use [`EngineExt::render_reader_streaming_to_with`].

mod backend;

pub use backend::{Backend, EngineExt};
pub use fulgur_blitz::*;

#[cfg(feature = "raikiri")]
pub use backend::{raikiri_renderer, raikiri_template_renderer};
#[cfg(feature = "raikiri")]
pub use fulgur_raikiri as raikiri;
