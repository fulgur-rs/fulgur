mod support;
use support::content_stream::page_ops;

use fulgur::config::PageSize;
use fulgur::{AssetBundle, Engine};
use std::path::PathBuf;

fn render_example(name: &str) -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples")
        .join(name);
    let html = std::fs::read_to_string(root.join("index.html")).unwrap();

    // The file size includes both font subsets. Keep the budget independent
    // of which sans-serif faces happen to be installed on the test host.
    let mut assets = AssetBundle::default();
    for file in ["NotoSans-Regular.ttf", "NotoSans-Bold.ttf"] {
        assets
            .add_font_file(root.join("../.fonts").join(file))
            .unwrap();
    }
    assets.add_css("body { font-family: 'Noto Sans' !important; }");
    let engine = Engine::builder()
        .page_size(PageSize::A4)
        .system_fonts(false)
        .assets(assets)
        .base_path(root)
        .build();

    engine.render(&html).expect("render should succeed")
}

#[test]
fn table_header_uses_rect_for_uniform_borders() {
    let pdf = render_example("table-header");
    let size = pdf.len();
    let counts = page_ops(pdf);

    assert!(counts.bt > 0, "table text was not rendered");
    // Thresholds are measured baseline × ~1.2 safety margin. A regression
    // that disables the rect branch pushes m+l back to ~1500.
    assert!(counts.m < 220, "got m={} l={}", counts.m, counts.l);
    assert!(
        counts.m + counts.l < 800,
        "got m={} l={}",
        counts.m,
        counts.l,
    );
    // Repeated graphics state and paths can compress well. Budget the
    // decoded page content separately (about 53 kB with bundled fonts).
    assert!(
        counts.decoded_bytes < 64_000,
        "decoded page content {} B",
        counts.decoded_bytes,
    );
    assert!(size < 44_032, "PDF size {size} B");
}

#[test]
fn dashed_uniform_border_keeps_per_edge_phase() {
    // Per-edge stroking keeps each edge's dash phase starting at the edge
    // origin, matching how browsers draw CSS dashed borders. Collapsing to
    // a single closed rect path would run the dash phase around the full
    // perimeter and break corner symmetry.
    let html = r#"
        <html><head><style>
            .b { width: 200px; height: 100px; border: 3px dashed #333; }
        </style></head><body><div class="b"></div></body></html>
    "#;

    let engine = Engine::builder().page_size(PageSize::A4).build();
    let pdf = engine.render(html).unwrap();

    let counts = page_ops(pdf);

    assert!(
        counts.m >= 4 && counts.l >= 4,
        "dashed borders must stay on 4-line path for CSS per-edge phase conformance, got m={} l={}",
        counts.m,
        counts.l,
    );
}

#[test]
fn double_uniform_border_uses_two_rects() {
    let html = r#"
        <html><head><style>
            .b { width: 200px; height: 100px; border: 9px double #444; }
        </style></head><body><div class="b"></div></body></html>
    "#;

    let engine = Engine::builder().page_size(PageSize::A4).build();
    let pdf = engine.render(html).unwrap();

    let counts = page_ops(pdf);

    // Each concentric rectangle can use a closed path or a single `re`.
    assert!(
        counts.m <= 2 && counts.l <= 6 && counts.re <= 2,
        "expected at most 2 rect subpaths, got m={} l={} re={}",
        counts.m,
        counts.l,
        counts.re,
    );
    assert!(
        counts.m + counts.re >= 2,
        "expected 2 rect subpaths (m or re >= 2 total), got m={} re={}",
        counts.m,
        counts.re,
    );
}

#[test]
fn double_uniform_border_below_3px_falls_back_to_solid() {
    // CSS Backgrounds L3: computed border-width < 3 の double は solid で描く。
    // rect fast path (draw_block_border の Double 分岐) が < 3px のとき
    // 2 本の hairline を emit せず、solid と同じ 1 本の rect 経路になるかを確認する。
    let html = r#"
        <html><head><style>
            .b { width: 200px; height: 100px; border: 2px double #444; }
        </style></head><body><div class="b"></div></body></html>
    "#;

    let engine = Engine::builder().page_size(PageSize::A4).build();
    let pdf = engine.render(html).unwrap();

    let counts = page_ops(pdf);

    // Solid と同じく 1 本の rect subpath のみ許容。2 本なら未修正。
    assert!(
        counts.m + counts.re == 1,
        "double < 3px should collapse to single solid rect, got m={} re={}",
        counts.m,
        counts.re,
    );
}

#[test]
fn double_per_edge_below_3px_falls_back_to_solid() {
    // non-uniform 境界（幅不一致）で rect fast path を避け、
    // draw_border_line の Double arm を通す経路。
    // < 3px のとき hairline 2 本ではなく単一 solid stroke になるか検証する。
    let html = r#"
        <html><head><style>
            .b {
                width: 200px;
                height: 100px;
                border-style: double;
                border-top-width: 2px;
                border-right-width: 4px;
                border-bottom-width: 2px;
                border-left-width: 4px;
                border-color: #444;
            }
        </style></head><body><div class="b"></div></body></html>
    "#;

    let engine = Engine::builder().page_size(PageSize::A4).build();
    let pdf = engine.render(html).unwrap();

    let counts = page_ops(pdf);

    // 修正前: 4 辺とも double で 2 本ずつ = 8 本の線 (m=8)。
    // 修正後: top/bottom (2px) は solid fallback で 1 本ずつ = 2 本、
    //         left/right (4px) は double のまま 2 本ずつ = 4 本、合計 6 本。
    // m <= 6 で未修正状態と区別できる。
    eprintln!("per-edge double: m={} l={}", counts.m, counts.l);
    assert!(
        counts.m <= 6,
        "double < 3px per-edge should reduce stroke count, got m={} l={}",
        counts.m,
        counts.l,
    );
}
