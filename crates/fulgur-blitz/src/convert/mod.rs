//! Convert a Blitz DOM (after style resolution + layout) into a `Drawables`
//! struct holding per-NodeId draw payload.
//!
//! A single DOM walk writes directly into `Drawables`'s per-NodeId maps.
//! Bookmark / string-set / counter-op / running-element side-channels are
//! read from their respective stores by the fragmenter and render pass
//! independently.

use crate::asset::AssetBundle;
use crate::blitz_adapter::{BaseDocument, Node, NodeData};
use crate::draw_primitives::{BlockStyle, Size};
use crate::drawables::{ImageMarker, ListItemMarker};
use crate::gcpm::CounterOp;
use crate::gcpm::running::RunningElementStore;
use crate::image::ImageRender;
use crate::paragraph::{
    InlineImage, LineFontMetrics, LineItem, LinkSpan, LinkTarget, ShapedGlyph, ShapedGlyphRun,
    ShapedLine, TextDecoration, TextDecorationLine, TextDecorationStyle, VerticalAlign,
};
use crate::units::{F32Units, Pt, Px};
use blitz_html::HtmlDocument;
use skrifa::MetadataProvider;
use std::collections::HashMap;
use std::ops::Deref;
use std::sync::Arc;

use crate::MAX_DOM_DEPTH;

mod block;
mod inline_root;
mod list_item;
mod list_marker;
mod positioned;
mod pseudo;
mod replaced;
// Local submodule shadows the Stylo extern crate `style` for any sibling that
// uses `use super::*;`. Such siblings must reach Stylo via `::style::...`.
// Code inside `convert/style/*.rs` is unaffected — `style::...` there resolves
// to the extern crate via Rust 2018 absolute-path rules.
mod style;
mod table;

use self::style::{absolute_to_rgba, extract_block_style, extract_opacity_visible};

// Parley places all glyphs on the first component of a ligature or
// combining sequence. Include the following glyphless components in
// logical order, including when visual traversal runs right to left.
fn cluster_source_range(
    cluster: &parley::Cluster<'_, impl parley::Brush>,
) -> std::ops::Range<usize> {
    let mut range = cluster.text_range();
    if cluster.is_ligature_start() {
        let mut next = cluster.next_logical();
        while let Some(component) = next {
            let part = component.text_range();
            if !component.is_ligature_continuation()
                || part.start != range.end
                || part.end <= range.end
            {
                break;
            }
            range.end = part.end;
            next = component.next_logical();
        }
    }
    range
}

/// Convert a Taffy `Layout` (CSS px) to PDF pt as `(x, y, width, height)`.
#[inline]
fn layout_in_pt(layout: &taffy::Layout) -> (Pt, Pt, Pt, Pt) {
    (
        layout.location.x.as_px().in_pt(),
        layout.location.y.as_px().in_pt(),
        layout.size.width.as_px().in_pt(),
        layout.size.height.as_px().in_pt(),
    )
}

/// Convert a Taffy `Size<f32>` (CSS px) to PDF pt as `(width, height)`.
#[inline]
fn size_in_pt(size: taffy::Size<f32>) -> (Pt, Pt) {
    (size.width.as_px().in_pt(), size.height.as_px().in_pt())
}

/// Default CSS line-height multiplier when the actual computed value is
/// unavailable (CSS 2 §10.8.1 initial value for `line-height: normal`).
const DEFAULT_LINE_HEIGHT_RATIO: f32 = 1.2;

/// Map a stylo `text-align` keyword to the corresponding parley
/// `Alignment`. Mirrors blitz-dom's own mapping
/// (`blitz-dom-0.2.4/src/layout/inline.rs:142-152`) so split paragraph
/// fragments render with the same alignment Blitz uses for the
/// non-split path. CSS values not directly representable in
/// `parley::Alignment` (e.g. legacy `-moz-*` keywords) collapse to
/// their nearest equivalent; anything entirely unknown falls back to
/// `Alignment::Start`.
fn css_text_align_to_parley_alignment(
    text_align: ::style::values::specified::TextAlignKeyword,
) -> parley::Alignment {
    use ::style::values::specified::TextAlignKeyword;
    match text_align {
        TextAlignKeyword::Start => parley::Alignment::Start,
        TextAlignKeyword::Left => parley::Alignment::Left,
        TextAlignKeyword::Right => parley::Alignment::Right,
        TextAlignKeyword::Center => parley::Alignment::Center,
        TextAlignKeyword::Justify => parley::Alignment::Justify,
        TextAlignKeyword::End => parley::Alignment::End,
        TextAlignKeyword::MozCenter => parley::Alignment::Center,
        TextAlignKeyword::MozLeft => parley::Alignment::Left,
        TextAlignKeyword::MozRight => parley::Alignment::Right,
    }
}

/// Context for DOM-to-Drawables conversion, bundling all shared state.
pub struct ConvertContext<'a> {
    pub running_store: &'a RunningElementStore,
    pub assets: Option<&'a AssetBundle>,
    pub(crate) font_cache: FontCache<'a>,
    /// String-set entries from DOM walk, keyed by node_id for O(1) lookup.
    pub string_set_by_node: HashMap<usize, Vec<(String, String)>>,
    /// Counter operations from CounterPass, keyed by node_id for O(1) lookup.
    pub counter_ops_by_node: HashMap<usize, Vec<CounterOp>>,
    /// Resolved bookmark entries from [`crate::blitz_adapter::BookmarkPass`],
    /// keyed by node_id for O(1) lookup. `dom_to_drawables` snapshots this
    /// map before walking the DOM and uses the snapshot to populate
    /// `drawables.bookmark_anchors`; the convert path itself no longer
    /// drains entries.
    pub bookmark_by_node: HashMap<usize, crate::blitz_adapter::BookmarkInfo>,
    /// Phase A `column-*` side-table harvested by
    /// [`crate::blitz_adapter::extract_column_style_table`]. `record_multicol_rule`
    /// reads `rule` properties from here when registering multicol containers
    /// in `drawables.multicol_rules`.
    pub(crate) column_styles: crate::column_css::ColumnStyleTable,
    /// Per-multicol-container geometry recorded by the Taffy multicol hook
    /// (see [`crate::multicol_layout::run_pass`]). `record_multicol_rule`
    /// reads this to register `column-rule` paint specs without re-running
    /// layout.
    pub multicol_geometry: crate::multicol_layout::MulticolGeometryTable,
    /// fulgur-cj6u Phase 1.1: per-body-child page-fragment geometry
    /// recorded by [`crate::pagination_layout::run_pass_with_break_styles`].
    pub pagination_geometry: crate::pagination_layout::PaginationGeometryTable,
    /// Anchor (`<a href>`) resolution cache shared across the entire
    /// conversion. Lifted out of `extract_paragraph` because inline-box
    /// extraction recurses through `convert_node → extract_paragraph`, and a
    /// per-paragraph cache would hand back two distinct `Arc<LinkSpan>` for
    /// the same anchor — one for the outer inline-box rect and one for the
    /// glyphs inside the box — producing duplicate `/Link` annotations in
    /// the emitted PDF (LinkCollector dedupes by `Arc::ptr_eq`). A single
    /// long-lived cache guarantees pointer identity across the whole tree.
    pub(crate) link_cache: LinkCache,
    pub(crate) capture_inline: bool,
    /// Initial CB approximation: page area dimensions in CSS px.
    /// `position: fixed` resolves its containing block against the viewport
    /// (CSS 2.1 §10.1.5). See `positioned::resolve_cb_for_absolute`.
    pub viewport_size_px: Option<(f32, f32)>,
}

/// Parley assigns an ID to each blob. Faces of a collection share
/// the bytes even when their indices differ.
#[derive(Default)]
pub(crate) struct FontCache<'a> {
    bundled: &'a [Arc<Vec<u8>>],
    /// Copies of system fonts, including those made by earlier layouts of
    /// the same PDF. Every layout assigns new blob IDs to the same file, but
    /// the PDF writer only recognizes a font by its buffer.
    copied: Vec<Arc<Vec<u8>>>,
    resolved: HashMap<u64, Arc<Vec<u8>>>,
}

impl<'a> FontCache<'a> {
    pub(crate) fn new(bundled: &'a [Arc<Vec<u8>>]) -> Self {
        Self::with_copied(bundled, Vec::new())
    }

    /// Reuse the copies returned by [`Self::into_copied`] for another layout.
    pub(crate) fn with_copied(bundled: &'a [Arc<Vec<u8>>], copied: Vec<Arc<Vec<u8>>>) -> Self {
        Self {
            bundled,
            copied,
            resolved: HashMap::new(),
        }
    }

    pub(crate) fn into_copied(self) -> Vec<Arc<Vec<u8>>> {
        self.copied
    }

    fn resolve(&mut self, font: &parley::FontData) -> Arc<Vec<u8>> {
        let blob = &font.data;
        self.resolved
            .entry(blob.id())
            .or_insert_with(|| {
                // Fontique erases the owner type. Recover the original Vec by
                // slice identity only on the first run using this blob. System
                // fonts may be memory mapped and need one owned Vec for the
                // public ShapedGlyphRun representation.
                let bytes = blob.data();
                self.bundled
                    .iter()
                    .find(|data| std::ptr::eq(data.as_slice(), bytes))
                    .or_else(|| self.copied.iter().find(|data| data.as_slice() == bytes))
                    .cloned()
                    .unwrap_or_else(|| {
                        let copy = Arc::new(bytes.to_vec());
                        self.copied.push(copy.clone());
                        copy
                    })
            })
            .clone()
    }
}

#[cfg(test)]
mod font_tests {
    use super::FontCache;
    use parley::{FontData, fontique::Blob};
    use std::sync::Arc;

    #[test]
    fn distinct_faces_share_storage_and_unbundled_blobs_are_copied_once() {
        let originals = [Arc::new(vec![1, 2]), Arc::new(vec![3, 4])];
        let mut cache = FontCache::new(&originals);
        let shared = Blob::new(originals[1].clone());
        for index in [0, 1] {
            let face = cache.resolve(&FontData::new(shared.clone(), index));
            assert!(Arc::ptr_eq(&face, &originals[1]));
        }
        let external = Blob::from(vec![5, 6]);
        let first = cache.resolve(&FontData::new(external.clone(), 0));
        let second = cache.resolve(&FontData::new(external, 1));
        assert_eq!(first.as_slice(), &[5, 6]);
        assert!(Arc::ptr_eq(&first, &second));
        let weak = Arc::downgrade(&first);
        drop((first, second, cache));
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn a_later_layout_reuses_copies_with_equal_bytes() {
        let mut cache = FontCache::new(&[]);
        let first = cache.resolve(&FontData::new(Blob::from(vec![5, 6]), 0));
        let mut cache = FontCache::with_copied(&[], cache.into_copied());
        let second = cache.resolve(&FontData::new(Blob::from(vec![5, 6]), 0));
        let other = cache.resolve(&FontData::new(Blob::from(vec![5, 7]), 0));
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(other.as_slice(), &[5, 7]);
        assert_eq!(cache.into_copied().len(), 2);
    }
}

/// Phase 4 (fulgur-9t3z) + PR 8i: convert a resolved Blitz document into a
/// `Drawables` struct holding per-NodeId draw payload, walking the DOM
/// directly and writing entries into `drawables` as it goes.
pub fn dom_to_drawables(
    doc: &HtmlDocument,
    ctx: &mut ConvertContext<'_>,
) -> crate::drawables::Drawables {
    // Snapshot the bookmark map up-front so deletions from
    // `ctx.bookmark_by_node` later in the pipeline (none in convert today,
    // but kept for symmetry with engine-level callers) don't perturb the
    // outline projection.
    let bookmark_snapshot = ctx.bookmark_by_node.clone();
    let mut drawables = crate::drawables::Drawables::new();
    let root = doc.root_element();
    if std::env::var("FULGUR_DEBUG").is_ok() {
        debug_print_tree(doc.deref(), root.id, 0);
    }
    convert_node(doc.deref(), root.id, ctx, 0, &mut drawables);
    drawables.bookmark_anchors = extract_bookmark_anchors(doc, &bookmark_snapshot, ctx.assets);
    drawables.body_offset_pt = extract_body_offset_pt(doc);
    drawables.root_dir_rtl = extract_root_dir_rtl(doc);
    drawables.root_id = Some(root.id);
    drawables.body_id = find_body_id_in_dom(doc);
    record_semantics_pass(doc, &mut drawables, &ctx.link_cache.names);
    let inline = Arc::make_mut(&mut drawables.inline_tags);
    for (&li, &body) in &drawables.li_lbody_ids {
        if let Some(runs) = inline.runs.remove(&li) {
            inline.runs.insert(body, runs);
        }
    }
    drawables
}

/// Locate the `<body>` element id by walking the html root's children.
/// Mirrors `pagination_layout::find_body_id` but operates on the
/// `HtmlDocument` API (the latter is private to that module).
fn find_body_id_in_dom(doc: &HtmlDocument) -> Option<usize> {
    use std::ops::Deref;
    let base = doc.deref();
    let root = doc.root_element();
    let root_node = base.get_node(root.id)?;
    for &child_id in &root_node.children {
        let Some(child) = base.get_node(child_id) else {
            continue;
        };
        if let blitz_dom::NodeData::Element(elem) = &child.data
            && elem.name.local.as_ref() == "body"
        {
            return Some(child_id);
        }
    }
    None
}

/// Walk the DOM to find the first `<body>` and return its
/// `(location.x, location.y)` in pt. The fragmenter records body's own
/// fragment at `(body_x, 0)` (body-content-area relative); the html →
/// body offset that CSS margin collapsing puts onto `body.location` lives
/// here so `render_v2` can add it to per-fragment draw positions.
fn extract_body_offset_pt(doc: &HtmlDocument) -> (crate::units::Pt, crate::units::Pt) {
    use std::ops::Deref;
    let base = doc.deref();
    let root = doc.root_element();
    let Some(root_node) = base.get_node(root.id) else {
        return (crate::units::Pt::ZERO, crate::units::Pt::ZERO);
    };
    for &child_id in &root_node.children {
        let Some(child) = base.get_node(child_id) else {
            continue;
        };
        if let blitz_dom::NodeData::Element(elem) = &child.data
            && elem.name.local.as_ref() == "body"
        {
            let (x, y, _, _) = layout_in_pt(&child.final_layout);
            return (x, y);
        }
    }
    (crate::units::Pt::ZERO, crate::units::Pt::ZERO)
}

/// Return `true` when the root `<html>` element has `direction: rtl`.
/// Used by `render_v2` to determine which page is the first `:left` page
/// (CSS Paged Media §5: RTL docs start on a `:left` page, LTR on `:right`).
fn extract_root_dir_rtl(doc: &HtmlDocument) -> bool {
    use ::style::properties::longhands::direction::computed_value::T as Dir;
    let base = doc.deref();
    base.get_node(doc.root_element().id)
        .and_then(|n| n.primary_styles())
        .is_some_and(|s| matches!(s.get_inherited_box().clone_direction(), Dir::Rtl))
}

/// O(1) probe answering "did *any* per-NodeId map grow?" — sums `.len()`
/// across the same six maps `Drawables::draw_mark` / `drawn_since` track. Callers
/// that only need the boolean "produced anything?" answer (not the
/// descendant set) should compare this value before/after a recursion
/// instead of constructing two `BTreeSet<usize>`s. Convert never removes
/// entries from these maps, so the sum is monotonic and a strict
/// inequality is exactly equivalent to set-difference being non-empty.
/// (fulgur-vrkv)
pub(super) fn drawables_total_len(out: &crate::drawables::Drawables) -> usize {
    out.block_styles.len()
        + out.paragraphs.len()
        + out.images.len()
        + out.svgs.len()
        + out.tables.len()
        + out.list_items.len()
}

/// Build the bookmark anchor map. The `bookmark_by_node` map on
/// `ConvertContext` is populated upstream (`engine.rs` runs
/// `BookmarkPass` before `dom_to_drawables`); we only project it into
/// the `Drawables` shape. The `_doc` / `_assets` arguments are
/// reserved for future enrichment.
fn extract_bookmark_anchors(
    _doc: &HtmlDocument,
    bookmark_by_node: &std::collections::HashMap<usize, crate::blitz_adapter::BookmarkInfo>,
    _assets: Option<&crate::asset::AssetBundle>,
) -> std::collections::BTreeMap<usize, crate::drawables::BookmarkAnchorEntry> {
    let mut out = std::collections::BTreeMap::new();
    for (&node_id, info) in bookmark_by_node {
        out.insert(
            node_id,
            crate::drawables::BookmarkAnchorEntry {
                level: info.level,
                label: info.label.clone(),
            },
        );
    }
    out
}

fn debug_print_tree(doc: &BaseDocument, node_id: usize, depth: usize) {
    if depth >= MAX_DOM_DEPTH {
        eprintln!("{}... (max depth reached)", "  ".repeat(depth));
        return;
    }
    let Some(node) = doc.get_node(node_id) else {
        return;
    };
    let (x, y, width, height) = layout_in_pt(&node.final_layout);
    let indent = "  ".repeat(depth);
    let tag = match &node.data {
        NodeData::Element(e) => e.name.local.to_string(),
        NodeData::Text(_) => "#text".to_string(),
        NodeData::Comment => "#comment".to_string(),
        _ => "#other".to_string(),
    };
    // `Pt` has no `Display` by design (a length must not silently format as a
    // bare number), so this dev-only dump formats the typed values with `{:?}`
    // rather than `.to_f32()`. Bonus: since the branch is FULGUR_DEBUG-gated and
    // never runs under test, `{:?}` keeps the migrated diff to one format-string
    // line instead of four uncovered `.to_f32()` arg lines in the patch.
    eprintln!(
        "{indent}{tag} id={} pos=({:?},{:?}) size={:?}x{:?} inline_root={}",
        node_id,
        x,
        y,
        width,
        height,
        node.flags.is_inline_root()
    );
    for &child_id in &node.children {
        debug_print_tree(doc, child_id, depth + 1);
    }
}

/// Convert a single DOM node into Drawables entries.
///
/// Wraps `convert_node_inner` with the post-pass that records `transform` /
/// `multicol-rule` entries by snapshotting the per-NodeId map keys before
/// recursion and diffing afterwards to find every descendant the inner
/// walk added. Bookmark / string-set / counter-op / running-element
/// wrapping is handled separately:
///
/// - `bookmark_anchors` is populated from `dom_to_drawables`'s up-front
///   snapshot of `ctx.bookmark_by_node`.
/// - String-set / counter-op / running-element side-channels feed the
///   fragmenter and render pass directly via the corresponding stores
///   (see `engine.rs`).
pub(super) fn convert_node(
    doc: &BaseDocument,
    node_id: usize,
    ctx: &mut ConvertContext<'_>,
    depth: usize,
    out: &mut crate::drawables::Drawables,
) {
    if depth >= MAX_DOM_DEPTH {
        return;
    }
    // Only `record_transform` consumes `before`, and `record_transform`
    // is a no-op for any node without a CSS transform. Snapshotting
    // every drawables map for every walked node was the dominant
    // O(N²) cost in document-grade documents (each `convert_node` call
    // copying every NodeId already inserted, summing to ~N²/2 inserts
    // for N nodes). Gate the snapshot on the transform check so the
    // common case stays O(N). (fulgur-v1cm)
    let mark = node_has_transform(doc, node_id).then(|| out.draw_mark());
    convert_node_inner(doc, node_id, ctx, depth, out);
    record_multicol_rule(doc, node_id, ctx, out);
    convert_multicol_paragraph_slices(doc, node_id, ctx, out);
    if let Some(mark) = mark {
        record_transform(doc, node_id, mark, out);
    }
}

/// Cheap pre-check that mirrors `record_transform`'s own bail conditions:
/// returns true only when this node would actually need a snapshot to
/// compute its transform descendants. Computing the matrix here costs
/// the same as `record_transform` would (and is bypassed by the early
/// `return`s in nodes without a `<style transform>`), but it keeps the
/// branch-free invariant that `record_transform`'s snapshot consumer
/// only fires for nodes that produce a `TransformEntry`.
fn node_has_transform(doc: &BaseDocument, node_id: usize) -> bool {
    doc.get_node(node_id)
        .and_then(|node| {
            let styles = node.primary_styles()?;
            let (w, h) = size_in_pt(node.final_layout.size);
            crate::blitz_adapter::compute_transform(&styles, w.to_f32(), h.to_f32())
        })
        .is_some()
}

/// Walk the DOM top-down from `<body>` and populate `out.semantics`
/// with one `SemanticEntry` per element whose local name is recognised
/// by `crate::tagging::classify_element`. Runs as a standalone pass
/// after `convert_node` so the classification covers elements (e.g.
/// `<thead>`, `<tbody>`) that the per-type converters traverse via
/// custom child walks instead of recursing through `convert_node`.
///
/// `<head>` and its descendants are intentionally skipped — none of
/// them participate in the StructTree, and starting from `<body>`
/// keeps later expansions of `classify_element` (e.g. promoting
/// `<header>` / `<footer>` to dedicated tags) from accidentally
/// classifying `<head>`'s `<title>` / `<style>` etc.
///
/// An inline body also owns a paragraph for text without an explicit block.
fn record_semantics_pass(
    doc: &HtmlDocument,
    out: &mut crate::drawables::Drawables,
    names: &crate::blitz_adapter::ReferencedNames,
) {
    use std::ops::Deref;
    let base = doc.deref();
    let Some(body_id) = out.body_id else {
        return;
    };
    let mut tables = fulgur_pdf::TableLinks::default();
    walk_semantics(base, body_id, 0, None, out, &mut tables, names);
    out.table_headers = tables.resolve();

    // Blitz inserts anonymous blocks only into the layout tree. They own
    // mixed inline content but their children remain in the original DOM.
    for &id in out.paragraphs.keys() {
        let Some(node) = base.get_node(id).filter(|node| node.is_anonymous()) else {
            continue;
        };
        let Some(&first) = node.children.first() else {
            continue;
        };
        let mut parent = node.parent;
        while let Some(pid) = parent {
            if out.semantics.contains_key(&pid) {
                parent = Some(out.li_lbody_ids.get(&pid).copied().unwrap_or(pid));
                break;
            }
            parent = base.get_node(pid).and_then(|n| n.parent);
        }
        out.anonymous_starts.insert(id, first);
        out.semantics.insert(
            id,
            crate::tagging::SemanticEntry {
                tag: crate::tagging::PdfTag::P,
                parent,
                alt_text: None,
            },
        );
        for child in &node.children {
            if let Some(entry) = out.semantics.get_mut(child)
                && entry.parent == parent
            {
                entry.parent = Some(id);
            }
        }
    }
}

fn walk_semantics(
    doc: &BaseDocument,
    node_id: usize,
    depth: usize,
    parent_override: Option<usize>,
    out: &mut crate::drawables::Drawables,
    tables: &mut fulgur_pdf::TableLinks,
    names: &crate::blitz_adapter::ReferencedNames,
) {
    use crate::tagging::PdfTag;
    if depth >= MAX_DOM_DEPTH {
        return;
    }
    let Some(node) = doc.get_node(node_id) else {
        return;
    };

    let child_override = if let Some(elem) = node.element_data() {
        // No descendant can restore a box under display:none. In particular,
        // an unpainted heading must not affect the PDF/UA heading sequence.
        if node
            .primary_styles()
            .is_some_and(|s| s.clone_display().is_none())
        {
            return;
        }
        if elem.name.local.as_ref() == "svg" && crate::blitz_adapter::decorative_svg(elem) {
            out.decorative_svgs.insert(node_id);
            return;
        }
        // CaptionRestructurePass lifts the caption into a layout-only div.
        // Restore the table as its semantic parent, even for bottom captions.
        if elem.name.local.as_ref() == "div"
            && let &[a, b] = node.children.as_slice()
            && let Some(first) = doc.get_node(a).and_then(Node::element_data)
            && let Some(second) = doc.get_node(b).and_then(Node::element_data)
        {
            let pair = match (first.name.local.as_ref(), second.name.local.as_ref()) {
                ("caption", "table") => Some((a, b)),
                ("table", "caption") => Some((b, a)),
                _ => None,
            };
            if let Some((caption, table)) = pair {
                walk_semantics(doc, table, depth + 1, parent_override, out, tables, names);
                walk_semantics(doc, caption, depth + 1, Some(table), out, tables, names);
                return;
            }
        }
        // Hidden or additional captions left inside a table have no painted box.
        if elem.name.local.as_ref() == "caption" && parent_override.is_none() {
            return;
        }
        // A body that is itself an inline formatting root owns the text
        // directly. Block children already carry their own structure.
        let tag = if Some(node_id) == out.body_id && out.paragraphs.contains_key(&node_id) {
            Some(crate::tagging::PdfTag::P)
        } else {
            let name = elem.name.local.as_ref();
            // A flattened heading owns its marks in the paragraph's inline
            // scopes. Keep the wrapper collapsible to avoid a second heading.
            let heading = crate::tagging::heading_tag(name, |key| get_attr(elem, key));
            if (name == "span" || heading.is_some()) && out.inline_tags.nodes.contains_key(&node_id)
            {
                Some(PdfTag::Span)
            } else {
                heading.or_else(|| crate::tagging::classify_element(name))
            }
        };
        // Visibility can be restored on descendants, so keep walking them.
        if let Some(mut tag) =
            tag.filter(|kind| !matches!(kind, PdfTag::H { .. }) || extract_opacity_visible(node).1)
        {
            // CSS list-style-type を読んで ListNumbering をオーバーライド
            if matches!(tag, crate::tagging::PdfTag::L { .. }) {
                if let Some(styles) = node.primary_styles() {
                    use crate::tagging::ListNumbering;
                    use ::style::properties::longhands::list_style_type::computed_value::T as LST;
                    let numbering = match styles.clone_list_style_type() {
                        LST::Disc => ListNumbering::Disc,
                        LST::Circle => ListNumbering::Circle,
                        LST::Square => ListNumbering::Square,
                        LST::Decimal => ListNumbering::Decimal,
                        LST::LowerAlpha => ListNumbering::LowerAlpha,
                        LST::UpperAlpha => ListNumbering::UpperAlpha,
                        _ => ListNumbering::None,
                    };
                    tag = crate::tagging::PdfTag::L { numbering };
                }
            }

            // parent を決定: override があればそれを使い、なければ DOM walk-up
            let parent_node_id = if let Some(ov) = parent_override {
                Some(ov)
            } else {
                let mut p = node.parent;
                loop {
                    let Some(pid) = p else { break None };
                    if out.semantics.contains_key(&pid) {
                        break Some(pid);
                    }
                    p = doc.get_node(pid).and_then(|n| n.parent);
                }
            };

            // `visibility: hidden` / `collapse` excludes the subtree from
            // the accessibility tree (CSS 2 §11.2 + WAI-ARIA; matched by
            // Chromium and Firefox), so an invisible <img> must not
            // surface its `alt` text through the Figure tag's `/Alt`
            // attribute either. Web-aware authoring uses sr-only
            // (position:absolute + clip) or aria-hidden to keep alt
            // available to assistive tech while hiding the visual — not
            // `visibility: hidden`. Gate here so the tag tree can use
            // `SemanticEntry.alt_text` directly.
            let alt_text = if matches!(tag, crate::tagging::PdfTag::Figure) {
                let (_opacity, visible) = extract_opacity_visible(node);
                if visible && elem.name.local.as_ref() == "svg" {
                    crate::blitz_adapter::svg_name(doc, node, names)
                } else if visible {
                    crate::blitz_adapter::explicit_name(doc, elem, names)
                        .or_else(|| get_attr(elem, "alt").map(str::to_owned))
                } else {
                    None
                }
            } else {
                None
            };

            let is_li = matches!(tag, crate::tagging::PdfTag::Li);
            if let Some(language) = get_attr(elem, "lang").filter(|s| !s.trim().is_empty()) {
                out.tag_languages.insert(node_id, language.to_owned());
            }
            let note = fulgur_pdf::is_document_note(&tag, get_attr(elem, "role"));
            if note && !is_li {
                out.note_nodes.insert(node_id);
            } else if let Some(role) = fulgur_pdf::grouping_role(elem.name.local.as_ref()) {
                out.grouping_roles.insert(node_id, role);
            }

            if matches!(tag, crate::tagging::PdfTag::Th { .. }) {
                let scope = crate::tagging::TableHeaderScope::from_html(get_attr(elem, "scope"));
                tag = crate::tagging::PdfTag::Th { scope };
            }

            if matches!(tag, PdfTag::Th { .. } | PdfTag::Td) {
                let spans =
                    fulgur_pdf::cell_spans(get_attr(elem, "colspan"), get_attr(elem, "rowspan"));
                if spans != (1, 1) {
                    out.cell_spans.insert(node_id, spans);
                }
                let name = matches!(tag, PdfTag::Th { .. })
                    .then(|| get_attr(elem, "id"))
                    .flatten()
                    .filter(|s| !s.is_empty());
                let headers = get_attr(elem, "headers").unwrap_or_default();
                if (name.is_some() || !headers.is_empty())
                    && let Some(table) =
                        std::iter::successors(parent_node_id, |n| out.semantics.get(n)?.parent)
                            .find(|n| {
                                out.semantics
                                    .get(n)
                                    .is_some_and(|e| matches!(e.tag, PdfTag::Table))
                            })
                {
                    tables.record(table as u64, node_id, name, headers);
                }
            }
            out.semantics.insert(
                node_id,
                crate::tagging::SemanticEntry {
                    tag,
                    parent: parent_node_id,
                    alt_text,
                },
            );

            // An inline SVG is painted as one replaced object.
            if elem.name.local.as_ref() == "svg" {
                return;
            }

            if is_li {
                // Lbl / LBody 合成エントリを作成。
                // alloc_synthetic_id() は降順に ID を払い出すため、先に lbody_id を取ると
                // lbl_id > lbody_id となり、BTreeMap のキー昇順イテレーション
                // (build_struct_tree) で Lbl → LBody の正しい PDF/UA 順序が得られる。
                let lbody_id = out.alloc_synthetic_id();
                let lbl_id = out.alloc_synthetic_id();
                out.semantics.insert(
                    lbl_id,
                    crate::tagging::SemanticEntry {
                        tag: crate::tagging::PdfTag::Lbl,
                        parent: Some(node_id),
                        alt_text: None,
                    },
                );
                out.semantics.insert(
                    lbody_id,
                    crate::tagging::SemanticEntry {
                        tag: crate::tagging::PdfTag::LBody,
                        parent: Some(node_id),
                        alt_text: None,
                    },
                );
                out.li_lbl_ids.insert(node_id, lbl_id);
                out.li_lbody_ids.insert(node_id, lbody_id);
                if note {
                    out.note_nodes.insert(lbody_id);
                }
                // li の子は lbody_id を parent として再帰
                for &child_id in &node.children {
                    walk_semantics(doc, child_id, depth + 1, Some(lbody_id), out, tables, names);
                }
                return; // 通常の再帰をスキップ
            }

            None // 分類済み要素 (Li 以外): 子への override はリセット
        } else {
            parent_override // 非分類要素: override を引き継ぐ
        }
    } else {
        parent_override // 要素でないノード: override を引き継ぐ
    };

    for &child_id in &node.children {
        walk_semantics(doc, child_id, depth + 1, child_override, out, tables, names);
    }
}

/// Inner dispatcher. Tries each specialized converter in order; falls
/// through to `block::convert` as the catch-all.
fn convert_node_inner(
    doc: &BaseDocument,
    node_id: usize,
    ctx: &mut ConvertContext<'_>,
    depth: usize,
    out: &mut crate::drawables::Drawables,
) {
    // List-item dispatch: outside marker / display:list-item fallback / inside marker.
    if list_item::try_convert(doc, node_id, ctx, depth, out) {
        return;
    }

    // Table dispatch: <table>.
    if table::try_convert(doc, node_id, ctx, depth, out) {
        return;
    }

    // Replaced-element dispatch: <img>, <svg>, content: url().
    if replaced::try_convert(doc, node_id, ctx, out) {
        return;
    }

    // Inline-root dispatch: paragraph + inline pseudo images.
    if inline_root::try_convert(doc, node_id, ctx, depth, out) {
        return;
    }

    block::convert(doc, node_id, ctx, depth, out);
}

/// Register a `TransformEntry` for `node_id` if its computed style
/// resolves to a non-identity transform. `mark` was captured before this
/// node's walk; the `NodeId`s inserted since then (excluding `node_id`
/// itself) are the strict descendant list the render pass needs to paint
/// inside the transform's `push_transform` / `pop` group. See
/// [`crate::drawables::Drawables::drawn_since`].
fn record_transform(
    doc: &BaseDocument,
    node_id: usize,
    mark: crate::drawables::DrawMark,
    out: &mut crate::drawables::Drawables,
) {
    let Some(node) = doc.get_node(node_id) else {
        return;
    };
    let Some(styles) = node.primary_styles() else {
        return;
    };
    // PR 8i note: `compute_transform` is documented to take CSS px (per
    // `.claude/rules/coordinate-system.md` and Stylo's `LengthPercentage`
    // contract), but is fed pt-valued box dims below (`width_pt`/`height_pt`),
    // technically violating that contract. This is intentional and remains
    // correct for percentage resolution (Length is unitless from Stylo's
    // perspective, so `%` round-trips identically against a pt basis or a
    // px basis — `transform-origin: 50%` is unaffected either way).
    //
    // Absolute-length components (`translate(Npx)`, `matrix()` tx/ty,
    // `transform-origin: Npx ...`) are a different story: `resolve()` ignores
    // this basis for them and returns the literal CSS px value, so
    // `compute_transform`/`op_to_matrix` fold px → pt for real
    // (`resolve_length_component`, fulgur-9vw5) before returning. The px →
    // origin → pt conversion this note used to defer to render as "a
    // separate cleanup tracked for a future PR" is therefore already done
    // by the time `render::draw_under_transform` consumes `tx.origin` and
    // the matrix — do not fold again there. Re-enabled by
    // `transform_integration::rotate_90_at_default_center_origin_fixes_center`.
    let (width_pt, height_pt) = size_in_pt(node.final_layout.size);
    let Some((matrix, origin)) =
        crate::blitz_adapter::compute_transform(&styles, width_pt.to_f32(), height_pt.to_f32())
    else {
        return;
    };
    let descendants: Vec<usize> = out
        .drawn_since(mark)
        .into_iter()
        .filter(|&id| id != node_id)
        .collect();
    out.transforms.insert(
        node_id,
        crate::drawables::TransformEntry {
            matrix,
            origin,
            descendants,
        },
    );
}

/// Register a `MulticolRuleEntry` for `node_id` if it is a multicol
/// container with a renderable `column-rule` spec and Taffy-recorded
/// geometry. No-op for non-multicol containers.
fn record_multicol_rule(
    doc: &BaseDocument,
    node_id: usize,
    ctx: &ConvertContext<'_>,
    out: &mut crate::drawables::Drawables,
) {
    let Some(node) = doc.get_node(node_id) else {
        return;
    };
    if !crate::blitz_adapter::is_multicol_container(node) {
        return;
    }
    let Some(rule) = ctx
        .column_styles
        .get(&node_id)
        .and_then(|props| props.rule)
        .filter(|r| {
            r.style != crate::column_css::ColumnRuleStyle::None && r.width > crate::units::Pt::ZERO
        })
    else {
        return;
    };
    let Some(geometry) = ctx.multicol_geometry.get(&node_id) else {
        return;
    };
    // `ColumnGroupGeometry` is recorded in CSS px; convert to the pt-typed
    // ColumnRuleGeometry carrier so downstream paint matches every other
    // Drawables entry's units. Each conversion is one multiply (byte-neutral).
    let groups: Vec<crate::drawables::ColumnRuleGeometry> = geometry
        .groups
        .iter()
        .map(|g| crate::drawables::ColumnRuleGeometry {
            x_offset: g.x_offset.in_pt(),
            y_offset: g.y_offset.in_pt(),
            col_w: g.col_w.in_pt(),
            gap: g.gap.in_pt(),
            n: g.n,
            col_heights: g.col_heights.iter().copied().map(|h| h.in_pt()).collect(),
        })
        .collect();
    out.multicol_rules.insert(
        node_id,
        crate::drawables::MulticolRuleEntry { rule, groups },
    );
}

/// fulgur-6q5 Task 7: populate `Drawables.paragraph_slices` for a multicol
/// container from `MulticolGeometry::paragraph_splits`.
///
/// For every `ParagraphSplitEntry` recorded by `multicol_layout` against
/// this container, materialise one `ParagraphSlice` per non-empty column.
/// Each slice carries `Vec<ShapedLine>` rebased to the slice's own top
/// edge, using the same rebase convention as continuation fragments after
/// a page break (commit 9c0e092).
///
/// Two source-layout sources, distinguished by whether
/// `source_node_id == node_id`:
///
/// - **Case A** (container is itself an inline root): the container's
///   `inline_layout_data.layout` was shaped at the container's content
///   width; multicol recorded line indices against a clone re-broken at
///   `col_w`. Convert reproduces that re-broken clone here.
/// - **Case B** (a child element is the inline root): Blitz already
///   re-broke the child's parley layout at `col_w` during
///   `compute_child_layout`, so the line indices stored against
///   `inline_layout_data` line up directly.
///
/// Scope: this path covers plain-text inline-root paragraphs only. Inline
/// boxes / replaced content aren't handled here — the paragraphs that
/// `multicol_layout` actually splits across columns never carry inline
/// boxes (Task 4 / 5 only emit `ParagraphSplitEntry` for pure-text inline
/// roots), so the simpler `GlyphRun`-only loop is sufficient and keeps
/// us out of `convert_inline_box_node`'s out-mutating descendant
/// machinery.
fn convert_multicol_paragraph_slices(
    doc: &BaseDocument,
    node_id: usize,
    ctx: &mut ConvertContext<'_>,
    out: &mut crate::drawables::Drawables,
) {
    let Some(node) = doc.get_node(node_id) else {
        return;
    };
    if !crate::blitz_adapter::is_multicol_container(node) {
        return;
    }
    let Some(geometry) = ctx.multicol_geometry.get(&node_id).cloned() else {
        return;
    };
    for group in &geometry.groups {
        if group.paragraph_splits.is_empty() {
            continue;
        }
        let group_x_pt = group.x_offset.in_pt();
        let group_y_pt = group.y_offset.in_pt();
        let col_w_pt = group.col_w.in_pt();

        for split in &group.paragraph_splits {
            let source_id = split.source_node_id;
            let case_a = source_id == node_id;

            // Pull the source `(layout, text)` pair from the source
            // node's `inline_layout_data`. For Case A we additionally
            // clone the layout and re-break at `col_w` so the line
            // indices recorded by `layout_self_inline_root_container`
            // resolve correctly. (Case B's layout was already re-broken
            // by Blitz during `compute_child_layout`.)
            let Some(source_node) = doc.get_node(source_id) else {
                continue;
            };
            let Some(elem) = source_node.element_data() else {
                continue;
            };
            let Some(text_layout) = elem.inline_layout_data.as_ref() else {
                continue;
            };
            let text: std::sync::Arc<str> = std::sync::Arc::from(text_layout.text.as_str());

            // Hold the rebroken clone alive across the per-line loop in
            // Case A. In Case B the borrowed reference into Blitz is
            // sufficient because Blitz already broke at `col_w`.
            //
            // For alignment: Blitz's own inline layout pass aligns each
            // inline-root layout with that node's resolved
            // `text-align`. Case B inherits that alignment for free
            // because we read the existing parley layout in place. Case
            // A re-clones + re-breaks here, which would otherwise
            // discard alignment unless we re-apply it. The container
            // (which IS the inline root in Case A — `source_id ==
            // node_id`) supplies the keyword via its primary styles,
            // matching the mapping at
            // `blitz-dom-0.2.4/src/layout/inline.rs:142-152`.
            let owned_layout: Option<parley::Layout<blitz_dom::node::TextBrush>> = if case_a {
                let alignment = source_node
                    .primary_styles()
                    .map(|s| css_text_align_to_parley_alignment(s.clone_text_align()))
                    .unwrap_or(parley::Alignment::Start);
                let mut cloned = text_layout.layout.clone();
                cloned.break_all_lines(Some(group.col_w.to_f32()));
                cloned.align(
                    Some(group.col_w.to_f32()),
                    alignment,
                    parley::AlignmentOptions::default(),
                );
                Some(cloned)
            } else {
                None
            };
            let layout_ref: &parley::Layout<blitz_dom::node::TextBrush> = match &owned_layout {
                Some(cloned) => cloned,
                None => &text_layout.layout,
            };

            // Materialise one `ShapedLine` per parley line. This is a
            // simplified version of the per-line shaping in
            // `inline_root::extract_paragraph` covering only `GlyphRun`s
            // — see this function's doc comment for scope notes.
            let all_lines = shape_paragraph_glyph_runs(doc, layout_ref, &text, ctx, source_id, out);
            if all_lines.is_empty() {
                continue;
            }

            let mut slices = Vec::new();
            for col_slice in &split.column_slices {
                if col_slice.line_range.is_empty() {
                    continue;
                }
                if col_slice.line_range.end > all_lines.len() {
                    debug_assert!(
                        false,
                        "ParagraphSplitEntry line_range {:?} exceeds shaped line count {}",
                        col_slice.line_range,
                        all_lines.len(),
                    );
                    continue;
                }

                // Rebase per-line baselines into slice-local space.
                // Same rebase used for continuation fragments after a page
                // break (commit 9c0e092):
                //
                // 1. `line.baseline -= consumed` shifts each line's
                //    baseline from parley-layout space (paragraph top →
                //    baseline) to slice-local space (slice top →
                //    baseline). `consumed` is the cumulative height of
                //    all *prior* parley lines that this slice does not
                //    own.
                // 2. `recalculate_paragraph_line_boxes` then defensively
                //    re-accumulates per-line `line_box` heights starting
                //    at zero — for GlyphRun-only slices the per-line
                //    height is already parley-final so this is a no-op
                //    on baselines, but the call keeps the slice contract
                //    aligned with `ParagraphEntry::lines`'s contract
                //    (every consumer of `Vec<ShapedLine>` expects
                //    `recalculate_paragraph_line_boxes` to have run).
                let consumed: crate::units::Pt = all_lines[..col_slice.line_range.start]
                    .iter()
                    .map(|l| l.height)
                    .sum();
                let mut lines: Vec<crate::paragraph::ShapedLine> = all_lines
                    [col_slice.line_range.clone()]
                .iter()
                .cloned()
                .map(|mut l| {
                    l.baseline -= consumed;
                    l
                })
                .collect();
                inline_root::recalculate_paragraph_line_boxes(&mut lines);

                // `group_*_pt`/`col_w_pt` (Pt, hoisted above) plus the `Px`
                // `col_slice` geometry, summed in Pt space. Same fold as the
                // pre-migration f32 code — byte-neutral.
                let origin_pt = (
                    group_x_pt + col_slice.origin.x.in_pt(),
                    group_y_pt + col_slice.origin.y.in_pt(),
                );
                let size_pt = (col_w_pt, col_slice.size.height.in_pt());

                slices.push(crate::drawables::ParagraphSlice {
                    origin_pt,
                    size_pt,
                    lines,
                });
            }

            if !slices.is_empty() {
                out.paragraph_slices.insert(
                    source_id,
                    crate::drawables::ParagraphSlicesEntry {
                        container_node_id: node_id,
                        slices,
                    },
                );
            }
        }
    }
}

/// Shape one `Vec<ShapedLine>` out of a parley layout, covering only
/// `GlyphRun` items (no inline boxes). Used by
/// [`convert_multicol_paragraph_slices`] — see that function for scope
/// notes. Mirrors the `GlyphRun` arm of `inline_root::extract_paragraph`'s
/// per-line loop.
///
/// `ShapedLine.baseline` for each emitted line is the **parley layout's
/// cumulative offset from the layout top edge to that line's baseline**
/// (not line-local; not page-absolute). For line `i`, this equals
/// `Σ_{k=0..i} line_height[k] - leading_below[i] + ascent[i]` as parley
/// reports it via `LineMetrics::baseline`. Convert consumers must rebase
/// this value (subtract the slice's prior consumed height, then call
/// `inline_root::recalculate_paragraph_line_boxes`) when emitting
/// per-slice fragments — see `convert_multicol_paragraph_slices`.
fn shape_paragraph_glyph_runs(
    doc: &BaseDocument,
    parley_layout: &parley::Layout<blitz_dom::node::TextBrush>,
    text: &std::sync::Arc<str>,
    ctx: &mut ConvertContext<'_>,
    owner: usize,
    out: &mut crate::drawables::Drawables,
) -> Vec<ShapedLine> {
    let mut shaped_lines = Vec::new();
    for line in parley_layout.lines() {
        let metrics = line.metrics();
        let mut items = Vec::new();
        let mut prev_run_key = usize::MAX;
        let mut run_glyph_offset = 0usize;
        for item in line.items() {
            if let parley::PositionedLayoutItem::GlyphRun(glyph_run) = item {
                let run = glyph_run.run();
                let font_ref = run.font();
                let font_index = font_ref.index;
                let font_arc = ctx.font_cache.resolve(font_ref);
                let font_size_parley = run.font_size();
                let font_size = font_size_parley.as_px().in_pt();

                let brush = &glyph_run.style().brush;
                let color = get_text_color(doc, brush.id);
                let decoration = get_text_decoration(doc, brush.id);
                let link = ctx.link_cache.lookup(doc, brush.id);

                let run_key = run.cluster_range().start;
                if run_key != prev_run_key {
                    prev_run_key = run_key;
                    run_glyph_offset = 0;
                }
                let glyph_start = run_glyph_offset;

                let mut annotated = run
                    .visual_clusters()
                    .flat_map(|cluster| {
                        let r = cluster_source_range(&cluster);
                        cluster.glyphs().map(move |g| (r.clone(), g))
                    })
                    .skip(glyph_start);

                let mut glyphs = Vec::new();
                for g in glyph_run.glyphs() {
                    let (text_range, _) = annotated.next().unwrap_or_else(|| {
                        panic!(
                            "annotated cluster iterator exhausted before glyph_run.glyphs(); \
                             run cluster_range={:?}, glyph_start={glyph_start}",
                            run.cluster_range()
                        )
                    });
                    run_glyph_offset += 1;
                    glyphs.push(ShapedGlyph {
                        id: g.id,
                        x_advance: ShapedGlyph::normalize_by_font_size(g.advance, font_size_parley),
                        x_offset: ShapedGlyph::normalize_by_font_size(g.x, font_size_parley),
                        y_offset: ShapedGlyph::normalize_by_font_size(g.y, font_size_parley),
                        text_range,
                    });
                }

                if !glyphs.is_empty() {
                    if ctx.capture_inline {
                        Arc::make_mut(&mut out.inline_tags).capture(
                            doc,
                            owner,
                            brush.id,
                            glyphs[0].text_range.start,
                        );
                    }
                    let run_text = std::sync::Arc::clone(text);
                    let run_x_offset = glyph_run.offset().as_px().in_pt();
                    items.push(LineItem::Text(ShapedGlyphRun {
                        font_data: font_arc,
                        font_index,
                        font_size,
                        color,
                        decoration,
                        glyphs,
                        text: run_text,
                        x_offset: run_x_offset,
                        link,
                    }));
                }
            }
            // InlineBox items are intentionally not handled — see
            // `convert_multicol_paragraph_slices`'s scope note.
        }

        let line_height = metrics.line_height.as_px().in_pt();
        shaped_lines.push(ShapedLine {
            height: line_height,
            baseline: metrics.baseline.as_px().in_pt(),
            items,
        });
    }
    shaped_lines
}

use crate::blitz_adapter::{extract_inline_svg_tree, get_attr};

/// Extract a trimmed, non-empty HTML `id` attribute from `node` and wrap it
/// in an `Arc<String>` so split fragments can share without cloning the string.
///
/// Returns `None` if the node has no element data, no `id` attribute, or an
/// empty/whitespace-only value.
fn extract_block_id(node: &Node) -> Option<Arc<String>> {
    let el = node.element_data()?;
    let raw = get_attr(el, "id")?.trim();
    if raw.is_empty() {
        None
    } else {
        Some(Arc::new(raw.to_string()))
    }
}

/// Whether `node` is a `::before` / `::after` pseudo-element, detected by
/// checking that its parent's `before` / `after` slot points back to it.
fn is_pseudo_node(doc: &BaseDocument, node: &Node) -> bool {
    node.parent
        .and_then(|pid| doc.get_node(pid))
        .is_some_and(|p| p.before == Some(node.id) || p.after == Some(node.id))
}

/// Geometry of a parent's content-box, used by the pseudo-image helpers so
/// `::before`/`::after` land at the content-box corners (not the border-box
/// corners) and percentage sizes resolve against the content-box dimensions.
///
/// `origin_x` / `origin_y` were once used by `wrap_with_block_pseudo_images`
/// to position pseudo images at the content-box top-left / bottom-left.
/// In v2 the render path derives those positions from `pagination_geometry`,
/// so the fields are kept (for the eventual abs/fixed migration) but
/// allowed to be dead-code-eliminated.
#[derive(Clone, Copy)]
#[allow(dead_code)]
struct ContentBox {
    origin_x: Px,
    origin_y: Px,
    width: Px,
    height: Px,
}

/// Compute the content-box of `node` from its computed style + Taffy layout.
/// Thin wrapper that projects `Node` + `BlockStyle` to primitives and
/// delegates the arithmetic to `content_box_from_geometry` (which is unit-
/// tested).
fn compute_content_box(node: &Node, style: &BlockStyle) -> ContentBox {
    let border_w = node.final_layout.size.width.as_px();
    let border_h = node.final_layout.size.height.as_px();
    content_box_from_geometry(border_w, border_h, &style.border_widths, &style.padding)
}

/// Pure arithmetic behind `compute_content_box`. Extracted so the
/// contract can be locked in by unit tests without fabricating a Blitz
/// `Node`.
///
/// All returned values are in **CSS px** (Blitz/Taffy layout space) — see
/// `.claude/rules/coordinate-system.md`.
///
/// Each inset side runs `.in_px()` on the border and padding operand
/// *separately* before summing (`(border[i].in_px()) + (padding[i].in_px())`
/// rather than `(border[i] + padding[i]).in_px()`). This is intentional:
/// it matches the float-op order that fulgur-m0xl's byte-neutral caller
/// stopgap performed, so any drift beyond the reordering documented in the
/// fulgur-bfu9 commit message stays out of the goldens. Do not fold the
/// two `.in_px()` calls per side into one.
fn content_box_from_geometry(
    border_w: Px,
    border_h: Px,
    border_widths: &[Pt; 4],
    padding: &[Pt; 4],
) -> ContentBox {
    // `border_widths` / `padding` are stored in CSS TRBL order:
    // [0]=top, [1]=right, [2]=bottom, [3]=left.
    let left_inset = border_widths[3].in_px() + padding[3].in_px();
    let top_inset = border_widths[0].in_px() + padding[0].in_px();
    let right_inset = border_widths[1].in_px() + padding[1].in_px();
    let bottom_inset = border_widths[2].in_px() + padding[2].in_px();
    ContentBox {
        origin_x: left_inset,
        origin_y: top_inset,
        width: (border_w - left_inset - right_inset).max(Px::ZERO),
        height: (border_h - top_inset - bottom_inset).max(Px::ZERO),
    }
}

/// Memoized lookup of the enclosing `<a href>` for a node.
#[derive(Default)]
pub(crate) struct LinkCache {
    by_start: HashMap<usize, Option<usize>>,
    by_anchor: HashMap<usize, Arc<LinkSpan>>,
    /// Shared by link names and image alternatives in the same document.
    pub(crate) names: crate::blitz_adapter::ReferencedNames,
}

impl LinkCache {
    /// Prepare for another document with its own node ids.
    pub(crate) fn clear_nodes(&mut self) {
        self.by_start.clear();
        self.by_anchor.clear();
        self.names.clear_targets();
    }

    pub(crate) fn lookup(&mut self, doc: &BaseDocument, start_id: usize) -> Option<Arc<LinkSpan>> {
        if let Some(cached) = self.by_start.get(&start_id) {
            let anchor_id = (*cached)?;
            return self.by_anchor.get(&anchor_id).cloned();
        }
        let anchor_id = inline_root::enclosing_anchor(doc, start_id);
        self.by_start.insert(start_id, anchor_id);
        let anchor_id = anchor_id?;
        if let Some(span) = self.by_anchor.get(&anchor_id) {
            return Some(span.clone());
        }
        let span = Arc::new(inline_root::link_span(doc, anchor_id, &self.names)?);
        self.by_anchor.insert(anchor_id, span.clone());
        Some(span)
    }
}

/// Extract the asset name from a URL that Stylo may have resolved to absolute.
fn extract_asset_name(url: &str) -> &str {
    url.strip_prefix("file:///").unwrap_or(url)
}

/// Check if a node is a non-visual element (head, script, style, etc.)
fn is_non_visual_element(node: &Node) -> bool {
    if let Some(elem) = node.element_data() {
        let tag = elem.name.local.as_ref();
        matches!(
            tag,
            "head" | "script" | "style" | "link" | "meta" | "title" | "noscript"
        )
    } else {
        false
    }
}

/// Get text color from a DOM node's computed styles.
fn get_text_color(doc: &BaseDocument, node_id: usize) -> [u8; 4] {
    if let Some(node) = doc.get_node(node_id)
        && let Some(styles) = node.primary_styles()
    {
        return absolute_to_rgba(styles.clone_color());
    }
    [0, 0, 0, 255] // Default: black
}

/// Get text-decoration properties from a DOM node's computed styles.
fn get_text_decoration(doc: &BaseDocument, node_id: usize) -> TextDecoration {
    if let Some(node) = doc.get_node(node_id)
        && let Some(styles) = node.primary_styles()
    {
        let current_color = styles.clone_color();

        // text-decoration-line (bitflags)
        let stylo_line = styles.clone_text_decoration_line();
        let mut line = TextDecorationLine::NONE;
        if stylo_line.contains(::style::values::specified::TextDecorationLine::UNDERLINE) {
            line = line | TextDecorationLine::UNDERLINE;
        }
        if stylo_line.contains(::style::values::specified::TextDecorationLine::OVERLINE) {
            line = line | TextDecorationLine::OVERLINE;
        }
        if stylo_line.contains(::style::values::specified::TextDecorationLine::LINE_THROUGH) {
            line = line | TextDecorationLine::LINE_THROUGH;
        }

        // text-decoration-style
        use ::style::properties::longhands::text_decoration_style::computed_value::T as StyloTDS;
        let style = match styles.clone_text_decoration_style() {
            StyloTDS::Solid => TextDecorationStyle::Solid,
            StyloTDS::Dashed => TextDecorationStyle::Dashed,
            StyloTDS::Dotted => TextDecorationStyle::Dotted,
            StyloTDS::Double => TextDecorationStyle::Double,
            StyloTDS::Wavy => TextDecorationStyle::Wavy,
            _ => TextDecorationStyle::Solid,
        };

        // text-decoration-color (resolve currentcolor)
        let deco_color = styles.clone_text_decoration_color();
        let color = absolute_to_rgba(deco_color.resolve_to_absolute(&current_color));

        return TextDecoration { line, style, color };
    }
    TextDecoration::default()
}

#[cfg(test)]
mod bookmark_outline_tests {
    //! Single-test mod kept post PR 8i: the migrated end-to-end check that
    //! bookmark anchors reach the v2 outline pipeline. The v1-extractor unit
    //! tests that previously lived in `extract_drawables_tests` were
    //! redundant after the convert layer started writing into Drawables
    //! directly, so they were deleted along with the extractor.

    /// Regression: `dom_to_drawables` must snapshot `ctx.bookmark_by_node`
    /// **before** walking the DOM. End-to-end test through `Engine::render_html`
    /// (defaulted to v2 in PR 7) with `bookmarks(true)`: the rendered PDF
    /// must contain `/Outlines` because the v2 path builds the outline.
    #[test]
    fn dom_to_drawables_preserves_bookmark_anchors_for_outline() {
        use crate::config::PageSize;
        use crate::engine::Engine;

        let html = "<!DOCTYPE html><html><head><style>body{margin:0;padding:0}</style></head><body><h1>Heading</h1></body></html>";
        let engine = Engine::builder()
            .page_size(PageSize::A4)
            .bookmarks(true)
            .build();
        let pdf = engine.render(html).expect("render v2");
        let pdf_str = String::from_utf8_lossy(&pdf);
        assert!(
            pdf_str.contains("/Outlines"),
            "bookmark anchors must reach the v2 outline pipeline; PDF missing /Outlines"
        );
    }
}

#[cfg(test)]
mod semantics_tests {
    //! fulgur-izp.3: convert-side semantic tag classification. Verifies
    //! `dom_to_drawables` populates `Drawables.semantics` with the
    //! expected `(tag, parent)` pairs for representative HTML fixtures.
    //!
    //! Render-side wire-up (`fulgur-izp.4`) and StructTree assembly
    //! (`fulgur-izp.5`) are out of scope; these tests assert the data
    //! shape only.

    use crate::tagging::PdfTag;
    use crate::units::F32Units;
    use std::ops::DerefMut;

    fn build_drawables(html: &str) -> crate::drawables::Drawables {
        // Drive the convert pipeline directly without the full Engine
        // so the assertions stay focused on `dom_to_drawables`.
        // `parse_and_layout` already runs stylo + Taffy + the
        // `position: fixed` relayout, matching what the engine feeds
        // into convert at this point.
        let mut doc = crate::blitz_adapter::parse_and_layout(
            html,
            595.0_f32.as_px(),
            842.0_f32.as_px(),
            &[],
            true,
        );

        let column_styles = crate::blitz_adapter::extract_column_style_table(&doc, &[]);
        let multicol_geometry = crate::multicol_layout::run_pass(doc.deref_mut(), &column_styles);
        let pagination_geometry = crate::pagination_layout::run_pass(doc.deref_mut(), 842.0);
        let running_store = crate::gcpm::running::RunningElementStore::new();
        let mut ctx = super::ConvertContext {
            running_store: &running_store,
            assets: None,
            font_cache: Default::default(),
            string_set_by_node: Default::default(),
            counter_ops_by_node: Default::default(),
            bookmark_by_node: Default::default(),
            column_styles,
            multicol_geometry,
            pagination_geometry,
            capture_inline: true,
            link_cache: Default::default(),
            viewport_size_px: Some((595.0, 842.0)),
        };
        super::dom_to_drawables(&doc, &mut ctx)
    }

    fn entries_by_tag(
        d: &crate::drawables::Drawables,
        target: &PdfTag,
    ) -> Vec<(usize, Option<usize>)> {
        d.semantics
            .iter()
            .filter(|(_, e)| e.tag == *target)
            .map(|(id, e)| (*id, e.parent))
            .collect()
    }

    #[test]
    fn dom_to_drawables_records_semantic_entries_for_block_elements() {
        let html = "<!DOCTYPE html><html><body><h1>T</h1><p>x</p><div><img src='a.png' alt='a'></div><p>y <span>inside</span> z</p></body></html>";
        let d = build_drawables(html);

        let h1s = entries_by_tag(&d, &PdfTag::H { level: 1 });
        assert_eq!(h1s.len(), 1, "expected one h1 entry");
        let ps = entries_by_tag(&d, &PdfTag::P);
        assert_eq!(ps.len(), 2, "expected two p entries");
        let divs = entries_by_tag(&d, &PdfTag::Div);
        assert_eq!(divs.len(), 1, "expected one div entry");
        let figures = entries_by_tag(&d, &PdfTag::Figure);
        assert_eq!(figures.len(), 1, "expected one figure entry for <img>");
        let spans = entries_by_tag(&d, &PdfTag::Span);
        assert_eq!(spans.len(), 1, "expected one span entry");

        let (img_id, img_parent) = figures[0];
        let (div_id, _) = divs[0];
        assert_eq!(
            img_parent,
            Some(div_id),
            "img semantic parent should be its enclosing div, got {img_parent:?} for img id {img_id}"
        );

        // span's parent must be one of the recorded paragraphs — the
        // exact NodeId depends on Blitz's parse order which is stable
        // but not part of the contract under test. Asserting set
        // membership keeps the test robust to renumbering.
        let p_ids: std::collections::BTreeSet<_> = ps.iter().map(|(id, _)| *id).collect();
        let (_, span_parent) = spans[0];
        assert!(
            span_parent.map(|p| p_ids.contains(&p)).unwrap_or(false),
            "span parent must be one of the recorded p NodeIds, got {span_parent:?}"
        );
    }

    #[test]
    fn dom_to_drawables_records_semantic_entries_for_lists() {
        let html = "<!DOCTYPE html><html><body><ul><li>a</li><li>b</li></ul></body></html>";
        let d = build_drawables(html);
        let lists = entries_by_tag(
            &d,
            &PdfTag::L {
                numbering: crate::tagging::ListNumbering::Disc,
            },
        );
        assert_eq!(lists.len(), 1, "expected one ul entry");
        let items = entries_by_tag(&d, &PdfTag::Li);
        assert_eq!(items.len(), 2, "expected two li entries");

        let (ul_id, _) = lists[0];
        for (li_id, parent) in &items {
            assert_eq!(
                *parent,
                Some(ul_id),
                "li {li_id} parent should be ul {ul_id}, got {parent:?}"
            );
        }
    }

    #[test]
    fn dom_to_drawables_records_semantic_entries_for_ordered_lists() {
        let html = "<!DOCTYPE html><html><body><ol><li>item</li></ol></body></html>";
        let d = build_drawables(html);
        let lists = entries_by_tag(
            &d,
            &PdfTag::L {
                numbering: crate::tagging::ListNumbering::Decimal,
            },
        );
        assert_eq!(lists.len(), 1, "one ol in semantics");
    }

    #[test]
    fn dom_to_drawables_records_semantic_entries_for_tables() {
        let html = "<!DOCTYPE html><html><body><table><thead><tr><th>h</th></tr></thead><tbody><tr><td>d</td></tr></tbody></table></body></html>";
        let d = build_drawables(html);

        let tables = entries_by_tag(&d, &PdfTag::Table);
        assert_eq!(tables.len(), 1);
        let theads = entries_by_tag(&d, &PdfTag::THead);
        assert_eq!(theads.len(), 1, "one thead");
        let tbodies = entries_by_tag(&d, &PdfTag::TBody);
        assert_eq!(tbodies.len(), 1, "one tbody");
        // Collect thead + tbody together so the parent-check loop below works
        // the same way as before (both must parent to the table).
        let row_groups: Vec<_> = theads.iter().chain(tbodies.iter()).copied().collect();
        assert_eq!(row_groups.len(), 2, "thead + tbody");
        let rows = entries_by_tag(&d, &PdfTag::Tr);
        assert_eq!(rows.len(), 2);
        let ths = entries_by_tag(
            &d,
            &PdfTag::Th {
                scope: crate::tagging::TableHeaderScope::Both,
            },
        );
        assert_eq!(ths.len(), 1);
        let tds = entries_by_tag(&d, &PdfTag::Td);
        assert_eq!(tds.len(), 1);

        let (table_id, _) = tables[0];
        for (_, parent) in &row_groups {
            assert_eq!(*parent, Some(table_id), "row group should parent to table");
        }
        // Each row's parent must be one of the row-group ids; each
        // header/data cell's parent must be one of the row ids. We
        // assert containment rather than specific ids because Blitz
        // assigns NodeIds during parse — the order is stable but
        // hard-coding ids would couple the test to internal numbering.
        let row_group_ids: std::collections::BTreeSet<_> =
            row_groups.iter().map(|(id, _)| *id).collect();
        for (_, parent) in &rows {
            assert!(
                parent.map(|p| row_group_ids.contains(&p)).unwrap_or(false),
                "tr parent must be a row group, got {parent:?}"
            );
        }
        let row_ids: std::collections::BTreeSet<_> = rows.iter().map(|(id, _)| *id).collect();
        for (_, parent) in ths.iter().chain(tds.iter()) {
            assert!(
                parent.map(|p| row_ids.contains(&p)).unwrap_or(false),
                "th/td parent must be a tr, got {parent:?}"
            );
        }
    }

    #[test]
    fn dom_to_drawables_skips_unrecognised_elements() {
        // The link and custom element share one anonymous paragraph.
        // Neither element should create its own structure entry.
        let html = "<!DOCTYPE html><html><body><script>x=1</script><a href='#'>link</a><custom-tag>y</custom-tag><p>z</p></body></html>";
        let d = build_drawables(html);

        assert_eq!(d.semantics.len(), 2);
        assert_eq!(d.anonymous_starts.len(), 1);
        let roots = d.semantic_children().remove(&None).unwrap();
        assert_eq!(roots.len(), 2);
        assert!(d.anonymous_starts.contains_key(&roots[0]));
        assert!(!d.anonymous_starts.contains_key(&roots[1]));
        for id in roots {
            assert_eq!(d.semantics[&id].tag, PdfTag::P);
            assert!(d.paragraphs.contains_key(&id));
        }
    }

    #[test]
    fn walk_semantics_li_creates_lbl_and_lbody_synthetic_entries() {
        let html = "<!DOCTYPE html><html><body><ul><li>item</li></ul></body></html>";
        let d = build_drawables(html);

        // li_lbl_ids と li_lbody_ids に 1 エントリずつあること
        assert_eq!(d.li_lbl_ids.len(), 1, "one li_lbl_ids entry");
        assert_eq!(d.li_lbody_ids.len(), 1, "one li_lbody_ids entry");

        // li_lbl_ids のキー = li NodeId、値 = Lbl 合成 NodeId
        let (&li_id, &lbl_id) = d.li_lbl_ids.iter().next().unwrap();
        let lbody_id = d.li_lbody_ids[&li_id];

        // semantics に Lbl エントリがあり、parent = li_id
        let lbl_entry = &d.semantics[&lbl_id];
        assert_eq!(lbl_entry.tag, PdfTag::Lbl);
        assert_eq!(lbl_entry.parent, Some(li_id));

        // semantics に LBody エントリがあり、parent = li_id
        let lbody_entry = &d.semantics[&lbody_id];
        assert_eq!(lbody_entry.tag, PdfTag::LBody);
        assert_eq!(lbody_entry.parent, Some(li_id));
    }

    #[test]
    fn walk_semantics_li_child_span_parent_is_lbody() {
        // li 直下の <span> は lbody_id を親に持つ
        let html = "<!DOCTYPE html><html><body><ul><li><span>text</span></li></ul></body></html>";
        let d = build_drawables(html);
        let (&li_id, _) = d.li_lbl_ids.iter().next().unwrap();
        let lbody_id = d.li_lbody_ids[&li_id];

        let span_entries: Vec<_> = d
            .semantics
            .iter()
            .filter(|(_, e)| e.tag == PdfTag::Span)
            .collect();
        assert!(
            !span_entries.is_empty(),
            "span inside li should be in semantics"
        );
        for (_, entry) in &span_entries {
            assert_eq!(
                entry.parent,
                Some(lbody_id),
                "span inside li should have lbody_id as parent, not li_id"
            );
        }
    }

    #[test]
    fn walk_semantics_nested_list_structure() {
        let html = "<!DOCTYPE html><html><body>\
            <ul><li><ol><li>nested</li></ol></li></ul>\
            </body></html>";
        let d = build_drawables(html);

        // 2 つの li があるので li_lbl_ids に 2 エントリ
        assert_eq!(d.li_lbl_ids.len(), 2);

        // inner ol の L エントリが存在すること
        let decimal_lists = entries_by_tag(
            &d,
            &PdfTag::L {
                numbering: crate::tagging::ListNumbering::Decimal,
            },
        );
        assert_eq!(decimal_lists.len(), 1, "one ol (Decimal)");
        let (_, inner_ol_parent) = decimal_lists[0];

        // inner ol の parent は outer li の lbody_id であること
        let outer_li_ids: Vec<_> = d
            .li_lbl_ids
            .keys()
            .copied()
            .filter(|&id| d.li_lbody_ids.get(&id).copied() == inner_ol_parent)
            .collect();
        assert_eq!(
            outer_li_ids.len(),
            1,
            "inner ol parent should be outer li's lbody"
        );
    }

    #[test]
    fn dom_to_drawables_records_alt_text_on_figure() {
        let figure_alt = |html: &str| {
            let d = build_drawables(html);
            let figures: Vec<_> = d
                .semantics
                .values()
                .filter(|e| e.tag == PdfTag::Figure)
                .collect();
            assert_eq!(figures.len(), 1);
            figures[0].alt_text.clone()
        };

        assert_eq!(
            figure_alt(
                "<!DOCTYPE html><html><body><img src='a.png' alt='photo of cat'></body></html>"
            )
            .as_deref(),
            Some("photo of cat"),
            "alt text should be captured"
        );
        assert_eq!(
            figure_alt("<!DOCTYPE html><html><body><img src='a.png' alt=''></body></html>")
                .as_deref(),
            Some(""),
            "empty alt should be Some(\"\")"
        );
        assert_eq!(
            figure_alt("<!DOCTYPE html><html><body><img src='a.png'></body></html>"),
            None,
            "missing alt should be None"
        );
    }

    #[test]
    fn dom_to_drawables_drops_alt_text_on_invisible_figure() {
        // CSS 2 §11.2 + WAI-ARIA: `visibility: hidden` / `collapse`
        // excludes the subtree from the accessibility tree (Chromium /
        // Firefox agreement). The Figure tag's `/Alt` attribute is an
        // accessibility payload, so an invisible <img> must not surface
        // its `alt` text through it — same regression class as the
        // heading `/T` gate (heading_title_of in render.rs).
        let figure_alt = |html: &str| {
            let d = build_drawables(html);
            let figures: Vec<_> = d
                .semantics
                .values()
                .filter(|e| e.tag == PdfTag::Figure)
                .collect();
            assert_eq!(figures.len(), 1);
            figures[0].alt_text.clone()
        };

        assert_eq!(
            figure_alt(
                "<!DOCTYPE html><html><body>\
                 <img src='a.png' alt='hidden secret' style='visibility:hidden'>\
                 </body></html>"
            ),
            None,
            "visibility:hidden should drop the alt payload"
        );
        assert_eq!(
            figure_alt(
                "<!DOCTYPE html><html><body>\
                 <img src='a.png' alt='collapsed secret' style='visibility:collapse'>\
                 </body></html>"
            ),
            None,
            "visibility:collapse should drop the alt payload"
        );
    }

    // ── walk_semantics: <th scope> attribute handling ─────────────────────

    #[test]
    fn walk_semantics_th_scope_row_overrides_default() {
        // <th scope="row"> must produce TableHeaderScope::Row, not the
        // default Both that classify_element initialises.
        let html = "<!DOCTYPE html><html><body>\
            <table><tr>\
                <th scope=\"row\">Row header</th>\
                <td>data</td>\
            </tr></table>\
            </body></html>";
        let d = build_drawables(html);
        let row_ths = entries_by_tag(
            &d,
            &PdfTag::Th {
                scope: crate::tagging::TableHeaderScope::Row,
            },
        );
        assert_eq!(row_ths.len(), 1, "one th with scope=row");
        let both_ths = entries_by_tag(
            &d,
            &PdfTag::Th {
                scope: crate::tagging::TableHeaderScope::Both,
            },
        );
        assert_eq!(
            both_ths.len(),
            0,
            "no default-scope th when scope=row is set"
        );
    }

    #[test]
    fn walk_semantics_th_scope_col_overrides_default() {
        // <th scope="col"> must produce TableHeaderScope::Column.
        let html = "<!DOCTYPE html><html><body>\
            <table><tr>\
                <th scope=\"col\">Col header 1</th>\
                <th scope=\"column\">Col header 2</th>\
            </tr></table>\
            </body></html>";
        let d = build_drawables(html);
        let col_ths = entries_by_tag(
            &d,
            &PdfTag::Th {
                scope: crate::tagging::TableHeaderScope::Column,
            },
        );
        assert_eq!(col_ths.len(), 2, "two th with scope=col/column");
    }

    #[test]
    fn walk_semantics_th_unrecognised_scope_falls_back_to_both() {
        // An unrecognised scope value (e.g. "invalid") produces the Both
        // fallback from TableHeaderScope::from_html.
        let html = "<!DOCTYPE html><html><body>\
            <table><tr>\
                <th scope=\"invalid\">Group header</th>\
            </tr></table>\
            </body></html>";
        let d = build_drawables(html);
        let both_ths = entries_by_tag(
            &d,
            &PdfTag::Th {
                scope: crate::tagging::TableHeaderScope::Both,
            },
        );
        assert_eq!(both_ths.len(), 1, "unrecognised scope falls back to Both");
    }

    // ── walk_semantics: list-style-type CSS override ──────────────────────

    #[test]
    fn walk_semantics_list_style_type_circle_maps_to_circle() {
        // <ul style="list-style-type:circle"> must override the default Disc
        // numbering that classify_element("ul") sets.
        let html = "<!DOCTYPE html><html><body>\
            <ul style=\"list-style-type:circle\"><li>item</li></ul>\
            </body></html>";
        let d = build_drawables(html);
        let circle_lists = entries_by_tag(
            &d,
            &PdfTag::L {
                numbering: crate::tagging::ListNumbering::Circle,
            },
        );
        assert_eq!(circle_lists.len(), 1, "one ul with Circle numbering");
        let disc_lists = entries_by_tag(
            &d,
            &PdfTag::L {
                numbering: crate::tagging::ListNumbering::Disc,
            },
        );
        assert_eq!(disc_lists.len(), 0, "no Disc list when circle is set");
    }

    #[test]
    fn walk_semantics_list_style_type_square_maps_to_square() {
        let html = "<!DOCTYPE html><html><body>\
            <ul style=\"list-style-type:square\"><li>item</li></ul>\
            </body></html>";
        let d = build_drawables(html);
        let square_lists = entries_by_tag(
            &d,
            &PdfTag::L {
                numbering: crate::tagging::ListNumbering::Square,
            },
        );
        assert_eq!(square_lists.len(), 1, "one ul with Square numbering");
    }

    #[test]
    fn walk_semantics_list_style_type_lower_alpha_maps_to_lower_alpha() {
        let html = "<!DOCTYPE html><html><body>\
            <ol style=\"list-style-type:lower-alpha\"><li>a</li></ol>\
            </body></html>";
        let d = build_drawables(html);
        let alpha_lists = entries_by_tag(
            &d,
            &PdfTag::L {
                numbering: crate::tagging::ListNumbering::LowerAlpha,
            },
        );
        assert_eq!(alpha_lists.len(), 1, "one ol with LowerAlpha numbering");
    }

    #[test]
    fn walk_semantics_list_style_type_upper_alpha_maps_to_upper_alpha() {
        let html = "<!DOCTYPE html><html><body>\
            <ol style=\"list-style-type:upper-alpha\"><li>A</li></ol>\
            </body></html>";
        let d = build_drawables(html);
        let alpha_lists = entries_by_tag(
            &d,
            &PdfTag::L {
                numbering: crate::tagging::ListNumbering::UpperAlpha,
            },
        );
        assert_eq!(alpha_lists.len(), 1, "one ol with UpperAlpha numbering");
    }

    #[test]
    fn walk_semantics_list_style_type_unhandled_maps_to_none() {
        // lower-greek is a CSS keyword Stylo/servo recognises (it is in servo's
        // single_keyword list) but is NOT in our explicit match arms, so it hits
        // `_ => ListNumbering::None`. lower-roman is NOT in servo's list, so
        // the inline style is rejected and the UA-stylesheet default takes over.
        let html = "<!DOCTYPE html><html><body>\
            <ol style=\"list-style-type:lower-greek\"><li>α</li></ol>\
            </body></html>";
        let d = build_drawables(html);
        let none_lists = entries_by_tag(
            &d,
            &PdfTag::L {
                numbering: crate::tagging::ListNumbering::None,
            },
        );
        assert_eq!(
            none_lists.len(),
            1,
            "lower-greek maps to ListNumbering::None"
        );
    }
}

#[cfg(test)]
mod debug_print_tree_tests {
    //! Tests that directly exercise `debug_print_tree`.
    //! Calling the function directly with a parsed `BaseDocument` avoids
    //! process-global env-var mutation and is safe under the parallel test
    //! harness (no `set_var` / `remove_var`, no mutex needed).

    use crate::units::F32Units;
    use std::ops::Deref;

    fn parsed_doc(html: &str) -> blitz_html::HtmlDocument {
        crate::blitz_adapter::parse_and_layout(
            html,
            595.0_f32.as_px(),
            842.0_f32.as_px(),
            &[],
            true,
        )
    }

    #[test]
    fn debug_print_tree_traverses_dom_without_panic() {
        // Covers the main body of debug_print_tree: all NodeData arms
        // (Element, Text, Comment) and the child-recursion loop.
        let doc = parsed_doc(
            "<!DOCTYPE html><html><body><p>text</p><!-- comment --><div><span>nested</span></div></body></html>",
        );
        let root_id = doc.root_element().id;
        super::debug_print_tree(doc.deref(), root_id, 0);
    }

    #[test]
    fn debug_print_tree_max_depth_guard_returns_early() {
        // Pass depth = MAX_DOM_DEPTH directly so the first line of
        // debug_print_tree hits the early-return guard without building a
        // pathologically deep DOM or running a large-stack thread.
        let doc = parsed_doc("<!DOCTYPE html><html><body><p>x</p></body></html>");
        let root_id = doc.root_element().id;
        super::debug_print_tree(doc.deref(), root_id, crate::MAX_DOM_DEPTH);
    }
}

#[cfg(test)]
mod utility_fn_tests {
    //! Unit tests for pure utility functions in this module.
    //! These exercise branches that the integration tests (semantics_tests,
    //! bookmark_outline_tests) do not reach because they rely on unusual CSS
    //! keyword variants or specific URL schemes.

    use super::*;

    // --- css_text_align_to_parley_alignment ---

    #[test]
    fn text_align_all_variants() {
        use ::style::values::specified::TextAlignKeyword;
        let cases: &[(TextAlignKeyword, parley::Alignment)] = &[
            (TextAlignKeyword::Start, parley::Alignment::Start),
            (TextAlignKeyword::Left, parley::Alignment::Left),
            (TextAlignKeyword::Right, parley::Alignment::Right),
            (TextAlignKeyword::Center, parley::Alignment::Center),
            (TextAlignKeyword::Justify, parley::Alignment::Justify),
            (TextAlignKeyword::End, parley::Alignment::End),
            // Moz* aliases map to their logical equivalents.
            // These keywords can't be produced from normal author CSS in Stylo
            // (they originate from internal browser UA/quirks paths), so the
            // only way to test them is through direct enum construction.
            (TextAlignKeyword::MozCenter, parley::Alignment::Center),
            (TextAlignKeyword::MozLeft, parley::Alignment::Left),
            (TextAlignKeyword::MozRight, parley::Alignment::Right),
        ];
        for &(keyword, expected) in cases {
            assert_eq!(
                css_text_align_to_parley_alignment(keyword),
                expected,
                "keyword {keyword:?} should map to {expected:?}"
            );
        }
    }

    // --- extract_asset_name ---

    #[test]
    fn extract_asset_name_strips_file_scheme() {
        assert_eq!(extract_asset_name("file:///foo/bar.png"), "foo/bar.png");
        assert_eq!(extract_asset_name("file:///"), "");
    }

    #[test]
    fn extract_asset_name_passthrough_non_file_url() {
        assert_eq!(extract_asset_name("logo.png"), "logo.png");
        assert_eq!(
            extract_asset_name("http://example.com/img.png"),
            "http://example.com/img.png"
        );
    }

    // --- layout_in_pt ---

    #[test]
    fn layout_in_pt_converts_px_pt() {
        // 1 CSS px = 0.75 PDF pt, so 4 px → 3 pt, 100 px → 75 pt.
        let layout = taffy::Layout {
            location: taffy::geometry::Point { x: 4.0, y: 8.0 },
            size: taffy::geometry::Size {
                width: 100.0,
                height: 200.0,
            },
            ..taffy::Layout::new()
        };
        let (x, y, w, h) = layout_in_pt(&layout);
        assert_eq!(x, 3.0_f32.as_pt());
        assert_eq!(y, 6.0_f32.as_pt());
        assert_eq!(w, 75.0_f32.as_pt());
        assert_eq!(h, 150.0_f32.as_pt());
    }

    #[test]
    fn layout_in_pt_zero_layout_stays_zero() {
        let layout = taffy::Layout::new();
        let (x, y, w, h) = layout_in_pt(&layout);
        assert_eq!(x, 0.0_f32.as_pt());
        assert_eq!(y, 0.0_f32.as_pt());
        assert_eq!(w, 0.0_f32.as_pt());
        assert_eq!(h, 0.0_f32.as_pt());
    }

    // --- size_in_pt ---

    #[test]
    fn size_in_pt_converts_px_pt() {
        // 80 px → 60 pt, 120 px → 90 pt
        let size = taffy::geometry::Size {
            width: 80.0,
            height: 120.0,
        };
        let (w, h) = size_in_pt(size);
        assert_eq!(w, 60.0_f32.as_pt());
        assert_eq!(h, 90.0_f32.as_pt());
    }

    #[test]
    fn size_in_pt_zero_size_stays_zero() {
        let size = taffy::geometry::Size {
            width: 0.0,
            height: 0.0,
        };
        let (w, h) = size_in_pt(size);
        assert_eq!(w, 0.0_f32.as_pt());
        assert_eq!(h, 0.0_f32.as_pt());
    }

    // --- content_box_from_geometry ---
    //
    // The `Node` / `BlockStyle` projection lives in `compute_content_box`;
    // these tests exercise the pure arithmetic. TRBL order: [0]=top,
    // [1]=right, [2]=bottom, [3]=left.

    fn tf(v: f32) -> crate::units::Pt {
        v.as_pt()
    }

    #[test]
    fn content_box_from_geometry_zero_insets_matches_border_box() {
        let cb = content_box_from_geometry(
            80.0_f32.as_px(),
            120.0_f32.as_px(),
            &[tf(0.0); 4],
            &[tf(0.0); 4],
        );
        assert_eq!(cb.origin_x, 0.0_f32.as_px());
        assert_eq!(cb.origin_y, 0.0_f32.as_px());
        assert_eq!(cb.width, 80.0_f32.as_px());
        assert_eq!(cb.height, 120.0_f32.as_px());
    }

    #[test]
    fn content_box_from_geometry_respects_trbl_index_mapping() {
        // Distinct border and padding per side so any transposition of
        // TRBL indices produces a different origin / width / height.
        // border TRBL = [1, 2, 3, 4] pt, padding TRBL = [5, 6, 7, 8] pt.
        let cb = content_box_from_geometry(
            80.0_f32.as_px(),
            120.0_f32.as_px(),
            &[tf(1.0), tf(2.0), tf(3.0), tf(4.0)],
            &[tf(5.0), tf(6.0), tf(7.0), tf(8.0)],
        );
        // origin_x = left  = border[3] + padding[3] = (4 + 8) pt → Px.
        assert_eq!(cb.origin_x, tf(4.0).in_px() + tf(8.0).in_px());
        // origin_y = top   = border[0] + padding[0] = (1 + 5) pt → Px.
        assert_eq!(cb.origin_y, tf(1.0).in_px() + tf(5.0).in_px());
        // width  = border_w - left - right  = 80px - (4+8)pt.in_px() - (2+6)pt.in_px()
        let left = tf(4.0).in_px() + tf(8.0).in_px();
        let right = tf(2.0).in_px() + tf(6.0).in_px();
        assert_eq!(cb.width, 80.0_f32.as_px() - left - right);
        // height = border_h - top - bottom = 120px - (1+5)pt.in_px() - (3+7)pt.in_px()
        let top = tf(1.0).in_px() + tf(5.0).in_px();
        let bottom = tf(3.0).in_px() + tf(7.0).in_px();
        assert_eq!(cb.height, 120.0_f32.as_px() - top - bottom);
    }

    #[test]
    fn content_box_from_geometry_folds_per_side_bit_identically() {
        // Guards the docstring's "do not fold" rule: summing then
        // converting must be bit-identical to converting-then-summing at
        // the values we actually feed. `Pt` addition uses raw f32 ops so
        // the equivalence is exact for these small integers, but the
        // test locks in the observable equality so a future
        // "cleanup" that changed the order would either have to update
        // the assertion or fail.
        let border = [tf(1.0), tf(2.0), tf(3.0), tf(4.0)];
        let padding = [tf(5.0), tf(6.0), tf(7.0), tf(8.0)];
        let cb = content_box_from_geometry(80.0_f32.as_px(), 120.0_f32.as_px(), &border, &padding);
        // Recompute each side out-of-line matching the callee's exact
        // per-operand `.in_px()` shape.
        let l = border[3].in_px() + padding[3].in_px();
        let t = border[0].in_px() + padding[0].in_px();
        let r = border[1].in_px() + padding[1].in_px();
        let b = border[2].in_px() + padding[2].in_px();
        assert_eq!(cb.origin_x, l);
        assert_eq!(cb.origin_y, t);
        assert_eq!(
            cb.width,
            (80.0_f32.as_px() - l - r).max(crate::units::Px::ZERO)
        );
        assert_eq!(
            cb.height,
            (120.0_f32.as_px() - t - b).max(crate::units::Px::ZERO),
        );
    }

    #[test]
    fn content_box_from_geometry_clamps_to_zero_when_insets_exceed_box() {
        // border_w = 10 px, insets = 100 pt/side border + 100 pt/side padding on left+right
        // → negative content width, must clamp to 0.
        let cb = content_box_from_geometry(
            10.0_f32.as_px(),
            10.0_f32.as_px(),
            &[tf(100.0); 4],
            &[tf(100.0); 4],
        );
        assert_eq!(cb.width, crate::units::Px::ZERO);
        assert_eq!(cb.height, crate::units::Px::ZERO);
    }

    // --- LinkCache::lookup cache hit paths ---
    //
    // Two paths through the cache-hit branch of `lookup` (line 1063) are not
    // reached by integration tests:
    //   line 1064: `let anchor_id = (*cached)?;` — None short-circuit
    //   line 1065: `return self.by_anchor.get(&anchor_id).cloned();` — Some hit
    // Covered here by calling `lookup` twice for the same node id.

    fn find_first_by_tag_in_tests(doc: &BaseDocument, start_id: usize, tag: &str) -> Option<usize> {
        let node = doc.get_node(start_id)?;
        if node
            .element_data()
            .is_some_and(|e| e.name.local.as_ref() == tag)
        {
            return Some(start_id);
        }
        for &c in &node.children {
            if let Some(found) = find_first_by_tag_in_tests(doc, c, tag) {
                return Some(found);
            }
        }
        None
    }

    #[test]
    fn link_cache_second_lookup_hits_cached_none() {
        // First call for a node not inside any <a> inserts None into by_start.
        // Second call finds the cached None and short-circuits at line 1064.
        let doc = crate::blitz_adapter::parse_and_layout(
            "<!DOCTYPE html><html><body><p>no anchor here</p></body></html>",
            595.0_f32.as_px(),
            842.0_f32.as_px(),
            &[],
            false,
        );
        let base: &BaseDocument = doc.deref();
        let root_id = doc.root_element().id;

        let mut cache = LinkCache::default();
        let first = cache.lookup(base, root_id);
        // Second call: cache hit → `(*cached)?` at line 1064 returns None.
        let second = cache.lookup(base, root_id);

        assert!(
            first.is_none(),
            "root element should not be inside an anchor"
        );
        assert!(
            second.is_none(),
            "cached None hit must also return None (line 1064)"
        );
    }

    #[test]
    fn link_cache_second_lookup_returns_cached_arc() {
        // First call for a node inside <a href="…"> resolves and caches the anchor.
        // Second call returns the Arc from by_anchor at line 1065.
        let doc = crate::blitz_adapter::parse_and_layout(
            r#"<!DOCTYPE html><html><body><a href="https://example.com"><span>link</span></a></body></html>"#,
            595.0_f32.as_px(),
            842.0_f32.as_px(),
            &[],
            false,
        );
        let base: &BaseDocument = doc.deref();
        let root_id = doc.root_element().id;
        let span_id = find_first_by_tag_in_tests(base, root_id, "span")
            .expect("<span> should exist inside <a>");

        let mut cache = LinkCache::default();
        let first = cache.lookup(base, span_id);
        // Second call: cache hit → returns Arc from by_anchor at line 1065.
        let second = cache.lookup(base, span_id);

        assert!(
            first.is_some(),
            "span inside <a href> should resolve to Some link"
        );
        assert!(
            second.is_some(),
            "cached anchor hit must also return Some link (line 1065)"
        );
        assert!(
            Arc::ptr_eq(first.as_ref().unwrap(), second.as_ref().unwrap()),
            "both calls must return the same Arc (memoization invariant)"
        );
    }

    // --- get_text_color fallback ---
    //
    // Production callers always pass valid, styled node ids, so the fallback
    // path at mod.rs:1110 (when `doc.get_node` returns None) is only reachable
    // via an out-of-range id. Tested here directly on the private function.

    #[test]
    fn get_text_color_falls_back_to_black_for_missing_node() {
        let doc = crate::blitz_adapter::parse_and_layout(
            "<!DOCTYPE html><html><body><p>text</p></body></html>",
            595.0_f32.as_px(),
            842.0_f32.as_px(),
            &[],
            false,
        );
        use std::ops::Deref;
        let base: &BaseDocument = doc.deref();
        assert_eq!(
            get_text_color(base, usize::MAX),
            [0, 0, 0, 255],
            "get_text_color must return opaque black for an out-of-range node id"
        );
    }
}

#[cfg(test)]
mod edge_case_tests {
    //! Tests for defensive guards and edge cases in convert/mod.rs:
    //! MAX_DOM_DEPTH truncation and empty/whitespace id="" attributes.
    //! These exercise branches that normal documents never reach but that
    //! protect against adversarial or malformed HTML.

    use std::ops::DerefMut;

    use crate::tagging::PdfTag;
    use crate::units::F32Units;

    fn build_drawables(html: &str) -> crate::drawables::Drawables {
        let mut doc = crate::blitz_adapter::parse_and_layout(
            html,
            595.0_f32.as_px(),
            842.0_f32.as_px(),
            &[],
            true,
        );
        let column_styles = crate::blitz_adapter::extract_column_style_table(&doc, &[]);
        let multicol_geometry = crate::multicol_layout::run_pass(doc.deref_mut(), &column_styles);
        let pagination_geometry = crate::pagination_layout::run_pass(doc.deref_mut(), 842.0);
        let running_store = crate::gcpm::running::RunningElementStore::new();
        let mut ctx = super::ConvertContext {
            running_store: &running_store,
            assets: None,
            font_cache: Default::default(),
            string_set_by_node: Default::default(),
            counter_ops_by_node: Default::default(),
            bookmark_by_node: Default::default(),
            column_styles,
            multicol_geometry,
            pagination_geometry,
            capture_inline: true,
            link_cache: Default::default(),
            viewport_size_px: Some((595.0, 842.0)),
        };
        super::dom_to_drawables(&doc, &mut ctx)
    }

    // --- MAX_DOM_DEPTH guard in convert_node and walk_semantics ---

    #[test]
    fn deeply_nested_html_does_not_panic_and_truncates_at_max_depth() {
        // MAX_DOM_DEPTH = 512. Build HTML with 560 levels of nesting so
        // both convert_node (line 333) and walk_semantics (line 401) hit
        // their depth guards. The render must complete without panicking,
        // shallow entries must be present, and elements past the depth cap
        // must NOT appear in drawables (verifying the guard actually fires).
        //
        // Sentinel placement: div at index 510.
        //   Depth from <html>: html=0, body=1, div[0]=2, …, div[510]=512.
        //   convert_node's guard fires at depth >= MAX_DOM_DEPTH (512), so
        //   div[510] is the *first* element NOT processed by convert_node.
        //   Removing convert_node's guard makes div[510] appear in
        //   block_styles, failing the assertion below.
        //
        //   Note: positioned::walk_children_into_drawables has its own
        //   independent guard at the same threshold (positioned.rs:25-27).
        //   That guard fires on the *parent's* depth, so when convert_node's
        //   guard is absent, div[510] is still processed (walk_children was
        //   called with depth=511) but div[511]+ are blocked by walk_children.
        //   The sentinel at div[510] therefore targets convert_node's guard
        //   specifically, not walk_children's backup guard.
        //
        // Run in a thread with a large stack because the Blitz/Taffy parse
        // + layout pipelines recurse through the DOM tree before fulgur's
        // depth guard triggers.
        let mut html = String::from("<!DOCTYPE html><html><body>");
        for i in 0..560 {
            if i == 510 {
                html.push_str("<div id=\"beyond-depth-limit\">");
            } else {
                html.push_str("<div>");
            }
        }
        html.push_str("deep text");
        for _ in 0..560 {
            html.push_str("</div>");
        }
        html.push_str("</body></html>");

        let d = std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024) // 64 MiB: blitz/taffy recurse before fulgur's guard fires
            .spawn(move || build_drawables(&html))
            .expect("thread spawn")
            .join()
            .expect("thread did not panic");

        // Shallow entries (before the depth cap) must be recorded.
        assert!(
            !d.block_styles.is_empty(),
            "shallow block entries must be recorded even with deep nesting"
        );
        // The element beyond MAX_DOM_DEPTH must not appear in any drawable map,
        // confirming the depth guard in convert_node / walk_semantics fires.
        let deep_in_blocks = d
            .block_styles
            .values()
            .any(|e| e.id.as_ref().map(|s| s.as_str()) == Some("beyond-depth-limit"));
        let deep_in_paras = d
            .paragraphs
            .values()
            .any(|e| e.id.as_ref().map(|s| s.as_str()) == Some("beyond-depth-limit"));
        assert!(
            !deep_in_blocks && !deep_in_paras,
            "element at depth > MAX_DOM_DEPTH must be absent from block_styles and paragraphs"
        );
        // Verify that walk_semantics also respects the depth cap.
        // walk_semantics starts from <body> at depth 0, so it processes
        // exactly MAX_DOM_DEPTH - 1 = 511 nested <div> elements before the
        // guard fires (div[0] at depth 1 … div[510] at depth 511; div[511]
        // at depth 512 >= MAX_DOM_DEPTH is skipped). Use strict `<` to
        // detect an off-by-one regression where the guard is relaxed from
        // `>= MAX_DOM_DEPTH` to `> MAX_DOM_DEPTH` — that would let div[511]
        // through, producing MAX_DOM_DEPTH entries and silently passing a
        // `<=` comparison. (Note: convert_node starts from <html> at depth 0,
        // so it truncates 2 levels earlier — the off-by-2 is intentional and
        // NOT a bug in walk_semantics.)
        let div_sem_count = d
            .semantics
            .values()
            .filter(|e| e.tag == PdfTag::Div)
            .count();
        assert!(
            div_sem_count < crate::MAX_DOM_DEPTH,
            "walk_semantics depth guard failed: {} Div entries in semantics, expected < {}",
            div_sem_count,
            crate::MAX_DOM_DEPTH
        );
    }

    // --- extract_block_id: empty id="" attribute ---

    #[test]
    fn empty_id_attribute_is_not_stored_in_block_entry() {
        // id="" trims to empty; extract_block_id must return None rather
        // than storing an empty Arc<String>. Use trim().is_empty() in the
        // filter so a regression that stores the untrimmed value is caught.
        // Use a border to force block entry creation so we can check both
        // block and paragraph id fields.
        let html = "<!DOCTYPE html><html><body>\
            <div id=\"\" style=\"border:1px solid black\">content with empty id</div>\
            <div id=\"valid-id\" style=\"border:1px solid red\">content with valid id</div>\
            </body></html>";

        let d = build_drawables(html);

        // No entry in block_styles or paragraphs should carry an empty/blank id.
        let empty_block_ids: Vec<_> = d
            .block_styles
            .values()
            .filter(|e| e.id.as_deref().map(|s| s.trim().is_empty()) == Some(true))
            .collect();
        assert!(
            empty_block_ids.is_empty(),
            "extract_block_id must not store empty id strings in block entries; found {}",
            empty_block_ids.len()
        );
        let empty_para_ids: Vec<_> = d
            .paragraphs
            .values()
            .filter(|e| e.id.as_deref().map(|s| s.trim().is_empty()) == Some(true))
            .collect();
        assert!(
            empty_para_ids.is_empty(),
            "extract_block_id must not store empty id strings in paragraph entries; found {}",
            empty_para_ids.len()
        );

        // The valid id must appear in at least one block or paragraph entry.
        let valid_block = d
            .block_styles
            .values()
            .any(|e| e.id.as_ref().map(|s| s.as_str()) == Some("valid-id"));
        let valid_para = d
            .paragraphs
            .values()
            .any(|e| e.id.as_ref().map(|s| s.as_str()) == Some("valid-id"));
        assert!(
            valid_block || valid_para,
            "valid-id should be stored in at least one block or paragraph entry"
        );
    }

    #[test]
    fn whitespace_only_id_attribute_is_not_stored() {
        // id="   " (spaces only) also trims to empty and must return None.
        // Use trim().is_empty() so a regression storing the untrimmed "   "
        // is detected. A <p> is an inline root, so its id lands in d.paragraphs.
        let html = "<!DOCTYPE html><html><body><p id=\"   \">paragraph</p></body></html>";

        let d = build_drawables(html);

        let bad_para_ids: Vec<_> = d
            .paragraphs
            .values()
            .filter(|e| e.id.as_deref().map(|s| s.trim().is_empty()) == Some(true))
            .collect();
        assert!(
            bad_para_ids.is_empty(),
            "whitespace-only id must not be stored in paragraph entries; found {}",
            bad_para_ids.len()
        );
        let bad_block_ids: Vec<_> = d
            .block_styles
            .values()
            .filter(|e| e.id.as_deref().map(|s| s.trim().is_empty()) == Some(true))
            .collect();
        assert!(
            bad_block_ids.is_empty(),
            "whitespace-only id must not be stored in block entries; found {}",
            bad_block_ids.len()
        );
    }
}
