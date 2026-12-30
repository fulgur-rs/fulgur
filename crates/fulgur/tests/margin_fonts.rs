//! Margin boxes are laid out as separate documents. They must reuse the
//! body's font buffers, or each page embeds another subset of the same face.

use fulgur::Engine;

const PAGES: usize = 6;

/// Number of composite fonts in a document whose body and margin boxes use
/// the default system font.
fn fonts(margin: &str) -> usize {
    let body = "<p>Page</p>".repeat(PAGES);
    let html = format!(
        "<html><head><style>@page {{ size: 300px 200px; margin: 40px; {margin} }}
         p {{ margin: 0; break-after: page }} p:last-child {{ break-after: auto }}</style></head>
         <body>{body}</body></html>"
    );
    let pdf = Engine::builder().build().render(&html).unwrap();
    let pdf = lopdf::Document::load_mem(&pdf).unwrap();
    assert_eq!(pdf.get_pages().len(), PAGES);
    pdf.objects
        .values()
        .filter_map(|object| object.as_dict().ok())
        .filter(|dict| {
            dict.get(b"Subtype")
                .and_then(lopdf::Object::as_name)
                .is_ok_and(|name| name == b"Type0")
        })
        .count()
}

#[test]
fn changing_margin_text_reuses_the_body_font() {
    let body = fonts("");
    let margins = fonts(
        "@top-center { content: \"Page \" counter(page) }
         @bottom-center { content: counter(page) \" / \" counter(pages) }",
    );
    assert_eq!(margins, body);
}
