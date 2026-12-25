//! Integration tests: end-to-end rendering with bookmarks enabled.

mod support;
use fulgur::asset::AssetBundle;
use fulgur::{Engine, PageSize};
use support::outline_entries;

fn render_with_bookmarks(html: &str, bookmarks: bool) -> Vec<u8> {
    let engine = Engine::builder()
        .page_size(PageSize::A4)
        .bookmarks(bookmarks)
        .build();
    engine.render(html).expect("render ok")
}

#[test]
fn bookmarks_disabled_produces_no_outline_marker() {
    let html = r#"<html><body><h1>A</h1><h2>B</h2></body></html>"#;
    let mut pdf = support::open_pdf(render_with_bookmarks(html, false));
    assert!(
        pdf.root_handle()
            .unwrap()
            .try_get_key(b"/Outlines")
            .unwrap()
            .is_null()
    );
    assert!(!pdf.any_warnings());
}

#[test]
fn bookmarks_enabled_emits_outline_with_heading_titles() {
    let html = r#"<html><body><h1>Chapter One</h1><p>Body</p><h2>Section</h2></body></html>"#;
    assert_eq!(
        outline_entries(render_with_bookmarks(html, true)),
        [(1, "Chapter One".into()), (2, "Section".into())]
    );
}

/// The default stylesheet creates a bookmark for an h1.
#[test]
fn end_to_end_h1_gets_bookmark_via_ua_css() {
    let html = r#"<html><body><h1>Title</h1></body></html>"#;
    let pdf = render_with_bookmarks(html, true);
    assert_eq!(outline_entries(pdf), [(1, "Title".into())]);
}

/// Helper: build an Engine with author CSS delivered via AssetBundle.
///
/// Uses `AssetBundle::add_css` — the canonical channel for library callers.
/// See `bookmarks_via_inline_style_block` for the inline-`<style>` variant.
fn engine_with_css(css: &str) -> Engine {
    let mut assets = AssetBundle::new();
    assets.add_css(css);
    Engine::builder()
        .page_size(PageSize::A4)
        .bookmarks(true)
        .assets(assets)
        .build()
}

/// Author CSS with `bookmark-level: none` on `h1` should override the UA
/// stylesheet's automatic h1 bookmark and suppress the entry entirely.
#[test]
fn author_css_can_suppress_h1_bookmark() {
    let engine = engine_with_css("h1 { bookmark-level: none; }");
    let html = r#"<html><body><h1>Hidden</h1></body></html>"#;
    let pdf = engine.render(html).expect("render ok");
    assert!(outline_entries(pdf).is_empty());
}

/// Author CSS can bookmark arbitrary elements (not just headings) via a
/// class selector, composing `bookmark-level`, literal strings, and
/// `attr()` in `bookmark-label`.
#[test]
fn custom_css_bookmarks_arbitrary_element() {
    let engine =
        engine_with_css(r#".ch { bookmark-level: 1; bookmark-label: "Ch. " attr(data-num); }"#);
    let html = r#"<html><body>
        <div class="ch" data-num="1">first</div>
        <div class="ch" data-num="2">second</div>
    </body></html>"#;
    let pdf = engine.render(html).expect("render ok");
    assert_eq!(
        outline_entries(pdf),
        [(1, "Ch. 1".into()), (1, "Ch. 2".into())]
    );
}

/// A custom level-two bookmark belongs underneath the heading.
#[test]
fn mixed_h1_and_custom_aside_produce_nested_outline() {
    let engine = engine_with_css(".aside { bookmark-level: 2; bookmark-label: attr(data-title); }");
    let html = r#"<html><body>
        <h1>Chapter</h1>
        <div class="aside" data-title="Note">body</div>
    </body></html>"#;
    let pdf = engine.render(html).expect("render ok");
    assert_eq!(
        outline_entries(pdf),
        [(1, "Chapter".into()), (2, "Note".into())]
    );
}

/// An unset counter must preserve the remaining label content.
#[test]
fn counter_in_bookmark_label_does_not_panic() {
    let engine = engine_with_css(r#"h1 { bookmark-label: counter(chapter) " " content(); }"#);
    let html = r#"<html><body><h1>Intro</h1></body></html>"#;
    let pdf = engine.render(html).expect("render ok");
    let titles = outline_entries(pdf);
    assert_eq!(titles.len(), 1);
    assert_eq!(titles[0].0, 1);
    assert!(titles[0].1.ends_with("Intro"), "{titles:?}");
}

/// When a rule declares `bookmark-level` without `bookmark-label`, the
/// label must fall back to the element's text content (equivalent to
/// `content()`). This guards the Phase 3 fallback path end-to-end.
#[test]
fn level_only_falls_back_to_element_text() {
    let engine = engine_with_css(".aside { bookmark-level: 2; }");
    let html = r#"<html><body>
        <div class="aside">Text Content</div>
    </body></html>"#;
    let pdf = engine.render(html).expect("render ok");
    assert_eq!(outline_entries(pdf), [(1, "Text Content".into())]);
}

/// Inline `<style>` blocks are supported since fulgur-mq5 — verify that
/// `bookmark-level` delivered via `<style>` produces an outline entry.
#[test]
fn bookmarks_via_inline_style_block() {
    let html = r#"<!doctype html><html><head>
        <style>
            aside { bookmark-level: 1; bookmark-label: "Sidebar"; }
        </style>
    </head><body>
        <aside>My sidebar</aside>
        <p>Some body text.</p>
    </body></html>"#;

    let engine = Engine::builder().bookmarks(true).build();
    let pdf = engine.render(html).expect("render");
    assert_eq!(outline_entries(pdf), [(1, "Sidebar".into())]);
}

#[test]
fn metadata_title_is_not_a_bookmark() {
    let pdf = Engine::builder()
        .title("Report")
        .bookmarks(false)
        .build()
        .render("<!doctype html><body>Summary</body>")
        .unwrap();
    assert!(outline_entries(pdf).is_empty());
}

#[test]
fn japanese_bookmarks_keep_order_and_depth() {
    use fulgur::{Backend, EngineExt};
    let html = "<!doctype html><style>body{font-family:'Noto Sans JP'} h1,h2{font-weight:400} h2,h2+h1{break-before:page}</style><body><h1>春の記録</h1><h2>鶴の観察</h2><h1>夏の記録</h1></body>";
    let mut assets = AssetBundle::new();
    assets
        .add_font_file(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/.fonts/NotoSansJP-Regular.otf"
        ))
        .unwrap();
    let engine = Engine::builder()
        .assets(assets)
        .system_fonts(false)
        .template("outline.html", html)
        .bookmarks(true)
        .build();
    let check = |bytes| {
        assert_eq!(
            support::outline_targets(bytes),
            [
                (1, "春の記録".into(), 1),
                (2, "鶴の観察".into(), 2),
                (1, "夏の記録".into(), 3)
            ]
        )
    };
    check(engine.render_html_with(Backend::Blitz, html).unwrap());
    #[cfg(feature = "raikiri")]
    {
        check(engine.render_html_with(Backend::Raikiri, html).unwrap());
        check(
            engine
                .render_template_streaming_with(Backend::Raikiri)
                .unwrap(),
        );
        let mut out = Vec::new();
        engine
            .render_template_streaming_to_with(Backend::Raikiri, &mut out)
            .unwrap();
        check(out);
    }
}
