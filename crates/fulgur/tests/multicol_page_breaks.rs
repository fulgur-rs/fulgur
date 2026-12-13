//! Multicol containers at page breaks, and page boxes of right-to-left
//! documents, checked on the laid-out geometry.

use fulgur::Engine;
use fulgur::engine::LayoutOutput;

/// Lay out `body` on pages with a 300 x 200 CSS px content box.
fn layout(css: &str, body: &str) -> LayoutOutput {
    Engine::builder()
        .build()
        .layout(&format!(
            "<!DOCTYPE html><html><head><style>\
             @page {{ size: 300px 200px; margin: 0 }} body {{ margin: 0 }}\
             {css}</style></head><body>{body}</body></html>"
        ))
        .expect("layout")
}

/// `(page, y, height)` in CSS px of the fragments of the block `id`.
fn fragments(out: &LayoutOutput, id: &str) -> Vec<(u32, f32, f32)> {
    let node = out
        .drawables
        .block_styles
        .iter()
        .find(|(_, b)| b.id.as_deref().map(String::as_str) == Some(id))
        .map(|(node, _)| *node)
        .unwrap_or_else(|| panic!("no block #{id}"));
    out.geometry[&node]
        .fragments
        .iter()
        .map(|f| {
            (
                f.page_index,
                f.y.to_f32().round(),
                f.height.to_f32().round(),
            )
        })
        .collect()
}

#[test]
fn text_directly_in_a_multicol_container_continues_on_the_next_page() {
    let words = "word ".repeat(400);
    for fill in ["auto", "balance"] {
        let out = layout(
            &format!(
                "#c {{ column-count: 2; column-gap: 0; column-fill: {fill};\
                 font-size: 16px; line-height: 20px; background: #eee }}"
            ),
            &format!("<div id=c>{words}</div>"),
        );
        let slices: Vec<(f32, f32, f32)> = out
            .drawables
            .paragraph_slices
            .values()
            .flat_map(|e| e.slices.iter())
            .map(|s| {
                let px = |pt: fulgur::units::Pt| (pt.to_f32() / 0.75).round();
                (px(s.origin_pt.0), px(s.origin_pt.1), px(s.size_pt.1))
            })
            .collect();
        // Both columns of the first page are filled to its end, then the
        // text goes on at the top of the second.
        assert!(slices.len() > 2, "{fill}: {slices:?}");
        assert_eq!(slices[0], (0.0, 0.0, 200.0), "{fill}");
        assert_eq!(slices[1], (150.0, 0.0, 200.0), "{fill}");
        assert_eq!((slices[2].0, slices[2].1), (0.0, 200.0), "{fill}");
        assert!(slices.iter().all(|s| s.2 <= 200.0), "{fill}: {slices:?}");
    }
}

#[test]
fn all_text_directly_in_a_multicol_container_is_drawn() {
    // 17px lines do not divide the 200px page; the container is in the body
    // and in a wrapper, after other content.
    let words: String = (0..900).map(|i| format!("w{i} ")).collect();
    for (open, close) in [("", ""), ("<section>", "</section>")] {
        let pdf = Engine::builder()
            .build()
            .render(&format!(
                "<!DOCTYPE html><style>@page {{ size: 300px 200px; margin: 0 }}\
                 body {{ margin: 0 }} #c {{ column-count: 2; padding: 5px;\
                 font-size: 12px; line-height: 17px }}</style>\
                 <p>intro</p>{open}<div id=c>{words}</div>{close}<p>end</p>"
            ))
            .expect("render");
        let doc = lopdf::Document::load_mem(&pdf).expect("pdf");
        let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
        let text = doc.extract_text(&pages).expect("text");
        let drawn: std::collections::BTreeSet<&str> = text
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| w.starts_with('w'))
            .collect();
        assert_eq!(drawn.len(), 900, "{open}");
    }
}

#[test]
fn blocks_that_do_not_fit_the_rest_of_the_page_start_on_the_next() {
    let out = layout(
        "#c { column-count: 2 } .b { height: 40px; background: red }",
        "<div style='height:170px'></div>\
         <div id=c><div class=b id=one></div><div class=b id=two></div></div>",
    );
    assert_eq!(fragments(&out, "one"), [(1, 0.0, 40.0)]);
    assert_eq!(fragments(&out, "two"), [(1, 0.0, 40.0)]);
}

#[test]
fn a_transformed_multicol_container_is_not_broken() {
    let blocks = "<div style='height:50px'>x</div>".repeat(12);
    let out = layout(
        "#c, #d { column-count: 2; transform: rotate(1deg); background: #eee }",
        &format!("<div id=c>{blocks}</div><section><div id=d>{blocks}</div></section>"),
    );
    for id in ["c", "d"] {
        assert_eq!(fragments(&out, id).len(), 1, "#{id}");
    }
}

#[test]
fn a_multicol_container_pushed_past_the_page_end_starts_on_the_next() {
    let blocks = "<div style='height:50px'>x</div>".repeat(12);
    let out = layout(
        "#c { column-count: 2; margin-top: 20px; background: #eee }",
        &format!("<div style='height:195px'></div><div id=c>{blocks}</div>"),
    );
    let first = fragments(&out, "c")[0];
    assert_eq!((first.0, first.1), (1, 0.0));
    assert_eq!(first.2, 200.0);
}

#[test]
fn a_plain_wrapper_in_columns_keeps_its_min_height() {
    let out = layout(
        "#c { column-count: 1; column-width: 300px }",
        "<div id=c><div style='min-height:120px'><div style='height:20px'></div></div>\
         <div id=after style='height:10px;background:red'></div></div>",
    );
    assert_eq!(fragments(&out, "after"), [(0, 120.0, 10.0)]);
}

#[test]
fn a_right_to_left_document_is_laid_out_for_its_left_first_page() {
    let css = "@page :left { margin: 0 } @page :right { margin: 0 100px 0 0 }";
    let width = |dir: &str| {
        let out = layout(
            &format!("{css} html {{ direction: {dir} }}"),
            "<div id=w style='height:10px;background:red'></div>",
        );
        let node = out
            .drawables
            .block_styles
            .iter()
            .find(|(_, b)| b.id.as_deref().map(String::as_str) == Some("w"))
            .map(|(n, _)| *n)
            .expect("#w");
        out.geometry[&node].fragments[0].width.to_f32().round()
    };
    assert_eq!(width("ltr"), 200.0);
    assert_eq!(width("rtl"), 300.0);
}

#[test]
fn a_break_inside_avoid_wrapper_stays_in_one_column() {
    // Flattened, the two lines would be balanced into a column each.
    let out = layout(
        "#c { column-count: 2; column-gap: 0 } #w { break-inside: avoid }\
         #a, #b { height: 20px; background: #ccc }",
        "<div style='height: 170px'></div>\
         <div id=c style='background: #eee'><div id=w><div id=a></div><div id=b></div></div></div>",
    );
    // Too tall for the 30px left on the first page, the wrapper moves to
    // the next one as a whole.
    assert_eq!(fragments(&out, "a"), [(1, 0.0, 20.0)]);
    assert_eq!(fragments(&out, "b"), [(1, 20.0, 20.0)]);
}

/// The words `w0`, `w1`, ... drawn in the PDF of `html`.
fn drawn_words(html: &str) -> std::collections::BTreeSet<String> {
    let pdf = Engine::builder().build().render(html).expect("render");
    let doc = lopdf::Document::load_mem(&pdf).expect("pdf");
    let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
    let text = doc.extract_text(&pages).expect("text");
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.starts_with('w') && w.len() > 1)
        .map(str::to_owned)
        .collect()
}

#[test]
fn all_text_of_a_multicol_container_under_a_repeated_table_header_is_drawn() {
    // The body of the table breaks every 180px, below a 20px header. The
    // text is one paragraph broken between lines, and blocks of one line.
    let words: String = (0..600).map(|i| format!("w{i} ")).collect();
    let paras: String = (600..720).map(|i| format!("<p>w{i}</p>")).collect();
    for content in [format!("<p>{words}</p>"), words.clone(), paras] {
        let drawn = drawn_words(&format!(
            "<!DOCTYPE html><style>@page {{ size: 300px 200px; margin: 0 }}\
             body {{ margin: 0 }} table {{ border-collapse: collapse; width: 100% }}\
             td, th {{ padding: 0 }} th {{ height: 20px }}\
             #c {{ column-count: 2; font-size: 12px; line-height: 20px }} p {{ margin: 0 }}\
             </style><table><thead><tr><th>head</th></tr></thead>\
             <tbody><tr><td><div id=c>{content}</div></td></tr></tbody></table>"
        ));
        let missing: Vec<&str> = content
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| w.starts_with('w') && w.len() > 1 && !drawn.contains(*w))
            .collect();
        assert!(missing.is_empty(), "{} missing: {missing:?}", missing.len());
    }
}

#[test]
fn a_forced_break_before_a_spanner_starts_a_new_page() {
    for (open, close) in [("", ""), ("<section>", "</section>")] {
        let out = layout(
            "#c { column-count: 2 } #a, #s, #b { height: 20px; background: #ccc }\
             #s { column-span: all; break-before: page }",
            &format!(
                "{open}<div id=c><div id=a></div><div id=s></div><div id=b></div></div>{close}"
            ),
        );
        assert_eq!(fragments(&out, "a"), [(0, 0.0, 20.0)], "{open}");
        assert_eq!(fragments(&out, "s"), [(1, 0.0, 20.0)], "{open}");
        assert_eq!(fragments(&out, "b"), [(1, 20.0, 20.0)], "{open}");
    }
}

#[test]
fn a_forced_break_after_a_spanner_starts_a_new_page() {
    // The container would not fit the rest of the first page anyway.
    let out = layout(
        "#c { column-count: 2 } #a, #s, #b { height: 20px; background: #ccc }\
         #s { column-span: all; break-after: page }",
        "<div style='height: 150px'></div>\
         <div id=c><div id=a></div><div id=s></div><div id=b></div></div>",
    );
    assert_eq!(fragments(&out, "a"), [(0, 150.0, 20.0)]);
    assert_eq!(fragments(&out, "s"), [(0, 170.0, 20.0)]);
    assert_eq!(fragments(&out, "b"), [(1, 0.0, 20.0)]);
}
