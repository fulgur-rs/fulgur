//! Thin adapter over Blitz APIs. All Blitz-specific code is isolated here
//! so that upstream API changes only require changes in this module.
//!
//! # Thread safety
//!
//! Blitz (as of `blitz-dom 0.2.4` / `blitz-html 0.2.0`) is thread-safe for the
//! operations fulgur uses: multiple threads may call `parse`, `resolve`, and
//! pass application concurrently on independent documents. The adapter does
//! not take any process-wide lock.
//!
//! # Stdout hygiene
//!
//! `blitz-html` prints `println!("ERROR: {error}")` in its `TreeSink::finish`
//! implementation for every non-fatal html5ever parse error (unclosed tags,
//! unexpected tokens, etc.). fulgur does *not* suppress these at the library
//! level because doing so required manipulating process-wide fd 1, which is
//! fundamentally racy in multi-threaded contexts. Callers that need clean
//! stdout (notably `fulgur-cli` when rendering to stdout with `-o -`) must
//! redirect fd 1 at their own call site where single-threaded execution is
//! guaranteed. See `docs/plans/2026-04-11-blitz-thread-safety-investigation.md`
//! for the full investigation and rationale.

use blitz_dom::CopyStyleGetters;
use blitz_dom::DocumentConfig;
use blitz_html::HtmlDocument;

// Type re-exports for adapter isolation (fulgur-x92a)
//
// `blitz_dom` 型は alias として再公開する。call site が `use crate::blitz_adapter::Node`
// と書けば、Blitz 内部での move/rename を adapter 内 1 箇所で吸収できる。
// 同じ alias を adapter 自身の public API（例: `extract_content_image_url(node: &blitz_dom::Node)`）
// が引数で受けるかは無関係——alias なので呼び出し元には透過。
pub use blitz_dom::node::{ListItemLayoutPosition, Marker};
pub use blitz_dom::{BaseDocument, Node, NodeData};
pub use blitz_traits::NodeId as BlitzNodeId;

// Blitz 0.3 replaced `usize` node ids with the versioned `blitz_traits::NodeId`
// (slot index in the low 32 bits, version in the high 32). fulgur keeps `usize`
// ids (`fulgur_core::tagging::NodeId` is shared with the Raikiri backend) and
// converts at the Blitz and Taffy API boundaries. On 64-bit targets the
// conversion is the raw `u64`. On 32-bit targets (wasm32) an id whose slot
// index and version fit is packed into 30 bits. The version grows by two each
// time Blitz reuses a slot (layout creates and drops anonymous blocks), so it
// can outgrow its bits on small documents too: such an id gets a number from a
// table instead, between `1 << 30` and the synthetic ids counting down from
// `usize::MAX / 2`.

/// Bits of the slot index and of the version in a packed 32-bit id.
const PACKED_INDEX_BITS: u32 = 22;
const PACKED_VERSION_BITS: u32 = 8;
/// First id handed out by [`IdTable`].
const TABLE_ID_BASE: u32 = 1 << 30;
/// Ids from [`IdTable`] stay below this, clear of the synthetic ids.
const TABLE_ID_END: u32 = (1 << 31) - (1 << 28);

/// Pack a raw Blitz id into 30 bits; `None` when a part does not fit.
fn pack_id(raw: u64) -> Option<u32> {
    let (index, version) = (raw as u32, (raw >> 32) as u32);
    (index < 1 << PACKED_INDEX_BITS && version < 1 << PACKED_VERSION_BITS)
        .then_some(version << PACKED_INDEX_BITS | index)
}

/// The raw Blitz id packed by [`pack_id`].
fn unpack_id(packed: u32) -> u64 {
    let index = packed & ((1 << PACKED_INDEX_BITS) - 1);
    u64::from(packed >> PACKED_INDEX_BITS) << 32 | u64::from(index)
}

/// Raw Blitz ids that [`pack_id`] cannot pack, numbered from [`TABLE_ID_BASE`].
/// A raw id keeps its number for the life of the thread, so the table only
/// grows with ids that were never seen before.
#[derive(Default)]
#[cfg_attr(target_pointer_width = "64", allow(dead_code))]
struct IdTable {
    numbers: std::collections::BTreeMap<u64, u32>,
    raw: Vec<u64>,
}

#[cfg_attr(target_pointer_width = "64", allow(dead_code))]
impl IdTable {
    fn number(&mut self, raw: u64) -> u32 {
        if let Some(&n) = self.numbers.get(&raw) {
            return n;
        }
        let n = u32::try_from(self.raw.len())
            .ok()
            .and_then(|i| TABLE_ID_BASE.checked_add(i))
            .filter(|&n| n < TABLE_ID_END)
            .expect("too many node ids for a 32-bit target");
        self.numbers.insert(raw, n);
        self.raw.push(raw);
        n
    }

    fn raw(&self, n: u32) -> u64 {
        self.raw[(n - TABLE_ID_BASE) as usize]
    }
}

thread_local! {
    #[cfg_attr(target_pointer_width = "64", allow(dead_code))]
    static ID_TABLE: std::cell::RefCell<IdTable> = Default::default();
}

/// A raw Blitz id as a 32-bit fulgur id.
#[cfg_attr(target_pointer_width = "64", allow(dead_code))]
fn narrow_id(raw: u64) -> u32 {
    pack_id(raw).unwrap_or_else(|| ID_TABLE.with(|t| t.borrow_mut().number(raw)))
}

/// The raw Blitz id of a 32-bit fulgur id from [`narrow_id`].
#[cfg_attr(target_pointer_width = "64", allow(dead_code))]
fn widen_id(id: u32) -> u64 {
    if id >= TABLE_ID_BASE {
        ID_TABLE.with(|t| t.borrow().raw(id))
    } else {
        unpack_id(id)
    }
}

/// fulgur `usize` node id → Blitz `NodeId`.
#[inline(always)]
pub fn bid(id: usize) -> BlitzNodeId {
    if cfg!(target_pointer_width = "64") {
        BlitzNodeId::from_u64(id as u64)
    } else {
        BlitzNodeId::from_u64(widen_id(id as u32))
    }
}

/// Blitz `NodeId` → fulgur `usize` node id.
#[inline(always)]
pub fn uid(id: BlitzNodeId) -> usize {
    if cfg!(target_pointer_width = "64") {
        id.as_u64() as usize
    } else {
        narrow_id(id.as_u64()) as usize
    }
}

/// fulgur `usize` node id → Taffy `NodeId` (the raw Blitz id).
#[inline(always)]
pub(crate) fn taffy_id(id: usize) -> taffy::NodeId {
    taffy::NodeId::from(bid(id).as_u64())
}

/// Taffy `NodeId` → fulgur `usize` node id.
#[inline(always)]
pub(crate) fn taffy_uid(id: taffy::NodeId) -> usize {
    uid(BlitzNodeId::from_u64(u64::from(id)))
}

/// Blitz `NodeId` list (e.g. `Node::children`) → fulgur `usize` ids.
#[inline]
pub fn uids(ids: &[BlitzNodeId]) -> Vec<usize> {
    ids.iter().map(|&id| uid(id)).collect()
}

/// `Marker` を空白追加なしの `String` に変換する。
///
/// `Marker::Char(c)` → `c.to_string()`、`Marker::String(s)` → `s.clone()`。
/// `extract_marker_lines` と `find_marker_font` で使う。
///
/// Blitz 0.3 系で variant が増えた場合は adapter 内でハンドリングを追加すれば
/// 呼び出し側 (convert/list_marker.rs) は無変更。
pub fn marker_to_string(marker: &Marker) -> String {
    match marker {
        Marker::Char(c) => c.to_string(),
        Marker::String(s) => s.clone(),
    }
}

/// `Marker` を skrifa shape 入力用テキストに変換する（**非対称な空白付与**）。
///
/// - `Marker::Char(c)` → `format!("{c} ")`（**末尾空白あり**: Blitz の
///   `build_inline_layout` が `format!("{char} ")` で生成するのと整合）
/// - `Marker::String(s)` → `s.clone()`（空白なし: 通常 `"1. "` のように
///   既に trailing space を含む形式が来る前提）
///
/// `shape_marker_with_skrifa` でのみ使用する。
pub fn marker_skrifa_text(marker: &Marker) -> String {
    match marker {
        Marker::Char(c) => format!("{c} "),
        Marker::String(s) => s.clone(),
    }
}

/// `ListItemLayoutPosition::Outside(layout)` の場合に `Some(&layout)`、
/// `Inside` の場合に `None` を返す。
///
/// `Outside` variant は `Box<parley::Layout<TextBrush>>` を持つが、call site が
/// `.lines()` で auto-deref することを前提に `&parley::Layout<TextBrush>` を返す。
///
/// Blitz 0.3 系で variant 追加・rename された場合は adapter 内で吸収する。
/// 呼び出し側 (convert/list_marker.rs / convert/list_item.rs) は本 helper 経由にすることで
/// pattern match に直接さらされない。
pub fn list_position_outside_layout(
    pos: &ListItemLayoutPosition,
) -> Option<&parley::Layout<blitz_dom::node::TextBrush>> {
    match pos {
        ListItemLayoutPosition::Outside(layout) => Some(layout.as_ref()),
        ListItemLayoutPosition::Inside => None,
    }
}

/// `ListItemLayoutPosition::Inside` であるかを返す boolean accessor。
pub fn is_list_position_inside(pos: &ListItemLayoutPosition) -> bool {
    matches!(pos, ListItemLayoutPosition::Inside)
}

/// Extract per-line height (CSS px) from a `parley::Layout`.
///
/// Returns one `f32` per line, matching `layout.lines().count()`. The
/// height is parley's absolute `LineMetrics::line_height` field — the
/// pen-advance the renderer applies when stacking the line below the
/// previous one. This matches what `convert::inline_root` already reads
/// in `crates/fulgur/src/convert/inline_root.rs:458` (which uses
/// `line.metrics()` for its own per-line render math).
///
/// Used by `multicol_layout::slice_lines_by_budget` to split an
/// inline-root paragraph across multicol columns (fulgur-6q5).
pub fn parley_line_heights(layout: &parley::Layout<blitz_dom::node::TextBrush>) -> Vec<f32> {
    layout
        .lines()
        .map(|line| line.metrics().line_height)
        .collect()
}
use blitz_traits::net::NetProvider;
use blitz_traits::net::Url;
use blitz_traits::shell::{ColorScheme, Viewport};
use parley::FontContext;
use std::path::Path;
use std::sync::Arc;

/// Re-exports of the Blitz network trait surface used by [`crate::net`].
///
/// All `blitz_traits::net::*` and `blitz_dom::net::*` references in fulgur
/// flow through this module so that upstream Blitz API churn (e.g. the
/// `NetProvider<Resource>` generic removal in blitz-dom 0.3) is contained
/// to `blitz_adapter.rs` — the same isolation rule documented in the file
/// header. `crate::net::FulgurNetProvider`'s `impl NetProvider` block still
/// has to be touched when the trait shape changes, but downstream call sites
/// and tests no longer name the upstream crates directly.
pub mod net {
    pub use blitz_traits::net::{Bytes, NetHandler, NetProvider, Request, Url};
}

/// Parse HTML and return a fully resolved document (styles + layout computed).
///
/// We pass the content width as the viewport width so Taffy wraps text
/// at the right column. The viewport height is forwarded to stylo so that
/// `vh` units and viewport-height media queries resolve consistently with
/// `Engine::render_html`'s `parse_html_with_local_resources` path; this
/// helper used to drop the height into a 10000px placeholder, which broke
/// `100vh`-anchored fixtures.
///
/// **Layout parity with `Engine::render_html`**: in addition to stylo + Taffy
/// resolution this also runs [`relayout_position_fixed`], so unit tests
/// that build documents through this helper observe the same fixed-position
/// sizing the renderer produces. Pass the same viewport dimensions the
/// renderer would use (`Config::content_width` / `Config::content_height`
/// in CSS px) for an exact match.
pub fn parse_and_layout(
    html: &str,
    viewport_width: crate::units::Px,
    viewport_height: crate::units::Px,
    font_data: &[Arc<Vec<u8>>],
    system_fonts: bool,
) -> HtmlDocument {
    let mut doc = parse_inner(
        html,
        viewport_width.to_f32(),
        viewport_height.to_f32() as u32,
        font_data,
        system_fonts,
        None,
        None,
    );
    resolve(&mut doc);
    relayout_position_fixed(&mut doc, viewport_width.to_f32(), viewport_height.to_f32());
    doc
}

/// Context available to each DOM pass.
pub struct PassContext<'a> {
    pub font_data: &'a [Arc<Vec<u8>>],
}

/// A single transformation step applied to the parsed DOM before layout resolution.
pub trait DomPass {
    fn apply(&self, doc: &mut HtmlDocument, ctx: &PassContext<'_>);
}

/// Parse HTML into a document without resolving styles or layout.
///
/// Uses Blitz's built-in `DummyNetProvider`, so `<link rel="stylesheet">`
/// and `@import` are silently ignored. For real-world rendering call
/// [`parse_html_with_local_resources`] instead, which wires fulgur's
/// own [`crate::net::FulgurNetProvider`] into Blitz.
pub fn parse(html: &str, viewport_width: f32, font_data: &[Arc<Vec<u8>>]) -> HtmlDocument {
    parse_inner(html, viewport_width, 10000, font_data, true, None, None)
}

/// Parse HTML and load any `<link rel="stylesheet">` / `@import` files
/// found inside the configured `base_path`.
///
/// Returns the parsed document plus a [`crate::gcpm::GcpmContext`]
/// containing every GCPM construct extracted from the loaded
/// stylesheets. The caller is expected to merge that context into its
/// own engine-level context (typically the one derived from `--css`).
///
/// This is the **only** entry point engine code should use for
/// production rendering: it owns construction of
/// [`crate::net::FulgurNetProvider`], the trait-object cast,
/// `base_path → file://` URL derivation, and resource draining,
/// keeping the Blitz API surface fully encapsulated in
/// `blitz_adapter.rs` (CLAUDE.md adapter-isolation rule).
///
/// Canonicalise `path` and return its `file://` directory URL.
///
/// Returns `None` on WASM (no filesystem) or when canonicalisation fails.
/// Used both by [`parse_html_with_local_resources`] (Blitz base URL) and
/// by `EngineBuilder::build` (`AssetBundle::set_base_url`) so the two paths
/// agree on the directory URL byte-for-byte.
pub fn canonical_directory_url(path: &Path) -> Option<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        path.canonicalize()
            .ok()
            .and_then(|p| Url::from_directory_path(&p).ok())
            .map(|u| u.to_string())
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        None
    }
}

/// Return type of [`parse_html_with_local_resources_with_link_nodes`]: the
/// parsed document, the merged flat GCPM context, the column-CSS
/// side-table texts, and (fulgur-smlr) the per-top-level-`<link>`
/// node-id-tagged GCPM contexts. A named alias avoids
/// `clippy::type_complexity` on the bare 4-tuple; see that function's own
/// doc comment for what each part means and its "Known limitation"
/// sections for caveats specific to media-restricted `<link>`s.
///
/// This is `pub(crate)`, not `pub`, on purpose: the 4th element is an
/// implementation detail this crate's own document-order GCPM fold needs
/// (see `document_ordered_gcpm_mappings`), not part of the stable public
/// contract. [`parse_html_with_local_resources`] is the public entry point
/// and keeps the original 3-tuple shape (codex review, PR #768, discussion
/// r4039213862 — a downstream caller destructuring that documented 3-tuple
/// would otherwise silently fail to compile against a 4-tuple with no
/// deprecation period).
pub(crate) type ParsedWithLocalResources = (
    HtmlDocument,
    crate::gcpm::GcpmContext,
    Vec<(usize, String)>,
    Vec<(usize, crate::gcpm::GcpmContext)>,
);

/// Public, stable-shape entry point: parse `html` and return the document,
/// merged flat GCPM context, and column-CSS side-table texts — the
/// original 3-tuple contract predating fulgur-smlr. Thin wrapper over
/// [`parse_html_with_local_resources_with_link_nodes`] that drops the 4th,
/// crate-internal element (see that function's doc comment for what it
/// carries and why it isn't part of this public signature).
pub fn parse_html_with_local_resources(
    html: &str,
    viewport_width: f32,
    viewport_height_px: u32,
    font_data: &[Arc<Vec<u8>>],
    system_fonts: bool,
    base_path: Option<&Path>,
) -> (HtmlDocument, crate::gcpm::GcpmContext, Vec<(usize, String)>) {
    let (doc, gcpm, column_css_texts, _link_gcpm_by_node) =
        parse_html_with_local_resources_with_link_nodes(
            html,
            viewport_width,
            viewport_height_px,
            font_data,
            system_fonts,
            base_path,
        );
    (doc, gcpm, column_css_texts)
}

/// # Known limitation (tracked as beads fulgur-owa)
///
/// Each `<link rel=stylesheet media=X>` that is rewritten to
/// `<style>@import url(Y) X;</style>` triggers two fetches of `Y`
/// through [`crate::net::FulgurNetProvider`]: once during the initial
/// HTML parse (discarded at the resource level here) and once when the
/// synthetic `<style>` is processed. The second fetch pushes a fresh
/// [`crate::gcpm::GcpmContext`] into the provider's buffer, but the
/// first fetch's context is still there because this function cannot
/// currently tell them apart. As a result, `@page` margin boxes,
/// running elements, and counters declared in media-restricted
/// stylesheets get registered twice. Fixing this requires
/// URL-tagged GCPM drain semantics in `FulgurNetProvider`; see
/// `bd show fulgur-owa`.
///
/// The node-id-tagged `link_gcpm_by_node` (4th return value, fulgur-smlr)
/// is affected by the same double-fetch, but not doubled: node ids are
/// assigned by matching the provider's top-level fetches against the
/// `<link rel=stylesheet>` elements *before* the media rewrite, and the
/// fetches made after the rewrite are discarded for that purpose, so the
/// second, correctly media-scoped fetch never produces its own entry. A media-restricted
/// `<link>`'s single `link_gcpm_by_node` entry therefore ends up keyed by
/// the original `<link>`'s node id, carrying content extracted while
/// ignoring `media` (same content the flat path above carries
/// unconditionally today).
pub(crate) fn parse_html_with_local_resources_with_link_nodes(
    html: &str,
    viewport_width: f32,
    viewport_height_px: u32,
    font_data: &[Arc<Vec<u8>>],
    system_fonts: bool,
    base_path: Option<&Path>,
) -> ParsedWithLocalResources {
    use std::collections::HashMap;
    use std::collections::HashSet;

    let net_provider = Arc::new(crate::net::FulgurNetProvider::new(
        base_path.map(|p| p.to_path_buf()),
    ));
    let provider: Arc<dyn NetProvider> = net_provider.clone();
    let base_url = base_path.and_then(canonical_directory_url);

    let mut doc = parse_inner(
        html,
        viewport_width,
        viewport_height_px,
        font_data,
        system_fonts,
        Some(provider),
        base_url.clone(),
    );

    // Identify <link rel=stylesheet media=X> nodes *before* mutating so
    // their attributes are stable.
    let rewrites = collect_link_media_rewrites(&doc);
    let rewrite_node_ids: HashSet<usize> = rewrites.iter().map(|r| r.link_node_id).collect();

    // First load: since blitz-dom 0.3 the fetch handlers post their results
    // to the document's channel; apply them all. Stylesheets of `<link>`s we
    // are about to rewrite are loaded too, but removing those `<link>`
    // nodes below unloads them again (Blitz drops a removed element's
    // stylesheet), so only the correctly media-scoped `@import`
    // replacement stays in effect.
    doc.handle_messages();

    // Pair each top-level fetch with the `<link rel=stylesheet>` that
    // issued it. Blitz issues `<link>` fetches in document order while
    // parsing, so per URL the n-th fetch belongs to the n-th `<link>`.
    let link_fetches: Vec<(usize, crate::net::TopLevelFetch)> = match_link_fetches(
        &doc,
        base_url.as_deref(),
        net_provider.drain_top_level_fetches(),
    );

    // Apply the DOM rewrite. Mutator's `drop` synchronously triggers
    // `process_style_element` for each new <style>, which parses the
    // @import, calls StylesheetLoader → NetProvider::fetch with
    // `MediaList` properly propagated.
    //
    // `link_rewrite_map` pairs each rewritten `<link>`'s original node id
    // with its freshly created replacement `<style>` node's id — needed
    // below to remap `link_gcpm_by_node`'s keys (see the "Node id reuse
    // hazard" doc comment on `apply_link_media_rewrites`).
    let link_rewrite_map = apply_link_media_rewrites(&mut doc, &rewrites);

    // Second load: the correctly-fetched stylesheets. Their top-level
    // fetch records belong to synthetic `<style>@import` nodes, not to a
    // `<link>`, so they are dropped (same as before the 0.3 port, where
    // only a `<link>`'s own fetch was ever node-tagged).
    doc.handle_messages();
    let _ = net_provider.drain_top_level_fetches();

    // Fold the per-stylesheet GCPM contexts into one. The caller still
    // has to merge this with its own AssetBundle-derived context.
    let mut gcpm = crate::gcpm::GcpmContext::default();
    for ctx in net_provider.drain_gcpm_contexts() {
        gcpm.extend_from(ctx);
    }

    // fulgur-smlr: unlike `gcpm_contexts` above and `column_css_texts`
    // below, a media-rewritten `<link>`'s double fetch does NOT produce a
    // duplicate here — see this function's doc comment for why (only the
    // wrong-media, original-`<link>`-node-id entry ever exists) — so no
    // `rewrite_node_ids` filter is applied.
    //
    // Node id remap (fulgur-smlr Part 0): `gcpm_by_link_node`'s keys were
    // captured at fetch time, *before* `apply_link_media_rewrites` ran.
    // `doc`'s node arena is a `slab::Slab`, so a media-rewritten `<link>`'s
    // freed id can be immediately reused for an unrelated `<link>`'s
    // replacement `<style>` node when 2+ media-restricted `<link>`s exist
    // in one document — a pre-rewrite key can therefore identify the
    // *wrong* node (or no live node at all) once `doc` is mutated. Remap
    // every entry whose key is a rewritten `<link>`'s original node id to
    // that rewrite's replacement `<style>` node id instead, so downstream
    // consumers walking the post-rewrite `doc` (Part 1/2 of this plan)
    // always resolve a live node. A non-rewritten `<link>`'s key is never
    // present in `link_rewrite_map` and passes through unchanged.
    let rewrite_id_map: HashMap<usize, usize> = link_rewrite_map.into_iter().collect();
    let link_gcpm_by_node: Vec<(usize, crate::gcpm::GcpmContext)> = link_fetches
        .iter()
        .map(|(node_id, f)| {
            let remapped_id = rewrite_id_map.get(node_id).copied().unwrap_or(*node_id);
            (remapped_id, f.gcpm.clone())
        })
        .collect();

    // fulgur-s5ro: a media-rewritten `<link>`'s original (wrong-media)
    // fetch is excluded via `rewrite_node_ids`; `extract_column_style_table`'s
    // DOM walk finds the replacement `<style>@import>` instead.
    let column_css_texts: Vec<(usize, String)> = link_fetches
        .into_iter()
        .filter(|(node_id, _)| !rewrite_node_ids.contains(node_id))
        .filter_map(|(node_id, f)| f.css_text.map(|t| (node_id, t)))
        .collect();
    (doc, gcpm, column_css_texts, link_gcpm_by_node)
}

/// The single primitive that actually constructs an `HtmlDocument`.
/// All other `parse*` functions in this module funnel through here.
fn parse_inner(
    html: &str,
    viewport_width: f32,
    viewport_height_px: u32,
    font_data: &[Arc<Vec<u8>>],
    system_fonts: bool,
    net_provider: Option<Arc<dyn NetProvider>>,
    base_url: Option<String>,
) -> HtmlDocument {
    // The page area is rarely a whole number of CSS px (A4 with 18mm margins
    // is 657.6px wide); Chromium lays it out at its exact width.
    let mut viewport = Viewport::new(0, 0, 1.0, ColorScheme::Light);
    viewport.set_logical_size(viewport_width, viewport_height_px as f32);

    let font_ctx = if font_data.is_empty() && system_fonts {
        // No bundled fonts and system fonts allowed: Blitz's own default
        // FontContext (system fonts and its list-marker bullet font), plus
        // the metric-compatible aliases (Arial → Liberation Sans, …).
        let mut ctx = FontContext {
            source_cache: parley::fontique::SourceCache::new_shared(),
            collection: parley::fontique::Collection::new(parley::fontique::CollectionOptions {
                shared: false,
                system_fonts: true,
            }),
        };
        ctx.collection.register_fonts(
            parley::fontique::Blob::new(Arc::new(blitz_dom::BULLET_FONT) as _),
            None,
        );
        #[cfg(not(target_arch = "wasm32"))]
        crate::font_aliases::register_metric_aliases(&mut ctx.collection);
        Some(ctx)
    } else {
        let collection = parley::fontique::Collection::new(parley::fontique::CollectionOptions {
            system_fonts,
            ..Default::default()
        });
        let mut ctx = FontContext {
            collection,
            source_cache: parley::fontique::SourceCache::new(Default::default()),
        };
        for data in font_data {
            let blob: parley::fontique::Blob<u8> = (**data).clone().into();
            ctx.collection.register_fonts(blob, None);
        }
        #[cfg(not(target_arch = "wasm32"))]
        crate::font_aliases::register_metric_aliases(&mut ctx.collection);
        Some(ctx)
    };

    let config = DocumentConfig {
        viewport: Some(viewport),
        font_ctx,
        base_url: Some(base_url.unwrap_or_else(|| "file:///".to_string())),
        net_provider,
        ..DocumentConfig::default()
    };

    HtmlDocument::from_html(html, config)
}

/// Apply a sequence of DOM passes to a parsed document.
pub fn apply_passes(doc: &mut HtmlDocument, passes: &[Box<dyn DomPass>], ctx: &PassContext<'_>) {
    for pass in passes {
        pass.apply(doc, ctx);
    }
}

/// Apply a single `DomPass` to a document.
///
/// Thin adapter that lets callers invoke a typed pass directly while still
/// going through `blitz_adapter`, preserving the module's role as the single
/// Blitz API surface (see `CLAUDE.md`: "Adapter isolation: Blitz API surface
/// is contained in `blitz_adapter.rs`"). Callers can retain access to
/// pass-specific accessors (for example `RunningElementPass::into_running_store`)
/// by borrowing the pass here rather than consuming it via `apply_passes`.
pub fn apply_single_pass<P: DomPass + ?Sized>(
    pass: &P,
    doc: &mut HtmlDocument,
    ctx: &PassContext<'_>,
) {
    pass.apply(doc, ctx);
}

/// Resolve styles (Stylo) and compute layout (Taffy).
pub fn resolve(doc: &mut HtmlDocument) {
    sanitize_inline_svgs(doc);
    doc.resolve(0.0);
}

/// Keep Blitz's inline `<svg>` parse from reading local files.
///
/// During layout construction Blitz serializes each `<svg>` subtree with
/// `outer_html()` and parses it with usvg's default options, whose image
/// resolver reads any `href` it cannot decode as a `data:` URL from the
/// filesystem, relative to the current working directory. That bypasses the
/// `AssetBundle` and the base directory confinement, and reads files even
/// when no base directory is configured. Blitz offers no hook to replace
/// those options, so this checks the exact source Blitz will produce and
/// cleans the DOM until that source is safe:
///
/// 1. Remove the offending `href` attributes on `image` / `feImage`.
/// 2. Escape `<` and `&` in text nodes. `outer_html()` writes text verbatim,
///    so text such as `&lt;image href=...&gt;` would otherwise reappear as
///    markup in the serialized SVG.
/// 3. If the source is still unsafe, drop the subtree's children.
///
/// Runs on every [`resolve`] call so subtrees inserted by DOM passes are
/// covered too. Each step only runs when the source is unsafe, so a clean
/// document is left untouched and repeated calls never re-escape text.
fn sanitize_inline_svgs(doc: &mut HtmlDocument) {
    let is_svg = |node: &blitz_dom::Node| {
        node.element_data()
            .is_some_and(|elem| (&elem.name.local) == "svg")
    };
    // Blitz parses only the outermost `<svg>`: construction stops there, so
    // a nested one is never parsed on its own and is covered by its root.
    let svg_ids: Vec<usize> = doc
        .tree()
        .iter()
        .filter(|(_, node)| is_svg(node))
        .filter(|(_, node)| {
            let mut ancestor = node.parent.and_then(|id| doc.get_node(id));
            while let Some(node) = ancestor {
                if is_svg(node) {
                    return false;
                }
                ancestor = node.parent.and_then(|id| doc.get_node(id));
            }
            true
        })
        .map(|(node_id, _)| uid(node_id))
        .collect();
    for svg_id in svg_ids {
        sanitize_inline_svg(doc, svg_id);
    }
}

fn sanitize_inline_svg(doc: &mut HtmlDocument, svg_id: usize) {
    let Some(scan) = crate::svg::scan_image_refs(&inline_svg_source(doc, svg_id)) else {
        return;
    };
    if scan.unsafe_attrs.is_empty() {
        return;
    }

    let mut subtree = Vec::new();
    let mut stack = vec![svg_id];
    while let Some(node_id) = stack.pop() {
        if let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) {
            subtree.push(node_id);
            stack.extend(node.children.iter().rev().map(|&c| uid(c)));
        }
    }

    let mut attrs_to_clear = Vec::new();
    let mut texts_to_escape = Vec::new();
    for &node_id in &subtree {
        let node = doc
            .get_node(crate::blitz_adapter::bid(node_id))
            .expect("collected above");
        if let Some(elem) = node.element_data() {
            let element = &*elem.name.local;
            if matches!(element, "image" | "feImage") {
                for attr in elem.attrs() {
                    if (&attr.name.local) == "href" && !crate::svg::is_data_url_href(&attr.value) {
                        attrs_to_clear.push((node_id, attr.name.clone()));
                    }
                }
            }
        } else if let Some(text) = node.text_data() {
            if text.content.contains(['<', '&']) {
                let escaped = text.content.replace('&', "&amp;").replace('<', "&lt;");
                texts_to_escape.push((node_id, escaped));
            }
        }
    }
    {
        let mut mutator = doc.mutate();
        for (node_id, name) in attrs_to_clear {
            mutator.clear_attribute(crate::blitz_adapter::bid(node_id), name);
        }
        for (node_id, escaped) in texts_to_escape {
            mutator.set_node_text(crate::blitz_adapter::bid(node_id), &escaped);
        }
    }

    drop_inline_svg_content_if_unsafe(doc, svg_id);
}

/// Last resort for [`sanitize_inline_svg`]: drop the children of `svg_id`
/// when its serialized source still references local files.
fn drop_inline_svg_content_if_unsafe(doc: &mut HtmlDocument, svg_id: usize) {
    let still_unsafe = crate::svg::scan_image_refs(&inline_svg_source(doc, svg_id))
        .is_some_and(|scan| !scan.unsafe_attrs.is_empty());
    if still_unsafe {
        log::warn!("dropping inline <svg> content that references local files");
        doc.mutate()
            .remove_and_drop_all_children(crate::blitz_adapter::bid(svg_id));
    }
}

/// The source Blitz hands to usvg for an inline `<svg>` element, mirroring
/// `blitz-dom` 0.2.4 `layout/construct.rs` (including its `xmlns` fix-up).
/// The exact source blitz-dom 0.3 hands to usvg for an inline `<svg>`
/// (`Node::svg_source`: namespaces declared, text escaped, `currentColor`
/// resolved), so the scan below sees what usvg will see.
fn inline_svg_source(doc: &HtmlDocument, svg_id: usize) -> String {
    doc.get_node(crate::blitz_adapter::bid(svg_id))
        .map(|node| node.svg_source())
        .unwrap_or_default()
}

/// Update the document's viewport size (in CSS px) and mark Stylo's stylist
/// dirty so the next `resolve()` re-cascades viewport-relative units (`vh`,
/// `vw`, `vmin`, `vmax`, `vi`, `vb`, etc.) against the new dimensions.
///
/// fulgur calls this after extracting `@page` size / margin overrides from
/// inline `<style>` blocks, but before the first `resolve()` pass. Without
/// this, Stylo binds `100vh` to the *initial* viewport height passed at parse
/// time (the full page height in CSS px), so a `height: 100vh` element
/// resolves to the page area instead of the @page-resolved content area —
/// the bottom margin gets ignored. See `engine.rs` and beads `fulgur-lv0a`.
///
/// `set_viewport()` updates the Stylo `Device` via `make_device()` and marks
/// stylesheets dirty (see blitz-dom 0.2.4 `document.rs:1002-1011`); the
/// downstream `resolve()` then re-runs the cascade with the corrected screen
/// size.
pub fn set_viewport_size_px(doc: &mut HtmlDocument, width_px: f32, height_px: f32) {
    let mut new_viewport = doc.viewport().clone();
    new_viewport.set_logical_size(width_px, height_px);
    doc.set_viewport(new_viewport);
}

/// Make the location of every out-of-flow box relative to its layout parent.
///
/// Blitz lays a `position: absolute` / `fixed` box out against its
/// containing block (the nearest positioned ancestor, or the initial
/// containing block) and stores its location relative to that box, which can
/// be several levels above the box's parent. fulgur positions a box by adding
/// its location to its parent's position, as with Blitz 0.2's Taffy, where
/// absolutely positioned boxes were placed relative to their parent. Without
/// this rebase an absolute box inside a table cell or a static `<div>`, with
/// no positioned ancestor, lands far from its real position: off the page,
/// widening the measured content, or on no fragment at all.
///
/// Run after every layout pass and before the fragmenter reads the layout.
pub fn rebase_out_of_flow_locations(doc: &mut HtmlDocument) {
    // Positions relative to the root, following the containing-block chain
    // as Blitz does (`BaseDocument::physical_unrounded_geometry`).
    fn origin(doc: &blitz_dom::BaseDocument, id: blitz_dom::NodeId, rounded: bool) -> (f32, f32) {
        let (mut x, mut y) = (0.0_f32, 0.0_f32);
        let mut current = Some(id);
        let mut steps = 0;
        while let Some(id) = current {
            let Some(node) = doc.get_node(id) else { break };
            let layout = if rounded {
                node.final_layout_or_zero()
            } else {
                node.unrounded_layout_or_zero()
            };
            x += layout.location.x;
            y += layout.location.y;
            current = node.containing_block();
            steps += 1;
            if steps > crate::MAX_DOM_DEPTH {
                break;
            }
        }
        (x, y)
    }

    /// A box and its parent-relative location, rounded and unrounded.
    type Move = (blitz_dom::NodeId, (f32, f32), (f32, f32));
    let moves: Vec<Move> = doc
        .tree()
        .iter()
        .filter_map(|(_, node)| {
            let cb = node.oof_containing_block.get()?;
            let parent = node.layout_parent.get()?;
            if cb == parent || node.try_layout_data().is_none() {
                return None;
            }
            let rel = |rounded| {
                let own = origin(doc, node.id, rounded);
                let base = origin(doc, parent, rounded);
                (own.0 - base.0, own.1 - base.1)
            };
            Some((node.id, rel(true), rel(false)))
        })
        .collect();
    for (id, rounded, unrounded) in moves {
        if let Some(node) = doc.get_node_mut(id) {
            let data = node.layout_data_mut();
            data.final_layout.location = taffy::Point {
                x: rounded.0,
                y: rounded.1,
            };
            data.unrounded_layout.location = taffy::Point {
                x: unrounded.0,
                y: unrounded.1,
            };
        }
    }
}

/// Re-run Taffy layout on every `position: fixed` subtree using the page area
/// as available space. CSS 2.1 §10.1.5 specifies the initial containing block
/// (viewport) as the CB for `position: fixed`, but `stylo_taffy::convert`
/// flattens `Position::Fixed` to `Position::Absolute` (see crate
/// `stylo_taffy/src/convert.rs:215`), so the main `doc.resolve(0.0)` pass
/// lays each fixed element out against its nearest positioned ancestor
/// instead. The result is a fixed element shrink-to-fit-clipped to the
/// ancestor's narrow box, which surfaces as wrap differences in
/// `css/css-page/fixedpos-*` reftests.
///
/// This second pass walks the DOM, collects every `position: fixed` node id,
/// and calls `taffy::compute_root_layout` on each subtree as if it were a
/// document root, with `available_space` set to the page area in CSS px.
/// Taffy's caching keys on `(node_id, inputs)`, so the new inputs (different
/// available space than the first pass used) bypass the cache and overwrite
/// `unrounded_layout`. We then `round_layout` to populate `final_layout`.
///
/// The position math (which page bottom, which CB origin) is still resolved
/// by `convert::positioned::build_absolute_*_children` against the
/// viewport-anchored CB, so this pass only needs to fix the *size*.
///
/// Page-repetition of fixed content (Chrome's "should repeat on every page"
/// behavior in WPT fixedpos-* tests) is intentionally **not** done here —
/// the slice path replicates `is_fixed` children at their viewport-relative
/// coordinates on every page.
pub fn relayout_position_fixed(doc: &mut HtmlDocument, viewport_w_px: f32, viewport_h_px: f32) {
    use ::style::properties::longhands::position::computed_value::T as Pos;
    use ::style::values::computed::Length;
    use ::style::values::generics::length::GenericSize;
    use ::style::values::generics::position::GenericInset;
    use std::ops::DerefMut;

    let mut fixed_ids: Vec<usize> = Vec::new();
    let root_id = doc.root_element().id;
    collect_position_fixed_ids(doc, crate::blitz_adapter::uid(root_id), &mut fixed_ids, 0);
    if fixed_ids.is_empty() {
        return;
    }

    // fulgur-6wap: pre-compute per-element CSS 2.1 §10.3.7 shrink-to-fit
    // metadata. A `position: fixed` element with `width: auto` and
    // exactly one of `left`/`right` set must shrink-to-fit on the inline
    // axis; passing `Definite(viewport_w_px)` would make Taffy fill the
    // viewport, and `resolve_viewport_cb_location` would then anchor
    // `right: 0` at x=0 (WPT fixedpos-009-print, pencil at left edge).
    //
    // §10.3.7's used width formula is:
    //   width = min(max(min_content, available_w), max_content)
    // where `available_w = cb_w - inset_start_or_end`. We approximate by
    // measuring max-content with a probe pass (`AvailableSpace::MaxContent`)
    // and clamping at `available_w`. Pure `MaxContent` is *not* a valid
    // substitute on its own — Taffy's `AvailableSpace::MaxContent` means
    // "indefinite, no soft line wrapping", so wrappable text would lay
    // out on a single unwrapped line and overflow the viewport.
    //
    // The block axis stays `Definite(viewport_h_px)`: Taffy's
    // block-layout algorithm already gives content-height for `auto`
    // height roots even with definite available space (verified by
    // WPT fixedpos-001/002/008 PASSing with this input).
    enum InlineMode {
        FillViewport,
        ShrinkToFit { available_w: f32 },
    }
    let mut inline_modes: Vec<InlineMode> = Vec::with_capacity(fixed_ids.len());
    for &id in &fixed_ids {
        let mode = doc
            .get_node(crate::blitz_adapter::bid(id))
            .and_then(|n| n.primary_styles())
            .and_then(|s| {
                let pos = s.get_position();
                let width_is_auto = matches!(pos.width, GenericSize::Auto);
                let left = match &pos.left {
                    GenericInset::LengthPercentage(lp) => {
                        Some(lp.resolve(Length::new(viewport_w_px)).px())
                    }
                    _ => None,
                };
                let right = match &pos.right {
                    GenericInset::LengthPercentage(lp) => {
                        Some(lp.resolve(Length::new(viewport_w_px)).px())
                    }
                    _ => None,
                };
                let needs_shrink = width_is_auto && (left.is_some() ^ right.is_some());
                if !needs_shrink {
                    return None;
                }
                let inset = left.or(right).unwrap_or(0.0);
                Some(InlineMode::ShrinkToFit {
                    available_w: (viewport_w_px - inset).max(0.0),
                })
            })
            .unwrap_or(InlineMode::FillViewport);
        inline_modes.push(mode);
    }

    let mut pass = blitz_dom::LayoutPassState::new(doc.deref_mut());
    let base = &mut pass;
    for (id, mode) in fixed_ids.into_iter().zip(inline_modes) {
        let nid = taffy_id(id);
        let width_avail = match mode {
            InlineMode::FillViewport => taffy::AvailableSpace::Definite(viewport_w_px),
            InlineMode::ShrinkToFit { available_w } => {
                // Probe pass: measure max-content width. Taffy caches on
                // (node_id, inputs); the MaxContent inputs differ from
                // the final pass below so both run.
                let probe = taffy::Size {
                    width: taffy::AvailableSpace::MaxContent,
                    height: taffy::AvailableSpace::Definite(viewport_h_px),
                };
                taffy::compute_root_layout(base, nid, probe);
                let max_content_w = base
                    .get_node(crate::blitz_adapter::bid(id))
                    .map(|n| n.final_layout_or_zero().size.width)
                    .unwrap_or(available_w);
                // §10.3.7: clamp max-content to the available width so
                // wrappable content wraps at the viewport edge instead
                // of overflowing on a single line.
                taffy::AvailableSpace::Definite(max_content_w.min(available_w))
            }
        };
        let avail = taffy::Size {
            width: width_avail,
            height: taffy::AvailableSpace::Definite(viewport_h_px),
        };
        taffy::compute_root_layout(base, nid, avail);
        taffy::round_layout(base, nid);
    }

    fn collect_position_fixed_ids(
        doc: &HtmlDocument,
        node_id: usize,
        out: &mut Vec<usize>,
        depth: usize,
    ) {
        if depth >= crate::MAX_DOM_DEPTH {
            return;
        }
        let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) else {
            return;
        };
        let is_fixed = node
            .primary_styles()
            .is_some_and(|s| matches!(s.get_box().slow_clone_position(), Pos::Fixed));
        if is_fixed {
            out.push(node_id);
        }
        // Use raw children, not layout_children — layout_children may already
        // be invalidated by the time the second-pass relayout runs, and we
        // want every styled fixed element regardless of whether the first
        // pass touched it. `::before` / `::after` pseudo-elements live in
        // `node.before` / `node.after`, *not* in `node.children`, so we
        // must visit them explicitly or a `::before { position: fixed; ... }`
        // would keep the stale first-pass layout.
        if let Some(before_id) = node.before() {
            collect_position_fixed_ids(doc, crate::blitz_adapter::uid(before_id), out, depth + 1);
        }
        let children = node.children.clone();
        for child_id in children {
            collect_position_fixed_ids(doc, crate::blitz_adapter::uid(child_id), out, depth + 1);
        }
        if let Some(after_id) = node.after() {
            collect_position_fixed_ids(doc, crate::blitz_adapter::uid(after_id), out, depth + 1);
        }
    }
}

/// Walk the DOM for inline `<style>` elements and fold every stylesheet's
/// GCPM context into one. This is the inline-HTML counterpart of the
/// link-loaded context returned by [`parse_html_with_local_resources`].
///
/// Inline `<style>` blocks are normally consumed by stylo for regular
/// CSS, but fulgur's [`crate::gcpm::parser::parse_gcpm`] is only wired to
/// stylesheets fetched via the `NetProvider` path (`<link rel="stylesheet">`
/// / `@import`). Without this helper, `@page`, margin-box, running-element,
/// and counter rules placed directly in an inline `<style>` are lost
/// (fulgur-mq5).
///
/// Synthetic `<style>` elements injected by [`apply_link_media_rewrites`]
/// contain `@import url(...) media;` only, so `parse_gcpm` returns an empty
/// context for them — harmless and intentionally not filtered.
pub fn extract_gcpm_from_inline_styles(doc: &HtmlDocument) -> crate::gcpm::GcpmContext {
    let mut out = crate::gcpm::GcpmContext::default();
    let root = doc.root_element();
    walk_for_inline_styles(doc, crate::blitz_adapter::uid(root.id), &mut out, 0);
    out
}

fn walk_for_inline_styles(
    doc: &HtmlDocument,
    node_id: usize,
    out: &mut crate::gcpm::GcpmContext,
    depth: usize,
) {
    if depth >= MAX_DOM_DEPTH {
        return;
    }
    let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) else {
        return;
    };
    if let Some(el) = node.element_data()
        && (&el.name.local) == "style"
    {
        let mut css = String::new();
        for &child_id in &node.children {
            if let Some(child) = doc.get_node(child_id)
                && let blitz_dom::node::NodeData::Text(t) = &child.data
            {
                css.push_str(&t.content);
            }
        }
        if !css.is_empty() {
            let ctx = crate::gcpm::parser::parse_gcpm(&css);
            out.extend_from(ctx);
        }
        // `<style>` element children are text nodes only — no need to
        // recurse into them.
        return;
    }
    for &child_id in &node.children {
        walk_for_inline_styles(doc, crate::blitz_adapter::uid(child_id), out, depth + 1);
    }
}

/// Like [`extract_gcpm_from_inline_styles`], but keyed by the `<style>`
/// element's node id instead of flattened into one context — feeds the
/// document-order GCPM cascade fold ([`document_ordered_gcpm_mappings`],
/// fulgur-smlr Part A).
///
/// `base_path` is threaded through to [`parse_gcpm_with_style_imports`] so a
/// `<style>` tag's own top-level `@import` targets get resolved too — see
/// that function's doc comment for why a plain `parse_gcpm` call on the
/// `<style>` tag's literal text alone is not enough.
fn collect_inline_gcpm_by_node(
    doc: &HtmlDocument,
    base_path: Option<&Path>,
) -> std::collections::BTreeMap<usize, crate::gcpm::GcpmContext> {
    let mut out = std::collections::BTreeMap::new();
    let root = doc.root_element();
    walk_for_inline_styles_by_node(
        doc,
        crate::blitz_adapter::uid(root.id),
        &mut out,
        0,
        base_path,
    );
    out
}

fn walk_for_inline_styles_by_node(
    doc: &HtmlDocument,
    node_id: usize,
    out: &mut std::collections::BTreeMap<usize, crate::gcpm::GcpmContext>,
    depth: usize,
    base_path: Option<&Path>,
) {
    if depth >= MAX_DOM_DEPTH {
        return;
    }
    let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) else {
        return;
    };
    if let Some(el) = node.element_data()
        && (&el.name.local) == "style"
    {
        let mut css = String::new();
        for &child_id in &node.children {
            if let Some(child) = doc.get_node(child_id)
                && let blitz_dom::node::NodeData::Text(t) = &child.data
            {
                css.push_str(&t.content);
            }
        }
        if !css.is_empty() {
            out.insert(node_id, parse_gcpm_with_style_imports(&css, base_path));
        }
        return;
    }
    for &child_id in &node.children {
        walk_for_inline_styles_by_node(
            doc,
            crate::blitz_adapter::uid(child_id),
            out,
            depth + 1,
            base_path,
        );
    }
}

/// Cheap presence check: does any `<style>` element in `doc` declare a
/// top-level `@import`? Pure text scanning via
/// [`crate::gcpm::parser::extract_top_level_import_hrefs`] — no filesystem
/// access, so this is safe to call regardless of whether a `base_path` is
/// configured (unlike [`parse_gcpm_with_style_imports`], which needs one to
/// actually resolve a target).
///
/// Used by `Engine::render`'s gate around `document_ordered_gcpm_mappings`
/// (fulgur-smlr code review, discussion r4039213856): that gate used to
/// skip the whole document-order recompute whenever a bare, import-blind
/// `parse_gcpm` on `combined_css` found no direct `position: running()`
/// rule. But a `<style>` block's own `@import` target can carry that rule
/// even when the `<style>` tag's own literal text does not — see
/// `parse_gcpm_with_style_imports`'s doc comment — and this bare-parse gate
/// runs BEFORE any import is resolved, so it can never see that content.
/// This check restores correctness cheaply: it forces the recompute (which
/// does resolve the import, via `collect_inline_gcpm_by_node`) whenever an
/// `@import` is merely PRESENT, without needing to resolve it here just to
/// decide whether to bother. Note this only needs to check `<style>`
/// elements, never `<link>`: a real `<link>`'s `@import` chain is already
/// resolved through Blitz's own `NetProvider` fetch path and folded into
/// `gcpm.running_mappings` before this gate runs (see
/// `parse_html_with_local_resources`'s `link_gcpm`), so the
/// `!gcpm.running_mappings.is_empty()` half of the gate already covers it.
pub(crate) fn document_has_style_import(doc: &HtmlDocument) -> bool {
    walk_for_style_import_presence(doc, crate::blitz_adapter::uid(doc.root_element().id), 0)
}

fn walk_for_style_import_presence(doc: &HtmlDocument, node_id: usize, depth: usize) -> bool {
    if depth >= MAX_DOM_DEPTH {
        return false;
    }
    let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) else {
        return false;
    };
    if let Some(el) = node.element_data()
        && (&el.name.local) == "style"
    {
        let mut css = String::new();
        for &child_id in &node.children {
            if let Some(child) = doc.get_node(child_id)
                && let blitz_dom::node::NodeData::Text(t) = &child.data
            {
                css.push_str(&t.content);
            }
        }
        return !crate::gcpm::parser::extract_top_level_import_hrefs(&css).is_empty();
    }
    node.children.iter().any(|&child_id| {
        walk_for_style_import_presence(doc, crate::blitz_adapter::uid(child_id), depth + 1)
    })
}

/// Bound on recursive `@import` resolution DEPTH for
/// [`resolve_style_imports`]. This walks the filesystem following
/// `@import` chains — outside the DOM tree structure entirely — so
/// `MAX_DOM_DEPTH` isn't the right guard here.
///
/// **This alone is not a sufficient guard against adversarial input.** A
/// depth cap only bounds a LINEAR chain (`a.css` imports `b.css` imports
/// `a.css`, ...). It does nothing against BRANCHING: a file with `k`
/// `@import` statements (e.g. all pointing at the same target) causes
/// `resolve_style_imports` to recurse into that target `k` times at each
/// level, so a self-referencing file with `k` imports produces on the
/// order of `k^MAX_STYLE_IMPORT_DEPTH` recursive calls before the depth
/// cap alone would stop it — at `k = 3` that is tens of millions of calls,
/// confirmed in review to not complete within 60 seconds. The `cache`
/// parameter threaded through [`resolve_style_imports`] is what actually
/// bounds total work FOR AN ACYCLIC GRAPH (to O(distinct files reachable
/// under `security_base`), each read+parsed at most once) — but a file
/// that's part of a genuine cycle is never cached (see the
/// `resolve_style_imports` doc comment on why), so branching inside a
/// cyclic subgraph is NOT bounded by the cache at all. See
/// [`MAX_STYLE_IMPORT_TOTAL_READS`] for the guard that covers that case.
const MAX_STYLE_IMPORT_DEPTH: usize = 16;

/// Hard ceiling on the TOTAL number of distinct file reads
/// [`resolve_style_imports`] will perform across one whole top-level
/// resolution, independent of caching, depth, or graph shape. This is the
/// backstop for exactly the case the cache can't cover (codex review,
/// PR #768, discussion r4039954605): a file that's part of a genuine
/// import cycle is never cached (a cut-short result must not be replayed
/// in an unrelated context — see the cache-safety doc comment), so a
/// cyclic subgraph with branching (`k` `@import`s of the next file at
/// every level, closing back on itself) reads and re-parses every branch
/// from scratch on every reference, reproducing the SAME
/// `k^MAX_STYLE_IMPORT_DEPTH` blowup the cache exists to prevent for the
/// acyclic case. A hard read budget bounds worst-case work to a small
/// constant regardless: once exhausted, every further `@import` is
/// treated the same as a depth-cap or cycle cut (skipped, contributing
/// nothing), so resolution always terminates quickly even for a
/// pathological all-cyclic, high-fan-out graph. Legitimate real-world
/// `@import` graphs are very unlikely to have anywhere near this many
/// distinct files.
const MAX_STYLE_IMPORT_TOTAL_READS: usize = 64;

/// Parse `css` for GCPM constructs via [`crate::gcpm::parser::parse_gcpm`],
/// then ALSO resolve any top-level `@import` statements `css` itself
/// declares, folding each imported file's own GCPM content in
/// (child-before-parent, matching `net.rs`'s existing `<link>`/`@import`
/// subtree fold convention — see `FulgurNetProvider::fetch`'s "post-order
/// push" comment). Imported content is folded in FIRST, then `css`'s own
/// direct declarations LAST — per CSS's "`@import` is equivalent to
/// inlining at the top of the importing stylesheet" semantics, `css`'s own
/// rules (which, if valid, can only appear textually AFTER its `@import`s)
/// must be able to override an imported rule at equal specificity, which
/// requires them to be *last* in the merged `Vec` for the `>=`-guarded
/// last-wins tie-break (`BookmarkPass::resolve_node`,
/// `RunningElementPass::find_running_name`) to pick them correctly.
///
/// # Why this exists (regression fix)
///
/// A `<style>` tag's own literal text — e.g.
/// `<style>@import url("chapters.css");</style>` — never triggers a
/// `NetProvider` fetch that `FulgurNetProvider` can attribute back to that
/// `<style>` DOM node. Blitz *does* fetch `chapters.css` (via
/// `StylesheetLoader::request_stylesheet`, triggered while Blitz's own CSS
/// engine parses the `<style>` tag's cascade), but the callback chain
/// carries no per-node context for this path — verified against blitz-dom
/// 0.2.4's `document.rs::make_stylesheet`, which passes `StylesheetLoader`
/// the *document's* id (`self.id`), not any node id, for every `<style>`
/// tag alike. So neither `link_gcpm_by_node` (keyed by `Resource::Css`'s
/// node id, never populated for this path — see
/// `parse_html_with_local_resources`'s doc comment) nor a plain
/// `parse_gcpm` on the `<style>` tag's own text (which contains no GCPM
/// declarations of its own — they're in the *imported* file, and
/// `parse_gcpm` is a pure-text parser with no filesystem access) can see
/// this content. Before the fulgur-smlr document-order fold existed, this
/// content still reached `gcpm.running_mappings`/`bookmark_mappings` via
/// the OLD flat `gcpm.extend_from(link_gcpm)` path (built from `net.rs`'s
/// `drain_gcpm_contexts()`, which DOES capture it, just without a node
/// id) — replacing that flat computation wholesale reintroduced a blind
/// spot for exactly this case. This function closes it by resolving the
/// `@import` ourselves, independently of `net.rs`.
///
/// `base_path` is the (uncanonicalized) directory `@import` hrefs resolve
/// relative to — the same directory `parse_html_with_local_resources`'s
/// `FulgurNetProvider` is rooted at. `None` (no base path configured)
/// means `@import` targets simply cannot be resolved, matching
/// `FulgurNetProvider::resolve_local_path`'s own behavior of rejecting
/// every fetch when no base path is configured.
fn parse_gcpm_with_style_imports(css: &str, base_path: Option<&Path>) -> crate::gcpm::GcpmContext {
    let mut ctx = crate::gcpm::GcpmContext::default();
    if let Some(base) = base_path
        && let Ok(canonical_base) = base.canonicalize()
    {
        let mut state = ImportResolutionState {
            in_progress: std::collections::HashSet::new(),
            cache: std::collections::HashMap::new(),
            remaining_reads: MAX_STYLE_IMPORT_TOTAL_READS,
        };
        resolve_style_imports(
            css,
            &canonical_base,
            &canonical_base,
            &mut ctx,
            0,
            &mut state,
        );
    }
    ctx.extend_from(crate::gcpm::parser::parse_gcpm(css));
    ctx
}

/// Resolve an `@import` href as a URL against `resolve_dir`, returning the
/// local filesystem path it points at — NOT joined as a raw filesystem
/// path component, so a query string (`chapters.css?v=1`) or a
/// percent-escape (`chapter%20one.css`) resolves and decodes the same way
/// Blitz's own fetch path does, instead of being treated as literal
/// filename characters.
///
/// `Url` (`blitz_traits::net::Url`) is only imported on non-wasm targets
/// (see its `use` site) — WASM has no real filesystem to resolve against
/// (`FulgurNetProvider::resolve_local_path`'s WASM stub and
/// `canonical_directory_url`'s WASM branch both unconditionally return
/// `None`/reject for the same reason), so this returns `None` there too
/// rather than pulling in the gated import.
#[cfg(not(target_arch = "wasm32"))]
fn resolve_import_href_as_url(resolve_dir: &Path, href: &str) -> Option<std::path::PathBuf> {
    let resolve_dir_url = Url::from_directory_path(resolve_dir).ok()?;
    let joined = resolve_dir_url.join(href).ok()?;
    joined.to_file_path().ok()
}

#[cfg(target_arch = "wasm32")]
fn resolve_import_href_as_url(_resolve_dir: &Path, _href: &str) -> Option<std::path::PathBuf> {
    None
}

/// Recursively resolve every `@import` reachable from `css`'s own top-level
/// `@import` statements and fold each imported file's GCPM content into
/// `out`. See [`parse_gcpm_with_style_imports`] for why this exists.
///
/// `security_base` is the ORIGINAL, fixed base directory (canonicalized
/// once by the caller) — every resolved target must stay inside it
/// regardless of recursion depth, mirroring
/// `FulgurNetProvider::resolve_local_path`'s path-traversal protection.
/// `resolve_dir` is the directory the CURRENT file's relative `@import`
/// hrefs resolve against, per CSS's own "relative to the importing
/// stylesheet" rule — it changes at each recursion level (to the imported
/// file's own parent directory) while `security_base` never does.
///
/// `in_progress` holds every canonicalized path currently being resolved on
/// the CURRENT recursion chain (an ancestor stack, not the whole call
/// tree) — a target already in it is a true cycle (`a.css` imports `b.css`
/// imports `a.css`) and is skipped to avoid infinite recursion. `cache`
/// holds the fully-resolved `GcpmContext` for every path that has FINISHED
/// resolving anywhere in the whole call tree WITHOUT being cut short, keyed
/// by canonical path, and is the primary guard against combinatorial
/// blowup: a file `@import`ing the same target `k` times only pays the
/// read+parse+recursion cost for that target ONCE (the first occurrence
/// populates `cache`); every subsequent reference — including one reached
/// from a completely different branch of the import graph — is a cheap
/// `HashMap` lookup followed by a clone-and-extend, not a
/// re-read/re-parse/re-recurse. Without this, `k` `@import`s of one target
/// multiply at EVERY recursion level, so `MAX_STYLE_IMPORT_DEPTH` alone
/// bounds a linear chain but not a branching one (see that constant's doc
/// comment).
///
/// Splitting the old single `visited` set into these two pieces (rather
/// than discarding every repeat outright) preserves CSS cascade order for
/// legitimately-repeated imports: `@import "a.css"; @import "b.css";
/// @import "a.css";` must fold `a`'s content in twice, at its two distinct
/// textual positions, so the final `a.css` occurrence can still win an
/// equal-specificity tie over `b.css` — collapsing it to one occurrence
/// (as a single shared `visited` set would) silently reorders the cascade.
///
/// Returns `true` if this call's own resolution (or any nested import it
/// resolved) was CUT SHORT — by hitting `MAX_STYLE_IMPORT_DEPTH`, by
/// skipping an import that collided with the current `in_progress`
/// ancestor chain, or by exhausting `remaining_reads`. Whether a given
/// target is "cut short" is NOT an inherent property of that file: it
/// depends on which ancestors happen to be active on THIS call chain
/// (codex review, PR #768, discussion r4039797387) — e.g. if `a.css`
/// imports `x.css` and `x.css` imports `a.css`, resolving `x.css` while
/// `a.css` is an active ancestor omits `a.css`'s content from `x.css`'s
/// result, but a SIBLING stylesheet that imports `x.css` outside that
/// ancestor chain would resolve it fully. A cut-short result is therefore
/// never written to `cache` — only a result that finished on its own
/// terms is safe to replay for an unrelated future reference.
///
/// `remaining_reads` is a budget shared across the WHOLE top-level
/// resolution (decremented, never reset, at every recursion level) — see
/// [`MAX_STYLE_IMPORT_TOTAL_READS`] for why this exists: a file inside a
/// genuine cycle is never cached (per the above), so a cyclic subgraph
/// with branching gets NO benefit from `cache` at all, and this budget is
/// what actually bounds worst-case work for that shape.
///
/// The three fields are threaded together (rather than as separate
/// `resolve_style_imports` parameters) purely to stay under
/// `clippy::too_many_arguments` — they have no relationship beyond "state
/// mutated across the whole recursive resolution," so this is a bundling
/// struct, not a meaningful abstraction. See the doc comments above for
/// what each field actually means and why it exists.
struct ImportResolutionState {
    in_progress: std::collections::HashSet<std::path::PathBuf>,
    cache: std::collections::HashMap<std::path::PathBuf, crate::gcpm::GcpmContext>,
    remaining_reads: usize,
}

fn resolve_style_imports(
    css: &str,
    security_base: &Path,
    resolve_dir: &Path,
    out: &mut crate::gcpm::GcpmContext,
    depth: usize,
    state: &mut ImportResolutionState,
) -> bool {
    if depth >= MAX_STYLE_IMPORT_DEPTH {
        return true;
    }
    let mut cut_short = false;
    for href in crate::gcpm::parser::extract_top_level_import_hrefs(css) {
        let Some(candidate) = resolve_import_href_as_url(resolve_dir, &href) else {
            continue;
        };
        let Ok(canonical) = candidate.canonicalize() else {
            continue;
        };
        if !canonical.starts_with(security_base) {
            continue;
        }
        if let Some(cached) = state.cache.get(&canonical) {
            out.extend_from(cached.clone());
            continue;
        }
        // `HashSet::insert` returns `false` if the value is already an
        // ancestor on this chain — a genuine cycle, not merely a repeat.
        if !state.in_progress.insert(canonical.clone()) {
            cut_short = true;
            continue;
        }
        // The read budget is checked AFTER the cycle check (a cycle skip
        // is free — no file read happens) but BEFORE actually reading —
        // once exhausted, every further distinct file is treated the same
        // as a depth-cap or cycle cut.
        let Some(new_remaining) = state.remaining_reads.checked_sub(1) else {
            state.in_progress.remove(&canonical);
            cut_short = true;
            continue;
        };
        state.remaining_reads = new_remaining;
        let Ok(bytes) =
            crate::asset::read_file_capped(&canonical, crate::asset::MAX_CSS_BYTES, "CSS file")
        else {
            state.in_progress.remove(&canonical);
            continue;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            state.in_progress.remove(&canonical);
            continue;
        };
        let child_dir = canonical.parent().unwrap_or(resolve_dir);
        // Child-before-parent: recurse into this file's own @imports
        // FIRST, matching net.rs's post-order convention for <link>/
        // @import subtrees.
        let mut file_ctx = crate::gcpm::GcpmContext::default();
        let child_cut_short = resolve_style_imports(
            &text,
            security_base,
            child_dir,
            &mut file_ctx,
            depth + 1,
            state,
        );
        file_ctx.extend_from(crate::gcpm::parser::parse_gcpm(&text));
        state.in_progress.remove(&canonical);
        if child_cut_short {
            cut_short = true;
        } else {
            state.cache.insert(canonical.clone(), file_ctx.clone());
        }
        out.extend_from(file_ctx);
    }
    cut_short
}

/// Folds GCPM contexts from `<link>`/`<style>` nodes into `out` in true DOM
/// document order. Mirrors `walk_for_column_styles`'s node-matching shape.
///
/// Takes a SINGLE node-id-keyed map rather than the two-map (`link_gcpm` /
/// `style_gcpm`) split an earlier sketch of this function used. A given
/// node id in the live `doc` is unambiguously either a `<link>` or a
/// `<style>` element — never both — and `document_ordered_gcpm_mappings`
/// has already merged every source (real `<link>` fetches, remapped
/// media-rewritten `<link>` fetches, inline `<style>` blocks, the
/// AssetBundle-injected `<style>`) into that one map before calling this
/// function. A two-map split would strand a media-rewritten `<link>`'s
/// entry: after `parse_html_with_local_resources`'s Part 0 remap, that
/// entry is keyed by its replacement `<style>` node's id, not any live
/// `<link>` id — the two-map version left it sitting in the "link" map
/// while only the `<style>` branch below would ever look it up. One
/// shared map sidesteps that: whichever branch's node-type check matches
/// at a given id is the only one that will ever consult it.
fn fold_gcpm_by_document_order(
    doc: &HtmlDocument,
    node_id: usize,
    node_gcpm: &std::collections::BTreeMap<usize, crate::gcpm::GcpmContext>,
    out: &mut crate::gcpm::GcpmContext,
    depth: usize,
) {
    if depth >= MAX_DOM_DEPTH {
        return;
    }
    let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) else {
        return;
    };
    if let Some(el) = node.element_data()
        && (&el.name.local) == "link"
        && el
            .attr(blitz_dom::LocalName::from("rel"))
            .is_some_and(|rel| {
                rel.split_ascii_whitespace()
                    .any(|tok| tok.eq_ignore_ascii_case("stylesheet"))
            })
    {
        if let Some(ctx) = node_gcpm.get(&node_id) {
            out.extend_from(ctx.clone());
        }
        return;
    }
    if let Some(el) = node.element_data()
        && (&el.name.local) == "style"
    {
        if let Some(ctx) = node_gcpm.get(&node_id) {
            out.extend_from(ctx.clone());
        }
        return;
    }
    for &child_id in &node.children {
        fold_gcpm_by_document_order(
            doc,
            crate::blitz_adapter::uid(child_id),
            node_gcpm,
            out,
            depth + 1,
        );
    }
}

/// Recomputes `running_mappings`/`bookmark_mappings` in true DOM document
/// order across AssetBundle CSS, `<link>`/`@import` CSS, and inline
/// `<style>` blocks (fulgur-smlr Part A). Must run after the pass that
/// injects AssetBundle's cleaned CSS as `<head>`'s last `<style>` child
/// (`InjectCssPass`), so that synthetic node is discoverable at its real
/// document position.
///
/// `link_gcpm_by_node` comes from [`parse_html_with_local_resources`]'s
/// return value — real per-`<link>` contexts (with `@import` subtrees
/// already folded in, and media-rewritten `<link>` keys already remapped
/// to their replacement `<style>` node's id — see that function's Part 0
/// doc comment and `apply_link_media_rewrites`'s "Node id reuse hazard"
/// note).
///
/// # Merge strategy (why not a plain three-way `extend`)
///
/// Every node-keyed GCPM source is folded into ONE `BTreeMap` before the
/// document-order walk, but the three sources are combined with two
/// *different* merge rules, not uniformly:
///
/// - `collect_inline_gcpm_by_node(doc, base_path)` seeds the map first.
///   This walk runs over the FINAL `doc` (after `apply_passes`), calling
///   [`parse_gcpm_with_style_imports`] on every `<style>` node's own text
///   — which, since the round-2 `@import`-resolution fix, ALSO resolves
///   any `@import` that text itself declares (ignoring media, since
///   [`crate::gcpm::parser::extract_top_level_import_hrefs`] doesn't check
///   it). That includes TWO kinds of node whose *own* text ends up a
///   near-duplicate of content that belongs to a different source: a
///   media-rewritten `<link>`'s synthetic
///   `<style>@import url(...) media;</style>` replacement (its `@import`
///   now resolves to the SAME file `link_gcpm_by_node`'s entry for this
///   same, remapped node id already carries in full — this is no longer
///   the "fully empty" case it used to be pre-round-2, see below), and —
///   when `assetbundle_css_injected` — `InjectCssPass`'s injected `<style>`
///   (its own text is `combined_css` with GCPM constructs ALREADY stripped
///   by the earlier `parse_gcpm` call in `engine.rs`, so
///   `bookmark-level`/`bookmark-label` *would* still be present verbatim
///   there — see below).
/// - `link_gcpm_by_node` entries are merged into that seed via `insert`
///   (overwrite, NOT `extend_from`/append). A live, non-rewritten `<link>`
///   node id never collides with the seed map at all (the seed only ever
///   contains `<style>` entries), so `insert` behaves identically to
///   `extend_from` there. For a media-rewritten `<link>`, the ONLY node id
///   `link_gcpm_by_node`'s (remapped) entry can collide with is that
///   `<link>`'s own synthetic `<style>@import>` replacement — whose seed
///   entry, per the point above, is now a duplicate (not empty) of
///   `link_gcpm_by_node`'s entry for the same content. `extend_from` here
///   used to append both, silently doubling every media-restricted
///   `<link>`'s mappings (harmless for the winner-take-all
///   `BookmarkPass`/`RunningElementPass` consumers today, but real wasted
///   `@import` file I/O per render, a live coverage gap, and this exact
///   doc comment's own stale claim — found in code review across the
///   whole fulgur-smlr range). `insert` discards the seed's redundant
///   duplicate outright and keeps `link_gcpm_by_node`'s copy — which is
///   authoritative anyway, being resolved via `net.rs`'s real per-file
///   fetch and its own child-before-parent `@import`-subtree fold, not a
///   filesystem re-walk from this function. See
///   `document_ordered_gcpm_mappings_media_link_merge_does_not_duplicate_bookmark_mapping`
///   in this module's test suite for the count-based regression guard.
/// - The AssetBundle-injected `<style>` node (when present) is handled
///   with a TARGETED merge, not a plain `extend_from`. The seed map's own
///   entry for this node — built from `collect_inline_gcpm_by_node`
///   parsing the injected node's own text (`combined_css`'s *cleaned*
///   form) via `parse_gcpm_with_style_imports` — is already complete for
///   `bookmark_mappings`: unlike `position: running(...)` (which
///   `parse_gcpm`'s `cleaned_css` builder replaces with `display: none`),
///   neither `bookmark-level`/`bookmark-label` NOR `@import` statements
///   are stripped from `cleaned_css`, so parsing the cleaned text finds
///   the exact same direct declarations AND resolves the exact same
///   `@import` chain (file I/O and all) that parsing the pre-strip
///   `combined_css` would. Only `running_mappings` has a real gap: a
///   DIRECT `position: running(...)` declaration in `combined_css`'s own
///   body never reaches the seed map's entry at all, because `cleaned_css`
///   replaced it with `display: none` before the walk ever saw the text.
///   Recovering that gap needs only a bare `parse_gcpm(combined_css)` (NOT
///   [`parse_gcpm_with_style_imports`] — `@import` resolution is already
///   correctly captured by the seed entry, and a plain `parse_gcpm` call
///   never resolves `@import` in the first place, so there is no risk of
///   redoing that resolution here) with just its `running_mappings`
///   folded in. `bookmark_mappings` is deliberately left untouched by this
///   step — the seed entry's copy is already complete, and merging a
///   second copy in would reintroduce the exact duplication a plain
///   `extend_from` here used to risk. This also means the `@import` file
///   I/O for this node's chain now runs exactly once per render, not
///   twice (fulgur-smlr code review, Minor #1 — a prior version of this
///   function `insert`ed a second, independent
///   `parse_gcpm_with_style_imports(combined_css, base_path)` call here,
///   which re-resolved the very same chain the seed-map walk had already
///   resolved for this same node, paying the read+parse+recursion cost of
///   every imported file twice for nothing). See
///   `document_ordered_gcpm_mappings_assetbundle_merge_does_not_duplicate_bookmark_mapping`
///   in this module's test suite, which asserts the `bookmark_mappings`
///   COUNT directly (not through a winner-take-all consumer that would
///   mask a regression back to a whole-context merge), so this invariant
///   has real coverage.
///
/// `base_path` is threaded through to [`parse_gcpm_with_style_imports`] so
/// a `<style>` tag's own top-level `@import` targets get resolved too
/// (inline `<style>` blocks AND the AssetBundle-injected one alike) —
/// content that neither `link_gcpm_by_node` nor a plain `parse_gcpm` of a
/// `<style>` tag's own literal text can see (see
/// `parse_gcpm_with_style_imports`'s doc comment for the full story; this
/// closes a real content-loss regression found in code review).
pub(crate) fn document_ordered_gcpm_mappings(
    doc: &HtmlDocument,
    combined_css: &str,
    assetbundle_css_injected: bool,
    link_gcpm_by_node: &[(usize, crate::gcpm::GcpmContext)],
    ua_bookmark_mappings: Vec<crate::gcpm::bookmark::BookmarkMapping>,
    base_path: Option<&Path>,
) -> (
    Vec<crate::gcpm::RunningMapping>,
    Vec<crate::gcpm::bookmark::BookmarkMapping>,
) {
    let mut node_gcpm = collect_inline_gcpm_by_node(doc, base_path);
    for (node_id, ctx) in link_gcpm_by_node.iter().cloned() {
        // `insert`, not `extend_from` — see the "Merge strategy" doc
        // comment above for why a media-rewritten `<link>`'s remapped
        // node id can collide with an already-non-empty seed entry now,
        // and why overwriting (not appending) is correct there.
        node_gcpm.insert(node_id, ctx);
    }
    if assetbundle_css_injected
        && let Some(head_id) = find_element_by_tag(doc, "head")
        && let Some(node) = doc.get_node(crate::blitz_adapter::bid(head_id))
        && let Some(&last_child) = node.children.last()
    {
        // See the "Merge strategy" doc comment above for why this reads
        // `combined_css` with a BARE `parse_gcpm` (not
        // `parse_gcpm_with_style_imports`) and only folds in
        // `running_mappings` — the seed map's entry for this node already
        // has correct `bookmark_mappings` AND correctly-resolved `@import`
        // content, so redoing either here would be wasted work at best
        // (re-reading every imported file) or a duplicate-mapping bug at
        // worst.
        let direct = crate::gcpm::parser::parse_gcpm(combined_css);
        node_gcpm
            .entry(crate::blitz_adapter::uid(last_child))
            .or_default()
            .running_mappings
            .extend(direct.running_mappings);
    }

    let mut ordered = crate::gcpm::GcpmContext::default();
    let root_id = doc.root_element().id;
    fold_gcpm_by_document_order(
        doc,
        crate::blitz_adapter::uid(root_id),
        &node_gcpm,
        &mut ordered,
        0,
    );

    let mut bookmark_mappings = ua_bookmark_mappings;
    bookmark_mappings.extend(ordered.bookmark_mappings);
    (ordered.running_mappings, bookmark_mappings)
}

/// Harvest the column-* properties that blitz/stylo (servo feature) does not
/// expose and return them as a [`crate::column_css::ColumnStyleTable`] keyed by
/// DOM node id.
///
/// This is the Phase A production entry point for the side-table built by
/// [`crate::column_css::build_column_style_table`]: it walks every top-level
/// `<style>` element, concatenates their text content, parses the aggregate
/// as a stylesheet, then hands it back to `build_column_style_table` which
/// also folds inline `style="..."` attributes per element.
///
/// Two traversals are intentional and trivial: the first collects stylesheet
/// bytes (O(nodes + css_bytes)), the second applies the cascade (also
/// O(nodes + css_bytes)). Keeping them separate mirrors the CSS cascade —
/// stylesheets are parsed once, then matched against every node.
///
/// `external_css` is the `(node_id, raw_css_text)` list drained from
/// [`crate::net::FulgurNetProvider::drain_column_css_texts`] by
/// [`parse_html_with_local_resources`] (fulgur-s5ro) — every successfully
/// loaded `<link rel=stylesheet>` / `@import` payload, so their `break-*` /
/// `column-*` declarations fold into the side-table the same as an inline
/// `<style>` block's would. Pass `&[]` when there is no linked-resource
/// context (e.g. `--css` inline content, or a test with no `base_path`).
pub(crate) fn extract_column_style_table(
    doc: &HtmlDocument,
    external_css: &[(usize, String)],
) -> crate::column_css::ColumnStyleTable {
    // 1. Concatenate every top-level <style> block's text content, folding
    //    in each `<link rel=stylesheet>`'s drained text at its own position
    //    in document order.
    let mut css = String::new();
    let root_id = doc.root_element().id;
    let external_by_node: std::collections::BTreeMap<usize, &str> = external_css
        .iter()
        .map(|(id, text)| (*id, text.as_str()))
        .collect();
    walk_for_column_styles(
        doc,
        crate::blitz_adapter::uid(root_id),
        &mut css,
        &external_by_node,
        0,
    );

    // 2. Parse the aggregate as a stylesheet. `parse_stylesheet` silently
    //    drops malformed rules / unsupported selectors — matches the
    //    project-wide "no panic on bad CSS" invariant.
    let rules = crate::column_css::parse_stylesheet(&css);

    // 3. Build the side-table (cascade: stylesheets folded in source order,
    //    inline `style` attributes applied last, per-node).
    crate::column_css::build_column_style_table(doc, &rules)
}

/// The `lang` attribute of the root `<html>` element, if it is a language
/// tag ([`language_tag`]).
pub fn extract_html_lang(doc: &HtmlDocument) -> Option<String> {
    let root = doc.root_element();
    let el = root.element_data()?;
    if (&el.name.local) != "html" {
        return None;
    }
    language_tag(el.attr(blitz_dom::LocalName::from("lang"))?)
}

/// The `lang` attribute of the root `<html>` element as written, trimmed,
/// if set and non-blank, whether or not it is a language tag.
pub fn extract_html_lang_attribute(doc: &HtmlDocument) -> Option<String> {
    let root = doc.root_element();
    let el = root.element_data()?;
    if (&el.name.local) != "html" {
        return None;
    }
    let lang = el.attr(blitz_dom::LocalName::from("lang"))?.trim();
    (!lang.is_empty()).then(|| lang.to_string())
}

/// A `lang` value as a language tag for the PDF's `/Lang`, or `None` when
/// it is blank or not one. HTML takes any value, but PDF/UA and PDF/A ask
/// for an RFC 3066 tag (`en-US`), and veraPDF rejects others: the common
/// slip `en_US` becomes `en-US`, and a value that is still no tag counts
/// as not set.
pub(crate) fn language_tag(value: &str) -> Option<String> {
    let tag = value.trim().replace('_', "-");
    let mut subtags = tag.split('-');
    let primary = subtags.next()?;
    let valid = (1..=8).contains(&primary.len())
        && primary.bytes().all(|b| b.is_ascii_alphabetic())
        && subtags
            .all(|s| (1..=8).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric()));
    valid.then_some(tag)
}

/// Languages of nodes, as [`effective_lang`] finds them.
pub(crate) type LangCache = std::collections::HashMap<usize, Option<std::sync::Arc<str>>>;

/// The language of a node: the `lang` attribute of the node or of its
/// nearest ancestor that has one that is a language tag
/// ([`language_tag`]). `cache` keeps the answer for
/// every node on the way, so each node is walked once.
pub(crate) fn effective_lang(
    doc: &blitz_dom::BaseDocument,
    node_id: usize,
    cache: &mut LangCache,
) -> Option<std::sync::Arc<str>> {
    let mut walked = Vec::new();
    let mut next = Some(node_id);
    let lang = loop {
        let Some(id) = next else { break None };
        if let Some(lang) = cache.get(&id) {
            break lang.clone();
        }
        let Some(node) = doc.get_node(bid(id)) else {
            break None;
        };
        walked.push(id);
        let own = node
            .element_data()
            .and_then(|el| get_attr(el, "lang"))
            .and_then(language_tag);
        if let Some(lang) = own {
            break Some(std::sync::Arc::from(lang));
        }
        next = node.parent.map(uid);
    };
    for id in walked {
        cache.insert(id, lang.clone());
    }
    lang
}

/// Extract the text content of the HTML `<title>` element, if present.
///
/// Returns `None` when no `<title>` element exists or its text content is
/// blank. The returned string is whitespace-trimmed.
pub fn extract_html_title(doc: &HtmlDocument) -> Option<String> {
    use std::ops::Deref;

    fn find_title(doc: &blitz_dom::BaseDocument, node_id: usize, depth: usize) -> Option<usize> {
        if depth >= crate::MAX_DOM_DEPTH {
            return None;
        }
        let node = doc.get_node(crate::blitz_adapter::bid(node_id))?;
        if let Some(el) = node.element_data() {
            if (&el.name.local) == "title" && el.name.ns == blitz_dom::ns!(html) {
                return Some(node_id);
            }
        }
        for &child_id in &node.children {
            if let Some(found) = find_title(doc, crate::blitz_adapter::uid(child_id), depth + 1) {
                return Some(found);
            }
        }
        None
    }

    let base = doc.deref();
    let title_id = find_title(base, crate::blitz_adapter::uid(doc.root_element().id), 0)?;
    let title_node = base.get_node(crate::blitz_adapter::bid(title_id))?;

    let mut text = String::new();
    for &child_id in &title_node.children {
        if let Some(child) = base.get_node(child_id) {
            if let blitz_dom::node::NodeData::Text(t) = &child.data {
                text.push_str(&t.content);
            }
        }
    }

    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Per-element used page-name endpoints (CSS Page 3 §5.3, fulgur-uebl).
///
/// Each entry is `(start, end)`:
/// - `start` is the page name the element exposes at its **first** in-flow
///   leaf — what the previous sibling compares against to decide whether
///   to break before this element.
/// - `end` is the page name at its **last** in-flow leaf — what the next
///   sibling compares against.
///
/// For a leaf element (no in-flow block children) `start == end`. For a
/// container with descendants whose `page` differs, `start` and `end`
/// can differ — that's how propagated-008-style "page name changes inside
/// a subtree" surface to the parent's sibling comparison.
///
/// `None` means the unnamed/auto page. The table covers every element
/// node in the document so consumers can index unconditionally; non-
/// element nodes are absent.
pub type UsedPageNameTable = std::collections::BTreeMap<usize, (Option<String>, Option<String>)>;

/// Compute the start/end used page-names for every element in `doc`.
///
/// Per CSS Page 3 §5.3, a forced break is induced between two adjacent
/// boxes whose used page-names differ. To detect "page name changes
/// inside a subtree" (e.g. `<div page:b><div page:c><div page:a>...`)
/// we record two values per element:
///
/// - `start`: the used page-name of the element's **first** in-flow
///   block-level descendant — propagated upward so a parent sees the
///   "first leaf's name" of each child subtree. Falls back to own
///   page (when applicable) and then to the inherited space name.
/// - `end`: the used page-name of the element's **last** in-flow
///   block-level descendant. Same fallback chain.
///
/// The fragmenter compares `prev_sibling.end` against `curr_sibling.start`
/// to decide whether to induce a forced break — that's the "adjacent
/// boxes with different page names" rule applied at every level.
///
/// **Block-level gate.** `page` only applies to elements with
/// `display.outside == Block` (CSS Page 3 §5.3 / CSS Fragmentation 3
/// class A break points). Inline-level elements (`<canvas>`, `<img>`
/// with default `display: inline`) ignore their own `page` and inherit
/// from the parent. This is what makes the WPT `page-name-canvas-001`
/// and `page-name-img-002` references work without breaking inline
/// usage.
///
/// **Flex / grid containers.** Children of a flex or grid container are
/// flex / grid items, not class A break points. The spec excludes them
/// from page-name propagation, so when the container is a flex / grid
/// container we treat it as opaque from the parent's perspective:
/// `start` and `end` revert to the container's own / inherited name,
/// independent of the items' names. Sibling comparison among the items
/// is suppressed by the fragmenter (see `fragment_block_subtree`).
///
/// **Out-of-flow children** (`position: absolute / fixed`, `float`) do
/// not contribute to the in-flow first/last child computation — same
/// filter the fragmenter applies when walking siblings.
pub fn compute_used_page_names(
    doc: &BaseDocument,
    table: &crate::column_css::ColumnStyleTable,
) -> UsedPageNameTable {
    let mut out = UsedPageNameTable::new();
    let root_id = doc.root_element().id;
    walk_used_page_names(
        doc,
        table,
        crate::blitz_adapter::uid(root_id),
        None,
        &mut out,
        0,
    );
    out
}

fn walk_used_page_names(
    doc: &BaseDocument,
    table: &crate::column_css::ColumnStyleTable,
    node_id: usize,
    parent_space: Option<&str>,
    out: &mut UsedPageNameTable,
    depth: usize,
) -> (Option<String>, Option<String>) {
    let inherit = || parent_space.map(|s| s.to_string());
    if depth >= MAX_DOM_DEPTH {
        return (inherit(), inherit());
    }
    let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) else {
        return (inherit(), inherit());
    };
    if node.element_data().is_none() {
        return (inherit(), inherit());
    }

    // Constraint-space page name for this element's children: own
    // (when applicable) overrides parent's, otherwise inherit.
    let own_named: Option<String> = if is_block_level_outside(node) {
        table
            .get(&node_id)
            .and_then(|props| props.page.as_ref())
            .and_then(|p| match p {
                crate::column_css::PageName::Named(s) => Some(s.clone()),
                crate::column_css::PageName::Auto => None,
            })
    } else {
        None
    };
    let space_name: Option<String> = own_named.clone().or_else(inherit);

    // Walk children, tracking first and last in-flow block-level
    // child's start / end pair. Suppress propagation for flex / grid
    // containers (CSS Page 3 / CSS Fragmentation 3 — children are not
    // class A break points) and for atomic inline boxes
    // (`inline-block` etc. — internal block flow does not paginate
    // independently from the parent line box).
    let suppress_propagation =
        is_flex_or_grid_container(node) || is_atomic_inline_container_node(node);
    let mut first_child_start: Option<Option<String>> = None;
    let mut last_child_end: Option<Option<String>> = None;
    for &child_id in &node.children {
        let (child_start, child_end) = walk_used_page_names(
            doc,
            table,
            crate::blitz_adapter::uid(child_id),
            space_name.as_deref(),
            out,
            depth + 1,
        );
        if suppress_propagation {
            continue;
        }
        let Some(child) = doc.get_node(child_id) else {
            continue;
        };
        if child.element_data().is_none() || !is_block_level_outside(child) {
            continue;
        }
        if child_is_out_of_flow(child) {
            continue;
        }
        // Orthogonal-flow child: treat as atomic from this parent's
        // perspective — its internal page-name propagation does not
        // surface here (CSS Writing Modes 4 §9 / WPT
        // `page-name-orthogonal-writing-001`). The child's *internal*
        // start/end pair is hidden, but the child's own declared
        // `page` (when block-level) must still drive a forced break
        // around the orthogonal box itself — collapsing every
        // orthogonal child to the parent's space would silently
        // suppress that. Resolve the child's own / inherited space
        // name and use that uniformly for both endpoints.
        let (effective_start, effective_end) = if is_orthogonal_to_parent(node, child) {
            let child_space = if is_block_level_outside(child) {
                table
                    .get(&crate::blitz_adapter::uid(child_id))
                    .and_then(|props| props.page.as_ref())
                    .and_then(|p| match p {
                        crate::column_css::PageName::Named(s) => Some(s.clone()),
                        crate::column_css::PageName::Auto => None,
                    })
                    .or_else(|| space_name.clone())
            } else {
                space_name.clone()
            };
            (child_space.clone(), child_space)
        } else {
            (child_start, child_end)
        };
        if first_child_start.is_none() {
            first_child_start = Some(effective_start);
        }
        last_child_end = Some(effective_end);
    }

    let start = first_child_start.unwrap_or_else(|| space_name.clone());
    let end = last_child_end.unwrap_or_else(|| space_name.clone());
    out.insert(node_id, (start.clone(), end.clone()));
    (start, end)
}

fn is_flex_or_grid_container(node: &Node) -> bool {
    is_flex_or_grid_container_node(node)
}

/// fulgur-uebl: true if `node` establishes a flex / grid formatting
/// context (its inside display is `Flex` or `Grid`). Children of such
/// containers are flex / grid items, which the spec excludes from
/// class A break points — the `page` property does not apply to them
/// and implicit page-name forced breaks should not fire among them.
pub fn is_flex_or_grid_container_node(node: &Node) -> bool {
    use ::style::values::specified::box_::DisplayInside;
    node.primary_styles().is_some_and(|s| {
        let inside = s.clone_display().inside();
        matches!(inside, DisplayInside::Flex | DisplayInside::Grid)
    })
}

/// fulgur-uebl: true if `node` establishes an atomic inline-level box
/// (`display: inline-block`, `inline-flex`, `inline-grid`, …). Atomic
/// inlines participate in their parent's line-box layout but their
/// internal block flow does not paginate independently — break
/// opportunities inside them are not class A break points from the
/// parent's perspective. The implicit page-name forced-break rule
/// must therefore be suppressed when descending through an atomic
/// inline (matching the WPT `page-name-inline-block-001` reference
/// which produces a single page despite differing page names inside).
///
/// **Plain `display: inline` is NOT atomic.** It establishes no BFC
/// of its own; its block-level descendants belong to the surrounding
/// block flow. Suppressing propagation through an inline wrapper
/// would silently hide page-name breaks the spec wants honoured. The
/// inside-display check (`!= Flow`) rejects it.
pub fn is_atomic_inline_container_node(node: &Node) -> bool {
    use ::style::values::specified::box_::{DisplayInside, DisplayOutside};
    node.primary_styles().is_some_and(|s| {
        let display = s.clone_display();
        display.outside() == DisplayOutside::Inline && display.inside() != DisplayInside::Flow
    })
}

/// fulgur-uebl: true if `child` is in an orthogonal flow with respect
/// to `parent` — i.e. their inline / block axes are perpendicular
/// (CSS Writing Modes 4 §7.3). An orthogonal block child is laid out
/// on the perpendicular axis and is sized atomically inside the
/// parent's flow (browsers treat it like an inline-block-shaped
/// atomic for pagination purposes). Page-name forced breaks must
/// therefore be suppressed when crossing the orthogonal boundary,
/// matching the WPT `page-name-orthogonal-writing-001/003` references
/// which produce a single page despite differing page names inside
/// the orthogonal child.
///
/// "Orthogonal" specifically means horizontal-vs-vertical: a parent of
/// `vertical-rl` and a child of `vertical-lr` share the vertical
/// axis (only their block-progression direction differs) and are
/// **not** orthogonal — comparing the raw enum would over-match those
/// pairs.
pub fn is_orthogonal_to_parent(parent: &Node, child: &Node) -> bool {
    let Some(parent_styles) = parent.primary_styles() else {
        return false;
    };
    let Some(child_styles) = child.primary_styles() else {
        return false;
    };
    let parent_mode = parent_styles.get_inherited_box().slow_clone_writing_mode();
    let child_mode = child_styles.get_inherited_box().slow_clone_writing_mode();
    is_vertical_writing_mode(parent_mode) != is_vertical_writing_mode(child_mode)
}

fn is_vertical_writing_mode(
    mode: ::style::properties::longhands::writing_mode::computed_value::T,
) -> bool {
    use ::style::properties::longhands::writing_mode::computed_value::T as W;
    !matches!(mode, W::HorizontalTb)
}

/// True when `node` is a text node holding nothing but whitespace.
///
/// The fragmenter skips these: markup formatting puts them between block
/// children, where they carry no content and have no box of their own. Keeping
/// the `text_data()` call here rather than at each call site keeps the Blitz
/// API surface inside this adapter.
pub fn is_whitespace_only_text_node(node: &Node) -> bool {
    node.text_data()
        .is_some_and(|text| text.content.chars().all(char::is_whitespace))
}

/// True when `node` is taken out of normal flow (absolutely positioned, fixed,
/// or floated) and so does not contribute to its parent's in-flow height.
pub fn is_out_of_flow_node(node: &Node) -> bool {
    child_is_out_of_flow(node)
}

fn child_is_out_of_flow(node: &Node) -> bool {
    use ::style::properties::longhands::position::computed_value::T as Pos;
    node.primary_styles().is_some_and(|s| {
        matches!(
            s.get_box().slow_clone_position(),
            Pos::Absolute | Pos::Fixed
        ) || s.get_box().slow_clone_float().is_floating()
    })
}

/// fulgur-uebl: true if `node` is floated (`float: left | right | inline-start
/// | inline-end`). Floated children are removed from their containing
/// block's normal flow, so they are not adjacent siblings in the
/// page-name break sense — same logical exclusion as `position:
/// absolute / fixed`. Re-exposed publicly for `pagination_layout` to
/// share the filter.
pub fn node_is_floating(node: &Node) -> bool {
    node.primary_styles()
        .is_some_and(|s| s.get_box().slow_clone_float().is_floating())
}

fn is_block_level_outside(node: &Node) -> bool {
    use ::style::values::specified::box_::DisplayOutside;
    node.primary_styles()
        .is_some_and(|s| s.clone_display().outside() == DisplayOutside::Block)
}

// TODO(phase-b): unify with walk_for_inline_styles — both are "find every
// top-level <style>, concatenate children text, stop recursing past the
// <style>". A shared `fn visit_style_blocks<F>(doc, F)` closure-based visitor
// would collapse them. Kept duplicated for now to avoid risky refactoring
// during v7a Phase A.
fn walk_for_column_styles(
    doc: &HtmlDocument,
    node_id: usize,
    out: &mut String,
    external_css: &std::collections::BTreeMap<usize, &str>,
    depth: usize,
) {
    if depth >= MAX_DOM_DEPTH {
        return;
    }
    let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) else {
        return;
    };
    if let Some(el) = node.element_data()
        && (&el.name.local) == "link"
        && el
            .attr(blitz_dom::LocalName::from("rel"))
            .is_some_and(|rel| {
                rel.split_ascii_whitespace()
                    .any(|tok| tok.eq_ignore_ascii_case("stylesheet"))
            })
    {
        // fulgur-s5ro: a plain `<link rel=stylesheet>` (no `media`
        // attribute — one with a non-empty, non-default value was
        // already rewritten to a synthetic `<style>@import ...>` by
        // `apply_link_media_rewrites` before this walk runs, so it no
        // longer exists as a `<link>` node here) whose fetch landed in
        // `external_css`, keyed by this node's own id.
        if let Some(text) = external_css.get(&node_id) {
            out.push_str(text);
            out.push('\n');
        }
        return;
    }
    if let Some(el) = node.element_data()
        && (&el.name.local) == "style"
    {
        // Honour `<style media="...">`: skip sheets whose media query
        // excludes the PDF render target. Phase A uses a simple token scan
        // that accepts the attribute when absent, empty, or contains `all`
        // / `print`. `screen` / `speech` / anything else means "don't fold
        // these rules into the column side-table". Full media-query
        // evaluation (size ranges, logical operators, etc.) is deferred —
        // the common author intent of `media="screen"` vs `media="print"`
        // is what we need to get right here.
        if let Some(media) = el.attr(blitz_dom::LocalName::from("media")) {
            let lower = media.to_ascii_lowercase();
            let applies = lower.split(',').any(|tok| {
                let t = tok.trim();
                t.is_empty() || t == "all" || t.contains("print")
            });
            if !applies {
                return;
            }
        }
        for &child_id in &node.children {
            if let Some(child) = doc.get_node(child_id)
                && let blitz_dom::node::NodeData::Text(t) = &child.data
            {
                out.push_str(&t.content);
                // Separate adjacent <style> blocks so the last declaration
                // of one cannot leak into the first selector of the next.
                out.push('\n');
            }
        }
        return;
    }
    for &child_id in &node.children {
        walk_for_column_styles(
            doc,
            crate::blitz_adapter::uid(child_id),
            out,
            external_css,
            depth + 1,
        );
    }
}

use crate::MAX_DOM_DEPTH;

/// Walk the DOM tree to find the first element with the given tag name.
/// Returns the node id if found.
fn find_element_by_tag(doc: &HtmlDocument, tag: &str) -> Option<usize> {
    let root = doc.root_element();
    find_element_by_tag_recursive(doc, crate::blitz_adapter::uid(root.id), tag, 0)
}

fn find_element_by_tag_recursive(
    doc: &HtmlDocument,
    node_id: usize,
    tag: &str,
    depth: usize,
) -> Option<usize> {
    if depth >= MAX_DOM_DEPTH {
        return None;
    }
    let node = doc.get_node(crate::blitz_adapter::bid(node_id))?;
    if let Some(el) = node.element_data() {
        if (&el.name.local) == tag {
            return Some(node_id);
        }
    }
    for &child_id in &node.children {
        if let Some(found) =
            find_element_by_tag_recursive(doc, crate::blitz_adapter::uid(child_id), tag, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

/// Get the value of an attribute by name from an element.
pub fn get_attr<'a>(elem: &'a blitz_dom::node::ElementData, name: &str) -> Option<&'a str> {
    elem.attrs()
        .iter()
        .find(|a| (&a.name.local) == name)
        .map(|a| a.value.as_ref())
}

/// Concatenate all descendant text under `node_id` into a single String (DFS).
///
/// Used to build a PDF link's `alt_text` (tooltip / accessibility label) from
/// the visible text of an `<a>` element. Returns an empty string if the node
/// has no text descendants or does not exist.
///
/// Word-boundary preservation: a single space is inserted before descending
/// into a child element when that child is `<br>` or a block-level element
/// (block boundaries act as implicit whitespace in the visual rendering).
/// Without this, `<a><div>foo</div><div>bar</div></a>` would collapse to
/// `"foobar"` — meaningless for screen readers. Spaces are deduped by
/// checking the accumulator's trailing char before pushing.
/// The text of the elements an element's `aria-labelledby` names, joined by a
/// space, when it says something. ARIA's accessible name computation takes it
/// before `aria-label` (accname 1.2 §4.3.2, step 2B). Ids that name no element
/// are skipped.
pub fn aria_labelledby_text(
    doc: &blitz_dom::BaseDocument,
    elem: &blitz_dom::node::ElementData,
) -> Option<String> {
    let ids = get_attr(elem, "aria-labelledby")?;
    let mut parts = Vec::new();
    for id in ids.split_ascii_whitespace() {
        let mut selector = String::from("#");
        if cssparser::serialize_identifier(id, &mut selector).is_err() {
            continue;
        }
        let Ok(Some(target)) = doc.query_selector(&selector) else {
            continue;
        };
        let text = element_text(doc, uid(target));
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !text.is_empty() {
            parts.push(text);
        }
    }
    let label = parts.join(" ");
    (!label.is_empty()).then_some(label)
}

pub fn element_text(doc: &blitz_dom::BaseDocument, node_id: usize) -> String {
    element_text_inner(doc, node_id, false)
}

/// [`element_text`] without the text of descendants with
/// `aria-hidden="true"`, which an accessible name leaves out (accname 1.2
/// §4.3.2, step 2A).
pub fn accessible_element_text(doc: &blitz_dom::BaseDocument, node_id: usize) -> String {
    element_text_inner(doc, node_id, true)
}

fn element_text_inner(doc: &blitz_dom::BaseDocument, node_id: usize, skip_hidden: bool) -> String {
    fn is_block_boundary_tag(tag: &str) -> bool {
        matches!(
            tag,
            "br" | "div"
                | "p"
                | "li"
                | "ul"
                | "ol"
                | "blockquote"
                | "section"
                | "article"
                | "header"
                | "footer"
                | "nav"
                | "aside"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "table"
                | "tr"
                | "td"
                | "th"
                | "pre"
                | "figure"
                | "hr"
        )
    }

    fn push_separator(out: &mut String) {
        if !out.is_empty() && !out.ends_with(|c: char| c.is_whitespace()) {
            out.push(' ');
        }
    }

    fn walk(
        doc: &blitz_dom::BaseDocument,
        id: usize,
        depth: usize,
        skip_hidden: bool,
        out: &mut String,
    ) {
        if depth >= MAX_DOM_DEPTH {
            return;
        }
        let Some(node) = doc.get_node(crate::blitz_adapter::bid(id)) else {
            return;
        };
        if let blitz_dom::node::NodeData::Text(t) = &node.data {
            out.push_str(&t.content);
        }
        for &child_id in &node.children {
            if let Some(child) = doc.get_node(child_id) {
                if let blitz_dom::node::NodeData::Element(el) = &child.data {
                    if skip_hidden
                        && get_attr(el, "aria-hidden")
                            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
                    {
                        continue;
                    }
                    if is_block_boundary_tag(&el.name.local) {
                        push_separator(out);
                    }
                }
            }
            walk(
                doc,
                crate::blitz_adapter::uid(child_id),
                depth + 1,
                skip_hidden,
                out,
            );
        }
    }
    let mut out = String::new();
    walk(doc, node_id, 0, skip_hidden, &mut out);
    out
}

/// Extract a `usvg::Tree` for an inline `<svg>` element, if Blitz parsed one.
///
/// Blitz parses inline `<svg>` elements during layout construction and
/// stores the result on `ElementData::image_data()`. Since blitz-dom 0.3
/// that tree is a `usvg` 0.50 tree, while `krilla-svg` (which draws it into
/// the PDF) is built on an older `usvg`, so the two `Tree` types are
/// distinct. Re-parse the exact source Blitz parsed (`Node::svg_source`,
/// with `currentColor` already resolved) with fulgur's own `usvg` and
/// sandboxed options instead. Only elements Blitz parsed successfully are
/// considered, so behaviour matches the old shared-tree path.
pub(crate) fn extract_inline_svg_tree(
    node: &blitz_dom::Node,
    fonts: &crate::svg::SvgFonts<'_>,
) -> Option<std::sync::Arc<usvg::Tree>> {
    use blitz_dom::node::ImageData;
    if !matches!(node.element_data()?.image_data()?, ImageData::Svg(_)) {
        return None;
    }
    let source = node.svg_source();
    usvg::Tree::from_str(&source, &fonts.sandboxed_options())
        .ok()
        .map(std::sync::Arc::new)
}

/// Inspect a node's computed `content` property and return the first `Image`
/// variant's URL as an owned `String` if the content is a single
/// `url(...)` / `image-set(url(...))` item.
///
/// This works for both pseudo-element nodes (`::before` / `::after`) and normal
/// element nodes — the underlying `primary_styles().get_counters().content`
/// path is the same for both.
///
/// This exists because `blitz-dom` 0.2.4 does not materialize `content: url(...)`
/// into a child image node — the match arm in
/// `blitz-dom/src/layout/construct.rs` for non-`String` ContentItem variants is
/// a TODO. fulgur bypasses that by reading the stylo computed value directly
/// and constructing an `ImageRender` itself (see `convert::build_pseudo_image`
/// and the normal-element `content: url()` path in `convert::convert_node_inner`).
///
/// Scope: only single-item content is matched (per the fulgur-ai3 design scope
/// — multi-item content that mixes text + image is out-of-scope). The URL is
/// returned owned because `primary_styles()` yields a short-lived borrow guard
/// that cannot outlive this function; callers normalize it (e.g. via
/// `convert::extract_asset_name`) before querying `AssetBundle`.
pub fn extract_content_image_url(node: &blitz_dom::Node) -> Option<String> {
    use style::values::generics::counters::{Content, ContentItem};
    let styles = node.primary_styles()?;
    let content = &styles.get_counters().content;
    let item_data = match content {
        Content::Items(item_data) => item_data,
        _ => return None,
    };
    // Only inspect the "main" items (before `alt_start`). Content after
    // `alt_start` is alt-text in CSS Level 3 Content.
    let main = &item_data.items[..item_data.alt_start];
    if main.len() != 1 {
        return None;
    }
    match &main[0] {
        ContentItem::Image(img) => extract_url_from_stylo_image(img).map(|s| s.to_string()),
        _ => None,
    }
}

/// Unwrap a `style::values::computed::image::Image` into a URL string when it
/// is an `Image::Url(ComputedUrl)` — or `image-set(...)` that selects one.
///
/// `image-set(...)` note: stylo tracks `selected_index` on `GenericImageSet`,
/// picking a specific candidate at computed-value time based on device pixel
/// ratio. We follow that index and then recurse once into the selected item's
/// own `Image`. Stylo does not produce nested image-sets in practice, so a
/// shallow recursion is sufficient.
fn extract_url_from_stylo_image(image: &style::values::computed::image::Image) -> Option<&str> {
    use style::url::ComputedUrl;
    use style::values::generics::image::Image as StyloImage;
    match image {
        StyloImage::Url(ComputedUrl::Valid(url)) => Some(url.as_str()),
        StyloImage::Url(ComputedUrl::Invalid(s)) => Some(s.as_str()),
        StyloImage::ImageSet(image_set) => {
            let idx = image_set.selected_index;
            let item = image_set.items.get(idx)?;
            extract_url_from_stylo_image(&item.image)
        }
        _ => None,
    }
}

/// Extract the CSS `vertical-align` value from a node's computed styles and
/// map it to fulgur's `VerticalAlign` enum.
pub fn extract_vertical_align(node: &blitz_dom::Node) -> crate::paragraph::VerticalAlign {
    use crate::paragraph::VerticalAlign;
    use crate::units::F32Units;
    let Some(styles) = node.primary_styles() else {
        return VerticalAlign::Baseline;
    };
    // Stylo 0.24 implements `vertical-align` as a shorthand for
    // `alignment-baseline` + `baseline-shift` (CSS Inline 3). A non-zero
    // shift (sub/super/top/bottom/<length>) wins; otherwise the alignment
    // baseline decides.
    use style::values::computed::box_::AlignmentBaseline as AB;
    use style::values::generics::box_::{BaselineShift, BaselineShiftKeyword as K};
    match styles.slow_clone_baseline_shift() {
        BaselineShift::Keyword(kw) => match kw {
            K::Sub => VerticalAlign::Sub,
            K::Super => VerticalAlign::Super,
            K::Top => VerticalAlign::Top,
            K::Bottom => VerticalAlign::Bottom,
            K::Center => VerticalAlign::Middle,
        },
        BaselineShift::Length(lp) if !style::Zero::is_zero(&lp) => {
            if let Some(pct) = lp.to_percentage() {
                VerticalAlign::Percent(pct.0)
            } else {
                // `.px()` here is parley/stylo's CSS-px scalar. Drawables
                // consume pt, so convert. For calc() with percentage
                // components the basis-0 resolve silently drops them —
                // acceptable because calc() on vertical-align is rare.
                let px = lp.resolve(style::values::computed::Length::new(0.0)).px();
                VerticalAlign::Length(px.as_px().in_pt())
            }
        }
        BaselineShift::Length(_) => match styles.clone_alignment_baseline() {
            AB::Middle => VerticalAlign::Middle,
            AB::TextTop => VerticalAlign::TextTop,
            AB::TextBottom => VerticalAlign::TextBottom,
            #[allow(unreachable_patterns)]
            _ => VerticalAlign::Baseline,
        },
    }
}

/// Resolved multicol container properties.
///
/// Only populated when at least one of `column-count` or `column-width` is
/// non-auto, matching the CSS definition of a multicol container.
///
/// ## stylo engine caveat
///
/// `stylo 0.8.0` gates `column-rule-*` and `column-fill` to its gecko engine,
/// and blitz uses the servo engine, so those properties are *not* exposed on
/// `ComputedValues`. A future custom-CSS-parser layer (planned for phase A-4)
/// will read them directly from the stylesheet source. This struct covers the
/// engine-available subset only.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MulticolProps {
    /// `column-count: N` as `Some(N)`, `auto` as `None`.
    pub column_count: Option<u32>,
    /// `column-width` in CSS pixels, or `None` for `auto`.
    pub column_width: Option<f32>,
    /// `column-gap` in CSS pixels. The CSS default `normal` is resolved to
    /// `1em` here per CSS Multi-column Level 1, so callers never see 0 for
    /// an unset property.
    pub column_gap: f32,
}

/// Extract multicol container properties from a node.
///
/// Returns `None` when the node is not a multicol container (i.e. both
/// `column-count` and `column-width` are `auto`).
/// Cheap check: is this node a multicol container?
///
/// Uses stylo's `ComputedValues::is_multicol` (`column-width` or
/// `column-count` non-auto). Prefer this over `extract_multicol_props` when
/// only the bool is needed — it avoids the `clone_column_*` calls used to
/// build the struct.
pub fn is_multicol_container(node: &blitz_dom::Node) -> bool {
    node.primary_styles()
        .map(|s| s.get_column().is_multicol())
        .unwrap_or(false)
}

pub fn extract_multicol_props(node: &blitz_dom::Node) -> Option<MulticolProps> {
    use style::values::computed::length::{
        NonNegativeLengthOrAuto, NonNegativeLengthPercentageOrNormal,
    };
    use style::values::generics::column::ColumnCount;

    let styles = node.primary_styles()?;
    if !styles.get_column().is_multicol() {
        return None;
    }

    let column_count = match styles.slow_clone_column_count() {
        ColumnCount::Integer(n) => Some(n.0.max(1) as u32),
        ColumnCount::Auto => None,
    };

    let column_width = match styles.slow_clone_column_width() {
        NonNegativeLengthOrAuto::LengthPercentage(l) => Some(l.px()),
        NonNegativeLengthOrAuto::Auto => None,
    };

    let column_gap = match styles.slow_clone_column_gap() {
        NonNegativeLengthPercentageOrNormal::LengthPercentage(lp) => {
            lp.0.to_used_value(style::values::computed::Length::new(0.0).into())
                .to_f32_px()
        }
        // CSS Multi-column Level 1 `§4 column-gap`: used value of `normal`
        // is `1em`. Resolve against the element's computed font-size so a
        // column-gap-less multicol still has visual separation.
        NonNegativeLengthPercentageOrNormal::Normal => {
            styles.slow_clone_font_size().used_size().px()
        }
    };

    Some(MulticolProps {
        column_count,
        column_width,
        column_gap,
    })
}

/// Returns true if this node carries `column-span: all`.
///
/// Used by the multicol converter to slice a multicol container into
/// alternating column-group / span-all segments.
pub fn has_column_span_all(node: &blitz_dom::Node) -> bool {
    let Some(styles) = node.primary_styles() else {
        return false;
    };
    matches!(
        styles.slow_clone_column_span(),
        style::properties::longhands::column_span::computed_value::T::All
    )
}

fn make_qual_name(local: &str) -> blitz_dom::QualName {
    blitz_dom::QualName::new(
        None,
        blitz_dom::ns!(html),
        blitz_dom::LocalName::from(local),
    )
}

/// Name for an attribute on an HTML element. HTML attributes live in the null
/// namespace; blitz-dom 0.3 compares attribute namespaces when matching
/// selectors, so an `html`-namespaced name would never match `[name]`.
fn make_attr_name(local: &str) -> blitz_dom::QualName {
    blitz_dom::QualName::new(None, blitz_dom::ns!(), blitz_dom::LocalName::from(local))
}

/// Create a `<style>` element with the given CSS text, attach it to the DOM,
/// and register it with Stylo. Returns the style node id.
///
/// If `insert_before` is `Some(sibling_id)`, the style element is inserted before
/// that sibling. Otherwise it is appended to `parent_id`.
fn inject_style_node(
    doc: &mut HtmlDocument,
    parent_id: usize,
    css: &str,
    insert_before: Option<usize>,
) -> usize {
    let style_id = {
        let mut mutator = doc.mutate();
        let style_id = mutator.create_element(make_qual_name("style"), vec![]);
        let text_id = mutator.create_text_node(css);
        if let Some(sibling) = insert_before {
            mutator.insert_nodes_before(crate::blitz_adapter::bid(sibling), &[style_id]);
        } else {
            mutator.append_children(crate::blitz_adapter::bid(parent_id), &[style_id]);
        }
        mutator.append_children(style_id, &[text_id]);
        style_id
    };
    doc.upsert_stylesheet_for_node(style_id);
    crate::blitz_adapter::uid(style_id)
}

/// Collect `(table_id, caption_id)` pairs for every `<table>` that has a
/// direct `<caption>` child. Only the first caption per table is returned
/// (per CSS the table generates at most one caption box; additional
/// captions are rare and out of scope).
fn collect_caption_tables(doc: &HtmlDocument) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let root = doc.root_element().id;
    collect_caption_tables_recursive(doc, crate::blitz_adapter::uid(root), 0, &mut out);
    out
}

fn collect_caption_tables_recursive(
    doc: &HtmlDocument,
    node_id: usize,
    depth: usize,
    out: &mut Vec<(usize, usize)>,
) {
    if depth >= MAX_DOM_DEPTH {
        return;
    }
    let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) else {
        return;
    };
    let is_table = node
        .element_data()
        .is_some_and(|el| (&el.name.local) == "table");
    if is_table {
        if let Some(&caption_id) = node.children.iter().find(|&&child_id| {
            doc.get_node(child_id)
                .and_then(|c| c.element_data())
                .is_some_and(|el| (&el.name.local) == "caption")
        }) {
            out.push((node_id, crate::blitz_adapter::uid(caption_id)));
        }
    }
    let children = node.children.clone();
    for child_id in children {
        collect_caption_tables_recursive(doc, crate::blitz_adapter::uid(child_id), depth + 1, out);
    }
}

/// Restructures `<table><caption>` so Blitz can lay the caption out.
///
/// blitz-dom drops any non-table-typed child of a `<table>` during box
/// construction (`layout/table.rs` "Probably a table caption: ignore"),
/// leaving the caption with a 0×0 box and no shaped text — so it never
/// renders. This pass, which runs before `resolve()`, moves the caption
/// out of the table and wraps `caption` + `table` in a `width:fit-content`
/// block container. The caption then becomes an ordinary block flow box
/// that Blitz constructs and lays out normally, and the standard
/// convert / paginate / render path picks it up with no further changes.
/// See `docs/plans/2026-06-17-table-caption-redesign.md`.
pub struct CaptionRestructurePass;

impl DomPass for CaptionRestructurePass {
    fn apply(&self, doc: &mut HtmlDocument, _ctx: &PassContext<'_>) {
        let pairs = collect_caption_tables(doc);
        if pairs.is_empty() {
            return;
        }
        // `caption-side` and `display` are computed (cascaded) styles, so
        // resolve once to read them. This pass runs before the engine's own
        // `resolve()`, which re-resolves the restructured tree afterwards; the
        // extra resolve is paid only when the document actually contains a
        // captioned table.
        resolve(doc);
        for (table_id, caption_id) in pairs {
            // Respect a cascade that hides the caption or its table
            // (fulgur-uoao). Blitz drops a non-table-typed child of `<table>`
            // during box construction, so a *skipped* caption simply stays
            // unrendered — exactly what a hidden caption / hidden table should
            // do. Restructuring would instead lift the caption into a visible
            // in-flow wrapper and leak text the cascade meant to hide. We read
            // the cascade *before* moving the caption, so a selector that only
            // matches in the original tree (e.g. `table > caption { visibility:
            // hidden }`) is still honoured here even though the move would later
            // break it. Skip on `display: none` (caption or table) and on a
            // `visibility: hidden` / `collapse` caption or table.
            if display_is_none(doc, table_id)
                || display_is_none(doc, caption_id)
                || visibility_is_hidden(doc, table_id)
                || visibility_is_hidden(doc, caption_id)
            {
                continue;
            }
            // Only override the UA `display: table-caption`; an explicit author
            // display (e.g. `caption { display: block }`) is already non-table
            // so Stylo will not re-wrap it, and clobbering it would lose the
            // author's cascade intent.
            let force_block = caption_display_is_table_caption(doc, caption_id);
            // `caption-side` only applies to `display: table-caption`. For an
            // author override to a non-table-caption display it does not apply,
            // so the caption keeps source order (before the table) — hence the
            // gate on `force_block`.
            let on_bottom = force_block && caption_side_is_bottom(doc, caption_id);
            let table_pct = table_percentage_width(doc, table_id);
            // The caption is in the table's language: the wrapper takes the
            // table's `lang`, so the moved caption keeps it.
            let table_lang = doc
                .get_node(crate::blitz_adapter::bid(table_id))
                .and_then(|n| n.element_data())
                .and_then(|el| get_attr(el, "lang"))
                .map(str::to_string);
            let mut mutator = doc.mutate();
            let wrapper_id = mutator.create_element(make_qual_name("div"), vec![]);
            mutator.set_style_property(wrapper_id, "display", "block");
            if let Some(lang) = table_lang {
                mutator.set_attribute(wrapper_id, make_qual_name("lang"), &lang);
            }
            if let Some(pct) = table_pct {
                // A percentage width (`width:100%` report tables) refers to the
                // table's containing block. Inside a `fit-content` wrapper it
                // would resolve against the shrink-wrapped wrapper instead, and
                // the table collapses to its content width (Taffy in blitz-dom
                // 0.3 sizes the wrapper from the table's auto width). Move the
                // percentage to the wrapper, which now has the original
                // containing block, and let the table fill the wrapper.
                mutator.set_style_property(wrapper_id, "width", &format!("{}%", pct * 100.0));
                mutator.set_style_property(crate::blitz_adapter::bid(table_id), "width", "100%");
            } else {
                // `fit-content` keeps the wrapper at the table's width when the
                // caption is narrower; a wider caption clamps to the available
                // (page) width and wraps.
                mutator.set_style_property(wrapper_id, "width", "fit-content");
            }
            // Override the UA `display: table-caption` so the moved caption
            // is a plain block (otherwise Stylo wraps it in an anonymous
            // table box again).
            if force_block {
                mutator.set_style_property(
                    crate::blitz_adapter::bid(caption_id),
                    "display",
                    "block",
                );
            }
            // Put the wrapper where the table was, then move caption + table
            // into it. `caption-side: top` (default) → caption first;
            // `bottom` → table first.
            mutator.replace_node_with(crate::blitz_adapter::bid(table_id), &[wrapper_id]);
            if on_bottom {
                mutator.append_children(
                    wrapper_id,
                    &[
                        crate::blitz_adapter::bid(table_id),
                        crate::blitz_adapter::bid(caption_id),
                    ],
                );
            } else {
                mutator.append_children(
                    wrapper_id,
                    &[
                        crate::blitz_adapter::bid(caption_id),
                        crate::blitz_adapter::bid(table_id),
                    ],
                );
            }
        }
    }
}

/// The table's computed `width` as a fraction when it is a pure percentage
/// (`width: 100%` → `Some(1.0)`); `None` for `auto`, lengths and mixed `calc()`.
fn table_percentage_width(doc: &HtmlDocument, table_id: usize) -> Option<f32> {
    use ::style::values::generics::length::GenericSize;
    let styles = doc
        .get_node(crate::blitz_adapter::bid(table_id))?
        .primary_styles()?;
    match styles.slow_clone_width() {
        GenericSize::LengthPercentage(lp) => lp.0.to_percentage().map(|p| p.0),
        _ => None,
    }
}

/// Read the resolved `caption-side` of a caption node. Returns `true` for
/// `bottom`, `false` for `top` (the default, also used when styles are
/// unavailable).
fn caption_side_is_bottom(doc: &HtmlDocument, caption_id: usize) -> bool {
    use ::style::values::computed::table::CaptionSide;
    doc.get_node(crate::blitz_adapter::bid(caption_id))
        .and_then(|n| n.primary_styles())
        .is_some_and(|s| s.slow_clone_caption_side() == CaptionSide::Bottom)
}

/// True when the cascade computed `display: none` for `node_id`. A node with
/// no resolved styles is treated as not-hidden — the caption restructure pass
/// only *skips* on an explicit hidden cascade, never on missing styles.
fn display_is_none(doc: &HtmlDocument, node_id: usize) -> bool {
    doc.get_node(crate::blitz_adapter::bid(node_id))
        .and_then(|n| n.primary_styles())
        .is_some_and(|s| s.clone_display().is_none())
}

/// True when the cascade computed a non-`visible` `visibility` (i.e. `hidden`
/// or `collapse`) for `node_id`. Used to keep a `visibility: hidden` table
/// from leaking its caption: fulgur already suppresses such a table's cells,
/// so restructuring would otherwise move the caption into a visible wrapper
/// where it re-inherits `visible` and renders alone (fulgur-uoao).
fn visibility_is_hidden(doc: &HtmlDocument, node_id: usize) -> bool {
    use style::properties::longhands::visibility::computed_value::T as Visibility;
    doc.get_node(crate::blitz_adapter::bid(node_id))
        .and_then(|n| n.primary_styles())
        .is_some_and(|s| s.clone_visibility() != Visibility::Visible)
}

/// True when the caption still carries the UA default `display: table-caption`
/// (the author did not override `display`). Only in that case must the pass
/// force `display: block`; any explicit author display is left intact.
fn caption_display_is_table_caption(doc: &HtmlDocument, caption_id: usize) -> bool {
    use ::style::values::specified::box_::Display;
    doc.get_node(crate::blitz_adapter::bid(caption_id))
        .and_then(|n| n.primary_styles())
        .is_some_and(|s| s.clone_display() == Display::TableCaption)
}

#[cfg(test)]
mod caption_restructure_tests {
    use super::*;

    /// `(table_id, caption_id)` lookup by element local name, for asserting
    /// `collect_caption_tables` returns the structurally-correct pairs without
    /// hard-coding Blitz node ids.
    fn tag_of(doc: &HtmlDocument, id: usize) -> Option<String> {
        doc.get_node(crate::blitz_adapter::bid(id))
            .and_then(|n| n.element_data())
            .map(|el| (*el.name.local).to_string())
    }

    #[test]
    fn collect_caption_tables_finds_direct_caption_child() {
        let doc = parse(
            r#"<html><body>
                 <table><caption>C</caption><tbody><tr><td>x</td></tr></tbody></table>
               </body></html>"#,
            600.0,
            &[],
        );
        let pairs = collect_caption_tables(&doc);
        assert_eq!(pairs.len(), 1, "exactly one captioned table");
        let (table_id, caption_id) = pairs[0];
        assert_eq!(tag_of(&doc, table_id).as_deref(), Some("table"));
        assert_eq!(tag_of(&doc, caption_id).as_deref(), Some("caption"));
    }

    #[test]
    fn collect_caption_tables_returns_only_first_caption() {
        let doc = parse(
            r#"<html><body>
                 <table><caption>FIRST</caption><caption>SECOND</caption>
                   <tbody><tr><td>x</td></tr></tbody></table>
               </body></html>"#,
            600.0,
            &[],
        );
        let pairs = collect_caption_tables(&doc);
        // One pair per table even with two captions: the first child caption.
        assert_eq!(pairs.len(), 1);
        // The collected caption must be the *first* one in document order.
        let (_table_id, caption_id) = pairs[0];
        let first_caption_text = doc
            .get_node(crate::blitz_adapter::bid(caption_id))
            .map(|n| n.children.len())
            .unwrap_or(0);
        assert!(first_caption_text > 0, "first caption has a text child");
    }

    #[test]
    fn collect_caption_tables_ignores_table_without_caption() {
        let doc = parse(
            r#"<html><body>
                 <table><tbody><tr><td>x</td></tr></tbody></table>
               </body></html>"#,
            600.0,
            &[],
        );
        assert!(collect_caption_tables(&doc).is_empty());
    }

    #[test]
    fn collect_caption_tables_handles_nested_tables() {
        // A caption inside an outer table's cell belongs to the inner table,
        // not the outer one. Both captioned tables must be collected.
        let doc = parse(
            r#"<html><body>
                 <table><caption>OUTER</caption><tbody><tr><td>
                   <table><caption>INNER</caption><tbody><tr><td>x</td></tr></tbody></table>
                 </td></tr></tbody></table>
               </body></html>"#,
            600.0,
            &[],
        );
        let pairs = collect_caption_tables(&doc);
        assert_eq!(pairs.len(), 2, "both outer and inner captioned tables");
        for (table_id, caption_id) in pairs {
            assert_eq!(tag_of(&doc, table_id).as_deref(), Some("table"));
            assert_eq!(tag_of(&doc, caption_id).as_deref(), Some("caption"));
        }
    }

    #[test]
    fn collect_caption_tables_recursive_respects_depth_limit() {
        // Beyond MAX_DOM_DEPTH the walk bails out, so a caption nested deeper
        // than the limit is not collected. Build a chain just past the cap.
        let mut html = String::from("<html><body>");
        for _ in 0..(MAX_DOM_DEPTH + 5) {
            html.push_str("<div>");
        }
        html.push_str("<table><caption>DEEP</caption><tbody><tr><td>x</td></tr></tbody></table>");
        for _ in 0..(MAX_DOM_DEPTH + 5) {
            html.push_str("</div>");
        }
        html.push_str("</body></html>");
        let doc = parse(&html, 600.0, &[]);
        // The deeply-buried caption is past the recursion cap → not collected.
        assert!(
            collect_caption_tables(&doc).is_empty(),
            "caption nested past MAX_DOM_DEPTH must not be collected"
        );
    }

    #[test]
    fn caption_side_is_bottom_reads_computed_value() {
        for (side, expect_bottom) in [("top", false), ("bottom", true)] {
            let mut doc = parse(
                &format!(
                    r#"<html><head><style>caption {{ caption-side: {side}; }}</style></head>
                       <body><table><caption>C</caption>
                         <tbody><tr><td>x</td></tr></tbody></table></body></html>"#
                ),
                600.0,
                &[],
            );
            resolve(&mut doc);
            let (_table_id, caption_id) = collect_caption_tables(&doc)[0];
            assert_eq!(
                caption_side_is_bottom(&doc, caption_id),
                expect_bottom,
                "caption-side: {side}"
            );
        }
    }

    #[test]
    fn caption_side_is_bottom_defaults_to_top() {
        let mut doc = parse(
            r#"<html><body><table><caption>C</caption>
                 <tbody><tr><td>x</td></tr></tbody></table></body></html>"#,
            600.0,
            &[],
        );
        resolve(&mut doc);
        let (_table_id, caption_id) = collect_caption_tables(&doc)[0];
        assert!(
            !caption_side_is_bottom(&doc, caption_id),
            "default caption-side is top"
        );
    }

    #[test]
    fn display_is_none_detects_author_hidden_caption() {
        // Caption hidden, table visible: blitz resolves the caption's own
        // cascade (its box is dropped, but the style is still computed), so
        // the pass can see the author `display: none`.
        let mut doc = parse(
            r#"<html><head><style>caption { display: none; }</style></head>
               <body><table><caption>C</caption>
                 <tbody><tr><td>x</td></tr></tbody></table></body></html>"#,
            600.0,
            &[],
        );
        resolve(&mut doc);
        let (_table_id, caption_id) = collect_caption_tables(&doc)[0];
        assert!(display_is_none(&doc, caption_id), "author-hidden caption");
    }

    #[test]
    fn display_is_none_detects_hidden_table() {
        // Table hidden: the table's own style resolves to `display: none`,
        // which is what the pass keys off to skip restructuring (leaving the
        // caption inside the hidden subtree, where blitz drops it).
        let mut doc = parse(
            r#"<html><head><style>table { display: none; }</style></head>
               <body><table><caption>C</caption>
                 <tbody><tr><td>x</td></tr></tbody></table></body></html>"#,
            600.0,
            &[],
        );
        resolve(&mut doc);
        let (table_id, _caption_id) = collect_caption_tables(&doc)[0];
        assert!(display_is_none(&doc, table_id), "hidden table");
    }

    #[test]
    fn display_is_none_false_for_visible_nodes() {
        let mut doc = parse(
            r#"<html><body><table><caption>C</caption>
                 <tbody><tr><td>x</td></tr></tbody></table></body></html>"#,
            600.0,
            &[],
        );
        resolve(&mut doc);
        let (table_id, caption_id) = collect_caption_tables(&doc)[0];
        assert!(!display_is_none(&doc, caption_id));
        assert!(!display_is_none(&doc, table_id));
    }

    #[test]
    fn visibility_is_hidden_detects_hidden_and_collapse_tables() {
        for value in ["hidden", "collapse"] {
            let mut doc = parse(
                &format!(
                    r#"<html><head><style>table {{ visibility: {value}; }}</style></head>
                       <body><table><caption>C</caption>
                         <tbody><tr><td>x</td></tr></tbody></table></body></html>"#
                ),
                600.0,
                &[],
            );
            resolve(&mut doc);
            let (table_id, _caption_id) = collect_caption_tables(&doc)[0];
            assert!(
                visibility_is_hidden(&doc, table_id),
                "visibility: {value} must count as hidden"
            );
        }
    }

    #[test]
    fn visibility_is_hidden_false_for_visible_table() {
        let mut doc = parse(
            r#"<html><body><table><caption>C</caption>
                 <tbody><tr><td>x</td></tr></tbody></table></body></html>"#,
            600.0,
            &[],
        );
        resolve(&mut doc);
        let (table_id, _caption_id) = collect_caption_tables(&doc)[0];
        assert!(!visibility_is_hidden(&doc, table_id));
    }

    #[test]
    fn caption_display_is_table_caption_distinguishes_ua_default_from_override() {
        // UA default: no author display → table-caption.
        let mut ua = parse(
            r#"<html><body><table><caption>C</caption>
                 <tbody><tr><td>x</td></tr></tbody></table></body></html>"#,
            600.0,
            &[],
        );
        resolve(&mut ua);
        let (_t, cap) = collect_caption_tables(&ua)[0];
        assert!(
            caption_display_is_table_caption(&ua, cap),
            "UA default caption display is table-caption"
        );

        // Author override: `caption { display: block }` is no longer
        // table-caption, so the pass must not clobber it.
        let mut overridden = parse(
            r#"<html><head><style>caption { display: block; }</style></head>
               <body><table><caption>C</caption>
                 <tbody><tr><td>x</td></tr></tbody></table></body></html>"#,
            600.0,
            &[],
        );
        resolve(&mut overridden);
        let (_t2, cap2) = collect_caption_tables(&overridden)[0];
        assert!(
            !caption_display_is_table_caption(&overridden, cap2),
            "author display:block is not the UA table-caption default"
        );
    }
}

/// Injects CSS text as a `<style>` element into the document's `<head>`.
pub struct InjectCssPass {
    pub css: String,
}

impl DomPass for InjectCssPass {
    fn apply(&self, doc: &mut HtmlDocument, _ctx: &PassContext<'_>) {
        if self.css.is_empty() {
            return;
        }

        // Find or create <head>
        let head_id = match find_element_by_tag(doc, "head") {
            Some(id) => id,
            None => {
                // Create <head> as first child of <html>
                let html_id = doc.root_element().id;
                let mut mutator = doc.mutate();
                let head_id = mutator.create_element(make_qual_name("head"), vec![]);
                let children = mutator.child_ids(html_id);
                if let Some(&first_child) = children.first() {
                    mutator.insert_nodes_before(first_child, &[head_id]);
                } else {
                    mutator.append_children(html_id, &[head_id]);
                }
                drop(mutator);
                crate::blitz_adapter::uid(head_id)
            }
        };

        inject_style_node(doc, head_id, &self.css, None);
    }
}

use crate::gcpm::bookmark::{BookmarkLevel, BookmarkMapping};
use crate::gcpm::counter::{CounterState, format_counter, format_counter_chain};
use crate::gcpm::running::{RunningElementStore, serialize_node};
use crate::gcpm::string_set::{StringSetEntry, StringSetStore, extract_text_content};
use crate::gcpm::{
    ContentCounterMapping, ContentItem, CounterMapping, CounterOp, ParsedSelector, PseudoElement,
    RunningMapping, StaticContentMapping, StringSetMapping, StringSetValue, TargetUrl,
};
use std::cell::RefCell;
use std::collections::BTreeMap;

fn target_href<'a>(
    url: &'a TargetUrl,
    element: Option<&'a blitz_dom::node::ElementData>,
) -> Option<&'a str> {
    match url {
        TargetUrl::Attr(name) => element.and_then(|el| get_attr(el, name.as_str())),
        TargetUrl::Literal(s) => Some(s.as_str()),
    }
}

/// Returns true for elements that should never be walked for GCPM detection
/// (head, script, style, etc.) — they contain no user-visible content.
fn is_non_visual_tag(tag: &str) -> bool {
    matches!(
        tag,
        "head" | "script" | "style" | "link" | "meta" | "title" | "noscript"
    )
}

/// Check whether a `ParsedSelector` (simple class/id/tag selector) matches the given element.
fn selector_matches(selector: &ParsedSelector, elem: &blitz_dom::node::ElementData) -> bool {
    match selector {
        ParsedSelector::Class(name) => get_attr(elem, "class")
            .is_some_and(|cls| cls.split_whitespace().any(|c| c == name.as_str())),
        ParsedSelector::Id(name) => get_attr(elem, "id") == Some(name.as_str()),
        ParsedSelector::Tag(name) => (*elem.name.local).eq_ignore_ascii_case(name),
    }
}

/// Extracts running elements from the DOM and stores their serialized HTML.
pub struct RunningElementPass {
    mappings: Vec<RunningMapping>,
    store: RefCell<RunningElementStore>,
}

impl RunningElementPass {
    pub fn new(mappings: Vec<RunningMapping>) -> Self {
        Self {
            mappings,
            store: RefCell::new(RunningElementStore::new()),
        }
    }

    pub fn into_running_store(self) -> RunningElementStore {
        self.store.into_inner()
    }
}

impl DomPass for RunningElementPass {
    fn apply(&self, doc: &mut HtmlDocument, ctx: &PassContext<'_>) {
        if self.mappings.is_empty() {
            return;
        }
        let root = doc.root_element();
        let root_id = root.id;
        self.walk_tree(doc, crate::blitz_adapter::uid(root_id), 0);
        self.hide_in_body(doc, ctx);
    }
}

/// Attribute set on every registered running element, matched by
/// [`RUNNING_HIDE_CSS`].
const RUNNING_ATTR: &str = "data-fulgur-running";

/// Takes running elements out of the body. AssetBundle and `<link>` CSS get
/// this from `cleaned_css` (`position: running()` becomes `display: none`),
/// but the text of an inline `<style>` is never rewritten, so without it a
/// running element declared there is drawn in its margin box and in the body.
const RUNNING_HIDE_CSS: &str = "[data-fulgur-running]{display:none !important}";

impl RunningElementPass {
    /// Marks each registered element with [`RUNNING_ATTR`] and injects
    /// [`RUNNING_HIDE_CSS`]. Runs after `walk_tree`, so the serialized HTML
    /// kept for the margin boxes does not carry the attribute.
    fn hide_in_body(&self, doc: &mut HtmlDocument, ctx: &PassContext<'_>) {
        let node_ids: Vec<usize> = self.store.borrow().node_ids().collect();
        if node_ids.is_empty() {
            return;
        }
        for node_id in node_ids {
            // Through the mutator, so the element is restyled (see CounterPass).
            if doc
                .get_node(crate::blitz_adapter::bid(node_id))
                .is_some_and(|n| n.element_data().is_some())
            {
                doc.mutate().set_attribute(
                    crate::blitz_adapter::bid(node_id),
                    make_attr_name(RUNNING_ATTR),
                    "",
                );
            }
        }
        InjectCssPass {
            css: RUNNING_HIDE_CSS.to_string(),
        }
        .apply(doc, ctx);
    }

    fn walk_tree(&self, doc: &HtmlDocument, node_id: usize, depth: usize) {
        if depth >= MAX_DOM_DEPTH {
            return;
        }
        let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) else {
            return;
        };

        if let Some(elem) = node.element_data() {
            if is_non_visual_tag(&elem.name.local) {
                return;
            }
            if let Some(running_name) = self.find_running_name(elem) {
                let html = serialize_node(doc, node_id);
                self.store
                    .borrow_mut()
                    .register(node_id, running_name, html);
                // Running elements are removed from flow — don't recurse.
                return;
            }
        }

        for &child_id in &node.children {
            self.walk_tree(doc, crate::blitz_adapter::uid(child_id), depth + 1);
        }
    }

    /// Picks the winning `position: running(name)` mapping for `elem` by
    /// specificity, then by `self.mappings` position (later wins ties) —
    /// see fulgur-smlr. The enumerate index doubles as the source-order
    /// key without needing a separate field on `RunningMapping`.
    fn find_running_name(&self, elem: &blitz_dom::node::ElementData) -> Option<String> {
        self.mappings
            .iter()
            .enumerate()
            .filter(|(_, m)| selector_matches(&m.parsed, elem))
            .max_by_key(|(i, m)| (crate::gcpm::specificity(&m.parsed), *i))
            .map(|(_, m)| m.running_name.clone())
    }
}

/// Extracts string-set values from the DOM by walking the tree and resolving text content.
pub struct StringSetPass {
    mappings: Vec<StringSetMapping>,
    store: RefCell<StringSetStore>,
    /// Running map `name -> latest value` updated as the DOM walk
    /// encounters string-set assignments. Snapshotted into
    /// `node_snapshots` at every visited element so `BookmarkPass` can
    /// resolve `string(name)` at the element's DOM position. Only built
    /// when `record_node_snapshots` is enabled — it has no other consumer,
    /// so the default render path leaves it empty. On the bookmark path its
    /// aggregate byte size is bounded by [`crate::MAX_STRING_SNAPSHOT_BYTES`]
    /// (the budget its per-node clones feed) via `running_bytes`.
    running: RefCell<BTreeMap<String, String>>,
    /// Running total of `name` + `value` bytes retained in `running`,
    /// enforcing the [`crate::MAX_STRING_SNAPSHOT_BYTES`] budget so folding
    /// many *distinct* named strings on one element cannot accumulate
    /// unbounded memory in the running map itself (a folding-DoS sink the
    /// store and snapshot budgets do not cover).
    running_bytes: std::cell::Cell<usize>,
    /// Per-node snapshot of `running` taken at every visited element
    /// after that element's own string-set assignment (if any) has been
    /// applied. Only populated when `record_node_snapshots` is enabled.
    /// Empty otherwise, including when `apply` did not visit any nodes
    /// (e.g. `mappings` is empty).
    node_snapshots: RefCell<BTreeMap<usize, BTreeMap<String, String>>>,
    /// Gate for `node_snapshots`. Mirrors `CounterPass`. Off by default
    /// so renders that do not emit bookmarks skip the per-element clone.
    record_node_snapshots: bool,
    /// Running total of string bytes stored across all `node_snapshots`,
    /// enforcing the [`crate::MAX_STRING_SNAPSHOT_BYTES`] budget so per-node
    /// snapshots of attacker-controlled named-string values cannot accumulate
    /// unbounded memory (see the recording site in `walk_tree`). String twin of
    /// `CounterPass::snapshot_entries`.
    snapshot_bytes: std::cell::Cell<usize>,
}

impl StringSetPass {
    pub fn new(mappings: Vec<StringSetMapping>) -> Self {
        Self {
            mappings,
            store: RefCell::new(StringSetStore::new()),
            running: RefCell::new(BTreeMap::new()),
            running_bytes: std::cell::Cell::new(0),
            node_snapshots: RefCell::new(BTreeMap::new()),
            record_node_snapshots: false,
            snapshot_bytes: std::cell::Cell::new(0),
        }
    }

    /// Enable per-node string-set snapshot recording. Required when a
    /// downstream `BookmarkPass` resolves `string(name)` inside
    /// `bookmark-label` (fulgur-70c). Off by default to avoid the
    /// per-element clone overhead on renders that don't emit bookmarks.
    pub fn with_snapshot_recording(mut self) -> Self {
        self.record_node_snapshots = true;
        self
    }

    pub fn into_store(self) -> StringSetStore {
        self.store.into_inner()
    }

    /// Take ownership of the per-node string-set snapshot map. Mirrors
    /// `CounterPass::take_node_snapshots`. Empty if snapshot recording
    /// was not enabled, if `apply` did not visit any nodes, or if this
    /// method has already been called once — call before `into_store`.
    pub fn take_node_snapshots(&self) -> BTreeMap<usize, BTreeMap<String, String>> {
        std::mem::take(&mut *self.node_snapshots.borrow_mut())
    }

    /// Total `name` + `value` bytes retained in the live `running` map.
    /// Test-only observability for the running-map memory budget: `running`
    /// has no public accessor and its only consumer (the per-node snapshot
    /// clone) is separately capped, so this is the honest window onto the
    /// running map's own peak retention.
    #[cfg(test)]
    fn running_retained_bytes(&self) -> usize {
        self.running
            .borrow()
            .iter()
            .map(|(name, value)| name.len() + value.len())
            .sum()
    }

    /// Number of live entries in the `running` map. Test-only: the byte-budget
    /// bounds entry *count* (via the per-entry overhead charge) as well as
    /// payload bytes, so a near-zero-value flood cannot retain unbounded map
    /// entries.
    #[cfg(test)]
    fn running_len(&self) -> usize {
        self.running.borrow().len()
    }
}

impl DomPass for StringSetPass {
    fn apply(&self, doc: &mut HtmlDocument, _ctx: &PassContext<'_>) {
        if self.mappings.is_empty() {
            return;
        }
        let root = doc.root_element();
        let root_id = root.id;
        self.walk_tree(doc, crate::blitz_adapter::uid(root_id), 0);
    }
}

impl StringSetPass {
    fn walk_tree(&self, doc: &HtmlDocument, node_id: usize, depth: usize) {
        if depth >= MAX_DOM_DEPTH {
            return;
        }
        let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) else {
            return;
        };

        if let Some(elem) = node.element_data() {
            if is_non_visual_tag(&elem.name.local) {
                return;
            }
            // Fold every matching mapping in cascade order. A single
            // element may match multiple `string-set` rules from different
            // selectors (and they may set distinct named strings); the
            // previous "first-match wins" lookup silently dropped the
            // remainder, which is observable from `bookmark-label:
            // string(...)` once snapshots are wired in.
            // `content(text)` resolves the same subtree for every matching
            // rule on this element; extract it once and share across them.
            let mut content_text_cache: Option<String> = None;
            for mapping in self
                .mappings
                .iter()
                .filter(|m| selector_matches(&m.parsed, elem))
            {
                let value = resolve_string_set_values(
                    doc,
                    node_id,
                    elem,
                    &mapping.values,
                    &mut content_text_cache,
                );
                // The running map is only consumed by the
                // `record_node_snapshots`-gated per-node snapshot clone below
                // (no other reader, no pub accessor). On the default path it is
                // dead state, so skip building it entirely — this both avoids a
                // wasted clone and closes the O(M × value_size) folding sink for
                // distinct named strings (`.cN { string-set: sN content(text) }`
                // folded per element) that the store/snapshot budgets do not
                // cover. On the bookmark path, keep it but charge each entry
                // against `MAX_STRING_SNAPSHOT_BYTES` (the budget its clones
                // feed): an entry is dropped once it would push the aggregate
                // past the cap (`string()` for the dropped name degrades to its
                // previous value / "" under adversarial input, matching
                // store/snapshot degradation). Both a *new* name (bounding the
                // distinct-name count M) and an *overwrite* that grows the value
                // are gated — otherwise an attacker admits many names with tiny
                // values, then overwrites each with a large one to bypass the
                // budget entirely (many-name x large-value amplification, PR
                // #584 review). A new name charges `name + value`; an overwrite
                // charges only the value delta (the name is already counted).
                if self.record_node_snapshots {
                    let mut running = self.running.borrow_mut();
                    let projected = match running.get(&mapping.name) {
                        Some(existing) => self
                            .running_bytes
                            .get()
                            .saturating_sub(existing.len())
                            .saturating_add(value.len()),
                        // A new entry is charged a per-record
                        // `STRING_ENTRY_OVERHEAD_BYTES` on top of its payload so
                        // the budget bounds the entry *count* as well as the
                        // bytes — otherwise many distinct names with empty / tiny
                        // values (`.cN { string-set: sN content(text) }` over a
                        // text-less element) would retain up to `budget /
                        // name_len` map entries, each with real per-node
                        // overhead. Mirrors the store / snapshot caps.
                        None => self.running_bytes.get().saturating_add(
                            crate::STRING_ENTRY_OVERHEAD_BYTES + mapping.name.len() + value.len(),
                        ),
                    };
                    if projected <= crate::MAX_STRING_SNAPSHOT_BYTES {
                        self.running_bytes.set(projected);
                        running.insert(mapping.name.clone(), value.clone());
                    }
                }
                self.store.borrow_mut().push(StringSetEntry {
                    name: mapping.name.clone(),
                    value,
                    node_id,
                });
            }
            // Snapshot the running map AFTER this element's own
            // assignment is folded in — bookmark-label on the same
            // element should observe its own string-set value.
            // Mirrors `CounterPass`'s per-node snapshot timing. Gated
            // on `record_node_snapshots` so non-bookmark renders skip
            // the clone (fulgur-70c). The `snapshot_bytes` budget bounds
            // the *aggregate* retained memory across nodes: the running
            // values are attacker-controlled (`content(text)` / `attr()`),
            // so cloning a large value at every one of N nodes is
            // O(N × value_size) memory. Each snapshot is charged its string
            // payload plus a per-snapshot `STRING_ENTRY_OVERHEAD_BYTES`
            // (recording is unconditional per visited element, so an empty
            // running map would otherwise retain ~N near-zero-byte snapshots
            // — bounding the count as well as the bytes). The size is
            // measured BEFORE cloning and the snapshot is skipped when it
            // would push the aggregate past the cap — a hard ceiling that
            // also avoids ever cloning an over-budget map. Once reached,
            // later nodes record nothing (their `string()` in
            // `bookmark-label` degrades to the CSS default "" — acceptable
            // under adversarial input). String twin of the CounterPass
            // `MAX_COUNTER_SNAPSHOT_ENTRIES` guard.
            if self.record_node_snapshots {
                let running = self.running.borrow();
                // Charge a base (the empty-map node_snapshots slot) plus the
                // per-record overhead for EACH cloned (name, value) B-tree entry
                // — the map's entry count equals the number of distinct named
                // strings, so many tiny distinct strings would otherwise retain
                // hundreds of entries per snapshot counted as only their payload.
                let cost: usize = crate::STRING_ENTRY_OVERHEAD_BYTES
                    + running
                        .iter()
                        .map(|(k, v)| crate::STRING_ENTRY_OVERHEAD_BYTES + k.len() + v.len())
                        .sum::<usize>();
                if self.snapshot_bytes.get().saturating_add(cost)
                    <= crate::MAX_STRING_SNAPSHOT_BYTES
                {
                    self.snapshot_bytes.set(self.snapshot_bytes.get() + cost);
                    self.node_snapshots
                        .borrow_mut()
                        .insert(node_id, running.clone());
                }
            }
        }

        // string-set targets stay in document flow — always recurse into children.
        for &child_id in &node.children {
            self.walk_tree(doc, crate::blitz_adapter::uid(child_id), depth + 1);
        }
    }
}

/// Walks the DOM applying counter-reset/increment/set operations and resolves
/// `content: counter()` in ::before/::after pseudo-elements by generating override CSS.
pub struct CounterPass {
    counter_mappings: Vec<CounterMapping>,
    content_mappings: Vec<ContentCounterMapping>,
    state: RefCell<CounterState>,
    generated_css: RefCell<String>,
    counter_id: RefCell<usize>,
    /// Counter ops keyed by node_id, for later use in drawable counter markers.
    ops_by_node: RefCell<Vec<(usize, Vec<CounterOp>)>>,
    /// Counter-state snapshot taken at each visited element after the
    /// element's own `counter-reset` / `counter-increment` / `counter-set`
    /// operations have been applied (Phase 2). Consumed by `BookmarkPass`
    /// to resolve `counter()` inside `bookmark-label`. Only populated when
    /// `record_node_snapshots` is enabled (the default is off, since most
    /// renders do not use `bookmark-label`).
    node_snapshots: RefCell<BTreeMap<usize, BTreeMap<String, Vec<i32>>>>,
    /// Gate for `node_snapshots`: the per-element snapshot clones the
    /// counter map and is only useful when a downstream `BookmarkPass`
    /// will consume it. Engine flips this on via
    /// [`with_snapshot_recording`] when bookmarks are emitted.
    record_node_snapshots: bool,
    /// Running total of counter values stored across all `node_snapshots`,
    /// enforcing the [`crate::MAX_COUNTER_SNAPSHOT_ENTRIES`] budget so
    /// per-node chain snapshots cannot accumulate unbounded memory (see the
    /// recording site in `resolve_node`).
    snapshot_entries: std::cell::Cell<usize>,
    /// Pass-2 cross-reference table built at the end of pass 1. When
    /// present, `target-counter()` / `target-counters()` / `target-text()`
    /// inside `::before` / `::after` `content` resolve against this map.
    /// When absent (pass 1, or single-pass renders without target refs),
    /// those variants substitute short placeholder strings so pass 1 has
    /// *some* width to lay out — width is a rough approximation only, see
    /// [`resolve_content`] and the fulgur-38y2 fixed-point follow-up.
    /// Set exactly once via [`with_anchor_map`] at construction; never
    /// mutated during `apply`, so no interior mutability is needed.
    anchor_map: Option<crate::gcpm::target_ref::AnchorMap>,
}

impl CounterPass {
    pub fn new(
        counter_mappings: Vec<CounterMapping>,
        content_mappings: Vec<ContentCounterMapping>,
    ) -> Self {
        Self {
            counter_mappings,
            content_mappings,
            state: RefCell::new(CounterState::new()),
            generated_css: RefCell::new(String::new()),
            counter_id: RefCell::new(0),
            ops_by_node: RefCell::new(Vec::new()),
            node_snapshots: RefCell::new(BTreeMap::new()),
            record_node_snapshots: false,
            snapshot_entries: std::cell::Cell::new(0),
            anchor_map: None,
        }
    }

    /// Supply the pass-2 cross-reference table built from pass-1 output.
    /// When set, `target-counter()` / `target-counters()` / `target-text()`
    /// inside `::before` / `::after` `content` resolve against this map.
    /// When unset (pass 1, or single-pass renders without target refs),
    /// those variants substitute short placeholder strings; the width is
    /// a rough approximation only — line breaks may shift between passes.
    pub fn with_anchor_map(mut self, map: crate::gcpm::target_ref::AnchorMap) -> Self {
        self.anchor_map = Some(map);
        self
    }

    /// Enable per-node counter snapshot recording. Required when a
    /// downstream `BookmarkPass` needs to resolve `counter()` inside
    /// `bookmark-label` (fulgur-70c). Off by default to avoid the
    /// O(|elements| × |counters|) clone cost on renders that do not
    /// consume bookmarks.
    pub fn with_snapshot_recording(mut self) -> Self {
        self.record_node_snapshots = true;
        self
    }

    pub fn generated_css(&self) -> String {
        self.generated_css.borrow().clone()
    }

    /// Take ownership of the per-node counter snapshots collected during
    /// `apply`. Each entry maps a DOM node id to its counter state at the
    /// point right after the element's own `counter-reset` /
    /// `counter-increment` / `counter-set` operations have been applied —
    /// the same timing CSS GCPM specifies for `counter()` inside
    /// `bookmark-label`. Empty if `apply` was never called, if there were
    /// no counter / content mappings (the early-return path), or if
    /// snapshot recording was not enabled via [`with_snapshot_recording`].
    /// Subsequent calls return an empty map (the snapshot is moved out).
    pub fn take_node_snapshots(&self) -> BTreeMap<usize, BTreeMap<String, Vec<i32>>> {
        std::mem::take(&mut *self.node_snapshots.borrow_mut())
    }

    /// Consume self and return (ops_by_node for drawable counter markers, generated CSS for body).
    pub fn into_parts(self) -> (Vec<(usize, Vec<CounterOp>)>, String) {
        (
            self.ops_by_node.into_inner(),
            self.generated_css.into_inner(),
        )
    }
}

impl DomPass for CounterPass {
    fn apply(&self, doc: &mut HtmlDocument, _ctx: &PassContext<'_>) {
        if self.counter_mappings.is_empty() && self.content_mappings.is_empty() {
            return;
        }
        let root = doc.root_element();
        let root_id = root.id;
        self.walk_tree(doc, crate::blitz_adapter::uid(root_id), 0);
    }
}

impl CounterPass {
    fn walk_tree(&self, doc: &mut HtmlDocument, node_id: usize, depth: usize) {
        if depth >= MAX_DOM_DEPTH {
            return;
        }
        // Phase 1: Read element data immutably to collect matched operations
        // and matched content mapping indices. We must drop the immutable borrow
        // before calling doc.get_node_mut().
        let phase1 = {
            let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) else {
                return;
            };
            let Some(elem) = node.element_data() else {
                // Not an element — just recurse into children
                let children: Vec<usize> = crate::blitz_adapter::uids(&node.children.clone());
                for child_id in children {
                    self.walk_tree(doc, child_id, depth + 1);
                }
                return;
            };

            if is_non_visual_tag(&elem.name.local) {
                return;
            }

            // Collect counter operations
            let mut matched_ops = Vec::new();
            for mapping in &self.counter_mappings {
                if selector_matches(&mapping.parsed, elem) {
                    matched_ops.extend(mapping.ops.clone());
                }
            }

            // Collect indices of matching content mappings (resolve values
            // after counter state is updated in phase 2)
            let mut matched_content_indices: Vec<usize> = Vec::new();
            for (i, mapping) in self.content_mappings.iter().enumerate() {
                if selector_matches(&mapping.parsed, elem) {
                    matched_content_indices.push(i);
                }
            }

            // Reconstruct the element's own compound (`tag#id.class`) so
            // an injected `::before` / `::after` rule out-specifies any
            // author rule that survives in the DOM and targets the same
            // element — the inline-`<style>` cascade collision fixed in
            // fulgur-da3u. `[data-fulgur-cid]` already pins the element
            // uniquely; this prefix only raises specificity. Computed
            // here, inside the Phase 1 immutable borrow, to reuse `elem`
            // instead of re-fetching the node later. Empty when no
            // content mapping matched (no rule will be injected).
            let specificity_prefix = if matched_content_indices.is_empty() {
                String::new()
            } else {
                element_specificity_prefix(Some(elem))
            };

            Some((matched_ops, matched_content_indices, specificity_prefix))
        };
        // immutable borrow of doc is now dropped

        let Some((matched_ops, matched_content_indices, specificity_prefix)) = phase1 else {
            return;
        };

        // Phase 2: Apply counter state changes (no doc borrow needed).
        // CSS Lists 3 §4.5: a counter instance created by `counter-reset`
        // is scoped to the originating element + its descendants +
        // following siblings. We model that by tagging the instance with
        // the originating element's *DOM parent*, then popping all
        // instances tagged with `node_id` in a post-order `leave_element`
        // call (see end of this function). Increment/set never push a
        // new instance, so their parent_id is unused — we still pass it
        // for API symmetry.
        if !matched_ops.is_empty() {
            let parent_id = doc
                .get_node(crate::blitz_adapter::bid(node_id))
                .and_then(|n| n.parent)
                .map_or(crate::gcpm::counter::COUNTER_ROOT_PARENT, uid);
            let mut state = self.state.borrow_mut();
            for op in &matched_ops {
                match op {
                    CounterOp::Reset { name, value } => {
                        state.reset_in_scope(name, *value, parent_id)
                    }
                    CounterOp::Increment { name, value } => {
                        state.increment_in_scope(name, *value, parent_id)
                    }
                    CounterOp::Set { name, value } => state.set_in_scope(name, *value, parent_id),
                }
            }
            drop(state);
            self.ops_by_node.borrow_mut().push((node_id, matched_ops));
        }

        // Snapshot the counter state at this element's "after own ops, before
        // children" position. This is the value bookmark-label sees (matches
        // `::before` content resolution timing). We snapshot unconditionally
        // for visited elements — even ones with no own counter ops — so that
        // `BookmarkPass` can still resolve inherited counter values for any
        // element that authors target with `bookmark-label`. Gated on
        // `record_node_snapshots` so renders that don't emit bookmarks pay
        // nothing for this clone (fulgur-70c).
        if self.record_node_snapshots
            && self.snapshot_entries.get() < crate::MAX_COUNTER_SNAPSHOT_ENTRIES
        {
            // `chain_snapshot` clamps each chain to `MAX_COUNTER_CHAIN_ENTRIES`
            // entries; this budget bounds the *aggregate* across nodes, since
            // storing even a clamped snapshot at every one of N nodes is still
            // input-proportional in N. Once reached, later nodes record
            // nothing (their `counter()` / `counters()` in `bookmark-label`
            // degrade to CSS defaults — acceptable under adversarial input).
            let snapshot = self.state.borrow().chain_snapshot();
            let entries: usize = snapshot.values().map(|chain| chain.len()).sum();
            self.snapshot_entries
                .set(self.snapshot_entries.get() + entries);
            self.node_snapshots.borrow_mut().insert(node_id, snapshot);
        }

        // Phase 3: Split ::before (resolve now) and ::after (resolve after children).
        // CSS spec: ::before is a first child, ::after is a last child, so
        // ::after must see counter state changes from descendants.
        let (before_indices, after_indices): (Vec<usize>, Vec<usize>) = matched_content_indices
            .into_iter()
            .partition(|&idx| self.content_mappings[idx].pseudo == PseudoElement::Before);

        // Allocate a cid if any content mappings matched (needed for both phases)
        let attr_value = if !before_indices.is_empty() || !after_indices.is_empty() {
            let mut id = self.counter_id.borrow_mut();
            let v = format!("{}", *id);
            *id += 1;
            drop(id);

            // Set data attribute once
            // Go through the mutator: blitz-dom 0.3 restyles incrementally, and
            // only `set_attribute` snapshots the element and marks it for
            // restyle, so the injected `[data-fulgur-cid]` rule can match.
            let qual = make_attr_name("data-fulgur-cid");
            if doc
                .get_node(crate::blitz_adapter::bid(node_id))
                .is_some_and(|n| n.element_data().is_some())
            {
                doc.mutate()
                    .set_attribute(crate::blitz_adapter::bid(node_id), qual, &v);
            }
            Some(v)
        } else {
            None
        };

        // `specificity_prefix` was computed in Phase 1 (above) — reused
        // verbatim for both `::before` and `::after`.

        // Resolve ::before now (before child traversal)
        if let Some(ref cid) = attr_value {
            use std::fmt::Write;
            let element = doc
                .get_node(crate::blitz_adapter::bid(node_id))
                .and_then(|n| n.element_data());
            let mut css = self.generated_css.borrow_mut();
            for idx in &before_indices {
                // Total-output budget: once the generated CSS reaches the cap,
                // stop emitting further per-element rules. Each element emits
                // its own rule and the sibling count is input-bounded only, so
                // without this the aggregate is a resource-exhaustion vector
                // even with each rule individually capped.
                if css.len() >= crate::MAX_GENERATED_CSS_BYTES {
                    break;
                }
                let mapping = &self.content_mappings[*idx];
                let resolved = self.resolve_content(&mapping.content, element);
                let _ = write!(
                    css,
                    "{}[data-fulgur-cid=\"{}\"]::before{{content:\"{}\"}}",
                    specificity_prefix,
                    cid,
                    crate::gcpm::parser::css_escape_string(&resolved)
                );
            }
        }

        // Recurse into children (re-read children since we may have mutated doc)
        let children: Vec<usize> = crate::blitz_adapter::uids(
            &doc.get_node(crate::blitz_adapter::bid(node_id))
                .map(|n| n.children.clone())
                .unwrap_or_default(),
        );
        for child_id in children {
            self.walk_tree(doc, child_id, depth + 1);
        }

        // Resolve ::after now (after child traversal, sees descendant counter changes)
        if let Some(ref cid) = attr_value {
            use std::fmt::Write;
            let element = doc
                .get_node(crate::blitz_adapter::bid(node_id))
                .and_then(|n| n.element_data());
            let mut css = self.generated_css.borrow_mut();
            for idx in &after_indices {
                // Total-output budget (see the `::before` loop above).
                if css.len() >= crate::MAX_GENERATED_CSS_BYTES {
                    break;
                }
                let mapping = &self.content_mappings[*idx];
                let resolved = self.resolve_content(&mapping.content, element);
                let _ = write!(
                    css,
                    "{}[data-fulgur-cid=\"{}\"]::after{{content:\"{}\"}}",
                    specificity_prefix,
                    cid,
                    crate::gcpm::parser::css_escape_string(&resolved)
                );
            }
        }

        // Post-order: pop instances created by this node's children. Per
        // CSS Lists 3 §4.5, an instance's scope is the originating
        // element + descendants + following siblings. Instances pushed
        // by children of `node_id` are scoped to `node_id`'s subtree, so
        // they must die now (we are returning from `node_id`). Placed
        // after the ::after resolution so descendant counter state is
        // still visible to `::after`'s `counter()` lookup.
        self.state.borrow_mut().leave_element(node_id);
    }

    fn resolve_content(
        &self,
        items: &[ContentItem],
        element: Option<&blitz_dom::node::ElementData>,
    ) -> String {
        let state = self.state.borrow();
        let mut out = String::new();
        for item in items {
            // Per-call materialization cap: a content list may hold an
            // unbounded number of (individually capped) `counters()` items, so
            // bound their sum before the per-element generated-CSS budget is
            // consulted (fulgur-rtts / GHSA-395p-pj7r-jm42).
            if out.len() >= crate::MAX_RESOLVED_CONTENT_BYTES {
                break;
            }
            match item {
                ContentItem::String(s) => out.push_str(s),
                ContentItem::Counter { name, style } => {
                    let value = state.get(name);
                    out.push_str(&format_counter(value, *style));
                }
                ContentItem::Counters {
                    name,
                    separator,
                    style,
                } => {
                    let chain = state.chain(name);
                    out.push_str(&format_counter_chain(&chain, separator, *style));
                }
                // Pass-1 placeholders for the three target-* arms below.
                // Width is a rough approximation only: `"00"` is a constant
                // 2 chars regardless of the final counter's digit count or
                // chain depth, and `' '` is a constant 1 space regardless
                // of the resolved label length. Line breaks may therefore
                // shift between pass 1 and pass 2.
                ContentItem::TargetCounter {
                    url,
                    counter_name,
                    style,
                } => {
                    let Some(href) = target_href(url, element) else {
                        continue;
                    };
                    match self.anchor_map.as_ref() {
                        Some(map) => {
                            out.push_str(&crate::gcpm::target_ref::resolve_target_counter(
                                href,
                                counter_name,
                                *style,
                                map,
                            ))
                        }
                        None => out.push_str("00"),
                    }
                }
                ContentItem::TargetCounters {
                    url,
                    counter_name,
                    separator,
                    style,
                } => {
                    let Some(href) = target_href(url, element) else {
                        continue;
                    };
                    match self.anchor_map.as_ref() {
                        Some(map) => {
                            out.push_str(&crate::gcpm::target_ref::resolve_target_counters(
                                href,
                                counter_name,
                                separator,
                                *style,
                                map,
                            ))
                        }
                        None => out.push_str("00"),
                    }
                }
                ContentItem::TargetText { url, kind } => {
                    let Some(href) = target_href(url, element) else {
                        continue;
                    };
                    match self.anchor_map.as_ref() {
                        Some(map) => out.push_str(&crate::gcpm::target_ref::resolve_target_text(
                            href, *kind, map,
                        )),
                        None => out.push(' '),
                    }
                }
                // `attr(<name>)` in pseudo content. Now that multi-item
                // lists route through here (fulgur-2ykw), `[" attr(x) "]`
                // must resolve the attribute rather than drop it. Missing
                // attributes resolve to the empty string (CSS Values 3
                // §attr() fallback grammar is not parsed by
                // `parse_content_value`, so there is no author fallback).
                ContentItem::Attr(name) => {
                    if let Some(v) = element.and_then(|el| get_attr(el, name)) {
                        out.push_str(v);
                    }
                }
                _ => {}
            }
        }
        out
    }
}

/// Resolved bookmark attributes for a single DOM element, as produced by
/// [`BookmarkPass`]. Consumed by the PDF outline emitter (`render.rs`) to
/// populate the document's bookmark tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookmarkInfo {
    /// 1-based outline depth (1 is top-level).
    pub level: u8,
    /// Resolved label text for the PDF outline entry.
    pub label: String,
}

/// Walks the DOM and, for each element, applies the cascade of
/// [`BookmarkMapping`] rules to decide whether a PDF outline entry should
/// be emitted for that element.
///
/// # Cascade semantics
///
/// `bookmark-level` and `bookmark-label` cascade independently, as two
/// separate CSS properties would: for each field, the matching mapping
/// with the highest selector specificity wins; among mappings tied on
/// specificity, the one later in `self.mappings`'s order wins ("last
/// declaration wins" on ties, same as real CSS). This lets an author
/// split a selector's level and label into separate rules of different
/// specificity and still get correct per-field resolution — not just
/// "the last matching mapping wins outright".
///
/// # Suppression
///
/// If the final resolved level is [`BookmarkLevel::None_`], no entry is
/// emitted for the node. This is the spec-prescribed way for an author
/// stylesheet to override the fulgur UA default that bookmarks every
/// `h1`–`h6`.
///
/// # Label fallback
///
/// When a mapping sets `bookmark-level` but leaves `bookmark-label`
/// unset, the label falls back to the element's rendered text content
/// (`content()` equivalent, matching GCPM's "unset label ⇒ use the
/// element's text" rule).
pub struct BookmarkPass {
    mappings: Vec<BookmarkMapping>,
    results: RefCell<Vec<(usize, BookmarkInfo)>>,
    /// Running total of resolved-label bytes pushed to `results`, used to
    /// enforce the [`crate::MAX_OUTLINE_LABEL_BYTES`] total-output budget so a
    /// `counters()`-amplified `bookmark-label` cannot grow the outline without
    /// bound (see the budget check in `resolve_node`).
    emitted_label_bytes: std::cell::Cell<usize>,
    /// Per-node counter-state snapshots produced by `CounterPass`.
    /// Each value is the full nesting chain (outer-to-inner) per CSS
    /// Lists 3 §4.5; `counter()` takes the innermost (`last()`) value.
    /// Empty map ⇒ `counter()` resolves to 0 (CSS spec: undefined
    /// counter is 0).
    counter_snapshots: BTreeMap<usize, BTreeMap<String, Vec<i32>>>,
    /// Per-node named-string snapshots produced by `StringSetPass`.
    /// Empty map ⇒ `string()` resolves to "" (no string ever set).
    string_snapshots: BTreeMap<usize, BTreeMap<String, String>>,
}

impl BookmarkPass {
    /// Construct a pass without snapshot connections. `counter()` and
    /// `string()` inside `bookmark-label` will fall back to their
    /// CSS-spec defaults (0 and "" respectively). Convenient for tests
    /// and for the ergonomic case where no GCPM counter / string
    /// machinery is in play.
    pub fn new(mappings: Vec<BookmarkMapping>) -> Self {
        Self::new_with_snapshots(mappings, BTreeMap::new(), BTreeMap::new())
    }

    /// Construct a pass that resolves `counter(name)` and `string(name)`
    /// inside `bookmark-label` against snapshots harvested from
    /// `CounterPass` / `StringSetPass` (see their `take_node_snapshots`
    /// methods). The snapshots are keyed by Blitz DOM node id and
    /// represent the running state at that element's DOM position
    /// (after own `counter-*` / `string-set` rules, before children) —
    /// matching CSS GCPM resolution timing for `bookmark-label`.
    pub fn new_with_snapshots(
        mappings: Vec<BookmarkMapping>,
        counter_snapshots: BTreeMap<usize, BTreeMap<String, Vec<i32>>>,
        string_snapshots: BTreeMap<usize, BTreeMap<String, String>>,
    ) -> Self {
        Self {
            mappings,
            results: RefCell::new(Vec::new()),
            emitted_label_bytes: std::cell::Cell::new(0),
            counter_snapshots,
            string_snapshots,
        }
    }

    pub fn into_results(self) -> Vec<(usize, BookmarkInfo)> {
        self.results.into_inner()
    }
}

impl DomPass for BookmarkPass {
    fn apply(&self, doc: &mut HtmlDocument, _ctx: &PassContext<'_>) {
        if self.mappings.is_empty() {
            return;
        }
        let root = doc.root_element();
        let root_id = root.id;
        self.walk_tree(doc, crate::blitz_adapter::uid(root_id), 0);
    }
}

impl BookmarkPass {
    fn walk_tree(&self, doc: &HtmlDocument, node_id: usize, depth: usize) {
        if depth >= MAX_DOM_DEPTH {
            return;
        }
        let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) else {
            return;
        };

        if let Some(elem) = node.element_data() {
            if is_non_visual_tag(&elem.name.local) {
                return;
            }
            self.resolve_node(doc, node_id, elem);
        }

        for &child_id in &node.children {
            self.walk_tree(doc, crate::blitz_adapter::uid(child_id), depth + 1);
        }
    }

    /// Apply the cascade of matching mappings to a single element and,
    /// if the resolution yields a visible bookmark, record it.
    fn resolve_node(
        &self,
        doc: &HtmlDocument,
        node_id: usize,
        elem: &blitz_dom::node::ElementData,
    ) {
        // Overlay accumulator — iterate forward; each field cascades
        // independently by specificity, then by self.mappings's current
        // order (Vec position) on ties (fulgur-smlr). Vec position IS true
        // DOM document order here — `self.mappings` arrives from
        // `document_ordered_gcpm_mappings` (`blitz_adapter.rs`), which
        // folds AssetBundle CSS, `<link>`/`@import` CSS, and inline
        // `<style>` blocks by walking the DOM in source order (fulgur-smlr
        // Part A/Task 7), not the old fixed `UA → AssetBundle → link →
        // inline` stylesheet concatenation order. The `>=` guard makes a
        // single forward pass sufficient: an equal-specificity match always
        // overwrites (last-wins on ties, same as before this change), and a
        // lower-specificity match appearing later never overwrites an
        // earlier, higher-specificity winner.
        let mut level: Option<BookmarkLevel> = None;
        let mut level_specificity: Option<crate::gcpm::SelectorSpecificity> = None;
        let mut label: Option<Vec<ContentItem>> = None;
        let mut label_specificity: Option<crate::gcpm::SelectorSpecificity> = None;
        let mut any_match = false;
        for mapping in &self.mappings {
            if !selector_matches(&mapping.selector, elem) {
                continue;
            }
            any_match = true;
            let spec = crate::gcpm::specificity(&mapping.selector);
            if let Some(l) = &mapping.level
                && level_specificity.is_none_or(|cur| spec >= cur)
            {
                level = Some(l.clone());
                level_specificity = Some(spec);
            }
            if let Some(lbl) = &mapping.label
                && label_specificity.is_none_or(|cur| spec >= cur)
            {
                label = Some(lbl.clone());
                label_specificity = Some(spec);
            }
        }
        if !any_match {
            return;
        }

        // `bookmark-level: none` suppresses the entry outright, regardless
        // of label.
        let level_int = match level {
            Some(BookmarkLevel::Integer(n)) => n,
            Some(BookmarkLevel::None_) => return,
            // A rule that only set `bookmark-label` without a level is
            // effectively inert — GCPM requires a level for an outline
            // entry. Skip silently.
            None => return,
        };

        // Total-output budget: once the accumulated outline labels reach the
        // cap, stop emitting further entries. `counters()` labels can be up to
        // `MAX_COUNTER_CHAIN_BYTES` each from a tiny element, so the outline is
        // an N-element amplification sink distinct from the generated CSS.
        // Checked before resolution so the per-label materialization work is
        // skipped too.
        if self.emitted_label_bytes.get() >= crate::MAX_OUTLINE_LABEL_BYTES {
            return;
        }

        // Label fallback: if no `bookmark-label` was declared, use the
        // element's text content (equivalent to `content()`).
        let resolved_label = match label {
            Some(items) => resolve_label(
                &items,
                doc,
                node_id,
                elem,
                self.counter_snapshots.get(&node_id),
                self.string_snapshots.get(&node_id),
            ),
            None => extract_text_content(doc, node_id),
        };

        // Skip entries with an empty resolved label. Emitting an outline
        // node with an empty title is observable but carries no useful
        // information — this matches the previous hardcoded h1-h6 path
        // which bailed out when `extract_text_content` was empty.
        if resolved_label.is_empty() {
            return;
        }

        self.emitted_label_bytes
            .set(self.emitted_label_bytes.get() + resolved_label.len());
        self.results.borrow_mut().push((
            node_id,
            BookmarkInfo {
                level: level_int,
                label: resolved_label,
            },
        ));
    }
}

/// Resolve a `bookmark-label` content list against a concrete DOM element
/// into a flat string.
///
/// Supported items:
/// - [`ContentItem::String`] — literal text.
/// - [`ContentItem::ContentText`] — the element's normalized text
///   content (same extraction as `string-set: … content(text)`).
/// - [`ContentItem::Attr`] — the named HTML attribute, or empty if
///   absent.
/// - [`ContentItem::Counter`] — resolved against `counter_snapshot`,
///   the per-node counter map produced by `CounterPass`. Missing
///   snapshot or missing counter ⇒ 0 (CSS spec: undefined counter is 0).
/// - [`ContentItem::StringRef`] — resolved against `string_snapshot`,
///   the per-node named-string map produced by `StringSetPass`. Since
///   bookmark-label resolves at a single DOM position rather than over a
///   page, all `StringPolicy` variants reduce to "the latest value seen
///   at this point in document order" — equivalent to a direct lookup.
///   Missing snapshot or missing name ⇒ "".
///
/// Skipped (no-op) items, tracked in beads `fulgur-yfx`:
/// - [`ContentItem::ContentBefore`] / [`ContentItem::ContentAfter`] —
///   pseudo-element text extraction is not yet wired in.
/// - [`ContentItem::Element`] — running-element references are
///   margin-box constructs that don't resolve in a bookmark-label
///   context.
/// - [`ContentItem::Leader`] — produces a fill character at render
///   time, not a plain label string; emit nothing here.
fn resolve_label(
    items: &[ContentItem],
    doc: &HtmlDocument,
    node_id: usize,
    elem: &blitz_dom::node::ElementData,
    counter_snapshot: Option<&BTreeMap<String, Vec<i32>>>,
    string_snapshot: Option<&BTreeMap<String, String>>,
) -> String {
    let mut out = String::new();
    for item in items {
        // Per-call materialization cap (see `resolve_content` / fulgur-rtts):
        // a label list may hold unbounded (individually capped) `counters()`
        // items; bound their sum before the per-label outline budget applies.
        if out.len() >= crate::MAX_RESOLVED_CONTENT_BYTES {
            break;
        }
        match item {
            ContentItem::String(s) => out.push_str(s),
            ContentItem::ContentText => {
                out.push_str(&extract_text_content(doc, node_id));
            }
            ContentItem::Attr(name) => {
                if let Some(v) = get_attr(elem, name) {
                    out.push_str(v);
                }
            }
            ContentItem::Counter { name, style } => {
                let value = counter_snapshot
                    .and_then(|s| s.get(name))
                    .and_then(|chain| chain.last().copied())
                    .unwrap_or(0);
                out.push_str(&format_counter(value, *style));
            }
            ContentItem::Counters {
                name,
                separator,
                style,
            } => {
                if let Some(chain) = counter_snapshot.and_then(|s| s.get(name)) {
                    out.push_str(&format_counter_chain(chain, separator, *style));
                }
            }
            ContentItem::StringRef { name, .. } => {
                if let Some(v) = string_snapshot.and_then(|s| s.get(name)) {
                    out.push_str(v);
                }
            }
            ContentItem::ContentBefore
            | ContentItem::ContentAfter
            | ContentItem::Element { .. }
            | ContentItem::Leader { .. }
            | ContentItem::TargetCounter { .. }
            | ContentItem::TargetCounters { .. }
            | ContentItem::TargetText { .. } => {}
        }
    }
    out
}

/// Serialize a string as a CSS identifier per the CSSOM
/// [serialize an identifier][algo] algorithm — the same logic as the
/// JavaScript `CSS.escape()` function.
///
/// [algo]: https://drafts.csswg.org/cssom/#serialize-an-identifier
///
/// Used by `CounterPass` to embed a DOM element's `id` / `class` token
/// into a generated selector when reconstructing specificity. The element
/// is already pinned uniquely by `[data-fulgur-cid="N"]`; the escaped
/// identifier only has to *match* the element and *carry the right
/// specificity*. Faithful escaping is therefore required — a mis-escaped
/// identifier would make the generated rule silently fail to match,
/// reintroducing the very cascade bug this reconstruction fixes.
fn css_escape_ident(s: &str) -> String {
    // Single pass over the `char`s — no `Vec<char>` buffer. `index` and
    // `prev` carry the position-dependent state the CSSOM algorithm
    // needs; `peek()` covers the bare-`-` look-ahead.
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    let mut index = 0usize;
    let mut prev: Option<char> = None;
    while let Some(ch) = chars.next() {
        match ch {
            // U+0000 NULL → U+FFFD REPLACEMENT CHARACTER.
            '\0' => out.push('\u{FFFD}'),
            // Control characters → `\<hex> `.
            c if ('\u{1}'..='\u{1F}').contains(&c) || c == '\u{7F}' => {
                out.push_str(&format!("\\{:x} ", c as u32));
            }
            // A leading digit, or a digit right after a leading hyphen,
            // would start a CSS number — escape it as `\<hex> `.
            c if c.is_ascii_digit() && (index == 0 || (index == 1 && prev == Some('-'))) => {
                out.push_str(&format!("\\{:x} ", c as u32));
            }
            // A bare `-` identifier would be ambiguous — escape it.
            '-' if index == 0 && chars.peek().is_none() => out.push_str("\\-"),
            // Identifier-safe code points pass through verbatim.
            c if c >= '\u{80}'
                || c == '-'
                || c == '_'
                || c.is_ascii_digit()
                || c.is_ascii_alphabetic() =>
            {
                out.push(c);
            }
            // Everything else is backslash-escaped literally.
            c => {
                out.push('\\');
                out.push(c);
            }
        }
        prev = Some(ch);
        index += 1;
    }
    out
}

/// Serialize flattened static pseudo-content mappings into CSS: one
/// `<selector><pseudo> { content: "<flattened>" }` rule per mapping.
///
/// Injected after the author stylesheet (via [`InjectCssPass`]), each rule
/// carries the same specificity as the author's simple-selector rule — the
/// GCPM parser only produces mappings for simple `.class` / `#id` / `tag`
/// selectors — and so wins by source order, rendering the full flattened
/// value where blitz-dom 0.2.4 would otherwise emit only `items[0]`. Cost is
/// O(mappings): unlike `CounterPass`, no DOM walk and no per-node rule, so a
/// hostile document cannot amplify a small input into an OOM (see
/// [`crate::gcpm::StaticContentMapping`]).
pub(crate) fn build_static_content_css(mappings: &[StaticContentMapping]) -> String {
    use std::fmt::Write;
    let mut css = String::new();
    for m in mappings {
        let selector = match &m.parsed {
            // Selector components here come from the trusted author CSS via
            // `gcpm::parser` (`Token::Ident` in cssparser), not from
            // arbitrary HTML. Tag names are lowercased to match HTML's
            // case-insensitive convention; id/class are still escaped
            // because a hostile author can craft a bare token containing
            // metacharacters via CSS escapes — defense in depth on the
            // trusted side, and required by `element_specificity_prefix`
            // for the untrusted case (fulgur-ka6c).
            ParsedSelector::Tag(name) => name.to_ascii_lowercase(),
            ParsedSelector::Class(name) => format!(".{}", css_escape_ident(name)),
            ParsedSelector::Id(name) => format!("#{}", css_escape_ident(name)),
        };
        let pseudo = match m.pseudo {
            PseudoElement::Before => "::before",
            PseudoElement::After => "::after",
        };
        let _ = write!(
            css,
            "{selector}{pseudo}{{content:\"{}\"}}",
            crate::gcpm::parser::css_escape_string(&m.text)
        );
    }
    css
}

/// Reconstruct a CSS selector prefix from an element's own identity —
/// its tag name, `id`, and every `class` token.
///
/// `CounterPass` appends `[data-fulgur-cid="N"]::before/::after` after
/// this prefix. The `data-fulgur-cid` attribute already pins the element
/// uniquely, so the prefix never changes *which* element matches; it only
/// raises the rule's specificity so a surviving author rule on the same
/// element (the inline-`<style>` case in fulgur-da3u) loses the cascade.
///
/// `id` and `class` come from arbitrary HTML attributes; the tag name
/// comes from `elem.name.local` (the element name html5ever produced).
/// All three are routed through [`css_escape_ident`]. For the tag prefix
/// the escaped form is compared against the lowercased source: when it
/// round-trips unchanged the tag is a plain CSS identifier and is
/// emitted as-is (the common case for `div`, `h2`, custom-element
/// names, …). Anything else — a tag name html5ever accepted verbatim
/// that contains CSS metacharacters — is dropped from the prefix.
///
/// Omitting the tag lowers the *type-selector* specificity component
/// (one type selector = specificity (0,0,1)), but `[data-fulgur-cid="N"]`
/// still pins the element uniquely and contributes an attribute-selector
/// specificity (0,1,0), which is what carries the cascade over a
/// surviving author rule on the same element (id/class prefixes stack
/// on top of that).
fn element_specificity_prefix(element: Option<&blitz_dom::node::ElementData>) -> String {
    let Some(elem) = element else {
        return String::new();
    };
    let tag_lower = (*elem.name.local).to_ascii_lowercase();
    let mut prefix = if css_escape_ident(&tag_lower) == tag_lower {
        tag_lower
    } else {
        String::new()
    };
    if let Some(id) = get_attr(elem, "id").filter(|s| !s.is_empty()) {
        prefix.push('#');
        prefix.push_str(&css_escape_ident(id));
    }
    if let Some(class) = get_attr(elem, "class") {
        for token in class.split_whitespace() {
            prefix.push('.');
            prefix.push_str(&css_escape_ident(token));
        }
    }
    prefix
}

fn resolve_string_set_values(
    doc: &HtmlDocument,
    node_id: usize,
    elem: &blitz_dom::node::ElementData,
    values: &[StringSetValue],
    content_text_cache: &mut Option<String>,
) -> String {
    let mut out = String::new();
    for val in values {
        match val {
            StringSetValue::ContentText => {
                // `content(text)` extracts the element's whole subtree, an
                // O(subtree) walk. A single element can match many
                // `string-set` rules (and one rule can list `content(text)`
                // more than once), so resolve it once per element and reuse
                // the result — without this, M matching rules re-walk the same
                // L-byte subtree M times (O(M x L), a folding-DoS CPU sink on
                // the default render path). The extraction depends only on the
                // element, so the cached value is identical for every use.
                let content =
                    content_text_cache.get_or_insert_with(|| extract_text_content(doc, node_id));
                out.push_str(content);
            }
            // content(before)/content(after) require pseudo-element computed styles.
            StringSetValue::ContentBefore | StringSetValue::ContentAfter => {}
            StringSetValue::Attr(attr_name) => {
                if let Some(v) = get_attr(elem, attr_name) {
                    out.push_str(v);
                }
            }
            StringSetValue::Literal(s) => out.push_str(s),
        }
    }
    out
}

// ─── transform support ────────────────────────────────────

use crate::draw_primitives::{Affine2D, Point2};

/// Read the computed `transform` and `transform-origin` from `styles` and
/// fold the `TransformOperation` list into a single pre-resolved affine
/// matrix.
///
/// Percentages in `translate` and `transform-origin` are resolved against
/// the caller-supplied `border_box_width` / `border_box_height` (Taffy's
/// final layout size — CSS `transform` does not affect layout, so this is
/// correct).
///
/// Returns `None` if the transform is absent, folds to identity, or
/// produces a non-finite matrix. Callers use this to suppress wrapper
/// construction in the fast path.
///
/// 3D operations (`translate3d`, `rotate3d`, `scale3d`, `matrix3d`,
/// `perspective`, etc.) are treated as identity with a `log::warn!`.
/// fulgur is a 2D PDF renderer.
pub(crate) fn compute_transform(
    styles: &style::properties::ComputedValues,
    border_box_width: f32,
    border_box_height: f32,
) -> Option<(Affine2D, Point2)> {
    // Fast path: most DOM nodes have no transform. Reading the
    // `OwnedSlice` through `get_box()` avoids cloning it for the empty
    // case, and lets the non-empty path borrow instead of clone.
    let transform = &styles.get_box().transform.0;
    if transform.is_empty() {
        return None;
    }

    let mut m = Affine2D::IDENTITY;
    for op in transform.iter() {
        m = m * op_to_matrix(op, border_box_width, border_box_height);
    }

    if !m.a.is_finite()
        || !m.b.is_finite()
        || !m.c.is_finite()
        || !m.d.is_finite()
        || !m.e.to_f32().is_finite()
        || !m.f.to_f32().is_finite()
    {
        log::warn!("transform produced non-finite matrix; falling back to identity");
        return None;
    }
    if m.is_identity() {
        return None;
    }

    let origin = styles.slow_clone_transform_origin();
    let origin_x = resolve_length_component(&origin.horizontal, border_box_width);
    let origin_y = resolve_length_component(&origin.vertical, border_box_height);

    Some((m, Point2::new(origin_x, origin_y)))
}

/// Resolve a `translate`/`transform-origin` length-percentage component
/// against `basis_pt` (the pt-basis dims `record_transform` feeds — see
/// the "PR 8i note" in `convert::record_transform`). Percentages resolve
/// self-consistently against the pt basis and land in pt units
/// unconverted; pure absolute lengths are genuine CSS px per Stylo's
/// `resolve()` contract and need the real px->pt fold. `calc(px + %)`
/// mixes both inside one `resolve()` call — treated as the percentage
/// path (documented limitation, not fixed here; see fulgur-9vw5 design).
fn resolve_length_component(
    lp: &style::values::computed::LengthPercentage,
    basis_pt: f32,
) -> crate::units::Pt {
    use crate::units::F32Units;
    use style::values::computed::Length;
    let resolved = lp.resolve(Length::new(basis_pt)).px();
    if lp.has_percentage() {
        resolved.as_pt()
    } else {
        resolved.as_px().in_pt()
    }
}

fn op_to_matrix(
    op: &style::values::computed::transform::TransformOperation,
    w: f32,
    h: f32,
) -> Affine2D {
    use crate::units::F32Units;
    use style::values::generics::transform::GenericTransformOperation::*;

    match op {
        // matrix()'s tx,ty are always absolute <number> (CSS px-equivalent
        // per spec, never a percentage), so they always take the real fold.
        Matrix(m) => Affine2D {
            a: m.a,
            b: m.b,
            c: m.c,
            d: m.d,
            e: m.e.as_px().in_pt(),
            f: m.f.as_px().in_pt(),
        },
        Translate(x, y) => Affine2D::translation(
            resolve_length_component(x, w),
            resolve_length_component(y, h),
        ),
        TranslateX(x) => {
            Affine2D::translation(resolve_length_component(x, w), crate::units::Pt::ZERO)
        }
        TranslateY(y) => {
            Affine2D::translation(crate::units::Pt::ZERO, resolve_length_component(y, h))
        }
        Scale(sx, sy) => Affine2D::scale(*sx, *sy),
        ScaleX(sx) => Affine2D::scale(*sx, 1.0),
        ScaleY(sy) => Affine2D::scale(1.0, *sy),
        Rotate(angle) | RotateZ(angle) => Affine2D::rotation(angle.radians()),
        Skew(ax, ay) => Affine2D::skew(ax.radians(), ay.radians()),
        SkewX(ax) => Affine2D::skew(ax.radians(), 0.0),
        SkewY(ay) => Affine2D::skew(0.0, ay.radians()),
        Matrix3D(_)
        | Translate3D(..)
        | TranslateZ(_)
        | Scale3D(..)
        | ScaleZ(_)
        | Rotate3D(..)
        | RotateX(_)
        | RotateY(_)
        | Perspective(_)
        | InterpolateMatrix { .. }
        | AccumulateMatrix { .. } => {
            log::warn!("unsupported 3D/animation transform op: {:?}", op);
            Affine2D::IDENTITY
        }
    }
}

/// Rewrite `::marker { content: url(...) }` rules into `list-style-image` equivalents.
///
/// Blitz 0.2.4 does not expose `::marker` pseudo-element computed styles, so we
/// rewrite the CSS text to convert `::marker { content: url(...) }` into
/// `list-style-image: url(...)` on the parent selector, which Blitz already supports.
///
/// The original rule is preserved verbatim (for forward-compat); the rewritten rule
/// is appended immediately after it.
pub fn rewrite_marker_content_url(css: &str) -> String {
    let chars: Vec<char> = css.chars().collect();
    let len = chars.len();

    // We'll collect "rewrites" — each is an extra CSS text string.
    // After scanning we append them all at the end of the CSS text.
    let mut rewrites: Vec<String> = Vec::new();

    // Track at-rule wrappers (e.g. @media print) so we can re-wrap the
    // generated rule in the same at-rule context.
    // Stack entries: (brace_depth_when_opened, header_text).
    let mut at_stack: Vec<(u32, String)> = Vec::new();

    // Unified brace-depth counter — incremented on every `{`, decremented
    // on every `}` (including those inside rule blocks we scan over).
    let mut brace_depth: u32 = 0;

    let mut i = 0;
    while i < len {
        let ch = chars[i];

        // Skip string literals so we don't match ::marker inside them.
        if ch == '"' || ch == '\'' {
            let quote = ch;
            i += 1;
            while i < len && chars[i] != quote {
                if chars[i] == '\\' {
                    i += 1; // skip escaped char
                }
                i += 1;
            }
            i += 1; // skip closing quote
            continue;
        }

        // Skip CSS comments.
        if ch == '/' && i + 1 < len && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < len && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i += 2; // skip */
            continue;
        }

        // Detect at-rule start: @something ... { OR @charset/import ... ;
        if ch == '@' {
            let at_start = i;
            // Scan to the first `{` or `;` — whichever comes first.
            while i < len && chars[i] != '{' && chars[i] != ';' {
                i += 1;
            }
            if i < len {
                if chars[i] == ';' {
                    // Statement at-rule (@charset, @import, etc.) — skip it
                    // without pushing onto at_stack.
                    i += 1; // skip ;
                } else {
                    // Block at-rule — push header and open brace.
                    let header: String = chars[at_start..i].iter().collect();
                    at_stack.push((brace_depth, header.trim_end().to_string()));
                    brace_depth += 1;
                    i += 1; // skip {
                }
            }
            continue;
        }

        // Detect closing brace — could close an at-rule or a rule block.
        if ch == '}' {
            brace_depth = brace_depth.saturating_sub(1);
            // If the top at-rule was opened at the current depth, pop it.
            if let Some(&(depth, _)) = at_stack.last() {
                if depth == brace_depth {
                    at_stack.pop();
                }
            }
            i += 1;
            continue;
        }

        // Anything else might be the start of a selector.
        // Scan the selector up to '{'.
        let selector_start = i;
        let mut found_brace = false;
        while i < len {
            if chars[i] == '{' {
                found_brace = true;
                break;
            }
            // If we hit } or ; outside a block, this isn't a rule.
            if chars[i] == '}' || chars[i] == ';' {
                break;
            }
            i += 1;
        }
        if !found_brace {
            i += 1;
            continue;
        }

        let selector: String = chars[selector_start..i].iter().collect();
        let selector = selector.trim();
        brace_depth += 1;
        i += 1; // skip {

        // Now scan the declaration block to the matching }.
        let block_start = i;
        let mut depth = 1u32;
        while i < len && depth > 0 {
            match chars[i] {
                '{' => {
                    depth += 1;
                    brace_depth += 1;
                }
                '}' => {
                    depth -= 1;
                    brace_depth = brace_depth.saturating_sub(1);
                }
                '"' | '\'' => {
                    let q = chars[i];
                    i += 1;
                    while i < len && chars[i] != q {
                        if chars[i] == '\\' {
                            i += 1;
                        }
                        i += 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        // i now points just past the closing }
        let block_end = i - 1; // index of the closing }
        let declarations: String = chars[block_start..block_end].iter().collect();

        // Check if selector contains ::marker
        if !selector.contains("::marker") {
            continue;
        }

        // Extract content: url(...) from declarations
        let url_value = extract_content_url(&declarations);
        if let Some(url) = url_value {
            // Build the stripped selector (remove ::marker)
            let stripped = selector.replace("::marker", "");
            let stripped = stripped.trim();

            // Skip if selector becomes empty (e.g., bare `::marker` without element)
            if stripped.is_empty() {
                continue;
            }

            // Build the new rule
            let new_rule = if at_stack.is_empty() {
                format!("\n{stripped}{{list-style-image:url({url})}}")
            } else {
                let (_, at_header) = at_stack.last().unwrap();
                format!("\n{at_header}{{{stripped}{{list-style-image:url({url})}}}}")
            };

            rewrites.push(new_rule);
        }
    }

    if rewrites.is_empty() {
        return css.to_string();
    }

    // Append all generated rules at the end of the CSS text so they are
    // never accidentally nested inside an existing at-rule block.
    let mut result = css.to_string();
    for extra in rewrites {
        result.push_str(&extra);
    }

    result
}

/// Rewrite `::marker { content: url(...) }` inside `<style>` blocks in HTML.
///
/// Finds all `<style>...</style>` regions in the HTML string and applies
/// [`rewrite_marker_content_url`] to each one's contents. Non-style
/// content is passed through unchanged.
pub fn rewrite_marker_content_url_in_html(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    // Quick check: bail early if no <style tag at all.
    if !lower.contains("<style") {
        return html.to_string();
    }

    let mut result = String::with_capacity(html.len());
    let mut cursor = 0;

    loop {
        // Find <style (case-insensitive) from cursor.
        let search = lower[cursor..].find("<style");
        let Some(rel_start) = search else {
            // No more <style tags; copy remainder.
            result.push_str(&html[cursor..]);
            break;
        };
        let tag_start = cursor + rel_start;

        // Find the end of the opening tag `>`.
        let Some(rel_gt) = html[tag_start..].find('>') else {
            // Malformed — no closing `>`; copy remainder as-is.
            result.push_str(&html[cursor..]);
            break;
        };
        let content_start = tag_start + rel_gt + 1;

        // Find </style (case-insensitive).
        let Some(rel_end) = lower[content_start..].find("</style") else {
            // No closing tag; copy remainder as-is.
            result.push_str(&html[cursor..]);
            break;
        };
        let content_end = content_start + rel_end;

        // Copy everything before the CSS content (including the <style> tag).
        result.push_str(&html[cursor..content_start]);

        // Rewrite the CSS content.
        let css_content = &html[content_start..content_end];
        let rewritten = rewrite_marker_content_url(css_content);
        result.push_str(&rewritten);

        // Advance cursor past the CSS content.
        cursor = content_end;
    }

    result
}

/// Extract the URL from a `content: url(...)` declaration, if present.
/// Returns the inner URL string (without the `url()` wrapper).
fn extract_content_url(declarations: &str) -> Option<String> {
    // Find `content` property followed by `:` and then `url(`
    let decls = declarations.trim();
    for decl in decls.split(';') {
        let decl = decl.trim();
        if let Some(value) = decl.strip_prefix("content") {
            let value = value.trim();
            if let Some(value) = value.strip_prefix(':') {
                let value = value.trim();
                if let Some(rest) = value.strip_prefix("url(") {
                    // Find the matching closing paren, respecting quotes.
                    let rest = rest.trim();
                    // The URL might be quoted or unquoted
                    let (url_inner, _) = if let Some(after_quote) = rest.strip_prefix('"') {
                        // Quoted with double quotes — find closing quote,
                        // then verify `)` follows. This handles parens
                        // inside the URL like `url("image(1).png")`.
                        let close_quote = after_quote.find('"')?;
                        let inner = &after_quote[..close_quote];
                        (inner, close_quote + 2) // +2 for both quotes
                    } else if let Some(after_quote) = rest.strip_prefix('\'') {
                        let close_quote = after_quote.find('\'')?;
                        let inner = &after_quote[..close_quote];
                        (inner, close_quote + 2)
                    } else {
                        // Unquoted — find the closing paren
                        let url_end = rest.find(')')?;
                        let inner = rest[..url_end].trim();
                        (inner, url_end)
                    };
                    return Some(format!("\"{}\"", url_inner));
                }
            }
        }
    }
    None
}

/// Description of a `<link rel="stylesheet" media=...>` node that needs
/// to be rewritten into `<style>@import url("...") media;</style>`.
///
/// Collected by [`collect_link_media_rewrites`] before DOM mutation so
/// the href and media values remain borrowed from a stable document
/// state (no interleaved mutation concerns).
#[derive(Debug, Clone)]
pub(crate) struct LinkMediaRewrite {
    pub link_node_id: usize,
    pub href: String,
    pub media: String,
}

/// Walk the parsed document and return every `<link rel=... stylesheet ...>`
/// element that carries a non-empty `media` attribute other than `all`.
///
/// Returned entries follow pre-order DOM traversal so the resulting
/// `<style>` elements keep the same cascade order as the original
/// `<link>` elements — insertion order matters for stylo's origin
/// sorting.
pub(crate) fn collect_link_media_rewrites(doc: &HtmlDocument) -> Vec<LinkMediaRewrite> {
    fn walk(doc: &HtmlDocument, node_id: usize, depth: usize, out: &mut Vec<LinkMediaRewrite>) {
        if depth >= MAX_DOM_DEPTH {
            return;
        }
        let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) else {
            return;
        };
        if let Some(el) = node.element_data() {
            if (&el.name.local) == "link" {
                let rel_ok = get_attr(el, "rel")
                    .map(|rel| {
                        rel.split_ascii_whitespace()
                            .any(|t| t.eq_ignore_ascii_case("stylesheet"))
                    })
                    .unwrap_or(false);
                let href = get_attr(el, "href").unwrap_or("").trim();
                let media = get_attr(el, "media").unwrap_or("").trim();
                let media_active = !media.is_empty() && !media.eq_ignore_ascii_case("all");
                if rel_ok && !href.is_empty() && media_active {
                    out.push(LinkMediaRewrite {
                        link_node_id: node_id,
                        href: href.to_string(),
                        media: media.to_string(),
                    });
                }
            }
        }
        for &child in &node.children {
            walk(doc, crate::blitz_adapter::uid(child), depth + 1, out);
        }
    }

    let mut out = Vec::new();
    let root = doc.root_element().id;
    walk(doc, crate::blitz_adapter::uid(root), 0, &mut out);
    out
}

/// Test-only stand-ins for the taffy-id based `BaseDocument` accessors
/// that blitz-dom 0.3 removed (`child_count`, `get_child_id`,
/// `get_unrounded_layout`).
#[cfg(test)]
pub(crate) trait TaffyDocExt {
    fn child_count(&self, id: taffy::NodeId) -> usize;
    fn get_child_id(&self, id: taffy::NodeId, i: usize) -> taffy::NodeId;
    fn get_unrounded_layout(&self, id: taffy::NodeId) -> taffy::Layout;
}

#[cfg(test)]
impl TaffyDocExt for blitz_dom::BaseDocument {
    fn child_count(&self, id: taffy::NodeId) -> usize {
        self.get_node(blitz_dom::dom_node_id(id))
            .map_or(0, |n| n.children.len())
    }
    fn get_child_id(&self, id: taffy::NodeId, i: usize) -> taffy::NodeId {
        blitz_dom::taffy_node_id(self.get_node(blitz_dom::dom_node_id(id)).unwrap().children[i])
    }
    fn get_unrounded_layout(&self, id: taffy::NodeId) -> taffy::Layout {
        *self
            .get_node(blitz_dom::dom_node_id(id))
            .unwrap()
            .unrounded_layout_or_zero()
    }
}

/// Layout reads that tolerate node kinds without layout data.
///
/// blitz-dom 0.2 stored a (zero) `Layout` on every node; 0.3 only stores
/// layout data on elements, anonymous blocks and the document, and
/// `Node::final_layout()` panics for text and comment nodes. fulgur's
/// walkers read layouts while iterating raw `children`, so they go through
/// these accessors to keep the 0.2 behaviour (a zero layout).
pub trait NodeLayoutExt {
    fn final_layout_or_zero(&self) -> &taffy::Layout;
    fn unrounded_layout_or_zero(&self) -> &taffy::Layout;
}

static ZERO_LAYOUT: taffy::Layout = taffy::Layout::new();

impl NodeLayoutExt for blitz_dom::Node {
    #[inline]
    fn final_layout_or_zero(&self) -> &taffy::Layout {
        self.try_layout_data()
            .map_or(&ZERO_LAYOUT, |ld| &ld.final_layout)
    }
    #[inline]
    fn unrounded_layout_or_zero(&self) -> &taffy::Layout {
        self.try_layout_data()
            .map_or(&ZERO_LAYOUT, |ld| &ld.unrounded_layout)
    }
}

/// Match the provider's top-level fetches to the `<link rel=stylesheet>`
/// elements that issued them (see `parse_html_with_local_resources_with_link_nodes`).
/// Fetches with no matching `<link>` (images, top-level `<style>@import`)
/// are dropped.
fn match_link_fetches(
    doc: &HtmlDocument,
    base_url: Option<&str>,
    fetches: Vec<crate::net::TopLevelFetch>,
) -> Vec<(usize, crate::net::TopLevelFetch)> {
    use std::collections::{HashMap, VecDeque};

    fn walk(doc: &HtmlDocument, node_id: usize, depth: usize, out: &mut Vec<(usize, String)>) {
        if depth >= MAX_DOM_DEPTH {
            return;
        }
        let Some(node) = doc.get_node(bid(node_id)) else {
            return;
        };
        if let Some(el) = node.element_data() {
            if (&el.name.local) == "link" {
                let rel_ok = get_attr(el, "rel").is_some_and(|rel| {
                    rel.split_ascii_whitespace()
                        .any(|t| t.eq_ignore_ascii_case("stylesheet"))
                });
                let href = get_attr(el, "href").unwrap_or("").trim();
                if rel_ok && !href.is_empty() {
                    out.push((node_id, href.to_string()));
                }
            }
        }
        for &child in &node.children {
            walk(doc, uid(child), depth + 1, out);
        }
    }

    let base = Url::parse(base_url.unwrap_or("file:///")).ok();
    let mut by_url: HashMap<String, VecDeque<crate::net::TopLevelFetch>> = HashMap::new();
    for f in fetches {
        by_url.entry(f.url.to_string()).or_default().push_back(f);
    }
    let mut links = Vec::new();
    walk(doc, uid(doc.root_element().id), 0, &mut links);
    links
        .into_iter()
        .filter_map(|(node_id, href)| {
            let url = match &base {
                Some(b) => b.join(&href).ok()?,
                None => Url::parse(&href).ok()?,
            };
            let f = by_url.get_mut(url.as_str())?.pop_front()?;
            Some((node_id, f))
        })
        .collect()
}

/// Escape a URL so it can appear inside a CSS `url("...")` literal.
///
/// Per CSS Syntax Module Level 3 §4.3.5, double quote and backslash
/// must be escaped as `\"` and `\\`. Newlines are disallowed inside
/// quoted strings but can be expressed as a numeric escape `\a`
/// (followed by a single space that the tokenizer consumes) — we do
/// the same for carriage return (`\d`).
fn escape_css_url(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str(r#"\""#),
            '\n' => out.push_str(r"\a "),
            '\r' => out.push_str(r"\d "),
            '\x0c' => out.push_str(r"\c "),
            _ => out.push(ch),
        }
    }
    out
}

/// Replace every collected `<link rel=stylesheet media=X href=Y>` with
/// a `<style>@import url("Y") X;</style>` element inserted in the same
/// document position.
///
/// Why this shape: blitz-dom 0.2.4's `CssHandler` hardcodes
/// `MediaList::empty()` when loading `<link>` stylesheets, so the
/// `media` attribute is silently dropped. However the `@import`
/// resolution path (`StylesheetLoaderInner::request_stylesheet`) does
/// propagate the media query into stylo's `ImportRule`, so routing the
/// load through `@import` re-activates the media restriction.
///
/// The `<style>` is inserted *before* the original `<link>` to preserve
/// cascade order; the `<link>` is then removed. The caller (Task 6
/// integration) must filter any stylesheet resources that blitz already
/// fetched for the `<link>` node before DOM mutation, otherwise the
/// empty-media copy would also apply.
///
/// **Node id reuse hazard** (fulgur-smlr): `mutator.remove_and_drop_node`
/// frees the original `<link>`'s slot in the DOM's `slab::Slab` node
/// arena, and the very next `mutator.create_element` (for this or a
/// later rewrite in the same batch) can reuse that freed id for an
/// unrelated `<style>` node. With 2+ media-restricted `<link>`s in one
/// document, a node id captured *before* this function runs (e.g.
/// `FulgurNetProvider`'s `gcpm_by_link_node`, keyed at fetch time) can
/// therefore end up identifying a *different* `<link>`'s replacement
/// `<style>` once this function returns. Anything consuming such
/// pre-rewrite ids against the post-rewrite `doc` must account for this.
///
/// Returns `(link_node_id, style_id)` pairs, one per rewrite, in the same
/// order as `rewrites` — the id of the removed original `<link>` paired
/// with the id of its freshly created replacement `<style>`. Callers that
/// captured a `<link>`'s node id *before* this function ran (e.g.
/// `FulgurNetProvider::drain_gcpm_by_link_node`) must remap through this
/// mapping afterward per the "Node id reuse hazard" note above —
/// `parse_html_with_local_resources` does exactly that.
pub(crate) fn apply_link_media_rewrites(
    doc: &mut HtmlDocument,
    rewrites: &[LinkMediaRewrite],
) -> Vec<(usize, usize)> {
    let mut id_map = Vec::with_capacity(rewrites.len());
    for rw in rewrites {
        let css = format!(
            r#"@import url("{}") {};"#,
            escape_css_url(&rw.href),
            rw.media
        );

        let mut mutator = doc.mutate();
        let style_id = mutator.create_element(make_qual_name("style"), vec![]);
        let text_id = mutator.create_text_node(&css);
        mutator.append_children(style_id, &[text_id]);
        mutator.insert_nodes_before(crate::blitz_adapter::bid(rw.link_node_id), &[style_id]);
        mutator.remove_and_drop_node(crate::blitz_adapter::bid(rw.link_node_id));
        id_map.push((rw.link_node_id, uid(style_id)));
    }
    id_map
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gcpm::TargetTextKind;
    use crate::units::F32Units;

    #[test]
    fn resolve_strips_inline_svg_file_image_refs() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("secret.png");
        std::fs::write(&png, crate::svg::TEST_PNG_1X1).unwrap();
        let html = format!(
            r#"<html><body><svg width="20" height="10">
                <image href="{file}" width="10" height="10"/>
                <image xlink:href="{file}" width="10" height="10"/>
                <image href="{data}" x="10" width="10" height="10"/>
            </svg></body></html>"#,
            file = png.display(),
            data = crate::svg::TEST_PNG_DATA_URL,
        );
        let mut doc = parse(&html, 400.0, &[]);
        resolve(&mut doc);

        let svg = doc
            .tree()
            .iter()
            .find_map(|(_, node)| {
                node.element_data()
                    .filter(|elem| (&elem.name.local) == "svg")
                    .map(|_| node)
            })
            .expect("inline svg element");
        let tree = extract_inline_svg_tree(svg, &crate::svg::SvgFonts::new(true, &[]))
            .expect("blitz parsed the inline svg");
        // Only the data URL survives; the two file references are dropped
        // before Blitz hands the subtree to usvg.
        assert_eq!(crate::svg::count_images(tree.root()), 1);
    }

    #[test]
    fn resolve_strips_inline_svg_markup_injected_through_text() {
        // `outer_html()` writes text nodes verbatim, so escaped markup in the
        // HTML would come back as a real `<image>` in the SVG source.
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("secret.png");
        std::fs::write(&png, crate::svg::TEST_PNG_1X1).unwrap();
        let html = format!(
            r#"<html><body><svg width="20" height="10"><g>&lt;image href="{file}" width="10" height="10"/&gt;</g><![CDATA[<image href="{file}" width="10" height="10"/>]]></svg></body></html>"#,
            file = png.display(),
        );
        let mut doc = parse(&html, 400.0, &[]);
        resolve(&mut doc);
        // A second resolve must not double-escape the text.
        resolve(&mut doc);

        let svg_id = doc
            .tree()
            .iter()
            .find(|(_, node)| {
                node.element_data()
                    .is_some_and(|elem| (&elem.name.local) == "svg")
            })
            .map(|(node_id, _)| node_id)
            .expect("inline svg element");
        let source = inline_svg_source(&doc, crate::blitz_adapter::uid(svg_id));
        let scan = crate::svg::scan_image_refs(&source).expect("source parses");
        assert!(scan.unsafe_attrs.is_empty(), "{source}");
        // The injected markup survives as escaped text, escaped only once.
        assert!(source.contains("&lt;image"), "{source}");
        assert!(!source.contains("&amp;lt;"), "{source}");
        let tree = extract_inline_svg_tree(
            doc.get_node(svg_id).unwrap(),
            &crate::svg::SvgFonts::new(true, &[]),
        )
        .expect("blitz parsed the inline svg");
        assert_eq!(crate::svg::count_images(tree.root()), 0);
    }

    #[test]
    fn unsafe_inline_svg_content_is_dropped_as_a_last_resort() {
        let mut doc = parse(
            r#"<html><body><svg><image href="/etc/secret.png"/></svg></body></html>"#,
            400.0,
            &[],
        );
        let svg_id = doc
            .tree()
            .iter()
            .find(|(_, node)| {
                node.element_data()
                    .is_some_and(|elem| (&elem.name.local) == "svg")
            })
            .map(|(node_id, _)| node_id)
            .expect("inline svg element");
        drop_inline_svg_content_if_unsafe(&mut doc, crate::blitz_adapter::uid(svg_id));
        assert!(doc.get_node(svg_id).unwrap().children.is_empty());
    }

    #[test]
    fn resolve_strips_href_from_inline_svg_with_bare_ampersand() {
        // blitz-dom 0.2 serialized the bare `&` as-is, so usvg could not
        // parse the subtree and never resolved the href. 0.3's
        // `svg_source` escapes text, the subtree parses, and the file
        // reference must therefore be stripped.
        let html = r#"<html><body><svg><text>a & b</text><image href="/etc/secret.png"/></svg></body></html>"#;
        let mut doc = parse(html, 400.0, &[]);
        resolve(&mut doc);
        let href = doc
            .tree()
            .iter()
            .filter_map(|(_, node)| node.element_data())
            .find(|elem| (&elem.name.local) == "image")
            .and_then(|elem| get_attr(elem, "href").map(str::to_owned));
        assert_eq!(href, None);
    }

    #[test]
    fn resolve_strips_feimage_fragments_and_nested_svg_refs() {
        // `feImage` `#id` links are dropped too: usvg reads the value as a
        // file path whenever its tree does not retain the target.
        let html = r##"<html><body><svg width="10" height="10"><rect id="shape" width="10" height="10"/><svg><filter id="f"><feImage href="#shape"/><feImage href="data:image/png;base64,AAAA"/></filter><image href="/etc/secret.png"/></svg></svg></body></html>"##;
        let mut doc = parse(html, 400.0, &[]);
        resolve(&mut doc);
        let hrefs = |local: &str| -> Vec<Option<String>> {
            doc.tree()
                .iter()
                .filter_map(|(_, node)| node.element_data())
                .filter(|elem| (&elem.name.local) == local)
                .map(|elem| get_attr(elem, "href").map(str::to_owned))
                .collect()
        };
        let mut fe_images = hrefs("feImage");
        fe_images.sort();
        assert_eq!(
            fe_images,
            vec![None, Some("data:image/png;base64,AAAA".to_owned())]
        );
        assert_eq!(hrefs("image"), vec![None]);
    }

    #[test]
    fn build_static_content_css_empty_for_no_mappings() {
        assert!(build_static_content_css(&[]).is_empty());
    }

    /// `relayout_position_fixed` must reshape every `position: fixed`
    /// subtree against the supplied viewport, not against the nearest
    /// positioned ancestor (the size that Taffy assigned during the
    /// first pass through `stylo_taffy::convert::map_position` flattens
    /// Fixed → Absolute). We construct a fixed div nested inside a
    /// 50px-wide abs ancestor with text wider than 50px, run the
    /// relayout, and assert the fixed element's `final_layout.size.width`
    /// expanded past the parent's 50px constraint — which only happens
    /// if Taffy was re-invoked with viewport-sized available space.
    #[test]
    fn relayout_position_fixed_reshapes_against_viewport() {
        let html = r#"<!doctype html>
<html><body style="margin:0">
<div id="abs" style="position:absolute; width:50px">
  <div id="fix" style="position:fixed">This text needs more than fifty pixels</div>
</div>
</body></html>"#;
        let mut doc = parse(html, 600.0, &[]);
        resolve(&mut doc);

        // Locate the fixed div before relayout to capture its size.
        fn find_by_id(doc: &HtmlDocument, id: &str) -> Option<usize> {
            fn walk(doc: &HtmlDocument, node_id: usize, target: &str) -> Option<usize> {
                let n = doc.get_node(crate::blitz_adapter::bid(node_id))?;
                if let Some(elem) = n.element_data()
                    && elem.attr(blitz_dom::LocalName::from("id")) == Some(target)
                {
                    return Some(node_id);
                }
                for &c in &n.children {
                    if let Some(found) = walk(doc, crate::blitz_adapter::uid(c), target) {
                        return Some(found);
                    }
                }
                None
            }
            walk(doc, crate::blitz_adapter::uid(doc.root_element().id), id)
        }
        let fix_id = find_by_id(&doc, "fix").expect("fixed div id=fix");
        let pre_width = doc
            .get_node(crate::blitz_adapter::bid(fix_id))
            .unwrap()
            .final_layout_or_zero()
            .size
            .width;
        // blitz-dom 0.2 flattened `fixed` to `absolute`, so its first pass
        // capped this box at the abs ancestor's 50px. 0.3 lays fixed boxes
        // out against the viewport itself, so the first pass is already
        // wide; the relayout below must keep it that way.
        assert!(
            pre_width > 50.5,
            "blitz-dom 0.3 first pass should already use the viewport; got {pre_width}"
        );

        // Now run the second pass with a 600 × 800 viewport and recheck.
        relayout_position_fixed(&mut doc, 600.0, 800.0);
        let post_width = doc
            .get_node(crate::blitz_adapter::bid(fix_id))
            .unwrap()
            .final_layout_or_zero()
            .size
            .width;
        assert!(
            post_width > 50.5,
            "viewport relayout should widen the fixed box past the 50px parent; \
             got {post_width} (pre was {pre_width})"
        );
    }

    /// fulgur-6wap: when a `position: fixed` element has `width: auto`
    /// with exactly one of `left`/`right` set, CSS 2.1 §10.3.7 says the
    /// width shrinks to fit content. Without the §10.3.7 path,
    /// `compute_root_layout` with `available_space = Definite(viewport_w)`
    /// makes `width = viewport_w`, and the start-side of a `right: 0`
    /// element resolves to `cb_w - viewport_w - 0 = 0`, painting at the
    /// left edge instead of the right. The repro mirrors WPT
    /// fixedpos-009-print: a fixed div with `right: 0` containing a
    /// 36×36 child should shrink to 36 px, not the viewport width.
    #[test]
    fn relayout_position_fixed_shrinks_to_fit_when_only_right_inset_set() {
        let html = r#"<!doctype html>
<html><body style="margin:0">
<div id="fix" style="position:fixed; right:0">
  <div id="child" style="width:36px; height:36px; background:black"></div>
</div>
</body></html>"#;
        let mut doc = parse(html, 600.0, &[]);
        resolve(&mut doc);

        fn find_by_id(doc: &HtmlDocument, id: &str) -> Option<usize> {
            fn walk(doc: &HtmlDocument, node_id: usize, target: &str) -> Option<usize> {
                let n = doc.get_node(crate::blitz_adapter::bid(node_id))?;
                if let Some(elem) = n.element_data()
                    && elem.attr(blitz_dom::LocalName::from("id")) == Some(target)
                {
                    return Some(node_id);
                }
                for &c in &n.children {
                    if let Some(found) = walk(doc, crate::blitz_adapter::uid(c), target) {
                        return Some(found);
                    }
                }
                None
            }
            walk(doc, crate::blitz_adapter::uid(doc.root_element().id), id)
        }
        let fix_id = find_by_id(&doc, "fix").expect("fixed div id=fix");

        relayout_position_fixed(&mut doc, 600.0, 800.0);
        let post_width = doc
            .get_node(crate::blitz_adapter::bid(fix_id))
            .unwrap()
            .final_layout_or_zero()
            .size
            .width;
        assert!(
            post_width < 600.0,
            "shrink-to-fit per CSS 2.1 §10.3.7: right:0 + width:auto must \
             not fill viewport (600); got {post_width}"
        );
        // The 36 px child sets max-content width; allow small slack for
        // box-model differences (borders, scrollbar) but not enough to
        // accommodate viewport-fill (~600).
        assert!(
            (post_width - 36.0).abs() < 1.0,
            "expected ~36 px shrink-to-fit width, got {post_width}"
        );
    }

    /// fulgur-6wap (regression net for the wrappable-text branch): CSS
    /// 2.1 §10.3.7 shrink-to-fit must clamp to the available width,
    /// `min(max(min-content, available), max-content)`. For a fixed
    /// element with `right: 0; width: auto` containing a long text node,
    /// the box must wrap to fit within the viewport — passing
    /// `AvailableSpace::MaxContent` to `compute_root_layout` would
    /// produce pure max-content (single unwrapped line) and overflow,
    /// which is exactly the regression coderabbit flagged on PR #342.
    #[test]
    fn relayout_position_fixed_shrink_to_fit_clamps_breakable_text_to_viewport() {
        let html = r#"<!doctype html>
<html><body style="margin:0">
<div id="fix" style="position:fixed; right:0; font-size:16px">This is a long sentence that should wrap to fit within the available viewport width when CSS 2.1 §10.3.7 shrink-to-fit is applied correctly, instead of laying out on a single very wide unwrapped line.</div>
</body></html>"#;
        let mut doc = parse(html, 600.0, &[]);
        resolve(&mut doc);

        fn find_by_id(doc: &HtmlDocument, id: &str) -> Option<usize> {
            fn walk(doc: &HtmlDocument, node_id: usize, target: &str) -> Option<usize> {
                let n = doc.get_node(crate::blitz_adapter::bid(node_id))?;
                if let Some(elem) = n.element_data()
                    && elem.attr(blitz_dom::LocalName::from("id")) == Some(target)
                {
                    return Some(node_id);
                }
                for &c in &n.children {
                    if let Some(found) = walk(doc, crate::blitz_adapter::uid(c), target) {
                        return Some(found);
                    }
                }
                None
            }
            walk(doc, crate::blitz_adapter::uid(doc.root_element().id), id)
        }
        let fix_id = find_by_id(&doc, "fix").expect("fixed div id=fix");

        // Viewport is 600 CSS px wide; shrink-to-fit available width
        // for `right: 0` is `viewport_w - 0 = 600`. The text's
        // max-content width is well over 600, so the box must clamp at
        // 600 and wrap, not stretch to max-content.
        relayout_position_fixed(&mut doc, 600.0, 800.0);
        let post_width = doc
            .get_node(crate::blitz_adapter::bid(fix_id))
            .unwrap()
            .final_layout_or_zero()
            .size
            .width;
        assert!(
            post_width <= 600.5,
            "shrink-to-fit must clamp at the available width (600); \
             got {post_width} — pure max-content would overflow viewport"
        );
    }

    #[test]
    fn parse_html_with_local_resources_orders_imports_before_parent() {
        // CSS cascade: `@import "child.css"` in parent.css must be
        // treated as if child.css were inlined at the top of parent.css,
        // so the parent's *own* rules override the imported ones when
        // they have the same specificity. The merged `cleaned_css` that
        // comes back from `parse_html_with_local_resources` feeds the
        // Pass-2 margin-box renderer, so the ordering there must match:
        // child rules first, parent rules last (so that later rules win).
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("parent.css"),
            r#"@import "child.css"; .parent-rule { color: red; }"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("child.css"),
            r#".child-rule { color: blue; }"#,
        )
        .unwrap();

        let html = r#"<!DOCTYPE html>
<html><head><link rel="stylesheet" href="parent.css"></head>
<body><p class="parent-rule child-rule">x</p></body></html>"#;

        let (_doc, gcpm, _column_css, _link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(
                html,
                400.0,
                10000,
                &[],
                true,
                Some(dir.path()),
            );

        let cleaned = &gcpm.cleaned_css;
        let child_pos = cleaned
            .find(".child-rule")
            .expect("child.css content should be in cleaned_css");
        let parent_pos = cleaned
            .find(".parent-rule")
            .expect("parent.css content should be in cleaned_css");
        assert!(
            child_pos < parent_pos,
            "child @import rules must come before parent's own rules in cleaned_css \
             to preserve CSS cascade. child at {child_pos}, parent at {parent_pos}.\n\
             cleaned_css:\n{cleaned}"
        );
    }

    // ── `link_gcpm_by_node` (fulgur-smlr) ──────────────────────────

    #[test]
    fn parse_html_with_local_resources_tags_single_link_by_node_id() {
        // A single `<link>` with no `@import` must produce exactly one
        // `link_gcpm_by_node` entry, keyed by that `<link>` element's own
        // node id, whose GCPM mappings mirror what that one file
        // declared.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("style.css"),
            r#".single-rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();

        let html = r#"<!DOCTYPE html>
<html><head><link id="the-link" rel="stylesheet" href="style.css"></head>
<body><p class="single-rule">x</p></body></html>"#;

        let (doc, _gcpm, _column_css, link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(
                html,
                400.0,
                10000,
                &[],
                true,
                Some(dir.path()),
            );

        assert_eq!(
            link_gcpm_by_node.len(),
            1,
            "expected exactly one top-level <link> entry, got {link_gcpm_by_node:?}"
        );

        use std::ops::Deref;
        let link_node_id = find_element_by_attr_id(doc.deref(), "the-link");
        let (node_id, ctx) = &link_gcpm_by_node[0];
        assert_eq!(
            *node_id, link_node_id,
            "entry must be keyed by the <link> element's own node id"
        );
        assert!(
            ctx.bookmark_mappings
                .iter()
                .any(|m| m.selector == ParsedSelector::Class("single-rule".to_string())),
            "expected the bookmark mapping declared in style.css, got {:?}",
            ctx.bookmark_mappings
        );
    }

    #[test]
    fn parse_html_with_local_resources_folds_import_subtree_into_one_link_entry() {
        // `<link href="parent.css">` where parent.css has
        // `@import "child.css"` must fold BOTH files' GCPM content into a
        // SINGLE `link_gcpm_by_node` entry keyed by the <link>'s own node
        // id (not two — child.css never gets its own entry, mirroring
        // `parse_html_with_local_resources_orders_imports_before_parent`
        // for the flat `cleaned_css` path). The child's mapping must
        // appear before the parent's own mapping in `bookmark_mappings`,
        // preserving the same child-before-parent post-order the
        // existing `cleaned_css` ordering test asserts.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("parent.css"),
            r#"@import "child.css"; .parent-rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("child.css"),
            r#".child-rule { bookmark-level: 2; bookmark-label: content(); }"#,
        )
        .unwrap();

        let html = r#"<!DOCTYPE html>
<html><head><link id="the-link" rel="stylesheet" href="parent.css"></head>
<body><p class="parent-rule child-rule">x</p></body></html>"#;

        let (doc, _gcpm, _column_css, link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(
                html,
                400.0,
                10000,
                &[],
                true,
                Some(dir.path()),
            );

        assert_eq!(
            link_gcpm_by_node.len(),
            1,
            "expected the whole @import subtree folded into ONE entry \
             (keyed by the top-level <link>), got {link_gcpm_by_node:?}"
        );

        use std::ops::Deref;
        let link_node_id = find_element_by_attr_id(doc.deref(), "the-link");
        let (node_id, ctx) = &link_gcpm_by_node[0];
        assert_eq!(
            *node_id, link_node_id,
            "the single folded entry must be keyed by the <link>'s node id, \
             not child.css (which has no node id of its own)"
        );

        let child_pos = ctx
            .bookmark_mappings
            .iter()
            .position(|m| m.selector == ParsedSelector::Class("child-rule".to_string()))
            .expect("child.css's bookmark mapping must be present");
        let parent_pos = ctx
            .bookmark_mappings
            .iter()
            .position(|m| m.selector == ParsedSelector::Class("parent-rule".to_string()))
            .expect("parent.css's own bookmark mapping must be present");
        assert!(
            child_pos < parent_pos,
            "child @import mapping must precede parent's own mapping (post-order), \
             child at {child_pos}, parent at {parent_pos}: {:?}",
            ctx.bookmark_mappings
        );
    }

    #[test]
    fn parse_html_with_local_resources_tags_two_independent_links_separately() {
        // Two independent top-level `<link>` tags (no `@import`) must
        // produce TWO `link_gcpm_by_node` entries, keyed by two DIFFERENT
        // node ids — node ids must not be accidentally shared between
        // unrelated `<link>` elements.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.css"),
            r#".a-rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("b.css"),
            r#".b-rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();

        let html = r#"<!DOCTYPE html>
<html><head>
<link id="link-a" rel="stylesheet" href="a.css">
<link id="link-b" rel="stylesheet" href="b.css">
</head>
<body><p class="a-rule b-rule">x</p></body></html>"#;

        let (doc, _gcpm, _column_css, link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(
                html,
                400.0,
                10000,
                &[],
                true,
                Some(dir.path()),
            );

        assert_eq!(
            link_gcpm_by_node.len(),
            2,
            "expected two independent <link> entries, got {link_gcpm_by_node:?}"
        );

        use std::ops::Deref;
        let link_a_id = find_element_by_attr_id(doc.deref(), "link-a");
        let link_b_id = find_element_by_attr_id(doc.deref(), "link-b");
        assert_ne!(
            link_a_id, link_b_id,
            "sanity: the two <link> elements must have distinct DOM node ids"
        );

        let node_ids: Vec<usize> = link_gcpm_by_node.iter().map(|(id, _)| *id).collect();
        assert!(
            node_ids.contains(&link_a_id) && node_ids.contains(&link_b_id),
            "expected entries keyed by both link-a's ({link_a_id}) and link-b's \
             ({link_b_id}) node ids, got {node_ids:?}"
        );
        assert_ne!(
            node_ids[0], node_ids[1],
            "the two entries must not share a node id"
        );
    }

    #[test]
    fn parse_html_with_local_resources_media_restricted_link_remaps_key_to_live_style_node() {
        // fulgur-smlr Part 0: a `<link rel=stylesheet media=X>` (X neither
        // empty nor "all") is fetched TWICE internally (see the "Known
        // limitation" doc comment on `parse_html_with_local_resources`) —
        // once directly for the original `<link>` node, ignoring `media`,
        // and once via the synthetic `<style>@import url(...) X;</style>`
        // that `apply_link_media_rewrites` creates. `Resource::Css` is
        // only ever reported for the first (a `<link>` element's own
        // fetch, never one reached via `@import`), so there is exactly
        // ONE `gcpm_by_link_node` entry — not two, and not zero.
        //
        // That entry is captured at fetch time keyed by the original
        // `<link>`'s node id, but `apply_link_media_rewrites` then removes
        // that `<link>` from `doc` and replaces it with the synthetic
        // `<style>` at a node id that can be a completely different slab
        // slot. Without a remap, the entry's key would dangle (or, with
        // 2+ media-restricted `<link>`s, silently point at a DIFFERENT
        // link's replacement node — see
        // `parse_html_with_local_resources_media_restricted_links_do_not_cross_attribute_after_remap`
        // below for that scenario). `parse_html_with_local_resources`
        // remaps the key through `apply_link_media_rewrites`'s returned
        // `(link_node_id, style_id)` pairs before returning, so the entry
        // here must now be keyed by the LIVE synthetic `<style>` node's
        // id, not the removed original `<link>`'s.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("print.css"),
            r#".print-rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();

        let html = r#"<!DOCTYPE html>
<html><head><link id="the-link" rel="stylesheet" href="print.css" media="print"></head>
<body><p class="print-rule">x</p></body></html>"#;

        let (doc, _gcpm, _column_css, link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(
                html,
                400.0,
                10000,
                &[],
                true,
                Some(dir.path()),
            );

        assert_eq!(
            link_gcpm_by_node.len(),
            1,
            "a media-restricted <link> must contribute exactly one \
             gcpm_by_link_node entry, got {link_gcpm_by_node:?}"
        );

        assert!(
            find_element_by_tag(&doc, "link").is_none(),
            "the original <link> must have been removed by the media rewrite"
        );
        let style_node_id =
            find_element_by_tag(&doc, "style").expect("synthetic <style> must exist");
        let (node_id, ctx) = &link_gcpm_by_node[0];
        assert_eq!(
            *node_id, style_node_id,
            "after the Part 0 remap, the entry must be keyed by the LIVE \
             synthetic <style>'s node id, not the removed original <link>'s \
             (possibly dangling or reused-by-someone-else) id"
        );
        assert!(
            ctx.bookmark_mappings
                .iter()
                .any(|m| m.selector == ParsedSelector::Class("print-rule".to_string())),
            "expected print.css's bookmark mapping, got {:?}",
            ctx.bookmark_mappings
        );
    }

    #[test]
    fn parse_html_with_local_resources_media_restricted_links_do_not_cross_attribute_after_remap() {
        // fulgur-smlr Part 0: the exact regression this fix targets. Two
        // `<link media=print>` tags in one document, each media-rewritten
        // to a synthetic `<style>@import ...>`. `doc`'s node arena is a
        // `slab::Slab` (LIFO free list): the first rewrite frees link A's
        // slot, and the second rewrite's `create_element` (for link B's
        // replacement `<style>`) can immediately reuse that freed slot.
        // Without the Part 0 remap, `link_gcpm_by_node`'s pre-rewrite keys
        // (captured at fetch time) would then be wrong: link A's entry
        // would dangle or resolve to link B's replacement node, and vice
        // versa, silently cross-attributing or dropping GCPM content.
        //
        // Assert BOTH entries survive, each keyed by a LIVE `<style>` node
        // in the final `doc`, and that each one's own content (a distinct
        // `bookmark-level` selector) is attributed to the correct
        // `@import` target — not swapped, not dropped, not duplicated.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.css"),
            r#".rule-a { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("b.css"),
            r#".rule-b { bookmark-level: 2; bookmark-label: content(); }"#,
        )
        .unwrap();

        let html = r#"<!DOCTYPE html>
<html><head>
<link rel="stylesheet" href="a.css" media="print">
<link rel="stylesheet" href="b.css" media="print">
</head>
<body><p class="rule-a rule-b">x</p></body></html>"#;

        let (doc, _gcpm, _column_css, link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(
                html,
                400.0,
                10000,
                &[],
                true,
                Some(dir.path()),
            );

        assert_eq!(
            link_gcpm_by_node.len(),
            2,
            "two media-restricted <link>s must contribute two entries, \
             got {link_gcpm_by_node:?}"
        );

        use std::ops::Deref;
        // Every live <style> node id in the final doc, so we can confirm
        // each entry's key resolves to a real, currently-live element
        // (not a stale/dangling pre-rewrite id).
        fn collect_style_ids(doc: &blitz_dom::BaseDocument, node_id: usize, out: &mut Vec<usize>) {
            let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) else {
                return;
            };
            if let Some(el) = node.element_data()
                && (&el.name.local) == "style"
            {
                out.push(node_id);
            }
            for &child_id in &node.children {
                collect_style_ids(doc, crate::blitz_adapter::uid(child_id), out);
            }
        }
        let mut live_style_ids = Vec::new();
        collect_style_ids(
            doc.deref(),
            crate::blitz_adapter::uid(doc.root_element().id),
            &mut live_style_ids,
        );
        assert_eq!(
            live_style_ids.len(),
            2,
            "expected exactly two synthetic <style> nodes, got {live_style_ids:?}"
        );

        assert!(
            find_element_by_tag(&doc, "link").is_none(),
            "both original <link>s must have been removed by the media rewrite"
        );

        // Each entry's key must be one of the two LIVE <style> ids...
        for (node_id, _) in &link_gcpm_by_node {
            assert!(
                live_style_ids.contains(node_id),
                "entry key {node_id} must be a live <style> node id, got live ids \
                 {live_style_ids:?} (this fails if the pre-remap dangling/stale key \
                 leaked through)"
            );
        }
        // ...and the two entries must not share a key (no cross-attribution
        // collapsing them onto the same node).
        assert_ne!(
            link_gcpm_by_node[0].0, link_gcpm_by_node[1].0,
            "the two entries must not share a node id after remap"
        );

        // Finally, confirm content: exactly one entry carries rule-a's
        // mapping and the OTHER carries rule-b's — never both on one
        // entry (which would mean the remap merged/duplicated) and never
        // neither (which would mean one was silently dropped).
        let has_rule_a: Vec<bool> = link_gcpm_by_node
            .iter()
            .map(|(_, ctx)| {
                ctx.bookmark_mappings
                    .iter()
                    .any(|m| m.selector == ParsedSelector::Class("rule-a".to_string()))
            })
            .collect();
        let has_rule_b: Vec<bool> = link_gcpm_by_node
            .iter()
            .map(|(_, ctx)| {
                ctx.bookmark_mappings
                    .iter()
                    .any(|m| m.selector == ParsedSelector::Class("rule-b".to_string()))
            })
            .collect();
        assert_eq!(
            has_rule_a.iter().filter(|&&b| b).count(),
            1,
            "exactly one entry must carry rule-a's mapping, got {link_gcpm_by_node:?}"
        );
        assert_eq!(
            has_rule_b.iter().filter(|&&b| b).count(),
            1,
            "exactly one entry must carry rule-b's mapping, got {link_gcpm_by_node:?}"
        );
        assert!(
            !(has_rule_a[0] && has_rule_b[0]),
            "a single entry must not carry BOTH rules' mappings (cross-attribution), \
             got {link_gcpm_by_node:?}"
        );
        assert!(
            !(has_rule_a[1] && has_rule_b[1]),
            "a single entry must not carry BOTH rules' mappings (cross-attribution), \
             got {link_gcpm_by_node:?}"
        );

        // Strongest check: correlate each entry's KEY (a live <style> node
        // id) with that SAME node's own `@import url("X.css")` text, and
        // confirm X.css is the file that actually declares the rule the
        // entry's `ctx` carries. This is the one check a "both entries'
        // content merely survived somewhere" style assertion would miss —
        // without the Part 0 remap, a key can resolve to a live <style>
        // node whose `@import` names the OTHER link's file while `ctx`
        // still carries content read from the correct file at fetch time,
        // i.e. content and key would point at two different links.
        fn style_import_href(doc: &blitz_dom::BaseDocument, style_id: usize) -> String {
            let node = doc
                .get_node(crate::blitz_adapter::bid(style_id))
                .expect("style node");
            let mut text = String::new();
            for &child_id in &node.children {
                if let Some(child) = doc.get_node(child_id)
                    && let blitz_dom::node::NodeData::Text(t) = &child.data
                {
                    text.push_str(&t.content);
                }
            }
            text
        }
        for (node_id, ctx) in &link_gcpm_by_node {
            let import_text = style_import_href(doc.deref(), *node_id);
            let carries_rule_a = ctx
                .bookmark_mappings
                .iter()
                .any(|m| m.selector == ParsedSelector::Class("rule-a".to_string()));
            if carries_rule_a {
                assert!(
                    import_text.contains(r#"url("a.css")"#),
                    "entry keyed by node {node_id} carries rule-a's mapping but its \
                     LIVE <style> node's @import is {import_text:?}, not a.css — \
                     key and content point at different links"
                );
            } else {
                assert!(
                    import_text.contains(r#"url("b.css")"#),
                    "entry keyed by node {node_id} carries rule-b's mapping but its \
                     LIVE <style> node's @import is {import_text:?}, not b.css — \
                     key and content point at different links"
                );
            }
        }
    }

    #[test]
    fn parse_html_with_local_resources_three_media_restricted_links_all_survive_remap() {
        // fulgur-smlr Part 0 edge case: 3+ media-restricted <link>s, not
        // just 2. Each rewrite in `apply_link_media_rewrites`'s loop frees
        // its own <link>'s slot right after creating its replacement
        // <style>, so slot reuse can chain across more than one pair (e.g.
        // link C's replacement could reuse link B's just-freed slot, which
        // itself may have reused link A's). The remap must stay correct
        // per-pair regardless of how many rewrites chain together.
        let dir = tempfile::tempdir().unwrap();
        for (name, sel, level) in [("a", "rule-a", 1), ("b", "rule-b", 2), ("c", "rule-c", 3)] {
            std::fs::write(
                dir.path().join(format!("{name}.css")),
                format!(".{sel} {{ bookmark-level: {level}; bookmark-label: content(); }}"),
            )
            .unwrap();
        }

        let html = r#"<!DOCTYPE html>
<html><head>
<link rel="stylesheet" href="a.css" media="print">
<link rel="stylesheet" href="b.css" media="print">
<link rel="stylesheet" href="c.css" media="print">
</head>
<body><p class="rule-a rule-b rule-c">x</p></body></html>"#;

        let (doc, _gcpm, _column_css, link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(
                html,
                400.0,
                10000,
                &[],
                true,
                Some(dir.path()),
            );

        assert_eq!(
            link_gcpm_by_node.len(),
            3,
            "three media-restricted <link>s must contribute three entries, \
             got {link_gcpm_by_node:?}"
        );
        assert!(
            find_element_by_tag(&doc, "link").is_none(),
            "all three original <link>s must have been removed by the media rewrite"
        );

        use std::ops::Deref;
        fn collect_style_ids(doc: &blitz_dom::BaseDocument, node_id: usize, out: &mut Vec<usize>) {
            let Some(node) = doc.get_node(crate::blitz_adapter::bid(node_id)) else {
                return;
            };
            if let Some(el) = node.element_data()
                && (&el.name.local) == "style"
            {
                out.push(node_id);
            }
            for &child_id in &node.children {
                collect_style_ids(doc, crate::blitz_adapter::uid(child_id), out);
            }
        }
        let mut live_style_ids = Vec::new();
        collect_style_ids(
            doc.deref(),
            crate::blitz_adapter::uid(doc.root_element().id),
            &mut live_style_ids,
        );
        assert_eq!(
            live_style_ids.len(),
            3,
            "expected exactly three synthetic <style> nodes, got {live_style_ids:?}"
        );

        // Every entry's key must be a live <style> id, and no two entries
        // may share a key.
        let mut keys: Vec<usize> = Vec::new();
        for (node_id, _) in &link_gcpm_by_node {
            assert!(
                live_style_ids.contains(node_id),
                "entry key {node_id} must be a live <style> node id, got live ids \
                 {live_style_ids:?}"
            );
            assert!(
                !keys.contains(node_id),
                "no two entries may share a node id, got {link_gcpm_by_node:?}"
            );
            keys.push(*node_id);
        }

        // Each of the three rules must appear in EXACTLY one entry, and no
        // entry may carry more than one rule's mapping.
        for sel in ["rule-a", "rule-b", "rule-c"] {
            let count = link_gcpm_by_node
                .iter()
                .filter(|(_, ctx)| {
                    ctx.bookmark_mappings
                        .iter()
                        .any(|m| m.selector == ParsedSelector::Class(sel.to_string()))
                })
                .count();
            assert_eq!(
                count, 1,
                "selector {sel} must appear in exactly one entry, got {link_gcpm_by_node:?}"
            );
        }
        for (node_id, ctx) in &link_gcpm_by_node {
            assert_eq!(
                ctx.bookmark_mappings.len(),
                1,
                "entry keyed by {node_id} must carry exactly one rule's mapping \
                 (no cross-attribution merge), got {:?}",
                ctx.bookmark_mappings
            );
        }
    }

    struct NoOpPass;
    impl DomPass for NoOpPass {
        fn apply(&self, _doc: &mut HtmlDocument, _ctx: &PassContext<'_>) {}
    }

    #[test]
    fn test_parse_resolve_roundtrip() {
        let html = "<html><body><p>Hello</p></body></html>";
        let mut doc = parse(html, 400.0, &[]);
        let ctx = PassContext { font_data: &[] };
        apply_passes(&mut doc, &[Box::new(NoOpPass)], &ctx);
        resolve(&mut doc);
        let root = doc.root_element();
        assert!(!root.children.is_empty());
    }

    #[test]
    fn test_parse_and_layout_unchanged() {
        let html = "<html><body><p>Test</p></body></html>";
        let doc = parse_and_layout(html, 400.0_f32.as_px(), 600.0_f32.as_px(), &[], true);
        let root = doc.root_element();
        assert!(!root.children.is_empty());
    }

    #[test]
    fn test_inject_css_pass_adds_style() {
        let html = "<html><head></head><body><p>Hello</p></body></html>";
        let mut doc = parse(html, 400.0, &[]);
        let pass = InjectCssPass {
            css: "p { color: red; }".to_string(),
        };
        let ctx = PassContext { font_data: &[] };
        apply_passes(&mut doc, &[Box::new(pass)], &ctx);
        resolve(&mut doc);
        assert!(
            find_element_by_tag(&doc, "style").is_some(),
            "Expected a <style> element to be injected into the DOM"
        );
    }

    #[test]
    fn test_inject_css_pass_empty_css_is_noop() {
        let html = "<html><body><p>Hello</p></body></html>";
        let mut doc = parse(html, 400.0, &[]);
        let pass = InjectCssPass { css: String::new() };
        let ctx = PassContext { font_data: &[] };
        apply_passes(&mut doc, &[Box::new(pass)], &ctx);
        resolve(&mut doc);
        assert!(
            find_element_by_tag(&doc, "style").is_none(),
            "Expected no <style> element when CSS is empty"
        );
    }

    /// fulgur-smlr: guards the AssetBundle-injected `<style>` node's
    /// TARGETED merge (folding in only `combined_css`'s DIRECT
    /// `running_mappings`, never re-touching `bookmark_mappings`) against
    /// regressing back to a whole-context `extend_from` — see
    /// `document_ordered_gcpm_mappings`'s doc comment "Merge strategy"
    /// section. Asserts the RAW `bookmark_mappings` COUNT directly (not
    /// through a winner-take-all consumer like `BookmarkPass`, which would
    /// mask a regression since duplicating a subsequence doesn't change
    /// which mapping wins a last-write cascade). Mirrors the real pipeline
    /// shape: `combined_css` is parsed once (as `engine.rs` does at the
    /// top of `layout_to_drawables`) to get `cleaned_css`, which is what
    /// actually gets injected via `InjectCssPass` — `bookmark-level`/
    /// `bookmark-label` survive verbatim in `cleaned_css` (unlike
    /// `position: running(...)`, which IS stripped), so the seed map's own
    /// walk over the injected node already produces one mapping before
    /// `document_ordered_gcpm_mappings`'s targeted-merge step runs at all.
    #[test]
    fn document_ordered_gcpm_mappings_assetbundle_merge_does_not_duplicate_bookmark_mapping() {
        let combined_css = r#".target { bookmark-level: 1; bookmark-label: "X"; }"#;
        let gcpm = crate::gcpm::parser::parse_gcpm(combined_css);
        let css_to_inject = gcpm.cleaned_css.clone();
        assert!(
            css_to_inject.contains("bookmark-level"),
            "sanity: bookmark-level must survive verbatim in cleaned_css \
             for this test to actually exercise the targeted-merge \
             distinction, got {css_to_inject:?}"
        );

        let html = "<html><head></head><body><p class=\"target\">Content</p></body></html>";
        let mut doc = parse(html, 400.0, &[]);
        let pass = InjectCssPass { css: css_to_inject };
        let ctx = PassContext { font_data: &[] };
        apply_passes(&mut doc, &[Box::new(pass)], &ctx);

        let (running, bookmarks) = document_ordered_gcpm_mappings(
            &doc,
            combined_css,
            true, // assetbundle_css_injected
            &[],  // link_gcpm_by_node
            Vec::new(),
            None, // base_path
        );

        assert!(running.is_empty());
        assert_eq!(
            bookmarks.len(),
            1,
            "AssetBundle's bookmark-level rule must appear exactly once — \
             duplicated to 2 if the targeted merge regresses back to a \
             whole-context extend_from, got {bookmarks:?}"
        );
        assert_eq!(
            bookmarks[0].selector,
            ParsedSelector::Class("target".to_string())
        );
    }

    /// fulgur-smlr code review (final pass across the whole
    /// bbcd3e98..cf8dfb8f range): guards the `link_gcpm_by_node` merge
    /// (`insert`, not `extend_from`) against the media-rewritten `<link>`
    /// case specifically — see `document_ordered_gcpm_mappings`'s doc
    /// comment "Merge strategy" section. Since round 2's
    /// `parse_gcpm_with_style_imports` fix, `collect_inline_gcpm_by_node`'s
    /// seed walk now resolves the media-rewrite replacement
    /// `<style>@import url(...) media;</style>` node's own `@import` too
    /// (ignoring the media qualifier) — producing a duplicate of the SAME
    /// content `link_gcpm_by_node`'s (remapped) entry for that same node
    /// id already carries via `net.rs`'s real fetch. Asserts the RAW
    /// mapping count directly (not PDF outline titles — outline-title
    /// assertions are exactly what let this slip through undetected
    /// across two prior review rounds, since `BookmarkPass`/
    /// `RunningElementPass` are winner-take-all and mask exact-duplicate
    /// mappings). Covers a media-restricted `<link>` whose file has a
    /// NESTED `@import` (`direct.css` imports `nested.css`), so this test
    /// catches duplication in both the direct and the nested content, not
    /// just the top-level file.
    #[test]
    fn document_ordered_gcpm_mappings_media_link_merge_does_not_duplicate_bookmark_mapping() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("direct.css"),
            r#"@import "nested.css"; .direct-rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("nested.css"),
            r#".nested-rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();

        let html = r#"<!DOCTYPE html>
<html><head><link rel="stylesheet" href="direct.css" media="print"></head>
<body><p class="direct-rule nested-rule">x</p></body></html>"#;

        let (doc, _gcpm, _column_css, link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(
                html,
                400.0,
                10000,
                &[],
                true,
                Some(dir.path()),
            );

        let (running, bookmarks) = document_ordered_gcpm_mappings(
            &doc,
            "",    // combined_css — no AssetBundle CSS in this scenario
            false, // assetbundle_css_injected
            &link_gcpm_by_node,
            Vec::new(),
            Some(dir.path()),
        );

        assert!(running.is_empty());
        assert_eq!(
            bookmarks.len(),
            2,
            "expected exactly one mapping each from direct.css and \
             nested.css — a media-restricted <link>'s content must not be \
             duplicated by the seed map's own (now non-empty since round \
             2) @import resolution of the media-rewrite replacement \
             <style> node, got {bookmarks:?}"
        );
        let direct_count = bookmarks
            .iter()
            .filter(|m| m.selector == ParsedSelector::Class("direct-rule".to_string()))
            .count();
        let nested_count = bookmarks
            .iter()
            .filter(|m| m.selector == ParsedSelector::Class("nested-rule".to_string()))
            .count();
        assert_eq!(
            direct_count, 1,
            "direct.css's own rule must appear exactly once, got {bookmarks:?}"
        );
        assert_eq!(
            nested_count, 1,
            "nested.css's rule (reached via direct.css's own @import) must \
             appear exactly once, got {bookmarks:?}"
        );
    }

    /// Defensive guard for `resolve_style_imports`'s filesystem-based
    /// recursion: a cyclic `@import` chain (`a.css` imports `b.css` imports
    /// `a.css`, ...) must not infinite-loop or stack overflow.
    ///
    /// Termination here is actually driven by the `visited` `HashSet`, not
    /// `MAX_STYLE_IMPORT_DEPTH`: the third hop (`b.css`'s own `@import
    /// "a.css"`) resolves to a path already in `visited` and is skipped
    /// immediately, so recursion stops at depth 2 — the depth cap (16)
    /// never comes into play for this LINEAR cycle at all. That's also
    /// exactly why this test alone doesn't prove the visited-set guards
    /// against BRANCHING (multiple `@import`s of the same target within
    /// one file) — see
    /// `resolve_style_imports_bounds_combinatorial_self_reference` for
    /// that case, which a depth-only guard would not survive.
    #[test]
    fn resolve_style_imports_bounds_cyclic_import_chain() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.css"),
            r#"@import "b.css"; .rule-a { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("b.css"),
            r#"@import "a.css"; .rule-b { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();

        let css = r#"@import url("a.css");"#;
        let ctx = parse_gcpm_with_style_imports(css, Some(dir.path()));

        // Exactly one mapping per distinct file (a.css, b.css) — the
        // visited-set means each is read and parsed exactly once, so this
        // is now an exact count, not just a bound.
        assert_eq!(
            ctx.bookmark_mappings.len(),
            2,
            "expected exactly one mapping each from a.css and b.css (each \
             visited exactly once), got {:?}",
            ctx.bookmark_mappings
        );
    }

    /// Blocking regression guard (found in code review): `@import`
    /// resolution must be immune to COMBINATORIAL, not just cyclic,
    /// blowup. A file with `k` `@import` statements pointing at the same
    /// (or a small set of) target(s) causes `resolve_style_imports` to
    /// recurse into that target `k` times at EVERY level it's reachable
    /// from — without the `visited` set, a self-referencing file with 3
    /// imports of itself produces on the order of `3^MAX_STYLE_IMPORT_DEPTH`
    /// recursive calls (confirmed in review to not complete within 60
    /// seconds). The `visited` `HashSet` converts this to
    /// O(distinct files) regardless of branching factor: the first
    /// `@import "self.css"` visits and reads it; the other two (and every
    /// subsequent reference at any depth) are `HashSet` lookups that skip
    /// immediately. Asserts a generous-but-real wall-clock bound so a
    /// regression back to depth-only bounding (which would hang for
    /// minutes, not merely run slow) fails this test rather than the CI
    /// timeout.
    #[test]
    fn resolve_style_imports_bounds_combinatorial_self_reference() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("self.css"),
            r#"@import "self.css"; @import "self.css"; @import "self.css"; .rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();

        let css = r#"@import url("self.css");"#;
        let start = std::time::Instant::now();
        let ctx = parse_gcpm_with_style_imports(css, Some(dir.path()));
        let elapsed = start.elapsed();

        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "combinatorial @import resolution took {elapsed:?} — expected \
             near-instant (O(1) distinct files) with the visited-set guard \
             in place; a multi-second-or-more result means the guard \
             regressed back to depth-only bounding"
        );
        // self.css is visited exactly once (the first of the three
        // identical @imports); its own rule appears exactly once, not
        // three times and not zero times.
        assert_eq!(
            ctx.bookmark_mappings.len(),
            1,
            "self.css must be visited exactly once despite being \
             @import-ed 3 times, got {:?}",
            ctx.bookmark_mappings
        );
    }

    /// Codex review (PR #768, discussion r4039213840): a LEGITIMATE repeat
    /// of the same import target (not a cycle — `a.css` never itself
    /// imports anything) must still be replayed at each of its textual
    /// positions, not collapsed to one occurrence. `@import "a.css";
    /// @import "b.css"; @import "a.css";` must fold `a`'s content in
    /// TWICE, so the final `a.css` occurrence can still win an
    /// equal-specificity cascade tie over `b.css` — collapsing it (the old
    /// single shared `visited` set's behavior) would silently make `b.css`
    /// win instead.
    #[test]
    fn resolve_style_imports_replays_repeated_non_cyclic_import() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.css"),
            r#".rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("b.css"),
            r#".other { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();

        let css = r#"@import "a.css"; @import "b.css"; @import "a.css";"#;
        let ctx = parse_gcpm_with_style_imports(css, Some(dir.path()));

        let selectors: Vec<_> = ctx
            .bookmark_mappings
            .iter()
            .map(|m| m.selector.clone())
            .collect();
        assert_eq!(
            selectors,
            vec![
                ParsedSelector::Class("rule".to_string()),
                ParsedSelector::Class("other".to_string()),
                ParsedSelector::Class("rule".to_string()),
            ],
            "expected a, b, a in cascade order, got {:?}",
            ctx.bookmark_mappings
        );
    }

    /// Codex review (PR #768, discussion r4039213844): an `@import` href
    /// must be resolved as a URL against the importing stylesheet's own
    /// directory, not joined as a raw filesystem path component. A query
    /// string (`?v=1`) is part of the URL, not the filename, and a
    /// percent-escape (`%20`) must be decoded — Blitz's own fetch path
    /// resolves both the same way, so `resolve_style_imports` must match
    /// it or silently drop the imported GCPM content.
    #[test]
    fn resolve_style_imports_resolves_href_with_query_string() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("chapters.css"),
            r#".rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();

        let css = r#"@import "chapters.css?v=1";"#;
        let ctx = parse_gcpm_with_style_imports(css, Some(dir.path()));

        assert_eq!(
            ctx.bookmark_mappings.len(),
            1,
            "a query string on the href must not prevent resolving the \
             underlying file, got {:?}",
            ctx.bookmark_mappings
        );
    }

    #[test]
    fn resolve_style_imports_resolves_percent_encoded_href() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("chapter one.css"),
            r#".rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();

        let css = r#"@import "chapter%20one.css";"#;
        let ctx = parse_gcpm_with_style_imports(css, Some(dir.path()));

        assert_eq!(
            ctx.bookmark_mappings.len(),
            1,
            "a percent-encoded href must decode to the real filename, \
             got {:?}",
            ctx.bookmark_mappings
        );
    }

    /// Codex review (PR #768, discussion r4039620905): the cache must not
    /// replay a TRUNCATED result for a file first reached near
    /// `MAX_STYLE_IMPORT_DEPTH`, when that same file is later reached
    /// again from a shallower position with enough depth budget left to
    /// resolve it fully. `shared.css` is reached twice: once through a
    /// 15-level wrapper chain (landing it at depth 16 — the cap — so its
    /// own `@import "child.css"` never resolves), and once directly at
    /// depth 1 (plenty of budget left). Keying the cache by `(path, depth)`
    /// instead of just `path` means the second reference is a cache MISS
    /// and gets fully resolved, so `child.css`'s mapping must be present
    /// — a bare-path-keyed cache would incorrectly replay the first,
    /// truncated resolution and drop it entirely.
    #[test]
    fn resolve_style_imports_does_not_reuse_depth_truncated_cache_entry() {
        let dir = tempfile::tempdir().unwrap();

        // 15-level wrapper chain: level1.css -> level2.css -> ... ->
        // level15.css -> shared.css. `shared.css` is processed at
        // depth 15, so ITS OWN `@import "child.css"` computes
        // child_depth = 16 == MAX_STYLE_IMPORT_DEPTH and never resolves.
        for i in 1..15 {
            std::fs::write(
                dir.path().join(format!("level{i}.css")),
                format!(r#"@import "level{}.css";"#, i + 1),
            )
            .unwrap();
        }
        std::fs::write(dir.path().join("level15.css"), r#"@import "shared.css";"#).unwrap();
        std::fs::write(
            dir.path().join("shared.css"),
            r#"@import "child.css"; .shared-rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("child.css"),
            r#".child-rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();

        // Root imports the deep chain FIRST (so shared.css's truncated
        // resolution is cached before the direct reference is seen), then
        // imports shared.css directly at depth 1.
        let css = r#"@import "level1.css"; @import "shared.css";"#;
        let ctx = parse_gcpm_with_style_imports(css, Some(dir.path()));

        let child_rule_count = ctx
            .bookmark_mappings
            .iter()
            .filter(|m| m.selector == ParsedSelector::Class("child-rule".to_string()))
            .count();
        assert!(
            child_rule_count >= 1,
            "child.css's mapping must be resolved via the direct, \
             shallow reference to shared.css even though an earlier deep \
             chain reference to the same file was truncated by the depth \
             cap — got {:?}",
            ctx.bookmark_mappings
        );
    }

    /// Codex review (PR #768, discussion r4039797387): whether a file's
    /// resolution is "cut short" depends on which ancestors are active on
    /// the CURRENT call chain, not on the file itself — so a cut-short
    /// result must never be cached, even when keyed by depth. `a.css`
    /// imports `x.css`, and `x.css` imports `a.css` back (a genuine
    /// cycle): resolving `x.css` while `a.css` is an active ancestor
    /// cuts off `x.css`'s own attempt to re-enter `a.css`. A SEPARATE,
    /// sibling reference to `x.css` (via `sibling.css`, never nested
    /// under `a.css`) is not part of that cycle at all and must resolve
    /// `x.css` -> `a.css` fully — a bug would instead replay the
    /// first (incomplete) resolution's cached, `a.css`-omitting result.
    #[test]
    fn resolve_style_imports_does_not_cache_cycle_truncated_result() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.css"),
            r#"@import "x.css"; .a-rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("x.css"),
            r#"@import "a.css"; .x-rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("sibling.css"),
            r#"@import "x.css"; .sibling-rule { bookmark-level: 1; bookmark-label: content(); }"#,
        )
        .unwrap();

        // `a.css` is resolved FIRST (so a cache bug would seed a
        // truncated entry for `x.css` before `sibling.css` ever gets a
        // chance to reach it independently).
        let css = r#"@import "a.css"; @import "sibling.css";"#;
        let ctx = parse_gcpm_with_style_imports(css, Some(dir.path()));

        let a_rule_count = ctx
            .bookmark_mappings
            .iter()
            .filter(|m| m.selector == ParsedSelector::Class("a-rule".to_string()))
            .count();
        assert!(
            a_rule_count >= 2,
            "sibling.css's independent reference to x.css must resolve \
             a.css's content fresh (not part of the a.css<->x.css cycle \
             in THIS context), so a-rule must appear once from the direct \
             a.css import and once more via sibling.css -> x.css -> \
             a.css — got {:?}",
            ctx.bookmark_mappings
        );
    }

    /// Codex review (PR #768, discussion r4039954605 — P1): a file inside
    /// a genuine `@import` cycle is never cached (see
    /// `resolve_style_imports_does_not_cache_cycle_truncated_result`
    /// above), so `cache` gives a CYCLIC, branching subgraph no help at
    /// all — reintroducing the exact `k^depth` blowup
    /// `resolve_style_imports_bounds_combinatorial_self_reference`
    /// already guards against for the acyclic case. Builds an 8-file
    /// chain (`level0` -> `level1` -> ... -> `level7` -> `level0`, closing
    /// the cycle) where EVERY level imports the next 3 times — with no
    /// budget this is on the order of `3^8` (~6500) uncached
    /// read+parse+recurse operations; `MAX_STYLE_IMPORT_TOTAL_READS`
    /// must keep it fast regardless.
    #[test]
    fn resolve_style_imports_bounds_cyclic_branching_via_read_budget() {
        let dir = tempfile::tempdir().unwrap();
        const CYCLE_LEN: usize = 8;
        for i in 0..CYCLE_LEN {
            let next = (i + 1) % CYCLE_LEN;
            std::fs::write(
                dir.path().join(format!("level{i}.css")),
                format!(
                    r#"@import "level{next}.css"; @import "level{next}.css"; @import "level{next}.css"; .level{i}-rule {{ bookmark-level: 1; bookmark-label: content(); }}"#
                ),
            )
            .unwrap();
        }

        let css = r#"@import url("level0.css");"#;
        let start = std::time::Instant::now();
        let _ctx = parse_gcpm_with_style_imports(css, Some(dir.path()));
        let elapsed = start.elapsed();

        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "cyclic branching import resolution took {elapsed:?} — expected \
             MAX_STYLE_IMPORT_TOTAL_READS to bound total work even though \
             every file in this cycle is uncacheable; a multi-second-or-more \
             result means the read-budget guard regressed"
        );
    }

    /// Codex review (PR #768, discussion r4039213856): `document_has_style_import`
    /// is the cheap presence check `Engine::render`'s gate now consults so it
    /// doesn't skip `document_ordered_gcpm_mappings` (and therefore never
    /// resolve the import) just because a bare, import-blind parse found no
    /// direct `position: running()` rule.
    #[test]
    fn document_has_style_import_detects_top_level_import() {
        let html = r#"<!doctype html><html><head>
            <style>@import "foo.css";</style>
        </head><body>x</body></html>"#;
        let (doc, _gcpm, _column_css, _link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(html, 400.0, 10000, &[], true, None);
        assert!(document_has_style_import(&doc));
    }

    #[test]
    fn document_has_style_import_false_for_no_style_import() {
        let html = r#"<!doctype html><html><head>
            <style>.x { color: red; }</style>
        </head><body>x</body></html>"#;
        let (doc, _gcpm, _column_css, _link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(html, 400.0, 10000, &[], true, None);
        assert!(!document_has_style_import(&doc));
    }

    #[test]
    fn document_has_style_import_false_for_no_style_tag_at_all() {
        let html = r#"<!doctype html><html><body>x</body></html>"#;
        let (doc, _gcpm, _column_css, _link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(html, 400.0, 10000, &[], true, None);
        assert!(!document_has_style_import(&doc));
    }

    #[test]
    fn test_running_element_pass_extracts_by_class() {
        let html = r#"<html><head><style>.header { display: none; }</style></head><body>
            <div class="header">Header Content</div>
            <p>Body text</p>
        </body></html>"#;
        let mut doc = parse(html, 400.0, &[]);

        let gcpm = crate::gcpm::GcpmContext {
            margin_boxes: vec![],
            running_mappings: vec![crate::gcpm::RunningMapping {
                parsed: crate::gcpm::ParsedSelector::Class("header".to_string()),
                running_name: "pageHeader".to_string(),
            }],
            string_set_mappings: vec![],
            counter_mappings: vec![],
            content_counter_mappings: vec![],
            static_content_mappings: vec![],
            page_settings: vec![],
            bookmark_mappings: vec![],
            cleaned_css: String::new(),
        };

        let pass = RunningElementPass::new(gcpm.running_mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);

        let store = pass.into_running_store();
        assert_eq!(
            store.instance_count(),
            1,
            "Expected exactly one running element instance to be registered"
        );
        assert_eq!(store.name_of(0), Some("pageHeader"));
        let html_content = store.get_html(0).unwrap();
        assert!(
            html_content.contains("Header Content"),
            "Expected serialized HTML to contain 'Header Content', got: {html_content}"
        );
    }

    #[test]
    fn test_running_element_pass_extracts_by_id() {
        let html = r#"<html><head><style>#title { display: none; }</style></head><body>
            <h1 id="title">Doc Title</h1>
            <p>Body text</p>
        </body></html>"#;
        let mut doc = parse(html, 400.0, &[]);

        let gcpm = crate::gcpm::GcpmContext {
            margin_boxes: vec![],
            running_mappings: vec![crate::gcpm::RunningMapping {
                parsed: crate::gcpm::ParsedSelector::Id("title".to_string()),
                running_name: "pageTitle".to_string(),
            }],
            string_set_mappings: vec![],
            counter_mappings: vec![],
            content_counter_mappings: vec![],
            static_content_mappings: vec![],
            page_settings: vec![],
            bookmark_mappings: vec![],
            cleaned_css: String::new(),
        };

        let pass = RunningElementPass::new(gcpm.running_mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);

        let store = pass.into_running_store();
        assert_eq!(store.instance_count(), 1);
        assert_eq!(store.name_of(0), Some("pageTitle"));
        assert!(store.get_html(0).unwrap().contains("Doc Title"));
    }

    #[test]
    fn find_running_name_prefers_higher_specificity_over_vec_position() {
        // Class mapping is FIRST in the Vec (would win under the old
        // first-match rule). Id mapping is SECOND but must win because it
        // has higher specificity.
        let html = r#"<html><head></head><body>
            <div id="main-hdr" class="hdr">Header Content</div>
            <p>Body text</p>
        </body></html>"#;
        let mut doc = parse(html, 400.0, &[]);

        let mappings = vec![
            crate::gcpm::RunningMapping {
                parsed: crate::gcpm::ParsedSelector::Class("hdr".to_string()),
                running_name: "fromClass".to_string(),
            },
            crate::gcpm::RunningMapping {
                parsed: crate::gcpm::ParsedSelector::Id("main-hdr".to_string()),
                running_name: "fromId".to_string(),
            },
        ];

        let pass = RunningElementPass::new(mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);

        let store = pass.into_running_store();
        assert_eq!(store.instance_count(), 1);
        assert_eq!(
            store.name_of(0),
            Some("fromId"),
            "Id selector (higher specificity) must win over Class selector \
             despite appearing later in the mappings Vec"
        );
    }

    #[test]
    fn find_running_name_prefers_higher_specificity_when_it_comes_first() {
        // Mirror image of the test above: Id is FIRST, so a naive
        // "last match wins" rule (ignoring specificity entirely) would
        // pick the Class mapping. Specificity must still win regardless
        // of which mapping comes first or last in the Vec.
        let html = r#"<html><head></head><body>
            <div id="main-hdr" class="hdr">Header Content</div>
            <p>Body text</p>
        </body></html>"#;
        let mut doc = parse(html, 400.0, &[]);

        let mappings = vec![
            crate::gcpm::RunningMapping {
                parsed: crate::gcpm::ParsedSelector::Id("main-hdr".to_string()),
                running_name: "fromId".to_string(),
            },
            crate::gcpm::RunningMapping {
                parsed: crate::gcpm::ParsedSelector::Class("hdr".to_string()),
                running_name: "fromClass".to_string(),
            },
        ];

        let pass = RunningElementPass::new(mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);

        let store = pass.into_running_store();
        assert_eq!(store.instance_count(), 1);
        assert_eq!(
            store.name_of(0),
            Some("fromId"),
            "specificity must outrank Vec position: Id wins even though \
             the lower-specificity Class mapping comes later"
        );
    }

    #[test]
    fn find_running_name_breaks_specificity_ties_by_later_vec_position() {
        // Both mappings are Class selectors (equal specificity) and both
        // match the same element. The one later in the Vec must win, same
        // as real CSS "last rule wins" behavior for equal specificity.
        let html = r#"<html><head></head><body>
            <div class="hdr">Header Content</div>
            <p>Body text</p>
        </body></html>"#;
        let mut doc = parse(html, 400.0, &[]);

        let mappings = vec![
            crate::gcpm::RunningMapping {
                parsed: crate::gcpm::ParsedSelector::Class("hdr".to_string()),
                running_name: "firstClass".to_string(),
            },
            crate::gcpm::RunningMapping {
                parsed: crate::gcpm::ParsedSelector::Class("hdr".to_string()),
                running_name: "secondClass".to_string(),
            },
        ];

        let pass = RunningElementPass::new(mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);

        let store = pass.into_running_store();
        assert_eq!(store.instance_count(), 1);
        assert_eq!(
            store.name_of(0),
            Some("secondClass"),
            "On equal specificity, the later mapping in the Vec must win the tie"
        );
    }

    #[test]
    fn test_running_element_pass_no_mappings_is_noop() {
        let html = "<html><body><p>Hello</p></body></html>";
        let mut doc = parse(html, 400.0, &[]);

        let gcpm = crate::gcpm::GcpmContext {
            margin_boxes: vec![],
            running_mappings: vec![],
            string_set_mappings: vec![],
            counter_mappings: vec![],
            content_counter_mappings: vec![],
            static_content_mappings: vec![],
            page_settings: vec![],
            bookmark_mappings: vec![],
            cleaned_css: String::new(),
        };

        let pass = RunningElementPass::new(gcpm.running_mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);

        let store = pass.into_running_store();
        assert_eq!(store.instance_count(), 0);
    }

    #[test]
    fn test_running_element_pass_skips_head_elements() {
        let html = r#"<html><head><style id="injected">p { color: red; }</style></head><body>
            <p>Body text</p>
        </body></html>"#;
        let mut doc = parse(html, 400.0, &[]);

        let gcpm = crate::gcpm::GcpmContext {
            margin_boxes: vec![],
            running_mappings: vec![crate::gcpm::RunningMapping {
                parsed: crate::gcpm::ParsedSelector::Id("injected".to_string()),
                running_name: "shouldNotMatch".to_string(),
            }],
            string_set_mappings: vec![],
            counter_mappings: vec![],
            content_counter_mappings: vec![],
            static_content_mappings: vec![],
            page_settings: vec![],
            bookmark_mappings: vec![],
            cleaned_css: String::new(),
        };

        let pass = RunningElementPass::new(gcpm.running_mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);

        let store = pass.into_running_store();
        assert_eq!(
            store.instance_count(),
            0,
            "Elements inside <head> (like <style>) should not be matched as running elements"
        );
    }

    // NOTE: The previous LinkStylesheetPass tests have been removed.
    // <link rel="stylesheet"> resolution now happens via Blitz's own
    // loader, driven by `crate::net::FulgurNetProvider`. Path-traversal,
    // http(s) rejection and missing-file behaviour are tested in
    // `crates/fulgur/src/net.rs`.

    #[test]
    fn test_counter_pass_generates_css() {
        use crate::gcpm::{
            ContentCounterMapping, CounterMapping, CounterOp, CounterStyle, PseudoElement,
        };

        let html = r#"<html><body>
            <h2>Chapter One</h2>
            <h2>Chapter Two</h2>
        </body></html>"#;
        let mut doc = parse(html, 400.0, &[]);
        let ctx = PassContext { font_data: &[] };

        let counter_mappings = vec![
            CounterMapping {
                parsed: crate::gcpm::ParsedSelector::Tag("body".into()),
                ops: vec![CounterOp::Reset {
                    name: "chapter".into(),
                    value: 0,
                }],
            },
            CounterMapping {
                parsed: crate::gcpm::ParsedSelector::Tag("h2".into()),
                ops: vec![CounterOp::Increment {
                    name: "chapter".into(),
                    value: 1,
                }],
            },
        ];

        let content_mappings = vec![ContentCounterMapping {
            parsed: crate::gcpm::ParsedSelector::Tag("h2".into()),
            pseudo: PseudoElement::Before,
            content: vec![
                crate::gcpm::ContentItem::Counter {
                    name: "chapter".into(),
                    style: CounterStyle::Decimal,
                },
                crate::gcpm::ContentItem::String(". ".into()),
            ],
        }];

        let pass = CounterPass::new(counter_mappings, content_mappings);
        pass.apply(&mut doc, &ctx);

        let css = pass.generated_css();
        // Should contain resolved values "1. " and "2. "
        assert!(
            css.contains("1. "),
            "CSS should contain resolved '1. ', got: {css}"
        );
        assert!(
            css.contains("2. "),
            "CSS should contain resolved '2. ', got: {css}"
        );

        let (ops_by_node, _) = pass.into_parts();
        // Should have 3 ops: body reset + h2 increment + h2 increment
        assert_eq!(
            ops_by_node.len(),
            3,
            "Should have exactly 3 ops: body reset + 2 h2 increments"
        );
    }

    #[test]
    fn counter_pass_records_per_node_snapshot() {
        use crate::gcpm::{CounterMapping, CounterOp, ParsedSelector};

        let html = r#"<html><body>
            <h1 id="a">A</h1><h1 id="b">B</h1>
        </body></html>"#;
        let mappings = vec![CounterMapping {
            parsed: ParsedSelector::Tag("h1".into()),
            ops: vec![CounterOp::Increment {
                name: "chapter".into(),
                value: 1,
            }],
        }];
        let mut doc = parse(html, 400.0, &[]);
        let pass = CounterPass::new(mappings, Vec::new()).with_snapshot_recording();
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let snapshots = pass.take_node_snapshots();

        let mut h1_ids: Vec<usize> = Vec::new();
        fn walk(doc: &HtmlDocument, id: usize, out: &mut Vec<usize>) {
            if let Some(node) = doc.get_node(crate::blitz_adapter::bid(id)) {
                if let Some(el) = node.element_data() {
                    if (&el.name.local) == "h1" {
                        out.push(id);
                    }
                }
                for &c in &node.children {
                    walk(doc, crate::blitz_adapter::uid(c), out);
                }
            }
        }
        walk(
            &doc,
            crate::blitz_adapter::uid(doc.root_element().id),
            &mut h1_ids,
        );
        assert_eq!(h1_ids.len(), 2);
        let a = snapshots.get(&h1_ids[0]).expect("snapshot at first h1");
        let b = snapshots.get(&h1_ids[1]).expect("snapshot at second h1");
        assert_eq!(a.get("chapter"), Some(&vec![1]));
        assert_eq!(b.get("chapter"), Some(&vec![2]));
    }

    #[test]
    fn counter_pass_skips_snapshot_when_recording_disabled() {
        use crate::gcpm::{CounterMapping, CounterOp, ParsedSelector};

        let html = r#"<html><body><h1>A</h1></body></html>"#;
        let mappings = vec![CounterMapping {
            parsed: ParsedSelector::Tag("h1".into()),
            ops: vec![CounterOp::Increment {
                name: "chapter".into(),
                value: 1,
            }],
        }];
        let mut doc = parse(html, 400.0, &[]);
        let pass = CounterPass::new(mappings, Vec::new());
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        // Default (no `with_snapshot_recording`) skips per-element clones.
        assert!(
            pass.take_node_snapshots().is_empty(),
            "snapshot map must be empty when recording is disabled"
        );
    }

    /// DoS hardening (snapshot storage): `chain_snapshot` clones the active
    /// chain per node, so N sibling `counter-reset`s would store a length-i
    /// chain at the i-th node — O(N²) memory. Per-node chain length is clamped
    /// to `MAX_COUNTER_CHAIN_ENTRIES` (a chain longer than that can only come
    /// from adversarial sibling accumulation, never realistic nesting, which
    /// is bounded by `MAX_DOM_DEPTH`).
    #[test]
    fn counter_pass_snapshot_clamps_per_node_chain_length() {
        use crate::gcpm::{CounterMapping, CounterOp, ParsedSelector};

        // More siblings than the clamp so the deepest chain is truncated.
        const SIBLINGS: usize = crate::MAX_COUNTER_CHAIN_ENTRIES + 500;
        let mut html = String::from("<html><body>");
        for _ in 0..SIBLINGS {
            html.push_str("<div></div>");
        }
        html.push_str("</body></html>");
        let mut doc = parse(&html, 400.0, &[]);

        let mappings = vec![CounterMapping {
            parsed: ParsedSelector::Tag("div".into()),
            ops: vec![CounterOp::Reset {
                name: "x".into(),
                value: 0,
            }],
        }];
        let pass = CounterPass::new(mappings, Vec::new()).with_snapshot_recording();
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let snapshots = pass.take_node_snapshots();

        let max_chain = snapshots
            .values()
            .flat_map(|m| m.values())
            .map(|chain| chain.len())
            .max()
            .unwrap_or(0);
        assert!(
            max_chain <= crate::MAX_COUNTER_CHAIN_ENTRIES,
            "per-node stored chain length {max_chain} exceeded clamp {}",
            crate::MAX_COUNTER_CHAIN_ENTRIES
        );
    }

    /// DoS hardening (snapshot storage): even with each chain clamped, storing
    /// a snapshot at every one of N nodes accumulates unbounded memory. The
    /// aggregate stored-value count is capped by `MAX_COUNTER_SNAPSHOT_ENTRIES`;
    /// recording stops once the budget is reached.
    #[test]
    fn counter_pass_snapshot_bounds_total_stored_entries() {
        use crate::gcpm::{CounterMapping, CounterOp, ParsedSelector};

        // Enough siblings that the per-node-clamped chains (≤
        // MAX_COUNTER_CHAIN_ENTRIES each) sum past the aggregate budget, so the
        // budget guard must engage. `budget / per_node + ramp` + margin.
        const SIBLINGS: usize = crate::MAX_COUNTER_SNAPSHOT_ENTRIES
            / crate::MAX_COUNTER_CHAIN_ENTRIES
            + crate::MAX_COUNTER_CHAIN_ENTRIES
            + 500;
        let mut html = String::from("<html><body>");
        for _ in 0..SIBLINGS {
            html.push_str("<div></div>");
        }
        html.push_str("</body></html>");
        let mut doc = parse(&html, 400.0, &[]);

        let mappings = vec![CounterMapping {
            parsed: ParsedSelector::Tag("div".into()),
            ops: vec![CounterOp::Reset {
                name: "x".into(),
                value: 0,
            }],
        }];
        let pass = CounterPass::new(mappings, Vec::new()).with_snapshot_recording();
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let snapshots = pass.take_node_snapshots();

        let total: usize = snapshots
            .values()
            .flat_map(|m| m.values())
            .map(|chain| chain.len())
            .sum();
        let slack = crate::MAX_COUNTER_CHAIN_ENTRIES;
        assert!(
            total <= crate::MAX_COUNTER_SNAPSHOT_ENTRIES + slack,
            "total stored snapshot entries {total} exceeded budget {}",
            crate::MAX_COUNTER_SNAPSHOT_ENTRIES
        );
        assert!(
            snapshots.len() < SIBLINGS,
            "budget did not engage: {} snapshots for {SIBLINGS} siblings",
            snapshots.len()
        );
    }

    #[test]
    fn counter_pass_nested_reset_records_chain_snapshot() {
        use crate::gcpm::{CounterMapping, CounterOp, ParsedSelector};

        // Outer ol resets `item`. Inner ol nested under outer's first li
        // resets `item` again — at that scope chain is length 2.
        let html = r#"<html><body>
            <ol><li><ol><li id="inner">Inner</li></ol></li></ol>
        </body></html>"#;
        let mappings = vec![
            CounterMapping {
                parsed: ParsedSelector::Tag("ol".into()),
                ops: vec![CounterOp::Reset {
                    name: "item".into(),
                    value: 0,
                }],
            },
            CounterMapping {
                parsed: ParsedSelector::Tag("li".into()),
                ops: vec![CounterOp::Increment {
                    name: "item".into(),
                    value: 1,
                }],
            },
        ];
        let mut doc = parse(html, 400.0, &[]);
        let pass = CounterPass::new(mappings, Vec::new()).with_snapshot_recording();
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let snapshots = pass.take_node_snapshots();

        fn find_inner_li(doc: &HtmlDocument, id: usize, ol_depth: usize) -> Option<usize> {
            if let Some(node) = doc.get_node(crate::blitz_adapter::bid(id)) {
                if let Some(el) = node.element_data() {
                    if (&el.name.local) == "li" && ol_depth >= 2 {
                        return Some(id);
                    }
                }
                let next_depth = node
                    .element_data()
                    .map(|el| {
                        if (&el.name.local) == "ol" {
                            ol_depth + 1
                        } else {
                            ol_depth
                        }
                    })
                    .unwrap_or(ol_depth);
                for &c in &node.children {
                    if let Some(found) =
                        find_inner_li(doc, crate::blitz_adapter::uid(c), next_depth)
                    {
                        return Some(found);
                    }
                }
            }
            None
        }

        let inner_id = find_inner_li(&doc, crate::blitz_adapter::uid(doc.root_element().id), 0)
            .expect("inner li");
        let snap = snapshots.get(&inner_id).expect("snapshot at inner li");
        let chain = snap.get("item").expect("item chain at inner li");
        assert_eq!(
            chain.len(),
            2,
            "nested counter-reset must yield chain of length 2, got {chain:?}"
        );
        // Both outer-li and inner-li have been incremented once; snapshot
        // is taken at inner-li after its own ops, so chain == [1, 1].
        assert_eq!(chain, &vec![1, 1]);
    }

    /// Snapshot test for the spec-compliant `counters()` resolution: a
    /// nested `<ol>` with `counters(item, ".") ". "` in `li::before`
    /// must produce one CSS rule per matched `<li>` whose resolved
    /// `content:"…"` contains exactly the expected chain markers.
    /// Asserts on `CounterPass::generated_css` — fully deterministic
    /// (no PDF rendering, no font/CMap dependency), unlike PDF text
    /// extraction which cannot decode krilla's ToUnicode CMap.
    #[test]
    fn counter_pass_resolves_counters_function() {
        use crate::gcpm::{
            ContentCounterMapping, CounterMapping, CounterOp, CounterStyle, ParsedSelector,
            PseudoElement,
        };

        let html = r#"<html><body>
            <ol>
              <li>Alpha</li>
              <li>Beta
                <ol>
                  <li>Beta-one</li>
                  <li>Beta-two</li>
                </ol>
              </li>
              <li>Gamma</li>
            </ol>
        </body></html>"#;
        let mut doc = parse(html, 400.0, &[]);
        let counter_mappings = vec![
            CounterMapping {
                parsed: ParsedSelector::Tag("ol".into()),
                ops: vec![CounterOp::Reset {
                    name: "item".into(),
                    value: 0,
                }],
            },
            CounterMapping {
                parsed: ParsedSelector::Tag("li".into()),
                ops: vec![CounterOp::Increment {
                    name: "item".into(),
                    value: 1,
                }],
            },
        ];
        let content_mappings = vec![ContentCounterMapping {
            parsed: ParsedSelector::Tag("li".into()),
            pseudo: PseudoElement::Before,
            content: vec![
                crate::gcpm::ContentItem::Counters {
                    name: "item".into(),
                    separator: ".".into(),
                    style: CounterStyle::Decimal,
                },
                crate::gcpm::ContentItem::String(". ".into()),
            ],
        }];

        let pass = CounterPass::new(counter_mappings, content_mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let css = pass.generated_css();

        // Five li::before rules. Order in `generated_css` mirrors DOM
        // traversal: outer 1 → outer 2 (Beta) → inner 2.1 → inner 2.2 →
        // outer 3. After leaving the inner ol, `leave_element(inner-ol)`
        // pops the inner-ol instance, so the third top-level li reads
        // chain `[3]` — emitted as `3.`, NOT `3.1.` (regression marker).
        for needle in [
            "content:\"1. \"",
            "content:\"2. \"",
            "content:\"2.1. \"",
            "content:\"2.2. \"",
            "content:\"3. \"",
        ] {
            assert!(
                css.contains(needle),
                "expected {needle:?} in generated CSS, got: {css}"
            );
        }
        assert!(
            !css.contains("content:\"3.1. \""),
            "leave_element regression: outer counter at third top-level li \
             should be `3.`, not `3.1.` (got: {css})"
        );
    }

    /// DoS hardening (single-element multi-item list): a `content` list may
    /// hold an unbounded number of `counters()` items. Each item is
    /// individually capped, but their sum is materialized into one string
    /// before the per-element generated-CSS budget is consulted, so a single
    /// element could otherwise allocate `item_count × MAX_COUNTER_CHAIN_BYTES`.
    /// `MAX_RESOLVED_CONTENT_BYTES` caps that per-call materialization.
    #[test]
    fn counter_pass_bounds_single_element_multi_item_content() {
        use crate::gcpm::{
            ContentCounterMapping, ContentItem, CounterMapping, CounterOp, CounterStyle,
            ParsedSelector, PseudoElement,
        };

        // Two nested `counter-reset:x` so the target's chain is length 2 and a
        // long separator makes each `counters()` item hit the per-chain cap.
        let html = r#"<html><body><div><div class="t"></div></div></body></html>"#;
        let mut doc = parse(html, 400.0, &[]);

        let counter_mappings = vec![CounterMapping {
            parsed: ParsedSelector::Tag("div".into()),
            ops: vec![CounterOp::Reset {
                name: "x".into(),
                value: 0,
            }],
        }];
        // One element, but its content list holds many `counters()` items.
        const ITEMS: usize = 500;
        let mut content = Vec::new();
        for _ in 0..ITEMS {
            content.push(ContentItem::Counters {
                name: "x".into(),
                separator: "x".repeat(4096),
                style: CounterStyle::Decimal,
            });
        }
        let content_mappings = vec![ContentCounterMapping {
            parsed: ParsedSelector::Class("t".into()),
            pseudo: PseudoElement::Before,
            content,
        }];

        let pass = CounterPass::new(counter_mappings, content_mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let css = pass.generated_css();

        // One element → one rule; its content must not exceed the per-call cap
        // (plus one final item and the rule-wrapper overhead).
        let slack = crate::MAX_COUNTER_CHAIN_BYTES + 256;
        assert!(
            css.len() <= crate::MAX_RESOLVED_CONTENT_BYTES + slack,
            "single-element generated CSS {} exceeded per-call cap {}",
            css.len(),
            crate::MAX_RESOLVED_CONTENT_BYTES
        );
    }

    /// DoS hardening: many sibling `counter-reset` elements each emitting a
    /// `counters(x, <long separator>)` `::before` rule must not grow the
    /// generated CSS without bound. Sibling resets share the parent scope
    /// (spec-correct), so the i-th sibling's chain has ≈ i entries and each
    /// rule would otherwise materialize `separator_len * i` bytes — quadratic
    /// in the sibling count. `MAX_COUNTER_CHAIN_BYTES` caps each rule and
    /// `MAX_GENERATED_CSS_BYTES` caps the aggregate; here we assert the
    /// aggregate stays within the total budget (plus one final rule).
    #[test]
    fn counter_pass_bounds_generated_css_under_sibling_reset_flood() {
        use crate::gcpm::{
            ContentCounterMapping, ContentItem, CounterMapping, CounterOp, CounterStyle,
            ParsedSelector, PseudoElement,
        };

        // Enough siblings that, once each chain is capped at
        // `MAX_COUNTER_CHAIN_BYTES`, the aggregate would exceed the total
        // budget — so the total-budget guard must engage.
        const SIBLINGS: usize = 2500;
        let mut html = String::from("<html><body>");
        for _ in 0..SIBLINGS {
            html.push_str("<div></div>");
        }
        html.push_str("</body></html>");
        let mut doc = parse(&html, 400.0, &[]);

        let counter_mappings = vec![CounterMapping {
            parsed: ParsedSelector::Tag("div".into()),
            ops: vec![CounterOp::Reset {
                name: "x".into(),
                value: 0,
            }],
        }];
        let separator = "x".repeat(4096); // attacker-controlled, ≥ chain cap
        let content_mappings = vec![ContentCounterMapping {
            parsed: ParsedSelector::Tag("div".into()),
            pseudo: PseudoElement::Before,
            content: vec![ContentItem::Counters {
                name: "x".into(),
                separator,
                style: CounterStyle::Decimal,
            }],
        }];

        let pass = CounterPass::new(counter_mappings, content_mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let css = pass.generated_css();

        // Aggregate bounded by the total budget plus at most one final rule.
        let slack = crate::MAX_COUNTER_CHAIN_BYTES + 4096;
        assert!(
            css.len() <= crate::MAX_GENERATED_CSS_BYTES + slack,
            "generated CSS {} exceeded budget {} (+slack {})",
            css.len(),
            crate::MAX_GENERATED_CSS_BYTES,
            slack
        );
        // The guard must actually have engaged: fewer emitted rules than
        // siblings (otherwise the budget was never reached and this test is
        // not exercising it).
        let emitted = css.matches("::before{content:").count();
        assert!(
            emitted < SIBLINGS,
            "budget did not engage: emitted {emitted} rules for {SIBLINGS} siblings"
        );
    }

    /// `target-counter(attr(href), <name>)` inside `::after` content must
    /// resolve against the supplied `AnchorMap`. Pass-1 (no map) emits the
    /// "00" placeholder; pass-2 (with map) emits the actual counter value.
    #[test]
    fn counter_pass_resolves_target_counter_with_anchor_map() {
        use crate::gcpm::target_ref::{AnchorEntry, AnchorMap};
        use crate::gcpm::{
            ContentCounterMapping, ContentItem, CounterStyle, ParsedSelector, PseudoElement,
            TargetUrl,
        };

        let html = r##"<html><body><a class="ref" href="#sec1">Sec1</a></body></html>"##;
        let mut doc = parse(html, 400.0, &[]);
        let content = vec![ContentItem::TargetCounter {
            url: TargetUrl::Attr("href".into()),
            counter_name: "page".into(),
            style: CounterStyle::Decimal,
        }];
        let mappings = vec![ContentCounterMapping {
            parsed: ParsedSelector::Class("ref".into()),
            pseudo: PseudoElement::After,
            content,
        }];

        let mut anchor = AnchorMap::new();
        let mut counters = BTreeMap::new();
        counters.insert("page".into(), vec![3]);
        anchor.insert(
            "sec1",
            AnchorEntry {
                page_num: 3,
                counters,
                text: String::new(),
                before_text: String::new(),
                after_text: String::new(),
            },
        );

        let pass = CounterPass::new(Vec::new(), mappings).with_anchor_map(anchor);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let (_, css) = pass.into_parts();
        assert!(css.contains("\"3\""), "CSS = {css}");
    }

    /// Literal URL form does not depend on the matched element's `href`.
    #[test]
    fn counter_pass_resolves_target_counter_literal_with_anchor_map() {
        use crate::gcpm::target_ref::{AnchorEntry, AnchorMap};
        use crate::gcpm::{
            ContentCounterMapping, ContentItem, CounterStyle, ParsedSelector, PseudoElement,
            TargetUrl,
        };

        let html = r##"<html><body><span class="ref">Sec1</span></body></html>"##;
        let mut doc = parse(html, 400.0, &[]);
        let content = vec![ContentItem::TargetCounter {
            url: TargetUrl::Literal("#sec1".into()),
            counter_name: "page".into(),
            style: CounterStyle::Decimal,
        }];
        let mappings = vec![ContentCounterMapping {
            parsed: ParsedSelector::Class("ref".into()),
            pseudo: PseudoElement::After,
            content,
        }];

        let mut anchor = AnchorMap::new();
        let mut counters = BTreeMap::new();
        counters.insert("page".into(), vec![4]);
        anchor.insert(
            "sec1",
            AnchorEntry {
                page_num: 4,
                counters,
                text: String::new(),
                before_text: String::new(),
                after_text: String::new(),
            },
        );

        let pass = CounterPass::new(Vec::new(), mappings).with_anchor_map(anchor);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let (_, css) = pass.into_parts();
        assert!(css.contains("\"4\""), "CSS = {css}");
    }

    /// Pass-1 placeholder path: when no `AnchorMap` is supplied (the
    /// pre-pagination pass), `target-counter()` inside `::after` content
    /// must substitute the `"00"` placeholder. Width is a rough
    /// approximation only — line breaks may shift between passes.
    #[test]
    fn counter_pass_target_counter_emits_placeholder_in_pass_one() {
        use crate::gcpm::{
            ContentCounterMapping, ContentItem, CounterStyle, ParsedSelector, PseudoElement,
            TargetUrl,
        };

        let html = r##"<html><body><a class="ref" href="#sec1">Sec1</a></body></html>"##;
        let mut doc = parse(html, 400.0, &[]);
        let content = vec![ContentItem::TargetCounter {
            url: TargetUrl::Attr("href".into()),
            counter_name: "page".into(),
            style: CounterStyle::Decimal,
        }];
        let mappings = vec![ContentCounterMapping {
            parsed: ParsedSelector::Class("ref".into()),
            pseudo: PseudoElement::After,
            content,
        }];

        // No `with_anchor_map` — exercise the pass-1 placeholder branch.
        let pass = CounterPass::new(Vec::new(), mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let (_, css) = pass.into_parts();
        assert!(css.contains("\"00\""), "CSS = {css}");
    }

    /// `target-text(attr(href))` inside `::after` content must resolve
    /// against the supplied `AnchorMap`'s `text` field (the anchor's
    /// resolved text, e.g. an `<h2>` heading's body) when the map is
    /// present in pass 2.
    #[test]
    fn counter_pass_resolves_target_text_with_anchor_map() {
        use crate::gcpm::target_ref::{AnchorEntry, AnchorMap};
        use crate::gcpm::{
            ContentCounterMapping, ContentItem, ParsedSelector, PseudoElement, TargetUrl,
        };

        let html = r##"<html><body><a class="ref" href="#sec1">Sec1</a></body></html>"##;
        let mut doc = parse(html, 400.0, &[]);
        let content = vec![ContentItem::TargetText {
            url: TargetUrl::Attr("href".into()),
            kind: TargetTextKind::Content,
        }];
        let mappings = vec![ContentCounterMapping {
            parsed: ParsedSelector::Class("ref".into()),
            pseudo: PseudoElement::After,
            content,
        }];

        let mut anchor = AnchorMap::new();
        anchor.insert(
            "sec1",
            AnchorEntry {
                page_num: 0,
                counters: BTreeMap::new(),
                text: "Hello".into(),
                before_text: String::new(),
                after_text: String::new(),
            },
        );

        let pass = CounterPass::new(Vec::new(), mappings).with_anchor_map(anchor);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let (_, css) = pass.into_parts();
        assert!(css.contains("Hello"), "CSS = {css}");
    }

    /// `target-counters(attr(href), <name>, <sep>)` inside `::after`
    /// content must walk the AnchorEntry's chain and join with the
    /// separator, mirroring the `Counters` arm.
    #[test]
    fn counter_pass_resolves_target_counters_with_anchor_map() {
        use crate::gcpm::target_ref::{AnchorEntry, AnchorMap};
        use crate::gcpm::{
            ContentCounterMapping, ContentItem, CounterStyle, ParsedSelector, PseudoElement,
            TargetUrl,
        };

        let html = r##"<html><body><a class="ref" href="#sec1">Sec1</a></body></html>"##;
        let mut doc = parse(html, 400.0, &[]);
        let content = vec![ContentItem::TargetCounters {
            url: TargetUrl::Attr("href".into()),
            counter_name: "section".into(),
            separator: ".".into(),
            style: CounterStyle::Decimal,
        }];
        let mappings = vec![ContentCounterMapping {
            parsed: ParsedSelector::Class("ref".into()),
            pseudo: PseudoElement::After,
            content,
        }];

        let mut anchor = AnchorMap::new();
        let mut counters = BTreeMap::new();
        counters.insert("section".into(), vec![1, 2, 3]);
        anchor.insert(
            "sec1",
            AnchorEntry {
                page_num: 0,
                counters,
                text: String::new(),
                before_text: String::new(),
                after_text: String::new(),
            },
        );

        let pass = CounterPass::new(Vec::new(), mappings).with_anchor_map(anchor);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let (_, css) = pass.into_parts();
        assert!(css.contains("\"1.2.3\""), "CSS = {css}");
    }

    /// Pass-1 placeholder for `target-counters` is the same `"00"` as
    /// `target-counter` (chain depth is unknown until pass 2 — width is
    /// a rough approximation).
    #[test]
    fn counter_pass_target_counters_emits_placeholder_in_pass_one() {
        use crate::gcpm::{
            ContentCounterMapping, ContentItem, CounterStyle, ParsedSelector, PseudoElement,
            TargetUrl,
        };

        let html = r##"<html><body><a class="ref" href="#sec1">Sec1</a></body></html>"##;
        let mut doc = parse(html, 400.0, &[]);
        let content = vec![ContentItem::TargetCounters {
            url: TargetUrl::Attr("href".into()),
            counter_name: "section".into(),
            separator: ".".into(),
            style: CounterStyle::Decimal,
        }];
        let mappings = vec![ContentCounterMapping {
            parsed: ParsedSelector::Class("ref".into()),
            pseudo: PseudoElement::After,
            content,
        }];

        let pass = CounterPass::new(Vec::new(), mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let (_, css) = pass.into_parts();
        assert!(css.contains("\"00\""), "CSS = {css}");
    }

    /// Pass-1 placeholder for `target-text` is a single space (width
    /// reservation only — actual heading text is unknown pre-pagination).
    #[test]
    fn counter_pass_target_text_emits_space_placeholder_in_pass_one() {
        use crate::gcpm::{
            ContentCounterMapping, ContentItem, ParsedSelector, PseudoElement, TargetUrl,
        };

        let html = r##"<html><body><a class="ref" href="#sec1">Sec1</a></body></html>"##;
        let mut doc = parse(html, 400.0, &[]);
        let content = vec![ContentItem::TargetText {
            url: TargetUrl::Attr("href".into()),
            kind: TargetTextKind::Content,
        }];
        let mappings = vec![ContentCounterMapping {
            parsed: ParsedSelector::Class("ref".into()),
            pseudo: PseudoElement::After,
            content,
        }];

        let pass = CounterPass::new(Vec::new(), mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let (_, css) = pass.into_parts();
        assert!(css.contains("\" \""), "CSS = {css}");
    }

    #[test]
    fn counter_pass_target_without_href_attr_emits_empty_content() {
        use crate::gcpm::{
            ContentCounterMapping, ContentItem, CounterStyle, ParsedSelector, PseudoElement,
            TargetUrl,
        };

        let html = r##"<html><body><span class="ref">Sec1</span></body></html>"##;
        let mut doc = parse(html, 400.0, &[]);
        let content = vec![
            ContentItem::TargetCounter {
                url: TargetUrl::Attr("href".into()),
                counter_name: "page".into(),
                style: CounterStyle::Decimal,
            },
            ContentItem::TargetCounters {
                url: TargetUrl::Attr("href".into()),
                counter_name: "section".into(),
                separator: ".".into(),
                style: CounterStyle::Decimal,
            },
            ContentItem::TargetText {
                url: TargetUrl::Attr("href".into()),
                kind: TargetTextKind::Content,
            },
        ];
        let mappings = vec![ContentCounterMapping {
            parsed: ParsedSelector::Class("ref".into()),
            pseudo: PseudoElement::After,
            content,
        }];

        let pass = CounterPass::new(Vec::new(), mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let (_, css) = pass.into_parts();
        assert!(
            css.contains("::after{content:\"\"}"),
            "target-* attr(href) without href should emit empty content, got {css}"
        );
        assert!(
            !css.contains("\"00\"") && !css.contains("\" \""),
            "target-* attr(href) without href should not emit placeholders, got {css}"
        );
    }

    /// `target-*` now resolves on arbitrary `attr(name)` targets,
    /// not only `attr(href)`. Missing attributes still resolve to
    /// empty content, while supplied attributes resolve against the
    /// provided `AnchorMap`.
    #[test]
    fn counter_pass_target_with_custom_url_attr_resolves_via_anchor_map() {
        use crate::gcpm::target_ref::{AnchorEntry, AnchorMap};
        use crate::gcpm::{
            ContentCounterMapping, ContentItem, CounterStyle, ParsedSelector, PseudoElement,
            TargetUrl,
        };

        let html =
            r##"<html><body><a class="ref" data-ref="#sec1" href="#other">Sec1</a></body></html>"##;
        let mut doc = parse(html, 400.0, &[]);
        let content = vec![
            ContentItem::TargetCounter {
                url: TargetUrl::Attr("data-ref".into()),
                counter_name: "page".into(),
                style: CounterStyle::Decimal,
            },
            ContentItem::TargetCounters {
                url: TargetUrl::Attr("data-ref".into()),
                counter_name: "section".into(),
                separator: ".".into(),
                style: CounterStyle::Decimal,
            },
            ContentItem::TargetText {
                url: TargetUrl::Attr("data-ref".into()),
                kind: TargetTextKind::Content,
            },
        ];
        let mappings = vec![ContentCounterMapping {
            parsed: ParsedSelector::Class("ref".into()),
            pseudo: PseudoElement::After,
            content,
        }];

        let mut anchor = AnchorMap::new();
        let mut counters = BTreeMap::new();
        counters.insert("page".into(), vec![3]);
        counters.insert("section".into(), vec![1, 2]);
        anchor.insert(
            "sec1",
            AnchorEntry {
                page_num: 3,
                counters,
                text: "should-not-appear".into(),
                before_text: String::new(),
                after_text: String::new(),
            },
        );

        let pass = CounterPass::new(Vec::new(), mappings).with_anchor_map(anchor);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let (_, css) = pass.into_parts();
        // Values from sec1 must be resolved through the custom attribute.
        assert!(
            css.contains("31.2") && css.contains("should-not-appear"),
            "custom attr should resolve to the referenced anchor, got {css}"
        );
        // The rule must still be emitted via the pseudo-element selector.
        assert!(
            css.contains("::after"),
            "matched rule should emit after-content CSS, got {css}"
        );
    }

    /// Covers `BookmarkPass::resolve_label`'s `Counters` arm. A single
    /// `bookmark-label: counters(section, ".")` rule against a chain
    /// snapshot of `[1, 2]` must resolve to `"1.2"`. Empty / missing
    /// chains resolve to `""` (CSS Lists 3 §3.3).
    #[test]
    fn bookmark_pass_resolves_counters_with_chain_snapshot() {
        use crate::gcpm::bookmark::{BookmarkLevel, BookmarkMapping};
        use crate::gcpm::{ContentItem, CounterStyle};

        let html = r#"<html><body><h1 id="t">Title</h1></body></html>"#;
        let mut doc = parse(html, 400.0, &[]);
        fn find_h1(doc: &HtmlDocument, id: usize) -> Option<usize> {
            if let Some(node) = doc.get_node(crate::blitz_adapter::bid(id)) {
                if let Some(el) = node.element_data() {
                    if (&el.name.local) == "h1" {
                        return Some(id);
                    }
                }
                for &c in &node.children {
                    if let Some(found) = find_h1(doc, crate::blitz_adapter::uid(c)) {
                        return Some(found);
                    }
                }
            }
            None
        }
        let h1_id =
            find_h1(&doc, crate::blitz_adapter::uid(doc.root_element().id)).expect("h1 node");

        let mut counter_snapshots = BTreeMap::new();
        let mut chain_for_h1 = BTreeMap::new();
        chain_for_h1.insert("section".to_string(), vec![1, 2]);
        counter_snapshots.insert(h1_id, chain_for_h1);

        let mappings = vec![BookmarkMapping {
            selector: ParsedSelector::Tag("h1".into()),
            level: Some(BookmarkLevel::Integer(1)),
            label: Some(vec![ContentItem::Counters {
                name: "section".into(),
                separator: ".".into(),
                style: CounterStyle::Decimal,
            }]),
        }];
        let pass = BookmarkPass::new_with_snapshots(mappings, counter_snapshots, BTreeMap::new());
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let results = pass.into_results();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].1.label, "1.2");
    }

    /// DoS hardening (bookmark sink, single-label multi-item list): a
    /// `bookmark-label` list may hold an unbounded number of `counters()`
    /// items, materialized into one label string before the per-label outline
    /// budget is consulted. `MAX_RESOLVED_CONTENT_BYTES` caps that per-call
    /// materialization.
    #[test]
    fn bookmark_pass_bounds_single_label_multi_item_content() {
        use crate::gcpm::bookmark::{BookmarkLevel, BookmarkMapping};
        use crate::gcpm::{ContentItem, CounterStyle};

        let html = r#"<html><body><h1 id="t">Title</h1></body></html>"#;
        let mut doc = parse(html, 400.0, &[]);
        fn find_h1(doc: &HtmlDocument, id: usize) -> Option<usize> {
            let node = doc.get_node(crate::blitz_adapter::bid(id))?;
            if node
                .element_data()
                .is_some_and(|el| (&el.name.local) == "h1")
            {
                return Some(id);
            }
            node.children
                .iter()
                .find_map(|&c| find_h1(doc, crate::blitz_adapter::uid(c)))
        }
        let h1_id =
            find_h1(&doc, crate::blitz_adapter::uid(doc.root_element().id)).expect("h1 node");

        // Length-2 chain so the (long) separator appears in each item.
        let mut counter_snapshots = BTreeMap::new();
        let mut chain = BTreeMap::new();
        chain.insert("x".to_string(), vec![1, 1]);
        counter_snapshots.insert(h1_id, chain);

        const ITEMS: usize = 500;
        let mut label = Vec::new();
        for _ in 0..ITEMS {
            label.push(ContentItem::Counters {
                name: "x".into(),
                separator: "x".repeat(4096),
                style: CounterStyle::Decimal,
            });
        }
        let mappings = vec![BookmarkMapping {
            selector: ParsedSelector::Tag("h1".into()),
            level: Some(BookmarkLevel::Integer(1)),
            label: Some(label),
        }];
        let pass = BookmarkPass::new_with_snapshots(mappings, counter_snapshots, BTreeMap::new());
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let results = pass.into_results();

        assert_eq!(results.len(), 1);
        let slack = crate::MAX_COUNTER_CHAIN_BYTES + 256;
        assert!(
            results[0].1.label.len() <= crate::MAX_RESOLVED_CONTENT_BYTES + slack,
            "single label {} exceeded per-call cap {}",
            results[0].1.label.len(),
            crate::MAX_RESOLVED_CONTENT_BYTES
        );
    }

    /// DoS hardening (bookmark sink): `bookmark-label: counters(x, <long sep>)`
    /// resolves to an up-to-`MAX_COUNTER_CHAIN_BYTES` label from a few bytes of
    /// element, so many sibling entries would accumulate an unbounded outline
    /// even though each single label is capped. The total-output
    /// `MAX_OUTLINE_LABEL_BYTES` budget must bound the aggregate — the outline
    /// is a separate sink from the generated CSS, which `MAX_GENERATED_CSS_BYTES`
    /// does not cover.
    #[test]
    fn bookmark_pass_bounds_total_label_bytes_under_sibling_flood() {
        use crate::gcpm::bookmark::{BookmarkLevel, BookmarkMapping};
        use crate::gcpm::{ContentItem, CounterStyle};

        const SIBLINGS: usize = 2500;
        let mut html = String::from("<html><body>");
        for _ in 0..SIBLINGS {
            html.push_str("<div></div>");
        }
        html.push_str("</body></html>");
        let mut doc = parse(&html, 400.0, &[]);

        fn collect_divs(doc: &HtmlDocument, id: usize, out: &mut Vec<usize>) {
            if let Some(node) = doc.get_node(crate::blitz_adapter::bid(id)) {
                if node
                    .element_data()
                    .is_some_and(|el| (&el.name.local) == "div")
                {
                    out.push(id);
                }
                for &c in &node.children {
                    collect_divs(doc, crate::blitz_adapter::uid(c), out);
                }
            }
        }
        let mut div_ids = Vec::new();
        collect_divs(
            &doc,
            crate::blitz_adapter::uid(doc.root_element().id),
            &mut div_ids,
        );
        assert_eq!(div_ids.len(), SIBLINGS);

        // Give every div a 2-entry chain so the resolved label (with a long
        // separator) hits the per-label cap.
        let mut counter_snapshots = BTreeMap::new();
        for &id in &div_ids {
            let mut chain = BTreeMap::new();
            chain.insert("x".to_string(), vec![1, 1]);
            counter_snapshots.insert(id, chain);
        }

        let separator = "x".repeat(4096);
        let mappings = vec![BookmarkMapping {
            selector: ParsedSelector::Tag("div".into()),
            level: Some(BookmarkLevel::Integer(1)),
            label: Some(vec![ContentItem::Counters {
                name: "x".into(),
                separator,
                style: CounterStyle::Decimal,
            }]),
        }];
        let pass = BookmarkPass::new_with_snapshots(mappings, counter_snapshots, BTreeMap::new());
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let results = pass.into_results();

        let total: usize = results.iter().map(|(_, b)| b.label.len()).sum();
        let slack = crate::MAX_COUNTER_CHAIN_BYTES + 64;
        assert!(
            total <= crate::MAX_OUTLINE_LABEL_BYTES + slack,
            "total outline label bytes {} exceeded budget {}",
            total,
            crate::MAX_OUTLINE_LABEL_BYTES
        );
        assert!(
            results.len() < SIBLINGS,
            "budget did not engage: {} entries for {SIBLINGS} siblings",
            results.len()
        );
    }

    #[test]
    fn string_set_pass_records_per_node_snapshot() {
        use crate::gcpm::StringSetValue;

        let html = r#"<html><body>
            <h1 id="a">First</h1>
            <p id="p1">Body</p>
            <h1 id="b">Second</h1>
            <p id="p2">Body2</p>
        </body></html>"#;
        let mappings = vec![StringSetMapping {
            parsed: ParsedSelector::Tag("h1".into()),
            name: "title".into(),
            values: vec![StringSetValue::ContentText],
        }];
        let mut doc = parse(html, 400.0, &[]);
        let pass = StringSetPass::new(mappings).with_snapshot_recording();
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let snapshots = pass.take_node_snapshots();

        let mut tag_ids: Vec<(String, usize)> = Vec::new();
        fn walk(doc: &HtmlDocument, id: usize, out: &mut Vec<(String, usize)>) {
            if let Some(node) = doc.get_node(crate::blitz_adapter::bid(id)) {
                if let Some(el) = node.element_data() {
                    let tag = (*el.name.local).to_string();
                    if matches!(tag.as_str(), "h1" | "p") {
                        out.push((tag, id));
                    }
                }
                for &c in &node.children {
                    walk(doc, crate::blitz_adapter::uid(c), out);
                }
            }
        }
        walk(
            &doc,
            crate::blitz_adapter::uid(doc.root_element().id),
            &mut tag_ids,
        );

        let p_ids: Vec<usize> = tag_ids
            .iter()
            .filter(|(t, _)| t == "p")
            .map(|(_, id)| *id)
            .collect();
        assert_eq!(p_ids.len(), 2);
        let p1 = p_ids[0];
        let p2 = p_ids[1];

        assert_eq!(
            snapshots.get(&p1).and_then(|m| m.get("title").cloned()),
            Some("First".to_string()),
            "first <p> should see title=First (set by preceding h1)"
        );
        assert_eq!(
            snapshots.get(&p2).and_then(|m| m.get("title").cloned()),
            Some("Second".to_string()),
            "second <p> should see title=Second (set by preceding h1)"
        );
    }

    /// DoS hardening (snapshot storage): the per-node running-map clone stores
    /// attacker-controlled named-string values at every visited element. Without
    /// an aggregate budget, one large `string-set` value snapshotted at N nodes
    /// is O(N × value_size) retained memory. `MAX_STRING_SNAPSHOT_BYTES` caps the
    /// aggregate; recording stops once the budget is reached. String twin of
    /// `counter_pass_snapshot_bounds_total_stored_entries`.
    #[test]
    fn string_set_pass_snapshot_bounds_total_stored_bytes() {
        use crate::gcpm::StringSetValue;

        // One heading sets a large named string; each following sibling triggers
        // a per-node snapshot clone of that value. Enough siblings that the
        // aggregate would blow past the budget without the guard.
        const BIG: usize = 64 * 1024; // 64 KiB value
        const SIBLINGS: usize = crate::MAX_STRING_SNAPSHOT_BYTES / BIG + 500;
        let big_text = "x".repeat(BIG);
        let mut html = format!("<html><body><h1>{big_text}</h1>");
        for _ in 0..SIBLINGS {
            html.push_str("<p></p>");
        }
        html.push_str("</body></html>");
        let mut doc = parse(&html, 400.0, &[]);

        let mappings = vec![StringSetMapping {
            parsed: ParsedSelector::Tag("h1".into()),
            name: "title".into(),
            values: vec![StringSetValue::ContentText],
        }];
        let pass = StringSetPass::new(mappings).with_snapshot_recording();
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let snapshots = pass.take_node_snapshots();

        let total: usize = snapshots
            .values()
            .flat_map(|m| m.iter())
            .map(|(k, v)| k.len() + v.len())
            .sum();
        // The guard measures each snapshot BEFORE cloning and skips any that
        // would exceed the cap, so the aggregate is a hard ceiling (no overshoot)
        // — the counted bytes never exceed the budget, and the payload measured
        // here is a subset of those counted bytes.
        assert!(
            total <= crate::MAX_STRING_SNAPSHOT_BYTES,
            "total stored snapshot bytes {total} exceeded budget {}",
            crate::MAX_STRING_SNAPSHOT_BYTES
        );
        assert!(
            snapshots.len() < SIBLINGS,
            "budget did not engage: {} snapshots for {SIBLINGS} siblings",
            snapshots.len()
        );
    }

    /// DoS hardening (store output): a repeated `string-set` literal matched by
    /// N elements pushes N copies of the value into the store — O(N × value_size)
    /// retained (and cloned again downstream into the per-node render map), on
    /// the *default* render path with no bookmark / target-ref opt-in (the store
    /// is ungated, unlike the snapshot). `MAX_STRING_SET_STORE_BYTES` caps the
    /// aggregate stored value bytes at the source push. Store sibling of
    /// `string_set_pass_snapshot_bounds_total_stored_bytes`.
    #[test]
    fn string_set_store_bounds_total_value_bytes() {
        use crate::gcpm::StringSetValue;

        // One large literal matched by many sibling elements: each match pushes
        // a full copy of the literal into the store from a single-copy input.
        const BIG: usize = 64 * 1024; // 64 KiB literal
        const MATCHES: usize = crate::MAX_STRING_SET_STORE_BYTES / BIG + 500;
        let big_literal = "y".repeat(BIG);
        let mut html = String::from("<html><body>");
        for _ in 0..MATCHES {
            html.push_str("<p class=\"m\"></p>");
        }
        html.push_str("</body></html>");
        let mut doc = parse(&html, 400.0, &[]);

        let mappings = vec![StringSetMapping {
            parsed: ParsedSelector::Class("m".into()),
            name: "x".into(),
            values: vec![StringSetValue::Literal(big_literal)],
        }];
        // No `.with_snapshot_recording()` — the store fills on the default path.
        let pass = StringSetPass::new(mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let store = pass.into_store();

        let total: usize = store
            .entries()
            .iter()
            .map(|e| e.name.len() + e.value.len())
            .sum();
        assert!(
            total <= crate::MAX_STRING_SET_STORE_BYTES,
            "total store value bytes {total} exceeded budget {}",
            crate::MAX_STRING_SET_STORE_BYTES
        );
        assert!(
            store.entries().len() < MATCHES,
            "budget did not engage: {} entries for {MATCHES} matches",
            store.entries().len()
        );
    }

    /// DoS hardening (running map, default path): the `running` named-string
    /// map is only consumed by the `record_node_snapshots`-gated per-node
    /// snapshot clone. On the default (no-bookmark) render path it is dead
    /// state, yet folding many distinct named strings on one large element
    /// (`.cN { string-set: sN content(text) }`) would otherwise retain
    /// O(M × value_size) here — the folding-DoS sink the store/snapshot caps
    /// do not cover. With recording off, the pass must not accumulate `running`.
    #[test]
    fn string_set_pass_default_path_does_not_build_running_map() {
        use crate::gcpm::StringSetValue;

        const BIG: usize = 64 * 1024; // 64 KiB per extracted value
        const RULES: usize = 40;
        let big_text = "z".repeat(BIG);
        let classes = (0..RULES)
            .map(|i| format!("c{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let html = format!("<html><body class=\"{classes}\">{big_text}</body></html>");
        let mappings = (0..RULES)
            .map(|i| StringSetMapping {
                parsed: ParsedSelector::Class(format!("c{i}")),
                name: format!("s{i}"),
                values: vec![StringSetValue::ContentText],
            })
            .collect();
        let mut doc = parse(&html, 400.0, &[]);

        // Default construction → recording OFF → running is never consumed.
        let pass = StringSetPass::new(mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);

        assert_eq!(
            pass.running_retained_bytes(),
            0,
            "running map must not be built on the default (no-snapshot) path"
        );
    }

    /// DoS hardening (running map, bookmark path): with snapshot recording on,
    /// the `running` map is the source cloned into per-node snapshots. Distinct
    /// named strings folded on one large element retain O(M × value_size) in
    /// `running` itself — outside the store and snapshot byte budgets. The
    /// running map must carry its own aggregate byte budget mirroring those
    /// sinks. String-folding twin of `string_set_store_bounds_total_value_bytes`.
    #[test]
    fn string_set_pass_running_map_bounds_distinct_named_values() {
        use crate::gcpm::StringSetValue;

        const BIG: usize = 64 * 1024; // 64 KiB per extracted value
        // Enough distinct names that M × BIG blows past the budget.
        const RULES: usize = crate::MAX_STRING_SNAPSHOT_BYTES / BIG + 500;
        let big_text = "z".repeat(BIG);
        let classes = (0..RULES)
            .map(|i| format!("c{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let html = format!("<html><body class=\"{classes}\">{big_text}</body></html>");
        let mappings = (0..RULES)
            .map(|i| StringSetMapping {
                parsed: ParsedSelector::Class(format!("c{i}")),
                name: format!("s{i}"),
                values: vec![StringSetValue::ContentText],
            })
            .collect();
        let mut doc = parse(&html, 400.0, &[]);

        let pass = StringSetPass::new(mappings).with_snapshot_recording();
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);

        assert!(
            pass.running_retained_bytes() <= crate::MAX_STRING_SNAPSHOT_BYTES,
            "running map retained bytes {} exceeded budget {}",
            pass.running_retained_bytes(),
            crate::MAX_STRING_SNAPSHOT_BYTES
        );
    }

    /// DoS hardening (running map, overwrite path): the byte budget must also
    /// gate *overwrites* of an existing name, not just new names. Otherwise an
    /// attacker admits many distinct names with tiny values (all within
    /// budget), then overwrites each with a large value on a later element —
    /// the value delta would bypass the new-key gate entirely. Reported by
    /// review on PR #584.
    #[test]
    fn string_set_pass_running_map_bounds_large_overwrites() {
        use crate::gcpm::StringSetValue;

        const BIG: usize = 64 * 1024; // 64 KiB overwrite value
        // Enough names that overwriting each with BIG blows past the budget.
        const NAMES: usize = crate::MAX_STRING_SNAPSHOT_BYTES / BIG + 200;
        let big_text = "z".repeat(BIG);
        let a_classes = (0..NAMES)
            .map(|i| format!("a{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let b_classes = (0..NAMES)
            .map(|i| format!("b{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        // First element sets every sN to a 1-byte literal (all admitted
        // cheaply under the budget); the second, later element overwrites every
        // sN with BIG via content(text).
        let html = format!(
            "<html><body><p class=\"{a_classes}\"></p><p class=\"{b_classes}\">{big_text}</p></body></html>"
        );
        let mut mappings: Vec<StringSetMapping> = (0..NAMES)
            .map(|i| StringSetMapping {
                parsed: ParsedSelector::Class(format!("a{i}")),
                name: format!("s{i}"),
                values: vec![StringSetValue::Literal("x".into())],
            })
            .collect();
        mappings.extend((0..NAMES).map(|i| StringSetMapping {
            parsed: ParsedSelector::Class(format!("b{i}")),
            name: format!("s{i}"),
            values: vec![StringSetValue::ContentText],
        }));
        let mut doc = parse(&html, 400.0, &[]);

        let pass = StringSetPass::new(mappings).with_snapshot_recording();
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);

        assert!(
            pass.running_retained_bytes() <= crate::MAX_STRING_SNAPSHOT_BYTES,
            "running map retained bytes {} exceeded budget {} after large overwrites",
            pass.running_retained_bytes(),
            crate::MAX_STRING_SNAPSHOT_BYTES
        );
    }

    /// DoS hardening (running map, entry count): with recording on, many
    /// distinct names with empty/tiny values would retain up to
    /// `budget / name_len` `BTreeMap` entries if only payload bytes were
    /// charged — each entry carries real per-node overhead. The budget charges
    /// `STRING_ENTRY_OVERHEAD_BYTES` per new entry to bound the count too.
    /// Reported by review on PR #584. Running twin of
    /// `string_set_store_bounds_entry_count_for_empty_values`.
    #[test]
    fn string_set_pass_running_map_bounds_entry_count_for_empty_values() {
        use crate::gcpm::StringSetValue;

        // Body has no text → every `content(text)` resolves empty. Enough
        // distinct names that the count would blow past the budget if charged
        // only by (near-zero) payload bytes. All rules use a `body` tag
        // selector so folding stays O(names) (no per-class scan).
        let ceiling = crate::MAX_STRING_SNAPSHOT_BYTES / crate::STRING_ENTRY_OVERHEAD_BYTES;
        let names = ceiling + 500;
        let html = "<html><body></body></html>";
        let mappings = (0..names)
            .map(|i| StringSetMapping {
                parsed: ParsedSelector::Tag("body".into()),
                name: format!("s{i}"),
                values: vec![StringSetValue::ContentText],
            })
            .collect();
        let mut doc = parse(html, 400.0, &[]);

        let pass = StringSetPass::new(mappings).with_snapshot_recording();
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);

        assert!(
            pass.running_len() <= ceiling,
            "running map retained {} entries, exceeding the count ceiling {ceiling}",
            pass.running_len()
        );
        assert!(
            pass.running_len() < names,
            "entry-count budget did not engage: {} entries for {names} names",
            pass.running_len()
        );
    }

    /// The per-element `content(text)` cache (which avoids re-walking the
    /// subtree once per matching rule) must yield identical text for every
    /// rule: an element matched by two distinct `string-set` rules that both
    /// use `content(text)` resolves both named strings to the element's text.
    #[test]
    fn string_set_pass_shares_content_text_across_matching_rules() {
        use crate::gcpm::StringSetValue;

        let html = r#"<html><body><h1 class="a b">Chapter</h1></body></html>"#;
        let mappings = vec![
            StringSetMapping {
                parsed: ParsedSelector::Class("a".into()),
                name: "one".into(),
                values: vec![StringSetValue::ContentText],
            },
            StringSetMapping {
                parsed: ParsedSelector::Class("b".into()),
                name: "two".into(),
                values: vec![StringSetValue::ContentText],
            },
        ];
        let mut doc = parse(html, 400.0, &[]);
        let pass = StringSetPass::new(mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let store = pass.into_store();

        let value_of = |name: &str| {
            store
                .entries()
                .iter()
                .find(|e| e.name == name)
                .map(|e| e.value.clone())
        };
        assert_eq!(value_of("one").as_deref(), Some("Chapter"));
        assert_eq!(value_of("two").as_deref(), Some("Chapter"));
    }

    /// DoS hardening (snapshot count): with recording enabled a snapshot is
    /// taken at every visited element even when the running map is empty
    /// (payload bytes = 0), so the byte budget alone would retain ~N empty
    /// `BTreeMap` snapshots. The per-snapshot `STRING_ENTRY_OVERHEAD_BYTES` base
    /// charge bounds the count.
    #[test]
    fn string_set_pass_snapshot_bounds_count_for_empty_values() {
        use crate::gcpm::StringSetValue;

        let ceiling = crate::MAX_STRING_SNAPSHOT_BYTES / crate::STRING_ENTRY_OVERHEAD_BYTES;
        let n = ceiling + 500;
        let mut html = String::from("<html><body>");
        for _ in 0..n {
            html.push_str("<p></p>");
        }
        html.push_str("</body></html>");
        let mut doc = parse(&html, 400.0, &[]);

        // Selector matches nothing → running map stays empty → every per-node
        // snapshot is an empty map (zero payload bytes), while recording is on.
        let mappings = vec![StringSetMapping {
            parsed: ParsedSelector::Tag("h9".into()),
            name: "x".into(),
            values: vec![StringSetValue::ContentText],
        }];
        let pass = StringSetPass::new(mappings).with_snapshot_recording();
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let snapshots = pass.take_node_snapshots();

        assert!(
            snapshots.len() <= ceiling + 1,
            "snapshot count {} not bounded by overhead budget (ceiling {ceiling})",
            snapshots.len()
        );
        assert!(
            snapshots.len() < n,
            "budget did not engage: {} snapshots for {n} elements",
            snapshots.len()
        );
    }

    /// DoS hardening (snapshot per-entry overhead): a per-node snapshot clones a
    /// `BTreeMap` whose entry count equals the number of distinct named strings
    /// (attacker-definable via many `string-set` rules). The budget must charge
    /// the per-record overhead for EACH map entry, not once per snapshot — else
    /// many distinct tiny named strings retain hundreds of B-tree entries per
    /// snapshot while being charged only their payload plus one base overhead.
    #[test]
    fn string_set_pass_snapshot_charges_per_map_entry_overhead() {
        use crate::gcpm::StringSetValue;

        // 1000 distinct named strings, all set (to empty values) on the first
        // <div>, so every subsequent per-node snapshot clones a 1000-entry map.
        const NAMES: usize = 1000;
        let mut mappings = Vec::with_capacity(NAMES);
        for i in 0..NAMES {
            mappings.push(StringSetMapping {
                parsed: ParsedSelector::Tag("div".into()),
                name: format!("n{i}"),
                values: vec![StringSetValue::Literal(String::new())],
            });
        }

        // Enough following elements that the base-only charge would admit far
        // more snapshots than the per-entry charge allows.
        let n = 2500;
        let mut html = String::from("<html><body><div></div>");
        for _ in 0..n {
            html.push_str("<p></p>");
        }
        html.push_str("</body></html>");
        let mut doc = parse(&html, 400.0, &[]);

        let pass = StringSetPass::new(mappings).with_snapshot_recording();
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let snapshots = pass.take_node_snapshots();

        // With per-entry overhead each 1000-entry snapshot costs
        // ~NAMES × STRING_ENTRY_OVERHEAD_BYTES, so far fewer than `n` snapshots
        // fit; a base-only charge (~NAMES × name_len) would admit thousands.
        assert!(
            snapshots.len() < 500,
            "per-entry overhead not charged: {} snapshots retained (n={n}, names={NAMES})",
            snapshots.len()
        );
    }

    /// DoS hardening (store entry count): empty / tiny `string-set` values must
    /// not let the byte budget admit an unbounded number of records. The
    /// per-record `STRING_ENTRY_OVERHEAD_BYTES` charge bounds the *count* too,
    /// not just payload bytes — otherwise `p { string-set: x "" }` matched by N
    /// elements retains ~N `StringSetEntry` records at near-zero counted bytes.
    #[test]
    fn string_set_store_bounds_entry_count_for_empty_values() {
        use crate::gcpm::StringSetValue;

        let ceiling = crate::MAX_STRING_SET_STORE_BYTES / crate::STRING_ENTRY_OVERHEAD_BYTES;
        let matches = ceiling + 500;
        let mut html = String::from("<html><body>");
        for _ in 0..matches {
            html.push_str("<p class=\"m\"></p>");
        }
        html.push_str("</body></html>");
        let mut doc = parse(&html, 400.0, &[]);

        let mappings = vec![StringSetMapping {
            parsed: ParsedSelector::Class("m".into()),
            name: "x".into(),
            values: vec![StringSetValue::Literal(String::new())],
        }];
        let pass = StringSetPass::new(mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let store = pass.into_store();

        assert!(
            store.entries().len() <= ceiling + 1,
            "store entry count {} not bounded by overhead budget (ceiling {ceiling})",
            store.entries().len()
        );
        assert!(
            store.entries().len() < matches,
            "budget did not engage: {} entries for {matches} matches",
            store.entries().len()
        );
    }

    #[test]
    fn string_set_pass_folds_multiple_matching_mappings() {
        use crate::gcpm::StringSetValue;

        // Two distinct selectors target the same element with different
        // named strings. The pass must apply BOTH (cascade order), not
        // short-circuit on the first match — otherwise `bookmark-label:
        // string(other-name)` reads stale / empty values.
        let html = r#"<html><body>
            <h1 class="ch">Heading</h1>
            <p>Body</p>
        </body></html>"#;
        let mappings = vec![
            StringSetMapping {
                parsed: ParsedSelector::Tag("h1".into()),
                name: "title".into(),
                values: vec![StringSetValue::ContentText],
            },
            StringSetMapping {
                parsed: ParsedSelector::Class("ch".into()),
                name: "section".into(),
                values: vec![StringSetValue::Literal("ch-1".into())],
            },
        ];
        let mut doc = parse(html, 400.0, &[]);
        let pass = StringSetPass::new(mappings).with_snapshot_recording();
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let snapshots = pass.take_node_snapshots();
        let store = pass.into_store();

        // Both store entries from the h1 should be present.
        let names: Vec<&str> = store.entries().iter().map(|e| e.name.as_str()).collect();
        assert!(
            names.contains(&"title"),
            "store should contain the `title` entry; got {names:?}"
        );
        assert!(
            names.contains(&"section"),
            "store should contain the `section` entry; got {names:?}"
        );

        // The <p>'s snapshot should observe BOTH named strings set by
        // the preceding h1 — proves the running map folded both
        // mappings, not just the first one.
        let mut p_id: Option<usize> = None;
        fn walk(doc: &HtmlDocument, id: usize, out: &mut Option<usize>) {
            if out.is_some() {
                return;
            }
            if let Some(node) = doc.get_node(crate::blitz_adapter::bid(id)) {
                if let Some(el) = node.element_data() {
                    if (&el.name.local) == "p" {
                        *out = Some(id);
                        return;
                    }
                }
                for &c in &node.children {
                    walk(doc, crate::blitz_adapter::uid(c), out);
                }
            }
        }
        walk(
            &doc,
            crate::blitz_adapter::uid(doc.root_element().id),
            &mut p_id,
        );
        let p = p_id.expect("<p> in fixture");

        let snap = snapshots.get(&p).expect("snapshot at <p>");
        assert_eq!(snap.get("title").cloned(), Some("Heading".to_string()));
        assert_eq!(snap.get("section").cloned(), Some("ch-1".to_string()));
    }

    /// Walk the DOM tree to find the first element with the given local name.
    /// Used by pseudo-content tests below.
    fn find_element_by_local_name(doc: &HtmlDocument, name: &str) -> Option<usize> {
        fn walk(doc: &blitz_dom::BaseDocument, id: usize, name: &str) -> Option<usize> {
            let node = doc.get_node(crate::blitz_adapter::bid(id))?;
            if let Some(ed) = node.element_data() {
                if (&ed.name.local) == name {
                    return Some(id);
                }
            }
            for &c in &node.children {
                if let Some(v) = walk(doc, crate::blitz_adapter::uid(c), name) {
                    return Some(v);
                }
            }
            None
        }
        use std::ops::Deref;
        walk(
            doc.deref(),
            crate::blitz_adapter::uid(doc.root_element().id),
            name,
        )
    }

    #[test]
    fn test_extract_content_image_url_simple() {
        let html = r#"<!doctype html><html><head><style>
            h1::before { content: url("logo.png"); }
        </style></head><body><h1>T</h1></body></html>"#;
        let mut doc = parse(html, 800.0, &[]);
        resolve(&mut doc);
        let h1_id = find_element_by_local_name(&doc, "h1").expect("h1");
        let before_id = doc
            .get_node(crate::blitz_adapter::bid(h1_id))
            .unwrap()
            .before()
            .expect("::before pseudo");
        let url = extract_content_image_url(doc.get_node(before_id).unwrap());
        assert!(url.is_some(), "expected Some(url), got None");
        let url = url.unwrap();
        assert!(url.ends_with("logo.png"), "unexpected url: {url}");
    }

    #[test]
    fn test_extract_content_image_url_returns_none_for_string_content() {
        let html = r#"<!doctype html><html><head><style>
            h1::before { content: "prefix "; }
        </style></head><body><h1>T</h1></body></html>"#;
        let mut doc = parse(html, 800.0, &[]);
        resolve(&mut doc);
        let h1_id = find_element_by_local_name(&doc, "h1").expect("h1");
        let before_id = doc
            .get_node(crate::blitz_adapter::bid(h1_id))
            .unwrap()
            .before()
            .expect("::before pseudo");
        assert!(
            extract_content_image_url(doc.get_node(before_id).unwrap()).is_none(),
            "string content should not return a url"
        );
    }

    #[test]
    fn test_extract_content_image_url_image_set() {
        // image-set(url(...) 1x) should resolve to the same URL after stylo
        // picks the selected candidate.
        let html = r#"<!doctype html><html><head><style>
            h1::before { content: image-set(url("hi.png") 1x); }
        </style></head><body><h1>T</h1></body></html>"#;
        let mut doc = parse(html, 800.0, &[]);
        resolve(&mut doc);
        let h1_id = find_element_by_local_name(&doc, "h1").expect("h1");
        let before_id = doc
            .get_node(crate::blitz_adapter::bid(h1_id))
            .unwrap()
            .before()
            .expect("::before pseudo");
        let url = extract_content_image_url(doc.get_node(before_id).unwrap());
        assert!(url.is_some(), "expected Some from image-set, got None");
        assert!(
            url.unwrap().ends_with("hi.png"),
            "image-set should resolve to the selected url"
        );
    }

    #[test]
    fn collect_link_media_rewrites_picks_only_linked_sheets_with_non_empty_media() {
        let html = r#"
            <html><head>
                <link rel="stylesheet" href="a.css" media="print">
                <link rel="stylesheet" href="b.css">
                <link rel="stylesheet" href="c.css" media="all">
                <link rel="stylesheet" href="d.css" media="">
                <link rel="stylesheet" href="e.css" media="screen and (min-width: 600px)">
                <link rel="stylesheet" href="g.css" media="screen, print">
                <link rel="alternate stylesheet" href="f.css" media="print">
                <link rel="icon" href="favicon.ico" media="print">
            </head><body><p>hi</p></body></html>
        "#;
        let doc = parse(html, 800.0, &[]);
        let rewrites = collect_link_media_rewrites(&doc);

        // a.css and e.css should be rewritten. f.css has `rel="alternate stylesheet"`
        // which tokenizes to ["alternate", "stylesheet"]; since "stylesheet" is a
        // token, include it. `media="all"` and `media=""` are treated as identity
        // (skipped). favicon is not a stylesheet.
        let hrefs: Vec<&str> = rewrites.iter().map(|r| r.href.as_str()).collect();
        assert_eq!(hrefs, vec!["a.css", "e.css", "g.css", "f.css"]);
        let medias: Vec<&str> = rewrites.iter().map(|r| r.media.as_str()).collect();
        assert_eq!(
            medias,
            vec![
                "print",
                "screen and (min-width: 600px)",
                "screen, print",
                "print"
            ]
        );
    }

    #[test]
    fn escape_css_url_escapes_backslash_and_quote() {
        assert_eq!(escape_css_url("a.css"), "a.css");
        assert_eq!(escape_css_url(r#"a"b.css"#), r#"a\"b.css"#);
        assert_eq!(escape_css_url(r"a\b.css"), r"a\\b.css");
        assert_eq!(escape_css_url("a\nb.css"), r"a\a b.css");
        assert_eq!(escape_css_url("a\rb.css"), r"a\d b.css");
        assert_eq!(escape_css_url("a\x0cb.css"), r"a\c b.css");
    }

    #[test]
    fn counter_pass_injected_selector_reconstructs_element_compound() {
        use crate::gcpm::{ContentCounterMapping, ContentItem, ParsedSelector, PseudoElement};

        // fulgur-da3u: when the original author rule survives in the DOM
        // (inline `<style>`), the CounterPass-injected rule must out-specify
        // it. The injected selector therefore reconstructs the target
        // element's own compound — tag + id + every class — so a surviving
        // author `#s::after` (specificity 1,0,1) loses to the injection.
        let html = r#"<html><body><h2 id="s" class="a b">Two</h2></body></html>"#;
        let mut doc = parse(html, 400.0, &[]);
        let content_mappings = vec![ContentCounterMapping {
            parsed: ParsedSelector::Id("s".into()),
            pseudo: PseudoElement::After,
            content: vec![ContentItem::String("[x]".into())],
        }];
        let pass = CounterPass::new(Vec::new(), content_mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let css = pass.generated_css();

        assert!(
            css.contains("h2#s.a.b[data-fulgur-cid=\"0\"]::after"),
            "injected selector must reconstruct the element's tag+id+classes \
             to out-specify a surviving author `#s::after` rule, got: {css}"
        );
    }

    #[test]
    fn counter_pass_injected_selector_for_bare_element_uses_tag() {
        use crate::gcpm::{ContentCounterMapping, ContentItem, ParsedSelector, PseudoElement};

        // An element with no id and no class: no id-based author rule can
        // target it, so the tag prefix plus `[data-fulgur-cid]` is enough.
        let html = r#"<html><body><div>x</div></body></html>"#;
        let mut doc = parse(html, 400.0, &[]);
        let content_mappings = vec![ContentCounterMapping {
            parsed: ParsedSelector::Tag("div".into()),
            pseudo: PseudoElement::Before,
            content: vec![ContentItem::String("[x]".into())],
        }];
        let pass = CounterPass::new(Vec::new(), content_mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let css = pass.generated_css();

        assert!(
            css.contains("div[data-fulgur-cid=\"0\"]::before"),
            "injected selector for a bare element must carry the tag prefix, \
             got: {css}"
        );
    }

    #[test]
    fn counter_pass_specificity_prefix_never_breaks_out_of_the_selector() {
        // fulgur-ka6c: `element_specificity_prefix` reconstructs the target
        // element's simple compound (tag + id + classes) so a surviving author
        // rule loses the cascade. `id` and `class` values are already routed
        // through `css_escape_ident`; the tag prefix must also be sanitized so
        // no attribute reached from arbitrary HTML can inject brace-terminated
        // rule bodies into the generated stylesheet.
        //
        // The concrete regression this pins is a class-selector content mapping
        // (author-trusted) matching an element whose tag name contains raw CSS
        // punctuation. Without escaping, the generated rule prefixes the class
        // selector with the raw tag and turns
        //     .x[data-fulgur-cid="0"]::before { … }
        // into a two-rule cascade the author never wrote.
        use crate::gcpm::{ContentCounterMapping, ContentItem, ParsedSelector, PseudoElement};

        let html = concat!(
            r#"<html><body>"#,
            r#"<x{}body{color:red} class="x">payload</x{}body{color:red}>"#,
            r#"</body></html>"#,
        );
        let mut doc = parse(html, 400.0, &[]);
        let content_mappings = vec![ContentCounterMapping {
            parsed: ParsedSelector::Class("x".into()),
            pseudo: PseudoElement::Before,
            content: vec![ContentItem::String("marker".into())],
        }];
        let pass = CounterPass::new(Vec::new(), content_mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let css = pass.generated_css();

        assert!(
            !css.contains("body{color:red}"),
            "generated CSS must not include a rule body the author never wrote; got: {css}"
        );
        assert!(
            !css.contains("{}"),
            "generated CSS must not include an empty rule block leaked from a tag name; got: {css}"
        );
    }

    #[test]
    fn element_specificity_prefix_escapes_tag_metacharacters() {
        // Direct unit for the escaping contract: any character in the tag name
        // that is not `css_escape_ident`-safe must either be dropped or
        // escaped so it cannot terminate the generated selector.
        //
        // A tag name that does not survive as a valid CSS identifier is
        // simply omitted from the prefix — the `[data-fulgur-cid]` attribute
        // still pins the element uniquely, so specificity is preserved even
        // without the type selector.
        let html = r#"<html><body><x{}body{color:red}></x{}body{color:red}></body></html>"#;
        let doc = parse(html, 400.0, &[]);
        fn find_crafted_tag(doc: &HtmlDocument, node_id: usize, depth: usize) -> Option<usize> {
            if depth >= MAX_DOM_DEPTH {
                return None;
            }
            let node = doc.get_node(crate::blitz_adapter::bid(node_id))?;
            if let Some(el) = node.element_data() {
                if (*el.name.local).contains('{') {
                    return Some(node_id);
                }
            }
            for &child_id in &node.children {
                if let Some(hit) =
                    find_crafted_tag(doc, crate::blitz_adapter::uid(child_id), depth + 1)
                {
                    return Some(hit);
                }
            }
            None
        }
        let node_id = find_crafted_tag(&doc, crate::blitz_adapter::uid(doc.root_element().id), 0)
            .expect("html5ever preserves the crafted tag name verbatim");
        let elem = doc
            .get_node(crate::blitz_adapter::bid(node_id))
            .and_then(|n| n.element_data());
        let prefix = element_specificity_prefix(elem);
        assert!(
            !prefix.contains('{') && !prefix.contains('}'),
            "prefix must not carry raw braces from the tag name; got: {prefix}"
        );
    }

    #[test]
    fn css_escape_ident_passes_through_plain_identifiers() {
        assert_eq!(css_escape_ident("foo"), "foo");
        assert_eq!(css_escape_ident("section-2"), "section-2");
        assert_eq!(css_escape_ident("_private"), "_private");
        assert_eq!(css_escape_ident("CamelCase"), "CamelCase");
    }

    #[test]
    fn css_escape_ident_escapes_leading_digit() {
        // CSSOM "serialize an identifier": a leading digit is escaped as
        // its code point in hex followed by a space.
        assert_eq!(css_escape_ident("2col"), r"\32 col");
        // A digit in second position is only escaped when the first
        // code point is a hyphen.
        assert_eq!(css_escape_ident("-2col"), r"-\32 col");
        // A non-leading digit is left as-is.
        assert_eq!(css_escape_ident("col2"), "col2");
    }

    #[test]
    fn css_escape_ident_escapes_special_chars() {
        // Punctuation that is not -, _, digit, or ASCII letter is
        // backslash-escaped literally.
        assert_eq!(css_escape_ident("foo:bar"), r"foo\:bar");
        assert_eq!(css_escape_ident("a.b"), r"a\.b");
        assert_eq!(css_escape_ident("with space"), r"with\ space");
        // A bare leading hyphen (the whole identifier is "-") is escaped.
        assert_eq!(css_escape_ident("-"), r"\-");
        // A leading hyphen followed by a non-digit is fine as-is.
        assert_eq!(css_escape_ident("-webkit"), "-webkit");
    }

    #[test]
    fn css_escape_ident_handles_control_chars_and_null() {
        // U+0000 NULL becomes U+FFFD REPLACEMENT CHARACTER.
        assert_eq!(css_escape_ident("a\0b"), "a\u{FFFD}b");
        // Control chars are escaped as hex + space.
        assert_eq!(css_escape_ident("a\x01b"), r"a\1 b");
        assert_eq!(css_escape_ident("a\x7fb"), r"a\7f b");
        // Empty identifier stays empty.
        assert_eq!(css_escape_ident(""), "");
    }

    #[test]
    fn apply_link_media_rewrites_replaces_link_with_style_import() {
        let html = r#"
            <html><head>
                <link rel="stylesheet" href="a.css" media="print">
                <link rel="stylesheet" href="b.css">
            </head><body><p>hi</p></body></html>
        "#;
        let mut doc = parse(html, 800.0, &[]);
        let rewrites = collect_link_media_rewrites(&doc);
        assert_eq!(rewrites.len(), 1);
        let original_link_node_id = rewrites[0].link_node_id;

        let id_map = apply_link_media_rewrites(&mut doc, &rewrites);

        let head = find_element_by_tag(&doc, "head").expect("head exists");
        let head_node = doc.get_node(crate::blitz_adapter::bid(head)).unwrap();

        let mut style_text_found: Option<String> = None;
        let mut style_node_id_found: Option<usize> = None;
        let mut a_css_link_found = false;
        let mut b_css_link_found = false;
        for &cid in &head_node.children {
            let child = doc.get_node(cid).unwrap();
            if let Some(el) = child.element_data() {
                match &*el.name.local {
                    "style" => {
                        style_node_id_found = Some(crate::blitz_adapter::uid(cid));
                        for &gc in &child.children {
                            let gnode = doc.get_node(gc).unwrap();
                            if let blitz_dom::node::NodeData::Text(t) = &gnode.data {
                                style_text_found = Some(t.content.clone());
                            }
                        }
                    }
                    "link" => match get_attr(el, "href") {
                        Some("a.css") => a_css_link_found = true,
                        Some("b.css") => b_css_link_found = true,
                        _ => {}
                    },
                    _ => {}
                }
            }
        }

        assert!(!a_css_link_found, "<link href=a.css> must be removed");
        assert!(b_css_link_found, "<link href=b.css> must be preserved");
        let text = style_text_found.expect("<style> with @import must exist");
        assert_eq!(text, r#"@import url("a.css") print;"#);

        // fulgur-smlr Part 0: the returned id map must pair the removed
        // original <link>'s node id with the replacement <style>'s own
        // (live) node id, so a caller holding a pre-rewrite key can remap
        // it to something that still resolves in the post-rewrite `doc`.
        assert_eq!(id_map.len(), 1, "one rewrite in, one mapping entry out");
        assert_eq!(
            id_map[0].0, original_link_node_id,
            "mapping's first element must be the original <link>'s node id"
        );
        assert_eq!(
            id_map[0].1,
            style_node_id_found.expect("synthetic <style> node must exist"),
            "mapping's second element must be the replacement <style>'s live node id"
        );
    }

    /// Codex review (PR #768, discussion r4039213862): the public
    /// `parse_html_with_local_resources` must keep its original 3-tuple
    /// return shape — a downstream caller destructuring `(doc, gcpm,
    /// column_css)` should still compile against this crate version. The
    /// 4th, node-id-tagged piece fulgur-smlr added lives only on the
    /// crate-internal `parse_html_with_local_resources_with_link_nodes`.
    #[test]
    fn parse_html_with_local_resources_keeps_three_tuple_public_contract() {
        let html = "<!doctype html><html><head></head><body>x</body></html>";
        let (_doc, _gcpm, _column_css): (
            HtmlDocument,
            crate::gcpm::GcpmContext,
            Vec<(usize, String)>,
        ) = parse_html_with_local_resources(html, 400.0, 10000, &[], true, None);
    }

    #[test]
    fn element_text_does_not_stack_overflow_on_deep_nesting() {
        // Regression guard: element_text used to recurse without a depth
        // bound, so attacker-controlled HTML with thousands of nested
        // elements could overflow the thread stack. MAX_DOM_DEPTH now caps
        // the recursion — building ~2000 nested divs must return (possibly
        // truncated) rather than panic.
        let mut html = String::from("<html><body>");
        for _ in 0..2000 {
            html.push_str("<div>");
        }
        html.push_str("leaf");
        for _ in 0..2000 {
            html.push_str("</div>");
        }
        html.push_str("</body></html>");

        let (doc, _gcpm, _column_css, _link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(&html, 400.0, 10000, &[], true, None);
        use std::ops::Deref;
        let root = doc.root_element();
        let _ = element_text(doc.deref(), crate::blitz_adapter::uid(root.id));
    }

    /// Walk the DOM to find the first element whose `id` attribute equals `id_value`.
    fn find_element_by_attr_id(doc: &blitz_dom::BaseDocument, id_value: &str) -> usize {
        fn walk(
            doc: &blitz_dom::BaseDocument,
            node_id: usize,
            want: &str,
            depth: usize,
        ) -> Option<usize> {
            if depth >= MAX_DOM_DEPTH {
                return None;
            }
            let node = doc.get_node(crate::blitz_adapter::bid(node_id))?;
            if let Some(el) = node.element_data() {
                if get_attr(el, "id") == Some(want) {
                    return Some(node_id);
                }
            }
            for &child_id in &node.children {
                if let Some(found) = walk(doc, crate::blitz_adapter::uid(child_id), want, depth + 1)
                {
                    return Some(found);
                }
            }
            None
        }
        let root_id = doc.root_element().id;
        walk(doc, crate::blitz_adapter::uid(root_id), id_value, 0)
            .unwrap_or_else(|| panic!("element with id={id_value:?} not found"))
    }

    #[test]
    fn element_text_inserts_space_between_block_children() {
        let html = "<html><body><a id='x'><div>foo</div><div>bar</div></a></body></html>";
        let (doc, _gcpm, _column_css, _link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(html, 400.0, 10000, &[], true, None);
        use std::ops::Deref;
        let a_id = find_element_by_attr_id(doc.deref(), "x");
        let text = element_text(doc.deref(), a_id);
        assert_eq!(text.trim(), "foo bar", "got {text:?}");
    }

    #[test]
    fn element_text_inserts_space_for_br() {
        let html = "<html><body><a id='x'>foo<br>bar</a></body></html>";
        let (doc, _gcpm, _column_css, _link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(html, 400.0, 10000, &[], true, None);
        use std::ops::Deref;
        let a_id = find_element_by_attr_id(doc.deref(), "x");
        let text = element_text(doc.deref(), a_id);
        assert_eq!(text.trim(), "foo bar");
    }

    #[test]
    fn element_text_does_not_double_whitespace() {
        // If the text already ends in whitespace, a block boundary should
        // not add another space.
        let html = "<html><body><a id='x'>foo <div>bar</div></a></body></html>";
        let (doc, _gcpm, _column_css, _link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(html, 400.0, 10000, &[], true, None);
        use std::ops::Deref;
        let a_id = find_element_by_attr_id(doc.deref(), "x");
        let text = element_text(doc.deref(), a_id);
        // Should be "foo bar" (single space), not "foo  bar".
        assert_eq!(text.trim(), "foo bar");
        assert!(!text.contains("  "));
    }

    // ── extract_gcpm_from_inline_styles (fulgur-mq5) ───────────────

    #[test]
    fn extract_gcpm_from_inline_styles_picks_up_at_page() {
        let html = r#"<!doctype html><html><head>
            <style>@page { size: A4 landscape; }</style>
        </head><body>x</body></html>"#;
        let (doc, _, _column_css, _link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(html, 400.0, 10000, &[], true, None);
        let gcpm = extract_gcpm_from_inline_styles(&doc);
        assert_eq!(
            gcpm.page_settings.len(),
            1,
            "expected the @page rule to be extracted"
        );
    }

    #[test]
    fn extract_gcpm_from_inline_styles_returns_empty_for_no_style_tag() {
        let html = r#"<!doctype html><html><body>x</body></html>"#;
        let (doc, _, _column_css, _link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(html, 400.0, 10000, &[], true, None);
        let gcpm = extract_gcpm_from_inline_styles(&doc);
        assert!(gcpm.page_settings.is_empty());
    }

    #[test]
    fn extract_gcpm_from_inline_styles_folds_multiple_style_blocks() {
        // Two `@page` rules with `size` or `margin` declarations both
        // produce PageSettingsRule entries (parser.rs:105 only emits a
        // rule when at least one of size/margin is set). The second
        // would be missed if the walker stopped after the first <style>.
        let html = r#"<!doctype html><html><head>
            <style>@page { size: A4 landscape; }</style>
            <style>@page { margin: 2cm; }</style>
        </head><body>x</body></html>"#;
        let (doc, _, _column_css, _link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(html, 400.0, 10000, &[], true, None);
        let gcpm = extract_gcpm_from_inline_styles(&doc);
        assert_eq!(
            gcpm.page_settings.len(),
            2,
            "expected both <style> blocks' @page rules to be folded"
        );
    }

    #[test]
    fn multicol_props_absent_on_plain_block() {
        let html = r#"<html><body><div id="p">plain</div></body></html>"#;
        let doc = parse_and_layout(html, 400.0_f32.as_px(), 2000.0_f32.as_px(), &[], true);
        let id = find_element_by_local_name(&doc, "div").expect("div");
        assert!(
            extract_multicol_props(doc.get_node(crate::blitz_adapter::bid(id)).unwrap()).is_none()
        );
    }

    #[test]
    fn multicol_props_column_count() {
        let html = r#"<html><body>
            <div id="m" style="column-count: 3; column-gap: 12px;">a</div>
        </body></html>"#;
        let doc = parse_and_layout(html, 400.0_f32.as_px(), 2000.0_f32.as_px(), &[], true);
        let id = find_element_by_local_name(&doc, "div").expect("div");
        let props = extract_multicol_props(doc.get_node(crate::blitz_adapter::bid(id)).unwrap())
            .expect("should be multicol");
        assert_eq!(props.column_count, Some(3));
        assert_eq!(props.column_width, None);
        assert!((props.column_gap - 12.0).abs() < 0.01);
    }

    #[test]
    fn multicol_props_column_width() {
        let html = r#"<html><body>
            <div id="m" style="column-width: 180px;">a</div>
        </body></html>"#;
        let doc = parse_and_layout(html, 400.0_f32.as_px(), 2000.0_f32.as_px(), &[], true);
        let id = find_element_by_local_name(&doc, "div").expect("div");
        let props = extract_multicol_props(doc.get_node(crate::blitz_adapter::bid(id)).unwrap())
            .expect("should be multicol");
        assert_eq!(props.column_count, None);
        assert_eq!(props.column_width, Some(180.0));
        // CSS Multi-column Level 1: `column-gap: normal` is `1em`. At the
        // body's default 16px font-size, that lands at 16.
        assert!(
            (props.column_gap - 16.0).abs() < 0.01,
            "column-gap: normal should resolve to 1em (16px at default font), got {}",
            props.column_gap
        );
    }

    #[test]
    fn vertical_align_length_returns_pt_not_px() {
        use crate::paragraph::VerticalAlign;
        // vertical-align: 8px → 8 × 0.75 = 6pt. Prior to the fix this
        // returned 8.0 (CSS px), which then got subtracted from pt-denominated
        // baselines in paragraph.rs, producing a 4/3-off visual shift. Guards
        // against regression of the PR #101 unit-consolidation.
        let html = r#"<html><body><img style="vertical-align: 8px;" src=""></body></html>"#;
        let doc = parse_and_layout(html, 400.0_f32.as_px(), 2000.0_f32.as_px(), &[], true);
        let id = find_element_by_local_name(&doc, "img").expect("img");
        let va = extract_vertical_align(doc.get_node(crate::blitz_adapter::bid(id)).unwrap());
        match va {
            VerticalAlign::Length(v) => {
                assert!(
                    (v.to_f32() - 6.0).abs() < 0.01,
                    "expected 6pt (8px × 0.75), got {v:?}"
                );
            }
            other => panic!("expected VerticalAlign::Length(6.0), got {other:?}"),
        }
    }

    #[test]
    fn vertical_align_percent_is_unit_agnostic_ratio() {
        use crate::paragraph::VerticalAlign;
        // `vertical-align: 50%` still returns a unitless ratio — the px→pt
        // fix on the Length branch must not touch Percent semantics.
        let html = r#"<html><body><img style="vertical-align: 50%;" src=""></body></html>"#;
        let doc = parse_and_layout(html, 400.0_f32.as_px(), 2000.0_f32.as_px(), &[], true);
        let id = find_element_by_local_name(&doc, "img").expect("img");
        let va = extract_vertical_align(doc.get_node(crate::blitz_adapter::bid(id)).unwrap());
        match va {
            VerticalAlign::Percent(p) => {
                assert!((p - 0.5).abs() < 1e-4, "expected 0.5, got {p}");
            }
            other => panic!("expected VerticalAlign::Percent(0.5), got {other:?}"),
        }
    }

    #[test]
    fn column_span_all_detected() {
        let html = r#"<html><body>
            <h1 style="column-span: all;">Big</h1>
            <p>plain</p>
        </body></html>"#;
        let doc = parse_and_layout(html, 400.0_f32.as_px(), 2000.0_f32.as_px(), &[], true);
        let h1 = find_element_by_local_name(&doc, "h1").expect("h1");
        let p = find_element_by_local_name(&doc, "p").expect("p");
        assert!(has_column_span_all(
            doc.get_node(crate::blitz_adapter::bid(h1)).unwrap()
        ));
        assert!(!has_column_span_all(
            doc.get_node(crate::blitz_adapter::bid(p)).unwrap()
        ));
    }

    // ── extract_column_style_table (fulgur-v7a Task 2) ─────────────

    #[test]
    fn extract_column_style_table_picks_up_inline_and_stylesheet() {
        let html = r#"<html><head><style>
            .mc { column-fill: auto; column-rule: 1pt solid blue; }
        </style></head><body>
            <div class="mc" id="a"></div>
            <div class="mc" id="b" style="column-rule: 2pt dashed red"></div>
        </body></html>"#;
        let mut doc = parse(html, 400.0, &[]);
        resolve(&mut doc);
        use std::ops::Deref;
        let a = find_element_by_attr_id(doc.deref(), "a");
        let b = find_element_by_attr_id(doc.deref(), "b");

        let table = extract_column_style_table(&doc, &[]);

        // `a` picks up both declarations from the stylesheet.
        let a_props = table.get(&a).expect("a in table");
        assert_eq!(a_props.fill, Some(crate::column_css::ColumnFill::Auto));
        let a_rule = a_props.rule.expect("a rule");
        assert_eq!(a_rule.color, [0, 0, 255, 255]); // blue
        assert_eq!(a_rule.style, crate::column_css::ColumnRuleStyle::Solid);

        // `b` inherits `column-fill: auto` from the stylesheet, but its
        // inline `column-rule` beats the stylesheet's rule declaration.
        let b_props = table.get(&b).expect("b in table");
        let b_rule = b_props.rule.expect("b rule");
        assert!((b_rule.width.to_f32() - 2.0).abs() < 1e-3);
        assert_eq!(b_rule.style, crate::column_css::ColumnRuleStyle::Dashed);
        assert_eq!(b_rule.color, [255, 0, 0, 255]); // inline red beats stylesheet blue
        // Inline `column-rule` overrides only the rule field — `column-fill`
        // is still populated from the stylesheet.
        assert_eq!(b_props.fill, Some(crate::column_css::ColumnFill::Auto));
    }

    /// fulgur-s5ro: `break-inside` (and the rest of `column_css`'s tiny
    /// grammar) declared in a genuinely *external* `<link rel=stylesheet>`
    /// file must reach the side-table, not just inline `style="..."` /
    /// `<style>` blocks. Before this fix, `walk_for_column_styles` only
    /// ever scanned inline `<style>` text nodes, so `column_styles.get`
    /// returned `None` for every element styled purely via `<link>` — the
    /// exact shape `examples/break-inside`'s `.callout` uses, which is why
    /// `needs_recursion`'s `avoid_fits_whole_page` guard (fulgur-2s7p.5)
    /// never actually fired for it despite the CSS declaring
    /// `break-inside: avoid`.
    #[test]
    fn extract_column_style_table_picks_up_linked_external_stylesheet() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("style.css"),
            r#".callout { break-inside: avoid; column-fill: auto; }"#,
        )
        .unwrap();

        let html = r#"<!DOCTYPE html>
<html><head><link rel="stylesheet" href="style.css"></head>
<body><div class="callout" id="c"></div></body></html>"#;

        let (doc, _gcpm, column_css_texts, _link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(
                html,
                400.0,
                10000,
                &[],
                true,
                Some(dir.path()),
            );
        assert!(
            !column_css_texts.is_empty(),
            "expected the linked stylesheet's text to be drained"
        );

        use std::ops::Deref;
        let c = find_element_by_attr_id(doc.deref(), "c");
        let table = extract_column_style_table(&doc, &column_css_texts);
        let props = table.get(&c).expect("callout div must be in the table");
        assert_eq!(
            props.break_inside,
            Some(crate::draw_primitives::BreakInside::Avoid),
            "break-inside: avoid from the linked stylesheet must resolve, got {props:?}"
        );
        assert_eq!(props.fill, Some(crate::column_css::ColumnFill::Auto));
    }

    #[test]
    fn extract_column_style_table_picks_up_extensionless_linked_stylesheet() {
        // codex P2 review on PR #741: `looks_like_css` only recognises a
        // stylesheet by MIME (`request.content_type`, always empty for
        // local `file://` fetches — Blitz never populates it there) or by
        // `.css` file extension. A `<link rel="stylesheet" href="theme">`
        // (no extension) used to be classified as non-CSS up front, so
        // `column_css_text` was never captured for it even though Blitz's
        // own callback still resolves the fetch as `Resource::Css` and
        // applies its declarations normally — silently dropping
        // `break-inside` / `column-*` from the side table for this file.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("theme"),
            r#".callout { break-inside: avoid; column-fill: auto; }"#,
        )
        .unwrap();

        let html = r#"<!DOCTYPE html>
<html><head><link rel="stylesheet" href="theme"></head>
<body><div class="callout" id="c"></div></body></html>"#;

        let (doc, _gcpm, column_css_texts, _link_gcpm_by_node) =
            parse_html_with_local_resources_with_link_nodes(
                html,
                400.0,
                10000,
                &[],
                true,
                Some(dir.path()),
            );
        assert!(
            !column_css_texts.is_empty(),
            "expected the extensionless linked stylesheet's text to be drained"
        );

        use std::ops::Deref;
        let c = find_element_by_attr_id(doc.deref(), "c");
        let table = extract_column_style_table(&doc, &column_css_texts);
        let props = table.get(&c).expect("callout div must be in the table");
        assert_eq!(
            props.break_inside,
            Some(crate::draw_primitives::BreakInside::Avoid),
            "break-inside: avoid from the extensionless linked stylesheet must \
             resolve, got {props:?}"
        );
        assert_eq!(props.fill, Some(crate::column_css::ColumnFill::Auto));
    }

    #[test]
    fn extract_column_style_table_respects_media_attribute() {
        // `<style media="screen">` must not feed the column side-table —
        // the PDF render path is the `print` medium. `<style media="print">`
        // and `<style media="all">` (or absent) must apply.
        let html = r#"<html><head>
            <style media="screen">
                .screen-only { column-rule: 1pt solid red; }
            </style>
            <style media="print">
                .print-only { column-rule: 2pt solid blue; }
            </style>
            <style media="all">
                .always { column-fill: auto; }
            </style>
            <style>
                .no-media { column-rule: 3pt solid green; }
            </style>
        </head><body>
            <div class="screen-only" id="s"></div>
            <div class="print-only" id="p"></div>
            <div class="always" id="a"></div>
            <div class="no-media" id="n"></div>
        </body></html>"#;
        let mut doc = parse(html, 400.0, &[]);
        resolve(&mut doc);
        use std::ops::Deref;
        let s = find_element_by_attr_id(doc.deref(), "s");
        let p = find_element_by_attr_id(doc.deref(), "p");
        let a = find_element_by_attr_id(doc.deref(), "a");
        let n = find_element_by_attr_id(doc.deref(), "n");

        let table = extract_column_style_table(&doc, &[]);

        // `screen` media: rule must NOT appear in the table.
        assert!(
            !table.contains_key(&s),
            "media=screen rule leaked into side-table"
        );
        // `print` media: rule applies.
        let p_rule = table.get(&p).and_then(|props| props.rule).expect("p rule");
        assert_eq!(p_rule.color, [0, 0, 255, 255]);
        // `all` media: fill applies.
        assert_eq!(
            table.get(&a).and_then(|props| props.fill),
            Some(crate::column_css::ColumnFill::Auto)
        );
        // No media attribute: rule applies (default = all).
        let n_rule = table.get(&n).and_then(|props| props.rule).expect("n rule");
        assert_eq!(n_rule.color, [0, 128, 0, 255]);
    }

    #[test]
    fn extract_column_style_table_populates_break_inside() {
        // Regression guard: `break-inside: avoid` declared in a <style> block
        // must survive the parser → ColumnStyleTable roundtrip keyed by node
        // id. column_css.rs is unit-tested directly; this test pins down the
        // blitz-dom integration so the property cannot silently get dropped
        // between parser and side-table.
        let html = r#"<!doctype html><html><head><style>
            .k { break-inside: avoid; }
        </style></head><body>
          <div class="k" id="k"></div>
        </body></html>"#;
        let mut doc = parse(html, 400.0, &[]);
        resolve(&mut doc);
        use std::ops::Deref;
        let k = find_element_by_attr_id(doc.deref(), "k");

        let table = extract_column_style_table(&doc, &[]);

        let props = table.get(&k).expect("k in table");
        assert_eq!(
            props.break_inside,
            Some(crate::draw_primitives::BreakInside::Avoid)
        );
    }

    #[test]
    fn parley_layout_line_heights_matches_lines_count_and_sum() {
        // Render a fixed paragraph at a fixed width through Blitz, recover
        // the parley layout via the inline-root NodeId, and inspect the
        // helper's output against parley::Line::metrics directly.
        let html = r#"<!doctype html><html><body><p style="width: 80px; font-size: 16px;">alpha alpha alpha alpha alpha alpha alpha alpha alpha alpha alpha alpha</p></body></html>"#;
        let mut doc = parse(html, 200.0, &[]);
        resolve(&mut doc);

        fn find_p(doc: &HtmlDocument, node_id: usize) -> Option<usize> {
            let n = doc.get_node(crate::blitz_adapter::bid(node_id))?;
            if let Some(elem) = n.element_data()
                && (&elem.name.local) == "p"
            {
                return Some(node_id);
            }
            for &c in &n.children {
                if let Some(found) = find_p(doc, crate::blitz_adapter::uid(c)) {
                    return Some(found);
                }
            }
            None
        }
        let p_id =
            find_p(&doc, crate::blitz_adapter::uid(doc.root_element().id)).expect("<p> must exist");
        let parley_layout = &doc
            .get_node(crate::blitz_adapter::bid(p_id))
            .unwrap()
            .element_data()
            .unwrap()
            .inline_layout_data
            .as_ref()
            .unwrap()
            .layout;
        let heights = parley_line_heights(parley_layout);
        assert_eq!(heights.len(), parley_layout.lines().count());
        let sum: f32 = heights.iter().sum();
        let total_height = parley_layout
            .lines()
            .last()
            .map(|l| {
                let m = l.metrics();
                m.block_max_coord
            })
            .unwrap_or(0.0);
        // Cross-validation between two formulas that should agree by
        // parley's design: cumulative `line_height` strides versus the
        // last line's `baseline + descent + leading`. Tolerance is
        // intentionally permissive because parley splits leading
        // between `leading_above` / `leading_below` differently across
        // platforms (macOS observed 1.0px drift for a 5-line layout)
        // and we only need to catch shape bugs (e.g. helper returning
        // `ascent` instead of `line_height`, which would diverge by
        // ~14px per line) — not fight font-metrics noise.
        let multi_line_drift_budget = (heights.len() as f32).max(1.0);
        assert!(
            (sum - total_height).abs() < multi_line_drift_budget,
            "sum of per-line heights {sum} should approximate total layout height {total_height} \
             (within ±{multi_line_drift_budget} for {} lines)",
            heights.len(),
        );
        assert!(heights.iter().all(|h| *h > 0.0));
    }
}

#[cfg(test)]
mod transform_tests {
    use super::*;
    use crate::draw_primitives::matrix_test_util::approx;
    use crate::draw_primitives::{Affine2D, Point2};
    use crate::units::F32Units;

    /// Parse a minimal HTML snippet and return the computed transform of
    /// the first `<div>` it contains, via `compute_transform()`.
    fn compute_for_div(html: &str, box_w: f32, box_h: f32) -> Option<(Affine2D, Point2)> {
        let doc = parse_and_layout(html, 400.0_f32.as_px(), 2000.0_f32.as_px(), &[], true);
        let div_id = find_element_by_tag(&doc, "div")?;
        let node = doc.get_node(crate::blitz_adapter::bid(div_id))?;
        let styles = node.primary_styles()?;
        compute_transform(&styles, box_w, box_h)
    }

    #[test]
    fn no_transform_returns_none() {
        let html = r#"<!DOCTYPE html><html><body><div>hi</div></body></html>"#;
        assert!(compute_for_div(html, 100.0, 100.0).is_none());
    }

    #[test]
    fn translate_px_returns_translation_matrix() {
        let html = r#"<!DOCTYPE html><html><body>
            <div style="transform: translate(10px, 20px)">hi</div>
        </body></html>"#;
        let (m, _) = compute_for_div(html, 100.0, 100.0).expect("should have transform");
        let me = m.e.to_f32();
        let mf = m.f.to_f32();
        // Absolute-length translate folds CSS px -> PDF pt (x0.75):
        // 10px -> 7.5pt, 20px -> 15pt (fulgur-9vw5).
        assert!(approx(me, 7.5));
        assert!(approx(mf, 15.0));
        assert!(approx(m.a, 1.0));
        assert!(approx(m.d, 1.0));
    }

    #[test]
    fn translate_x_only_sets_e_leaves_f_zero() {
        let html = r#"<!DOCTYPE html><html><body>
            <div style="transform: translateX(10px)">hi</div>
        </body></html>"#;
        let (m, _) = compute_for_div(html, 100.0, 100.0).expect("should have transform");
        let me = m.e.to_f32();
        let mf = m.f.to_f32();
        assert!(approx(me, 7.5), "translateX e should be 7.5, got {me}");
        assert!(approx(mf, 0.0), "translateX f should be 0, got {mf}");
    }

    #[test]
    fn translate_y_only_sets_f_leaves_e_zero() {
        let html = r#"<!DOCTYPE html><html><body>
            <div style="transform: translateY(20px)">hi</div>
        </body></html>"#;
        let (m, _) = compute_for_div(html, 100.0, 100.0).expect("should have transform");
        let me = m.e.to_f32();
        let mf = m.f.to_f32();
        assert!(approx(me, 0.0), "translateY e should be 0, got {me}");
        assert!(approx(mf, 15.0), "translateY f should be 15, got {mf}");
    }

    #[test]
    fn translate_percent_resolves_against_border_box() {
        let html = r#"<!DOCTYPE html><html><body>
            <div style="transform: translate(50%, 25%)">hi</div>
        </body></html>"#;
        let (m, _) = compute_for_div(html, 200.0, 80.0).expect("should have transform");
        let me = m.e.to_f32();
        let mf = m.f.to_f32();
        assert!(approx(me, 100.0), "expected 100 (50% of 200), got {me}");
        assert!(approx(mf, 20.0), "expected 20 (25% of 80), got {mf}");
    }

    #[test]
    fn matrix_is_preserved_verbatim() {
        let html = r#"<!DOCTYPE html><html><body>
            <div style="transform: matrix(1, 2, 3, 4, 5, 6)">hi</div>
        </body></html>"#;
        let (m, _) = compute_for_div(html, 100.0, 100.0).expect("should have transform");
        assert!(approx(m.a, 1.0));
        assert!(approx(m.b, 2.0));
        assert!(approx(m.c, 3.0));
        assert!(approx(m.d, 4.0));
        let me = m.e.to_f32();
        let mf = m.f.to_f32();
        // matrix()'s tx,ty are always absolute CSS px, so they fold to pt
        // (x0.75): 5px -> 3.75pt, 6px -> 4.5pt (fulgur-9vw5).
        assert!(approx(me, 3.75));
        assert!(approx(mf, 4.5));
    }

    #[test]
    fn origin_default_is_center() {
        let html = r#"<!DOCTYPE html><html><body>
            <div style="transform: rotate(45deg)">hi</div>
        </body></html>"#;
        let (_, origin) = compute_for_div(html, 100.0, 60.0).expect("should have transform");
        let ox = origin.x.to_f32();
        let oy = origin.y.to_f32();
        assert!(
            approx(ox, 50.0),
            "default origin x should be 50% of 100, got {ox}"
        );
        assert!(
            approx(oy, 30.0),
            "default origin y should be 50% of 60, got {oy}"
        );
    }

    #[test]
    fn identity_transform_returns_none() {
        let html = r#"<!DOCTYPE html><html><body>
            <div style="transform: translate(0, 0)">hi</div>
        </body></html>"#;
        assert!(compute_for_div(html, 100.0, 100.0).is_none());
    }

    #[test]
    fn three_d_op_folds_to_identity_and_is_suppressed() {
        let html = r#"<!DOCTYPE html><html><body>
            <div style="transform: translate3d(0, 0, 50px)">hi</div>
        </body></html>"#;
        assert!(compute_for_div(html, 100.0, 100.0).is_none());
    }

    #[test]
    fn rotate_z_is_treated_as_2d_rotation() {
        // CSS spec: rotateZ(angle) is equivalent to rotate(angle).
        // Both must produce the same 2D rotation matrix, not fall back
        // to identity through the 3D arm.
        let html = r#"<!DOCTYPE html><html><body>
            <div style="transform: rotateZ(90deg); transform-origin: 0 0">hi</div>
        </body></html>"#;
        let (m, _) = compute_for_div(html, 100.0, 100.0).expect("rotateZ should produce a wrapper");
        // 90° rotation: (1, 0) → (0, 1).
        let x = m.a * 1.0 + m.c * 0.0 + m.e.to_f32();
        let y = m.b * 1.0 + m.d * 0.0 + m.f.to_f32();
        assert!(approx(x, 0.0), "x expected 0.0, got {x}");
        assert!(approx(y, 1.0), "y expected 1.0, got {y}");
    }
}

#[cfg(test)]
mod marker_rewrite_tests {
    use super::*;

    /// Locate the first element with the given local tag name in
    /// document order. Mirrors `tests::find_element_by_local_name` —
    /// duplicated here because each `#[cfg(test)] mod` is a separate
    /// scope and the helper isn't worth promoting to the crate API.
    fn find_first_element(doc: &HtmlDocument, name: &str) -> Option<usize> {
        fn walk(doc: &blitz_dom::BaseDocument, id: usize, name: &str) -> Option<usize> {
            let node = doc.get_node(crate::blitz_adapter::bid(id))?;
            if let Some(ed) = node.element_data() {
                if (&ed.name.local) == name {
                    return Some(id);
                }
            }
            for &c in &node.children {
                if let Some(v) = walk(doc, crate::blitz_adapter::uid(c), name) {
                    return Some(v);
                }
            }
            None
        }
        use std::ops::Deref;
        walk(
            doc.deref(),
            crate::blitz_adapter::uid(doc.root_element().id),
            name,
        )
    }

    #[test]
    fn test_rewrite_marker_content_url_simple() {
        let css = r#"li::marker { content: url("star.png"); }"#;
        let result = rewrite_marker_content_url(css);
        assert!(result.contains("::marker"), "original rule preserved");
        assert!(result.contains("list-style-image"), "new rule appended");
        assert!(result.contains("star.png"), "URL preserved");
    }

    #[test]
    fn test_rewrite_marker_content_url_compound_selector() {
        let css = r#".list li.custom::marker { content: url("check.svg"); }"#;
        let result = rewrite_marker_content_url(css);
        assert!(result.contains(".list li.custom") && result.contains("list-style-image"));
    }

    #[test]
    fn test_rewrite_marker_content_url_no_marker_passthrough() {
        let css = "p { color: red; }";
        let result = rewrite_marker_content_url(css);
        assert_eq!(result, css);
    }

    #[test]
    fn test_rewrite_marker_content_url_non_url_content_ignored() {
        let css = r#"li::marker { content: "→ "; }"#;
        let result = rewrite_marker_content_url(css);
        assert!(!result.contains("list-style-image"));
    }

    #[test]
    fn test_rewrite_marker_content_url_at_media() {
        let css = r#"@media print { li::marker { content: url("print-bullet.png"); } }"#;
        let result = rewrite_marker_content_url(css);

        // The original @media block must remain intact.
        assert!(
            result.starts_with(css),
            "original CSS must be preserved at the start, got:\n{result}"
        );

        // The generated list-style-image rule must appear AFTER the
        // original @media block, wrapped in its own @media print { }.
        let suffix = &result[css.len()..];
        assert!(
            suffix.contains("@media print"),
            "generated rule must be wrapped in @media print, suffix:\n{suffix}"
        );
        assert!(
            suffix.contains("li{list-style-image:url("),
            "generated rule must contain li{{list-style-image:...}}, suffix:\n{suffix}"
        );

        // There must be exactly two @media print occurrences — the original
        // and the generated one — proving there is no double-wrapping.
        let count = result.matches("@media print").count();
        assert_eq!(
            count, 2,
            "expected exactly 2 @media print occurrences (original + generated), got {count}\nresult:\n{result}"
        );
    }

    #[test]
    fn test_rewrite_marker_content_url_preserves_other_rules() {
        let css =
            "h1 { font-size: 2em; }\nli::marker { content: url(\"icon.png\"); }\np { margin: 0; }";
        let result = rewrite_marker_content_url(css);
        assert!(result.contains("h1 { font-size: 2em; }"));
        assert!(result.contains("p { margin: 0; }"));
        assert!(result.contains("list-style-image"));
    }

    #[test]
    fn test_rewrite_marker_content_url_with_charset() {
        let css = r#"@charset "UTF-8"; li::marker { content: url("star.png"); }"#;
        let result = rewrite_marker_content_url(css);
        assert!(
            result.contains("list-style-image"),
            "should work with @charset prefix, got: {result}"
        );
        assert!(
            result.contains(r#"@charset "UTF-8";"#),
            "charset rule preserved"
        );
    }

    #[test]
    fn test_rewrite_marker_content_url_with_import() {
        let css = r#"@import url("base.css"); li::marker { content: url("icon.png"); }"#;
        let result = rewrite_marker_content_url(css);
        assert!(
            result.contains("list-style-image"),
            "should work with @import prefix, got: {result}"
        );
    }

    #[test]
    fn test_rewrite_marker_content_url_in_html_rewrites_style() {
        let html = r#"<html><head><style>
li::marker { content: url("star.png"); }
</style></head><body><ul><li>x</li></ul></body></html>"#;
        let result = rewrite_marker_content_url_in_html(html);
        assert!(
            result.contains("list-style-image"),
            "should rewrite inside <style>, got: {result}"
        );
    }

    #[test]
    fn test_rewrite_marker_content_url_in_html_no_style_passthrough() {
        let html = "<html><body><p>Hello</p></body></html>";
        let result = rewrite_marker_content_url_in_html(html);
        assert_eq!(result, html);
    }

    #[test]
    fn test_rewrite_marker_content_url_in_html_multiple_style_blocks() {
        let html = r#"<html><head>
<style>p { color: red; }</style>
<style>li::marker { content: url("a.png"); }</style>
</head><body><ul><li>x</li></ul></body></html>"#;
        let result = rewrite_marker_content_url_in_html(html);
        assert!(
            result.contains("list-style-image"),
            "second style block rewritten"
        );
        assert!(
            result.contains("p { color: red; }"),
            "first style block preserved"
        );
    }

    #[test]
    fn test_extract_content_url_quoted_parens() {
        let url = extract_content_url(r#"content: url("image(1).png")"#);
        assert_eq!(
            url.as_deref(),
            Some("\"image(1).png\""),
            "should handle parentheses inside quoted URL"
        );
    }

    #[test]
    fn test_rewrite_marker_content_url_bare_marker_selector() {
        // A bare `::marker` selector (no element) should not produce an
        // empty-selector rule like `{list-style-image:...}`.
        let css = r#"::marker { content: url("star.png"); }"#;
        let result = rewrite_marker_content_url(css);
        assert!(
            !result.contains("\n{"),
            "bare ::marker should not produce empty-selector rule, got: {result}"
        );
    }

    #[test]
    fn test_rewrite_marker_content_url_in_html_uppercase_style_with_attrs() {
        let html = r#"<html><head><STYLE type="text/css">
li::marker { content: url("star.png"); }
</STYLE></head><body></body></html>"#;
        let result = rewrite_marker_content_url_in_html(html);
        assert!(
            result.contains("list-style-image"),
            "should handle uppercase STYLE with attributes, got: {result}"
        );
    }

    // ─── BookmarkPass ──────────────────────────────────────────────

    fn run_bookmark_pass(html: &str, mappings: Vec<BookmarkMapping>) -> Vec<(usize, BookmarkInfo)> {
        let mut doc = parse(html, 400.0, &[]);
        let pass = BookmarkPass::new(mappings);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        pass.into_results()
    }

    #[test]
    fn bookmark_pass_matches_class_selector() {
        let html = r#"<html><body><div class="ch" data-title="Intro">X</div></body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![BookmarkMapping {
                selector: ParsedSelector::Class("ch".into()),
                level: Some(BookmarkLevel::Integer(1)),
                label: Some(vec![ContentItem::Attr("data-title".into())]),
            }],
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].1.level, 1);
        assert_eq!(results[0].1.label, "Intro");
    }

    #[test]
    fn bookmark_pass_resolves_content_text() {
        let html = r#"<html><body><h2>Hello World</h2></body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![BookmarkMapping {
                selector: ParsedSelector::Tag("h2".into()),
                level: Some(BookmarkLevel::Integer(2)),
                label: Some(vec![ContentItem::ContentText]),
            }],
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].1.level, 2);
        assert_eq!(results[0].1.label, "Hello World");
    }

    #[test]
    fn bookmark_pass_resolves_literal_and_mixed() {
        let html = r#"<html><body>
            <section class="ch" data-num="1"><h2>Intro</h2></section>
        </body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![BookmarkMapping {
                selector: ParsedSelector::Class("ch".into()),
                level: Some(BookmarkLevel::Integer(1)),
                label: Some(vec![
                    ContentItem::String("Ch. ".into()),
                    ContentItem::Attr("data-num".into()),
                    ContentItem::String(": ".into()),
                    ContentItem::ContentText,
                ]),
            }],
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].1.level, 1);
        assert_eq!(results[0].1.label, "Ch. 1: Intro");
    }

    #[test]
    fn bookmark_pass_unset_counter_resolves_to_zero() {
        use crate::gcpm::CounterStyle;

        let html = r#"<html><body><h1>Title</h1></body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![BookmarkMapping {
                selector: ParsedSelector::Tag("h1".into()),
                level: Some(BookmarkLevel::Integer(1)),
                label: Some(vec![
                    ContentItem::Counter {
                        name: "chapter".into(),
                        style: CounterStyle::Decimal,
                    },
                    ContentItem::String(": ".into()),
                    ContentItem::ContentText,
                ]),
            }],
        );
        assert_eq!(results.len(), 1);
        // CSS spec: undefined counter resolves to 0.
        // BookmarkPass::new (no snapshots) ⇒ counter() falls back to 0.
        assert_eq!(results[0].1.label, "0: Title");
    }

    #[test]
    fn bookmark_pass_resolves_counter_with_snapshot() {
        use crate::gcpm::CounterStyle;
        use std::collections::BTreeMap;

        let html = r#"<html><body><h1>Title</h1></body></html>"#;
        let mappings = vec![BookmarkMapping {
            selector: ParsedSelector::Tag("h1".into()),
            level: Some(BookmarkLevel::Integer(1)),
            label: Some(vec![
                ContentItem::Counter {
                    name: "chapter".into(),
                    style: CounterStyle::Decimal,
                },
                ContentItem::String(". ".into()),
                ContentItem::ContentText,
            ]),
        }];
        let mut doc = parse(html, 400.0, &[]);
        let h1 = find_first_element(&doc, "h1").expect("h1 in fixture");

        let mut counter_snap = BTreeMap::new();
        let mut h1_state = BTreeMap::new();
        h1_state.insert("chapter".to_string(), vec![1]);
        counter_snap.insert(h1, h1_state);

        let pass = BookmarkPass::new_with_snapshots(mappings, counter_snap, BTreeMap::new());
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let results = pass.into_results();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].1.label, "1. Title");
    }

    #[test]
    fn bookmark_pass_resolves_string_ref_with_snapshot() {
        use crate::gcpm::StringPolicy;
        use std::collections::BTreeMap;

        let html = r#"<html><body><h1>Body Heading</h1></body></html>"#;
        let mappings = vec![BookmarkMapping {
            selector: ParsedSelector::Tag("h1".into()),
            level: Some(BookmarkLevel::Integer(1)),
            label: Some(vec![ContentItem::StringRef {
                name: "section".into(),
                policy: StringPolicy::First,
            }]),
        }];
        let mut doc = parse(html, 400.0, &[]);
        let h1 = find_first_element(&doc, "h1").expect("h1 in fixture");

        let mut string_snap = BTreeMap::new();
        let mut h1_state = BTreeMap::new();
        h1_state.insert("section".to_string(), "Intro".to_string());
        string_snap.insert(h1, h1_state);

        let pass = BookmarkPass::new_with_snapshots(mappings, BTreeMap::new(), string_snap);
        let ctx = PassContext { font_data: &[] };
        pass.apply(&mut doc, &ctx);
        let results = pass.into_results();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].1.label, "Intro");
    }

    #[test]
    fn bookmark_pass_none_suppresses_entry() {
        let html = r#"<html><body><h1>Title</h1></body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![
                BookmarkMapping {
                    selector: ParsedSelector::Tag("h1".into()),
                    level: Some(BookmarkLevel::Integer(1)),
                    label: Some(vec![ContentItem::ContentText]),
                },
                BookmarkMapping {
                    selector: ParsedSelector::Tag("h1".into()),
                    level: Some(BookmarkLevel::None_),
                    label: None,
                },
            ],
        );
        assert!(
            results.is_empty(),
            "bookmark-level: none must suppress the entry, got: {results:?}"
        );
    }

    #[test]
    fn bookmark_pass_fallback_label_when_level_only() {
        let html = r#"<html><body><div class="aside">Note text</div></body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![BookmarkMapping {
                selector: ParsedSelector::Class("aside".into()),
                level: Some(BookmarkLevel::Integer(2)),
                label: None,
            }],
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].1.level, 2);
        assert_eq!(results[0].1.label, "Note text");
    }

    #[test]
    fn bookmark_pass_cascade_last_wins() {
        let html = r#"<html><body><h1>Heading</h1></body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![
                BookmarkMapping {
                    selector: ParsedSelector::Tag("h1".into()),
                    level: Some(BookmarkLevel::Integer(1)),
                    label: Some(vec![ContentItem::String("A".into())]),
                },
                BookmarkMapping {
                    selector: ParsedSelector::Tag("h1".into()),
                    level: Some(BookmarkLevel::Integer(2)),
                    label: Some(vec![ContentItem::String("B".into())]),
                },
            ],
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].1.level, 2);
        assert_eq!(results[0].1.label, "B");
    }

    #[test]
    fn bookmark_pass_level_specificity_beats_later_lower_specificity_mapping() {
        // Id mapping (higher specificity) sets `level` only and comes
        // FIRST. Tag mapping (lower specificity) comes SECOND and tries to
        // override `level` while also setting `label` (a field the Id
        // mapping left untouched).
        //
        // Under the OLD code (pure forward field overlay, ignoring
        // specificity), the later Tag mapping would win the `level` field
        // since it iterates last — wrong. The new code must let the
        // higher-specificity Id mapping's `level` survive, while still
        // picking up the Tag mapping's `label` (fields cascade
        // independently).
        let html = r#"<html><body><h1 id="hdr">Heading</h1></body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![
                BookmarkMapping {
                    selector: ParsedSelector::Id("hdr".into()),
                    level: Some(BookmarkLevel::Integer(1)),
                    label: None,
                },
                BookmarkMapping {
                    selector: ParsedSelector::Tag("h1".into()),
                    level: Some(BookmarkLevel::Integer(5)),
                    label: Some(vec![ContentItem::String("Overridden".into())]),
                },
            ],
        );
        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].1.level, 1,
            "higher-specificity Id mapping's level must survive the later, \
             lower-specificity Tag mapping's attempt to override it"
        );
        assert_eq!(
            results[0].1.label, "Overridden",
            "label must still cascade from the Tag mapping — level and \
             label cascade independently per field"
        );
    }

    #[test]
    fn bookmark_pass_label_specificity_beats_later_lower_specificity_mapping() {
        // Mirror image of the level test above, but for `label`: Id mapping
        // (higher specificity) sets BOTH `level` and `label` and comes
        // FIRST. Tag mapping (lower specificity) comes SECOND and tries to
        // override `label` only (leaving `level` untouched).
        //
        // Under the OLD code (pure forward field overlay), the later Tag
        // mapping would win the `label` field — wrong. This also proves
        // `label` cascades BY specificity, not merely independently of
        // `level`: every other test in this suite leaves
        // `label_specificity` at `None` when the winning label is set, so
        // none of them exercise the reject branch of the label guard.
        let html = r#"<html><body><h1 id="hdr">Heading</h1></body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![
                BookmarkMapping {
                    selector: ParsedSelector::Id("hdr".into()),
                    level: Some(BookmarkLevel::Integer(1)),
                    label: Some(vec![ContentItem::String("FromId".into())]),
                },
                BookmarkMapping {
                    selector: ParsedSelector::Tag("h1".into()),
                    level: None,
                    label: Some(vec![ContentItem::String("FromTag".into())]),
                },
            ],
        );
        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].1.level, 1,
            "label-only Tag mapping must not disturb level"
        );
        assert_eq!(
            results[0].1.label, "FromId",
            "higher-specificity Id mapping's label must survive the later, \
             lower-specificity Tag mapping's attempt to override it"
        );
    }

    #[test]
    fn bookmark_pass_level_specificity_wins_regardless_of_mapping_order() {
        // Mirror image of the test above: the lower-specificity Tag
        // mapping now comes FIRST and the higher-specificity Id mapping
        // comes SECOND. Both the old and new code happen to agree here
        // (forward "last wins" already matches "higher specificity wins"
        // when the higher-specificity mapping is later) — this test
        // guards against a specificity implementation that is secretly
        // just order-dependent.
        let html = r#"<html><body><h1 id="hdr">Heading</h1></body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![
                BookmarkMapping {
                    selector: ParsedSelector::Tag("h1".into()),
                    level: Some(BookmarkLevel::Integer(5)),
                    label: None,
                },
                BookmarkMapping {
                    selector: ParsedSelector::Id("hdr".into()),
                    level: Some(BookmarkLevel::Integer(1)),
                    label: None,
                },
            ],
        );
        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].1.level, 1,
            "higher-specificity Id mapping must win regardless of Vec order"
        );
    }

    #[test]
    fn bookmark_pass_level_specificity_survives_later_lower_specificity_none() {
        // `bookmark-level: none` is just another value competing in the
        // same per-property `level` cascade — it is not a special
        // out-of-band kill switch. A higher-specificity Id mapping sets a
        // numeric level and comes FIRST; a lower-specificity Tag mapping
        // sets `None_` and comes SECOND.
        //
        // Under the OLD code (pure forward field overlay, ignoring
        // specificity), the later `None_` would unconditionally suppress
        // the entry — wrong. The new code must let the higher-specificity
        // numeric level survive, so the entry is emitted with level=3.
        let html = r#"<html><body><h1 id="hdr">Heading</h1></body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![
                BookmarkMapping {
                    selector: ParsedSelector::Id("hdr".into()),
                    level: Some(BookmarkLevel::Integer(3)),
                    label: None,
                },
                BookmarkMapping {
                    selector: ParsedSelector::Tag("h1".into()),
                    level: Some(BookmarkLevel::None_),
                    label: None,
                },
            ],
        );
        assert_eq!(
            results.len(),
            1,
            "the lower-specificity Tag mapping's `none` must not suppress \
             the entry set by the higher-specificity Id mapping"
        );
        assert_eq!(results[0].1.level, 3);
        assert_eq!(results[0].1.label, "Heading");
    }

    #[test]
    fn bookmark_pass_label_specificity_wins_regardless_of_mapping_order() {
        // Mirror image of `bookmark_pass_level_specificity_wins_regardless_of_mapping_order`,
        // but for `label`: the lower-specificity Tag mapping (which also
        // sets `level`, so an entry is actually emitted) comes FIRST, and
        // a STRICTLY higher-specificity Id mapping overwrites `label`
        // SECOND. `level`'s and `label`'s guards in `resolve_node` are
        // structurally identical — this closes the coverage gap for
        // `label` symmetric to the existing `level` test, guarding
        // against a specificity implementation that is secretly just
        // order-dependent for one field but not the other.
        let html = r#"<html><body><h1 id="hdr">Heading</h1></body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![
                BookmarkMapping {
                    selector: ParsedSelector::Tag("h1".into()),
                    level: Some(BookmarkLevel::Integer(1)),
                    label: Some(vec![ContentItem::String("FromTag".into())]),
                },
                BookmarkMapping {
                    selector: ParsedSelector::Id("hdr".into()),
                    level: None,
                    label: Some(vec![ContentItem::String("FromId".into())]),
                },
            ],
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].1.level, 1, "level-only Tag mapping must win");
        assert_eq!(
            results[0].1.label, "FromId",
            "strictly higher-specificity Id mapping must win the label \
             field regardless of Vec order"
        );
    }

    #[test]
    fn bookmark_pass_no_mappings_is_noop() {
        let html = r#"<html><body><h1>Title</h1></body></html>"#;
        let results = run_bookmark_pass(html, vec![]);
        assert!(results.is_empty());
    }

    #[test]
    fn bookmark_pass_skips_non_visual_tags() {
        // <style> content must not leak into the bookmark label even when
        // a broad `*` or matching tag selector hits it.
        let html = r#"<html><head><style>h1 { color: red; }</style></head>
            <body><h1>Heading</h1></body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![BookmarkMapping {
                selector: ParsedSelector::Tag("style".into()),
                level: Some(BookmarkLevel::Integer(1)),
                label: Some(vec![ContentItem::ContentText]),
            }],
        );
        assert!(
            results.is_empty(),
            "<style> is a non-visual tag and must be skipped"
        );
    }

    #[test]
    fn bookmark_pass_label_only_without_level_is_skipped() {
        // A mapping with only `bookmark-label` and no level is inert —
        // GCPM requires a level to emit an outline entry.
        let html = r#"<html><body><h1>Title</h1></body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![BookmarkMapping {
                selector: ParsedSelector::Tag("h1".into()),
                level: None,
                label: Some(vec![ContentItem::ContentText]),
            }],
        );
        assert!(results.is_empty());
    }

    #[test]
    fn bookmark_pass_skips_entry_when_resolved_label_is_empty() {
        // Regression guard: the previous hardcoded h1-h6 path in
        // `convert.rs::maybe_wrap_heading` bailed out when the extracted
        // text was empty, so `<h1></h1>` produced no outline entry. The
        // CSS-driven path must preserve that behaviour — emitting an
        // outline node with an empty title is observable but silent.

        // Case 1: `<h1></h1>` with the UA-style `bookmark-label: content()`
        // resolves to "" and must not emit an entry.
        let html = r#"<html><body><h1></h1></body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![BookmarkMapping {
                selector: ParsedSelector::Tag("h1".into()),
                level: Some(BookmarkLevel::Integer(1)),
                label: Some(vec![ContentItem::ContentText]),
            }],
        );
        assert!(
            results.is_empty(),
            "empty content() must skip the outline entry, got: {results:?}"
        );

        // Case 2: level-only rule on an empty element — label falls back
        // to `extract_text_content`, which is also "", so the entry must
        // still be skipped.
        let html = r#"<html><body><div class="ch"></div></body></html>"#;
        let results = run_bookmark_pass(
            html,
            vec![BookmarkMapping {
                selector: ParsedSelector::Class("ch".into()),
                level: Some(BookmarkLevel::Integer(1)),
                label: None,
            }],
        );
        assert!(
            results.is_empty(),
            "empty text-content fallback must skip the outline entry, got: {results:?}"
        );
    }
}

#[cfg(test)]
mod marker_helper_tests {
    use super::*;

    #[test]
    fn marker_to_string_char_returns_single_char_string() {
        let m = Marker::Char('•');
        assert_eq!(marker_to_string(&m), "•");
    }

    #[test]
    fn marker_to_string_string_returns_owned_clone() {
        let m = Marker::String("1.".to_string());
        assert_eq!(marker_to_string(&m), "1.");
    }

    #[test]
    fn marker_skrifa_text_char_appends_trailing_space() {
        let m = Marker::Char('•');
        assert_eq!(marker_skrifa_text(&m), "• ");
    }

    #[test]
    fn marker_skrifa_text_string_keeps_as_is_no_trailing_space() {
        // Marker::String は既に "1. " のように trailing space を含むケースを想定するため、
        // helper では追加のスペースを付けない（list_marker.rs:336-339 と同等）。
        let m = Marker::String("1.".to_string());
        assert_eq!(marker_skrifa_text(&m), "1.");
    }
}

#[cfg(test)]
mod list_position_helper_tests {
    use super::*;

    #[test]
    fn list_position_outside_layout_returns_none_for_inside() {
        // ListItemLayoutPosition::Outside の生成は parley::Layout<TextBrush> を Box で持つため
        // ユニットテストで構築するのが煩雑（parley::Layout は private な builder 経由）。
        // ここでは "Inside の場合 None を返す" 性質だけ確認し、Outside の挙動は VRT に任せる。
        assert!(list_position_outside_layout(&ListItemLayoutPosition::Inside).is_none());
    }

    #[test]
    fn is_list_position_inside_returns_true_for_inside() {
        assert!(is_list_position_inside(&ListItemLayoutPosition::Inside));
    }
}

#[cfg(test)]
mod extract_html_title_tests {
    use super::*;

    fn parse(html: &str, width: f32, _resources: &[()]) -> HtmlDocument {
        crate::blitz_adapter::parse(html, width, &[])
    }

    #[test]
    fn extract_html_lang_reads_the_root_lang() {
        let doc = parse(r#"<html lang=" ja "><body></body></html>"#, 600.0, &[]);
        assert_eq!(super::extract_html_lang(&doc), Some("ja".to_string()));
        let doc = parse(r#"<html lang=""><body></body></html>"#, 600.0, &[]);
        assert_eq!(super::extract_html_lang(&doc), None);
        let doc = parse("<p>no lang</p>", 600.0, &[]);
        assert_eq!(super::extract_html_lang(&doc), None);
    }

    #[test]
    fn extract_html_title_finds_title_element() {
        let doc = parse(
            r#"<html><head><title>My Document</title></head><body></body></html>"#,
            600.0,
            &[],
        );
        assert_eq!(
            super::extract_html_title(&doc),
            Some("My Document".to_string())
        );
    }

    #[test]
    fn extract_html_title_returns_none_when_absent() {
        let doc = parse(
            r#"<html><head></head><body><p>No title here</p></body></html>"#,
            600.0,
            &[],
        );
        assert_eq!(super::extract_html_title(&doc), None);
    }

    #[test]
    fn extract_html_title_trims_whitespace() {
        let doc = parse(
            r#"<html><head><title>  Padded Title  </title></head><body></body></html>"#,
            600.0,
            &[],
        );
        assert_eq!(
            super::extract_html_title(&doc),
            Some("Padded Title".to_string())
        );
    }

    #[test]
    fn extract_html_title_returns_none_for_empty_title() {
        let doc = parse(
            r#"<html><head><title>   </title></head><body></body></html>"#,
            600.0,
            &[],
        );
        assert_eq!(super::extract_html_title(&doc), None);
    }

    #[test]
    fn extract_html_title_ignores_svg_title() {
        let doc = parse(
            r#"<html><head></head><body><svg><title>SVG Title</title></svg></body></html>"#,
            600.0,
            &[],
        );
        assert_eq!(super::extract_html_title(&doc), None);
    }
}

#[cfg(test)]
mod packed_id_tests {
    use super::{IdTable, TABLE_ID_BASE, narrow_id, pack_id, unpack_id, widen_id};

    #[test]
    fn packed_ids_round_trip_and_refuse_what_does_not_fit() {
        for raw in [1 << 32, 1 << 32 | 7, 255 << 32 | ((1 << 22) - 1)] {
            let packed = pack_id(raw).expect("fits");
            assert_eq!(unpack_id(packed), raw);
            assert!(packed < 1 << 30, "clear of the synthetic ids");
        }
        assert_eq!(pack_id(1 << 32 | 1 << 22), None);
        assert_eq!(pack_id(256 << 32), None);
    }

    #[test]
    fn ids_that_do_not_pack_round_trip_through_the_table() {
        // A slot reused 128 times has version 257.
        for raw in [257 << 32 | 3, 1 << 32 | 1 << 22, u64::MAX >> 1, 1 << 32 | 9] {
            let id = narrow_id(raw);
            assert_eq!(widen_id(id), raw);
            assert_eq!(narrow_id(raw), id, "the same number every time");
            assert!(id < super::TABLE_ID_END);
        }
        let mut table = IdTable::default();
        assert_eq!(table.number(5 << 40), TABLE_ID_BASE);
        assert_eq!(table.number(6 << 40), TABLE_ID_BASE + 1);
        assert_eq!(table.number(5 << 40), TABLE_ID_BASE);
        assert_eq!(table.raw(TABLE_ID_BASE + 1), 6 << 40);
    }

    #[test]
    fn reused_anonymous_block_slots_outgrow_the_packed_version() {
        // Layout creates and drops a whitespace-only anonymous block for each
        // `<div>` here, reusing one slot, so the block holding `B` ends up
        // with a version that does not fit the packed 8 bits.
        use crate::units::F32Units;
        let html = format!(
            "<html><body>A<div></div>{}B</body></html>",
            " <div></div>".repeat(128)
        );
        let doc = super::parse_and_layout(&html, 400.0_f32.as_px(), 2000.0_f32.as_px(), &[], true);
        let mut stack = vec![doc.root_element().id];
        let mut unpackable = 0;
        while let Some(id) = stack.pop() {
            let raw = id.as_u64();
            unpackable += usize::from(pack_id(raw).is_none());
            assert_eq!(widen_id(narrow_id(raw)), raw);
            let node = doc.get_node(id).unwrap();
            stack.extend(node.children.iter().copied());
            stack.extend(node.layout_children.borrow().iter().flatten().copied());
        }
        assert!(
            unpackable > 0,
            "the document should reach a version past 8 bits"
        );
    }
}
