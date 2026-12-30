//! Every letter a glyph stands for must reach the PDF, or text extraction,
//! search, copy and screen readers lose it.
//!
//! Parley gives all the glyphs of a multi-letter cluster (a ligature such as
//! `fi`, or an Arabic letter with its marks) to one cluster and none to the
//! others. In right-to-left text that cluster is the last letter in logical
//! order, so a glyph run must take its letters from the clusters before it.
//!
//! Run with:
//!   cargo test -p fulgur --test cluster_text_test

use fulgur::paragraph::LineItem;
use fulgur::{AssetBundle, Engine, LayoutOutput};
use std::path::PathBuf;

const MUHAMMAD: &str = "مُحَمَّد";

fn engine() -> Engine {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut assets = AssetBundle::default();
    for font in [
        manifest.join("tests/fixtures/fonts/NotoNaskhArabic-Regular-subset.ttf"),
        manifest.join("../../examples/.fonts/NotoSans-Regular.ttf"),
    ] {
        assets
            .add_font_file(&font)
            .unwrap_or_else(|e| panic!("failed to load {}: {e}", font.display()));
    }
    assets.add_css("body { font-family: 'Noto Naskh Arabic', 'Noto Sans'; font-size: 16px; }");
    Engine::builder().assets(assets).system_fonts(false).build()
}

fn layout(html: &str) -> LayoutOutput {
    engine().layout(html).expect("layout should succeed")
}

/// The letters of each paragraph that no glyph carries.
fn letters_without_glyph(layout: &LayoutOutput) -> Vec<String> {
    let mut missing = Vec::new();
    let mut saw_text = false;
    for paragraph in layout.drawables.paragraphs.values() {
        let mut text = None;
        let mut covered = Vec::new();
        for line in &paragraph.lines {
            for item in &line.items {
                if let LineItem::Text(run) = item {
                    let text: &str = text.get_or_insert_with(|| run.text.clone());
                    covered.resize(text.len(), false);
                    for glyph in &run.glyphs {
                        covered[glyph.text_range.clone()].fill(true);
                    }
                }
            }
        }
        if let Some(text) = text {
            saw_text |= !text.trim().is_empty();
            missing.extend(
                text.char_indices()
                    .filter(|(i, c)| !c.is_whitespace() && !covered[*i])
                    .map(|(_, c)| c.to_string()),
            );
        }
    }
    assert!(saw_text, "layout produced no non-whitespace text runs");
    missing
}

/// The `/ActualText` strings of the first page's content stream.
fn actual_texts(pdf: &[u8]) -> Vec<String> {
    let doc = lopdf::Document::load_mem(pdf).expect("parse pdf");
    let page = *doc.get_pages().values().next().expect("one page");
    let content =
        lopdf::content::Content::decode(&doc.get_page_content(page)).expect("decode content");
    content
        .operations
        .iter()
        .filter(|op| op.operator == "BDC")
        .filter_map(|op| op.operands.get(1)?.as_dict().ok()?.get(b"ActualText").ok())
        .filter_map(|text| text.as_str().ok())
        .map(|bytes| {
            let units: Vec<u16> = bytes
                .strip_prefix(&[0xFE, 0xFF])
                .unwrap_or(bytes)
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_be_bytes(*pair))
                .collect();
            String::from_utf16_lossy(&units)
        })
        .collect()
}

#[test]
fn arabic_marks_keep_their_base_letters() {
    let layout = layout(&format!("<p dir=\"rtl\">{MUHAMMAD}</p>"));
    assert_eq!(letters_without_glyph(&layout), Vec::<String>::new());
}

#[test]
fn ligatures_keep_all_their_letters() {
    let layout = layout("<p>office affluent Workflow</p>");
    assert_eq!(letters_without_glyph(&layout), Vec::<String>::new());
}

/// The text of every glyph whose letters mix Latin and Arabic.
fn glyphs_across_scripts(layout: &LayoutOutput) -> Vec<String> {
    layout
        .drawables
        .paragraphs
        .values()
        .flat_map(|paragraph| &paragraph.lines)
        .flat_map(|line| &line.items)
        .filter_map(|item| match item {
            LineItem::Text(run) => Some(run),
            _ => None,
        })
        .flat_map(|run| {
            run.glyphs
                .iter()
                .map(|glyph| run.text[glyph.text_range.clone()].to_string())
        })
        .filter(|text| text.chars().any(|c| c.is_ascii()) && !text.is_ascii())
        .collect()
}

#[test]
fn right_to_left_cluster_stops_at_a_left_to_right_run() {
    let layout = layout(&format!(
        "<p dir=\"rtl\">{MUHAMMAD} office staff{MUHAMMAD}</p>"
    ));
    assert_eq!(letters_without_glyph(&layout), Vec::<String>::new());
    assert_eq!(glyphs_across_scripts(&layout), Vec::<String>::new());
}

#[test]
fn pdf_actual_text_carries_base_letter_and_marks() {
    let pdf = engine()
        .render(&format!("<p dir=\"rtl\">{MUHAMMAD}</p>"))
        .expect("render");
    let texts = actual_texts(&pdf);
    for cluster in ["مُ", "مَّ"] {
        assert!(
            texts.iter().any(|text| text == cluster),
            "no /ActualText {cluster:?} in {texts:?}"
        );
    }
}
