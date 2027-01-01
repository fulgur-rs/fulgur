use crate::tests::render_tag_fixture as render;
use fulgur_core::Config;
use lopdf::{Dictionary, Document, Object};

#[cfg(feature = "verapdf")]
fn assert_language_error(error: fulgur_core::Error) {
    {
        let fulgur_core::Error::Io(err) = error else {
            panic!("{error}");
        };
        let rejected = err
            .get_ref()
            .unwrap()
            .downcast_ref::<crate::validation::Rejected>()
            .unwrap();
        assert!(
            rejected
                .0
                .iter()
                .any(|d| d.rule == "yuba.language" && d.message.contains("document language")),
            "{rejected:?}"
        );
    }
}

fn tagged_pdf(html: &str, config: &Config) -> Document {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.html");
    std::fs::write(&path, html).unwrap();
    let bytes = render(&path, config).unwrap();
    Document::load_mem(&bytes).unwrap()
}

fn tagged() -> Config {
    Config::builder().tagged(true).build()
}

fn resolve<'a>(pdf: &'a Document, object: &'a Object) -> &'a Object {
    match object {
        Object::Reference(id) => pdf.get_object(*id).unwrap(),
        object => object,
    }
}

/// The structure tree as `Tag[children]`, with `#` for a marked-content
/// reference and `@` for an annotation reference.
fn outline(pdf: &Document) -> String {
    let catalog = pdf.catalog().unwrap();
    let root = resolve(pdf, catalog.get(b"StructTreeRoot").unwrap())
        .as_dict()
        .unwrap();
    let mut out = String::new();
    kids(pdf, root.get(b"K").unwrap(), &mut out);
    out
}

fn kids(pdf: &Document, object: &Object, out: &mut String) {
    match resolve(pdf, object) {
        Object::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(' ');
                }
                kids(pdf, item, out);
            }
        }
        Object::Integer(_) => out.push('#'),
        Object::Dictionary(dict) => element(pdf, dict, out),
        other => panic!("unexpected structure kid {other:?}"),
    }
}

fn element(pdf: &Document, dict: &Dictionary, out: &mut String) {
    match dict.get(b"Type").and_then(Object::as_name) {
        Ok(b"MCR") => return out.push('#'),
        Ok(b"OBJR") => return out.push('@'),
        _ => {}
    }
    out.push_str(std::str::from_utf8(dict.get(b"S").unwrap().as_name().unwrap()).unwrap());
    if let Ok(k) = dict.get(b"K")
        && !matches!(resolve(pdf,k), Object::Array(a) if a.is_empty())
    {
        out.push('[');
        kids(pdf, k, out);
        out.push(']');
    }
}

/// Every structure element with the role `tag`.
fn elements<'a>(pdf: &'a Document, tag: &[u8]) -> Vec<&'a Dictionary> {
    pdf.objects
        .values()
        .filter_map(|object| object.as_dict().ok())
        .filter(|dict| dict.get(b"S").and_then(Object::as_name).ok() == Some(tag))
        .collect()
}

fn text(dict: &Dictionary, key: &[u8]) -> String {
    lopdf::decode_text_string(dict.get(key).unwrap()).unwrap()
}

#[test]
fn untagged_output_has_no_structure_tree() {
    let pdf = tagged_pdf("<p>Hello</p>", &Config::default());
    assert!(!pdf.catalog().unwrap().has(b"StructTreeRoot"));
}

#[test]
fn headings_and_paragraphs_follow_document_order() {
    let pdf = tagged_pdf(
        "<section><h1>Title</h1><p>One <span>two</span> three</p></section><p>Four</p>",
        &tagged(),
    );
    assert_eq!(
        outline(&pdf),
        "Document[Sect[H1[#] P[# Span[#] #]] P[#]]",
        "{}",
        outline(&pdf)
    );
    assert_eq!(text(elements(&pdf, b"H1")[0], b"T"), "Title");
}

#[test]
fn all_html_heading_levels_keep_their_roles_and_titles() {
    let pdf = tagged_pdf(
        "<h1>One</h1><h2>Two</h2><h3>Three</h3><h4>Four</h4><h5>Five</h5><h6>Six</h6>",
        &tagged(),
    );
    assert_eq!(
        outline(&pdf),
        "Document[H1[#] H2[#] H3[#] H4[#] H5[#] H6[#]]"
    );
    for (level, title) in ["One", "Two", "Three", "Four", "Five", "Six"]
        .iter()
        .enumerate()
    {
        let key = format!("H{}", level + 1);
        assert_eq!(text(elements(&pdf, key.as_bytes())[0], b"T"), *title);
    }
}

#[test]
fn text_outside_classified_elements_gets_a_paragraph() {
    let pdf = tagged_pdf("Loose text<p>Para</p>", &tagged());
    assert_eq!(outline(&pdf), "Document[P[#] P[#]]");
}

#[test]
fn loose_text_around_a_paragraph_keeps_reading_order() {
    let pdf = tagged_pdf("Before<p>Middle</p>After", &tagged());
    let catalog = pdf.catalog().unwrap();
    let root = resolve(&pdf, catalog.get(b"StructTreeRoot").unwrap())
        .as_dict()
        .unwrap();
    let children = |dict: &Dictionary| match resolve(&pdf, dict.get(b"K").unwrap()) {
        Object::Array(kids) => kids.clone(),
        kid => vec![kid.clone()],
    };
    let top = children(root);
    assert_eq!(top.len(), 1);
    let doc = resolve(&pdf, &top[0]).as_dict().unwrap();
    let mut paragraphs = Vec::new();
    for kid in children(doc) {
        let paragraph = resolve(&pdf, &kid).as_dict().unwrap();
        assert_eq!(paragraph.get(b"S").unwrap().as_name().unwrap(), b"P");
        let mut text = String::new();
        for item in children(paragraph) {
            let id = match resolve(&pdf, &item) {
                Object::Integer(id) => *id,
                Object::Dictionary(dict) => dict.get(b"MCID").unwrap().as_i64().unwrap(),
                other => panic!("unexpected paragraph kid {other:?}"),
            };
            let page = pdf.get_pages()[&1];
            let mut content = lopdf::content::Content::decode(&pdf.get_page_content(page)).unwrap();
            let mut open = Vec::new();
            content.operations.retain(|op| {
                match op.operator.as_str() {
                    "BDC" => open.push(
                        op.operands[1]
                            .as_dict()
                            .ok()
                            .and_then(|d| d.get(b"MCID").ok())
                            .and_then(|v| v.as_i64().ok()),
                    ),
                    "BMC" => open.push(None),
                    "EMC" => {
                        open.pop();
                    }
                    "TJ" | "Tj" => return open.iter().rev().flatten().next() == Some(&id),
                    _ => {}
                }
                true
            });
            let mut copy = pdf.clone();
            copy.change_page_content(page, content.encode().unwrap())
                .unwrap();
            text.extend(copy.extract_text(&[1]).unwrap().split_whitespace());
        }
        paragraphs.push(text);
    }
    assert_eq!(paragraphs, ["Before", "Middle", "After"]);
}

#[test]
fn transparent_text_is_still_tagged() {
    let pdf = tagged_pdf("<p style='color: transparent'>Hidden ink</p>", &tagged());
    assert_eq!(outline(&pdf), "Document[P[#]]");
}

#[test]
fn list_items_have_label_and_body() {
    let pdf = tagged_pdf("<ol><li>First</li><li>Second</li></ol>", &tagged());
    assert_eq!(
        outline(&pdf),
        "Document[L[LI[Lbl[#] LBody[#]] LI[Lbl[#] LBody[#]]]]"
    );
    let list = elements(&pdf, b"L")[0];
    let attributes = resolve(&pdf, list.get(b"A").unwrap());
    assert!(
        format!("{attributes:?}").contains("Decimal"),
        "{attributes:?}"
    );
}

#[test]
fn tables_carry_header_scope() {
    let pdf = tagged_pdf(
        "<table><thead><tr><th scope=COL>H</th></tr></thead><tbody><tr><td>D</td></tr></tbody></table>",
        &tagged(),
    );
    assert_eq!(
        outline(&pdf),
        "Document[Table[THead[TR[TH[#]]] TBody[TR[TD[#]]]]]"
    );
    let header = elements(&pdf, b"TH")[0];
    let attributes = resolve(&pdf, header.get(b"A").unwrap());
    assert!(
        format!("{attributes:?}").contains("Column"),
        "{attributes:?}"
    );
}

#[test]
fn links_hold_their_content_and_annotation() {
    let pdf = tagged_pdf(
        "<p>See <a href='https://example.com/'>the site</a>.</p>",
        &tagged(),
    );
    assert_eq!(outline(&pdf), "Document[P[# Link[# @] #]]");
    let page = pdf.get_dictionary(pdf.get_pages()[&1]).unwrap();
    let annotation = resolve(
        &pdf,
        &page.get_deref(b"Annots", &pdf).unwrap().as_array().unwrap()[0],
    )
    .as_dict()
    .unwrap();
    assert!(annotation.has(b"StructParent"));
    assert_eq!(text(annotation, b"Contents"), "the site");
}

#[test]
fn images_are_figures_with_alt_text() {
    let pdf = tagged_pdf(
        "<p><img alt='A chart' src='missing.png' width=10 height=10></p>",
        &tagged(),
    );
    let figure = elements(&pdf, b"Figure")[0];
    assert_eq!(text(figure, b"Alt"), "A chart");
}

#[test]
fn repeated_table_headers_are_tagged_once() {
    let rows: String = (0..40)
        .map(|i| format!("<tr><td>Row {i}</td></tr>"))
        .collect();
    let pdf = tagged_pdf(
        &format!(
            "<style>@page {{ size: 300px 200px; margin: 10px }} body {{ margin: 0 }}</style>\
             <table><thead><tr><th>Head</th></tr></thead><tbody>{rows}</tbody></table>"
        ),
        &tagged(),
    );
    assert!(pdf.get_pages().len() > 1);
    let header = elements(&pdf, b"TH");
    assert_eq!(header.len(), 1);
    let mut marks = String::new();
    kids(&pdf, header[0].get(b"K").unwrap(), &mut marks);
    assert_eq!(marks, "#");
    let second = pdf.get_page_content(pdf.get_pages()[&2]);
    assert!(
        String::from_utf8_lossy(&second).contains("/Artifact"),
        "the repeated header is an artifact on later pages"
    );
}

#[test]
fn fixed_boxes_are_tagged_on_their_first_page_only() {
    let pdf = tagged_pdf(
        "<style>@page { size: 300px 200px; margin: 10px } body { margin: 0 }</style>\
         <div style='position: fixed; top: 0; left: 0'><span>Fixed</span></div>\
         <p style='height: 150px'>One</p><p style='height: 150px'>Two</p>",
        &tagged(),
    );
    assert!(pdf.get_pages().len() > 1);
    let spans = elements(&pdf, b"Span");
    assert_eq!(spans.len(), 1);
    let mut marks = String::new();
    kids(&pdf, spans[0].get(b"K").unwrap(), &mut marks);
    assert_eq!(marks, "#");
}

#[test]
fn multicolumn_text_is_tagged() {
    let pdf = tagged_pdf(
        "<div style='column-count: 2; column-rule: 1px solid black'><p>Left</p><p>Right</p></div>",
        &tagged(),
    );
    assert_eq!(outline(&pdf), "Document[Div[P[#] P[#]]]");
}

#[test]
fn box_decorations_and_margin_boxes_are_artifacts() {
    let pdf = tagged_pdf(
        "<style>@page { @bottom-center { content: 'Footer' } } p { background: red }</style><p>Body</p>",
        &tagged(),
    );
    let content = String::from_utf8_lossy(&pdf.get_page_content(pdf.get_pages()[&1])).into_owned();
    assert!(content.contains("/Artifact"), "{content}");
    assert!(content.contains("/Footer"), "{content}");
    assert_eq!(outline(&pdf), "Document[P[#]]");
}

#[test]
fn text_shadows_are_artifacts() {
    let pdf = tagged_pdf(
        "<p style='text-shadow: 2px 2px red, 4px 4px blue'>Body</p>",
        &tagged(),
    );
    let content = String::from_utf8_lossy(&pdf.get_page_content(pdf.get_pages()[&1])).into_owned();
    assert!(content.contains("/Artifact"), "{content}");
    assert_eq!(outline(&pdf), "Document[P[#]]");
}

#[test]
#[cfg(feature = "verapdf")]
#[ignore = "requires veraPDF"]
fn pdf_ua_output_validates() {
    let config = Config::builder()
        .pdf_ua(true)
        .title("Report")
        .lang("en")
        .build();
    let pdf = tagged_pdf(
        "<style>p::before{content:'* ' / 'Note: '} p::after{content:' ~' / ''}</style>\
         <h1>Report</h1><p>Body with <a href='https://example.com/'>a link</a>.</p>\
         <ul><li>Item</li></ul>",
        &config,
    );
    let catalog = pdf.catalog().unwrap();
    assert!(catalog.has(b"StructTreeRoot"));
    assert_eq!(text(elements(&pdf, b"Span")[0], b"Alt"), "Note: ");
    assert!(catalog.has(b"Outlines"), "PDF/UA implies bookmarks");
}

#[cfg(feature = "verapdf")]
fn pdf_ua() -> Config {
    Config::builder().pdf_ua(true).lang("en").build()
}

#[test]
#[cfg(feature = "verapdf")]
#[ignore = "requires veraPDF"]
fn pdf_ua_takes_the_title_from_the_html() {
    let pdf = tagged_pdf(
        "<html><head><title> From HTML </title></head><body><p>Body</p></body></html>",
        &pdf_ua(),
    );
    let info = resolve(&pdf, pdf.trailer.get(b"Info").unwrap())
        .as_dict()
        .unwrap();
    assert_eq!(text(info, b"Title"), "From HTML");
}

#[test]
#[cfg(feature = "verapdf")]
#[ignore = "requires veraPDF"]
fn pdf_ua_omits_invisible_figures_and_headings() {
    let config = Config::builder().pdf_ua(true).title("T").lang("en").build();
    let pdf = tagged_pdf(
        "<h1 style='visibility: hidden'>Gone</h1>\
         <p><img style='visibility: hidden' alt='gone' src='missing.png' width=10 height=10></p>",
        &config,
    );
    assert!(elements(&pdf, b"Figure").is_empty());
    assert!(elements(&pdf, b"H1").is_empty());
}

#[test]
#[cfg(feature = "verapdf")]
#[ignore = "requires veraPDF"]
fn image_links_are_named_by_their_alt_text() {
    let config = Config::builder().pdf_ua(true).title("T").lang("en").build();
    let pdf = tagged_pdf(
        "<p><a href='https://example.com/'><img alt='Home' src='missing.png' width=10 height=10></a></p>",
        &config,
    );
    let page = pdf.get_dictionary(pdf.get_pages()[&1]).unwrap();
    let annotation = resolve(
        &pdf,
        &page.get_deref(b"Annots", &pdf).unwrap().as_array().unwrap()[0],
    )
    .as_dict()
    .unwrap();
    assert_eq!(text(annotation, b"Contents"), "Home");
}

#[test]
fn repeated_links_stay_in_the_structure_tree() {
    let pdf = tagged_pdf(
        "<style>@page { size: 300px 200px; margin: 10px } body { margin: 0 }</style>\
         <div style='position: fixed; top: 0; left: 0'><a href='https://example.com/'>Home</a></div>\
         <p style='height: 150px'>One</p><p style='height: 150px'>Two</p>",
        &tagged(),
    );
    let pages = pdf.get_pages();
    assert!(pages.len() > 1);
    for page in pages.values() {
        let page = pdf.get_dictionary(*page).unwrap();
        for annotation in page.get_deref(b"Annots", &pdf).unwrap().as_array().unwrap() {
            assert!(
                resolve(&pdf, annotation)
                    .as_dict()
                    .unwrap()
                    .has(b"StructParent")
            );
        }
    }
    let links = elements(&pdf, b"Link");
    assert_eq!(links.len(), 1);
    let mut marks = String::new();
    kids(&pdf, links[0].get(b"K").unwrap(), &mut marks);
    assert_eq!(marks, format!("#{}", " @".repeat(pages.len())));
}

#[test]
fn margin_boxes_map_to_header_footer_or_page_artifacts() {
    use crate::tagging::ArtifactType;
    use raikiri_html::PageMarginBoxSlot::*;
    for slot in [TopLeftCorner, TopLeft, TopCenter, TopRight, TopRightCorner] {
        assert!(matches!(
            super::margin_box_artifact(slot),
            ArtifactType::Header
        ));
    }
    for slot in [
        BottomLeftCorner,
        BottomLeft,
        BottomCenter,
        BottomRight,
        BottomRightCorner,
    ] {
        assert!(matches!(
            super::margin_box_artifact(slot),
            ArtifactType::Footer
        ));
    }
    for slot in [
        LeftTop,
        LeftMiddle,
        LeftBottom,
        RightTop,
        RightMiddle,
        RightBottom,
    ] {
        assert!(matches!(
            super::margin_box_artifact(slot),
            ArtifactType::Page
        ));
    }
}

#[test]
fn list_style_types_map_to_list_numbering() {
    use fulgur_core::tagging::ListNumbering;
    use raikiri_html::computed::ComputedListStyleType as Style;
    let cases = [
        ("disc", ListNumbering::Disc),
        ("circle", ListNumbering::Circle),
        ("square", ListNumbering::Square),
        ("decimal", ListNumbering::Decimal),
        ("lower-alpha", ListNumbering::LowerAlpha),
        ("lower-latin", ListNumbering::LowerAlpha),
        ("upper-alpha", ListNumbering::UpperAlpha),
        ("upper-latin", ListNumbering::UpperAlpha),
        ("lower-roman", ListNumbering::LowerRoman),
        ("upper-roman", ListNumbering::UpperRoman),
        ("hiragana", ListNumbering::None),
    ];
    for (name, expected) in cases {
        assert_eq!(
            super::list_numbering(&Style::Named(name.into())),
            expected,
            "{name}"
        );
    }
    assert_eq!(super::list_numbering(&Style::Disc), ListNumbering::Disc);
    assert_eq!(super::list_numbering(&Style::None), ListNumbering::None);
    assert_eq!(
        super::list_numbering(&Style::String("-".into())),
        ListNumbering::None
    );
}

#[test]
fn every_tag_converts_to_a_structure_element() {
    use fulgur_core::tagging::{ListNumbering, PdfTag, TableHeaderScope};
    use yuba::Role;
    let mut tags = vec![
        PdfTag::P,
        PdfTag::H { level: 0 },
        PdfTag::H { level: 9 },
        PdfTag::Div,
        PdfTag::Span,
        PdfTag::Figure,
        PdfTag::Lbl,
        PdfTag::LBody,
        PdfTag::Li,
        PdfTag::Table,
        PdfTag::THead,
        PdfTag::TBody,
        PdfTag::TFoot,
        PdfTag::Tr,
        PdfTag::Td,
        PdfTag::Link,
    ];
    tags.extend(
        [
            ListNumbering::None,
            ListNumbering::Disc,
            ListNumbering::Circle,
            ListNumbering::Square,
            ListNumbering::Decimal,
            ListNumbering::LowerRoman,
            ListNumbering::UpperRoman,
            ListNumbering::LowerAlpha,
            ListNumbering::UpperAlpha,
        ]
        .map(|numbering| PdfTag::L { numbering }),
    );
    tags.extend(
        [
            TableHeaderScope::Row,
            TableHeaderScope::Column,
            TableHeaderScope::Both,
        ]
        .map(|scope| PdfTag::Th { scope }),
    );
    for tag in &tags {
        let kind = fulgur_pdf::structure_tag(tag);
        match tag {
            PdfTag::H { .. } => assert!(matches!(kind.role, Role::H1 | Role::H6)),
            PdfTag::L { .. } => assert!(kind.role == Role::L && kind.numbering.is_some()),
            PdfTag::Th { .. } => assert!(kind.role == Role::TH && kind.scope.is_some()),
            _ => {}
        }
    }
}

#[test]
#[cfg(feature = "verapdf")]
#[ignore = "requires veraPDF"]
fn pdf_ua_skips_undisplayed_and_decorative_images() {
    let config = Config::builder().pdf_ua(true).title("T").lang("en").build();
    let pdf = tagged_pdf(
        "<p>Text<img style='display: none' src='missing.png' width=10 height=10>\
         <img alt='' src='missing.png' width=10 height=10></p>",
        &config,
    );
    assert!(elements(&pdf, b"Figure").is_empty());
    assert_eq!(outline(&pdf), "Document[P[#]]");
}

#[test]
#[cfg(feature = "verapdf")]
#[ignore = "requires veraPDF"]
fn headings_without_text_take_their_accessible_name() {
    let config = Config::builder().pdf_ua(true).title("T").lang("en").build();
    let pdf = tagged_pdf(
        "<h1 aria-label='Named'></h1><h2><img alt='Logo' src='missing.png' width=10 height=10></h2>",
        &config,
    );
    assert_eq!(text(elements(&pdf, b"H1")[0], b"T"), "Named");
    assert_eq!(text(elements(&pdf, b"H2")[0], b"T"), "Logo");
}

#[test]
#[cfg(feature = "verapdf")]
#[ignore = "requires veraPDF"]
fn aria_labelledby_names_links_and_headings() {
    let config = Config::builder().pdf_ua(true).title("T").lang("en").build();
    let pdf = tagged_pdf(
        "<p id='a'>Chapter</p><p id='b'>One</p><h1 aria-labelledby='a missing b'></h1>\
         <p><a href='https://example.com/' aria-labelledby='b' style='display:inline-block;width:20px;height:10px'></a></p>",
        &config,
    );
    assert_eq!(text(elements(&pdf, b"H1")[0], b"T"), "Chapter One");
    let page = pdf.get_dictionary(pdf.get_pages()[&1]).unwrap();
    let annotation = resolve(
        &pdf,
        &page.get_deref(b"Annots", &pdf).unwrap().as_array().unwrap()[0],
    )
    .as_dict()
    .unwrap();
    assert_eq!(text(annotation, b"Contents"), "One");
}

#[test]
#[cfg(feature = "verapdf")]
#[ignore = "requires veraPDF"]
fn pdf_ua_takes_the_language_from_the_html() {
    let config = Config::builder().pdf_ua(true).title("T").build();
    let pdf = tagged_pdf("<html lang='ja'><body><p>本文</p></body></html>", &config);
    let catalog = pdf.catalog().unwrap();
    assert_eq!(text(catalog, b"Lang"), "ja");
}

#[test]
#[cfg(feature = "verapdf")]
#[ignore = "requires veraPDF"]
fn pdf_ua_without_a_language_is_rejected() {
    let config = Config::builder().pdf_ua(true).title("T").build();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.html");
    std::fs::write(&path, "<p>Body</p>").unwrap();
    let error = render(&path, &config).unwrap_err();
    assert_language_error(error);
}

#[test]
#[cfg(feature = "verapdf")]
#[ignore = "requires veraPDF"]
fn pdf_ua_treats_a_blank_language_as_unset() {
    let config = Config::builder().pdf_ua(true).title("T").lang(" ").build();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.html");
    std::fs::write(&path, "<p>Body</p>").unwrap();
    let error = render(&path, &config).unwrap_err();
    assert_language_error(error);
    std::fs::write(&path, "<html lang='de'><p>Body</p></html>").unwrap();
    let bytes = render(&path, &config).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("/Lang (de)"));
}

#[test]
#[cfg(feature = "verapdf")]
#[ignore = "requires veraPDF"]
fn running_elements_are_footer_and_header_artifacts() {
    let config = Config::builder().pdf_ua(true).title("T").lang("en").build();
    let pdf = tagged_pdf(
        "<style>@page {size:300px 200px; margin:40px; @top-center {content: element(hdr)}} \
         body {margin:0} .hdr {position: running(hdr)}</style>\
         <div class='hdr'><a href='https://example.com/'>Home</a></div><p>Body</p>",
        &config,
    );
    let content = String::from_utf8_lossy(&pdf.get_page_content(pdf.get_pages()[&1])).into_owned();
    assert!(content.contains("/Header"), "{content}");
    let page = pdf.get_dictionary(pdf.get_pages()[&1]).unwrap();
    let annotation = resolve(
        &pdf,
        &page.get_deref(b"Annots", &pdf).unwrap().as_array().unwrap()[0],
    )
    .as_dict()
    .unwrap();
    assert_eq!(text(annotation, b"Contents"), "Home");
}

#[test]
fn generated_content_and_marker_images_are_tagged() {
    let pdf = tagged_pdf(
        "<style>p::before{content:'Pre '} p::after{content:' Post'} \
         ul{list-style-image:url(\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' \
         width='8' height='8'><rect width='8' height='8'/></svg>\")}</style>\
         <p>Body</p><ul><li>Item</li></ul>",
        &tagged(),
    );
    assert_eq!(outline(&pdf), "Document[P[# # #] L[LI[Lbl[#] LBody[#]]]]");
}

#[test]
fn generated_content_images_are_tagged_in_reading_order() {
    let image = "url(\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' \
                 width='8' height='8'><rect width='8' height='8'/></svg>\")";
    let pdf = tagged_pdf(
        &format!(
            "<style>p::before{{content:{image}}} p::after{{content:{image}}}</style>\
             <p>Body</p>"
        ),
        &tagged(),
    );
    assert_eq!(outline(&pdf), "Document[P[# # #]]");
}

/// What the marked content of each MCID on the first page draws: `T` for
/// text, `I` for an image, whether an XObject or filled vector paths.
fn mcid_kinds(pdf: &Document) -> std::collections::HashMap<i64, char> {
    let page_id = *pdf.get_pages().values().next().unwrap();
    let content = lopdf::content::Content::decode(&pdf.get_page_content(page_id)).unwrap();
    let mut kinds = std::collections::HashMap::new();
    let mut open: Vec<Option<i64>> = Vec::new();
    for operation in &content.operations {
        match operation.operator.as_str() {
            "BDC" => open.push(
                operation
                    .operands
                    .get(1)
                    .and_then(|properties| match properties {
                        Object::Dictionary(dict) => dict.get(b"MCID").ok(),
                        _ => None,
                    })
                    .and_then(|mcid| mcid.as_i64().ok()),
            ),
            "BMC" => open.push(None),
            "EMC" => {
                open.pop();
            }
            operator @ ("Do" | "f" | "f*" | "Tj" | "TJ") => {
                if let Some(&Some(mcid)) = open.iter().rev().find(|mcid| mcid.is_some()) {
                    let kind = if operator.starts_with('T') { 'T' } else { 'I' };
                    // Text wins over the paths of its own decorations.
                    if kinds.get(&mcid) != Some(&'T') {
                        kinds.insert(mcid, kind);
                    }
                }
            }
            _ => {}
        }
    }
    kinds
}

/// The content of the first `P` element in reading order, as `mcid_kinds`.
fn paragraph_leaves(pdf: &Document) -> String {
    let kinds = mcid_kinds(pdf);
    let paragraph = elements(pdf, b"P")[0];
    let mcid = |object: &Object| match resolve(pdf, object) {
        Object::Integer(mcid) => *mcid,
        Object::Dictionary(dict) => dict.get(b"MCID").unwrap().as_i64().unwrap(),
        other => panic!("unexpected paragraph kid {other:?}"),
    };
    let leaves: Vec<i64> = match resolve(pdf, paragraph.get(b"K").unwrap()) {
        Object::Array(items) => items.iter().map(mcid).collect(),
        single => vec![mcid(single)],
    };
    leaves.iter().map(|mcid| kinds[mcid]).collect()
}

#[test]
fn after_images_follow_the_element_text() {
    let image = "url(\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' \
                 width='8' height='8'><rect width='8' height='8'/></svg>\")";
    let pdf = tagged_pdf(
        &format!(
            "<style>p::before{{content:{image}}} p::after{{content:{image}}}</style>\
             <p>Body</p>"
        ),
        &tagged(),
    );
    assert_eq!(paragraph_leaves(&pdf), "ITI");
}

#[test]
fn generated_text_and_images_keep_their_content_list_order() {
    let image = "url(\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' \
                 width='8' height='8'><rect width='8' height='8'/></svg>\")";
    // Paint draws the line's image before its text; the structure follows
    // the `content` list instead.
    let pdf = tagged_pdf(
        &format!("<style>p::before{{content:'Note: ' {image} ' end '}}</style><p>Body</p>"),
        &tagged(),
    );
    assert_eq!(paragraph_leaves(&pdf), "TITT");
}

#[test]
fn generated_images_on_mixed_direction_lines_keep_paint_order() {
    let image = "url(\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' \
                 width='8' height='8'><rect width='8' height='8'/></svg>\")";
    // A line that mixes bidi directions gives the image no offset, so it
    // keeps its place before the line's text.
    let pdf = tagged_pdf(
        &format!(
            "<style>p::before{{content:'Note: ' {image} ' \u{5e9}\u{5dc}\u{5d5}\u{5dd} '}}</style>\
             <p>Body</p>"
        ),
        &tagged(),
    );
    // The number of text runs depends on the fonts that cover Hebrew.
    let leaves = paragraph_leaves(&pdf);
    assert!(leaves.starts_with('I'), "{leaves}");
    assert!(leaves[1..].len() >= 2 && leaves[1..].chars().all(|kind| kind == 'T'));
}

#[test]
fn generated_content_with_alternative_text_is_a_span_with_alt() {
    let image = "url(\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' \
                 width='8' height='8'><rect width='8' height='8'/></svg>\")";
    let pdf = tagged_pdf(
        &format!(
            "<style>p::before{{content:{image} ' Note: ' / attr(data-kind) ' note'}}</style>\
             <p data-kind=Warning>Body</p>"
        ),
        &tagged(),
    );
    // The image and the text of the pseudo-element share the Span, read in
    // their content-list order, and the element's own text follows it.
    assert_eq!(outline(&pdf), "Document[P[Span[# #] #]]");
    let span = elements(&pdf, b"Span")[0];
    assert_eq!(text(span, b"Alt"), "Warning note");
}

#[test]
fn generated_content_with_empty_alternative_text_is_an_artifact() {
    let image = "url(\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' \
                 width='8' height='8'><rect width='8' height='8'/></svg>\")";
    let pdf = tagged_pdf(
        &format!(
            "<style>p::before{{content:{image} ' * ' / ''}} \
             p::after{{content:' end'}}</style><p>Body</p>"
        ),
        &tagged(),
    );
    // The decorative `::before` leaves only the text and the `::after`.
    assert_eq!(paragraph_leaves(&pdf), "TT");
    assert!(elements(&pdf, b"Span").is_empty());
}

#[test]
fn marker_alternative_text_names_the_label() {
    let pdf = tagged_pdf(
        "<style>li::marker{content:'* ' / 'Important'}</style><ul><li>First</li></ul>",
        &tagged(),
    );
    assert_eq!(outline(&pdf), "Document[L[LI[Lbl[#] LBody[#]]]]");
    let label = elements(&pdf, b"Lbl")[0];
    assert_eq!(text(label, b"Alt"), "Important");
}

#[test]
fn decorative_markers_are_artifacts() {
    // The label stays, but the marker it held is drawn as an artifact.
    let pdf = tagged_pdf(
        "<style>li::marker{content:'* ' / ''}</style><ul><li>First</li></ul>",
        &tagged(),
    );
    assert_eq!(outline(&pdf), "Document[L[LI[Lbl LBody[#]]]]");
}

#[test]
fn markers_outside_list_items_belong_to_their_element() {
    // A list item that is not an `<li>` has no label, so its marker is
    // content of the element, before its text.
    let pdf = tagged_pdf(
        "<p style='display:list-item;list-style:inside decimal'>Body</p>",
        &tagged(),
    );
    assert!(elements(&pdf, b"Lbl").is_empty());
    let leaves = paragraph_leaves(&pdf);
    assert!(leaves.len() >= 2 && leaves.chars().all(|kind| kind == 'T'));
}

#[test]
fn links_are_named_by_nested_image_alt_text() {
    let pdf = tagged_pdf(
        "<p><a href='https://example.com/'><span> \
         <img alt='Home' src='missing.png' width=10 height=10></span></a></p>",
        &tagged(),
    );
    let page = pdf.get_dictionary(pdf.get_pages()[&1]).unwrap();
    let annotation = resolve(
        &pdf,
        &page.get_deref(b"Annots", &pdf).unwrap().as_array().unwrap()[0],
    )
    .as_dict()
    .unwrap();
    assert_eq!(text(annotation, b"Contents"), "Home");
}

#[test]
fn fixed_generated_content_and_marker_images_are_tagged_once() {
    let pdf = tagged_pdf(
        "<style>@page { size: 300px 200px; margin: 10px } body { margin: 0 } \
         span::before { content: 'Pre ' } \
         ul { list-style-image: url(\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' \
         width='8' height='8'><rect width='8' height='8'/></svg>\") }</style>\
         <div style='position: fixed; top: 0; left: 0'><span>Fixed</span>\
         <ul><li>Item</li></ul></div>\
         <p style='height: 150px'>One</p><p style='height: 150px'>Two</p>",
        &tagged(),
    );
    assert!(pdf.get_pages().len() > 1);
    assert_eq!(
        outline(&pdf),
        "Document[Div[Span[# #] L[LI[Lbl[#] LBody[#]]]] P[#] P[#]]"
    );
}

fn stream_pdf(html: &str) -> Document {
    stream_pdf_with(&crate::Renderer::new(Default::default()).unwrap(), html)
}

fn stream_pdf_with(renderer: &crate::Renderer<'_>, html: &str) -> Document {
    let mut bytes = Vec::new();
    renderer
        .render_generated_streaming_to(None, &tagged(), &mut bytes, |w| {
            w.write_all(html.as_bytes())?;
            Ok(())
        })
        .unwrap();
    parse_without_repair(bytes)
}

fn parse_without_repair(bytes: Vec<u8>) -> Document {
    let pdf = Document::load_mem(&bytes).unwrap();
    let mut strict = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        !flpdf::PageDocumentHelper::new(&mut strict)
            .get_all_pages()
            .unwrap()
            .is_empty()
    );
    assert!(!strict.any_warnings());
    pdf
}

#[test]
fn native_stream_structure() {
    let html = "<html lang=ja><style>p{border:1px solid}</style><section><h1>Title</h1><p>One <span>two</span> <a href='#end'>more</a></p></section><p style='break-before:page' id=end>Four</p>";
    let pdf = stream_pdf(html);
    assert_eq!(pdf.get_pages().len(), 2);
    assert_eq!(outline(&pdf), outline(&tagged_pdf(html, &tagged())));
    assert_eq!(text(elements(&pdf, b"H1")[0], b"T"), "Title");
    let link = elements(&pdf, b"Link")[0];
    let kids = link.get(b"K").unwrap().as_array().unwrap();
    let annotation = resolve(
        &pdf,
        kids.last().unwrap().as_dict().unwrap().get(b"Obj").unwrap(),
    )
    .as_dict()
    .unwrap();
    assert!(annotation.has(b"StructParent"));
    assert_eq!(text(annotation, b"Contents"), "more");
}

#[test]
fn native_stream_lists_tables_and_generated_content() {
    for html in [
        "<ol><li>One</li><li>Two</li></ol>",
        "<table><thead><tr><th scope=col>Head</th></tr></thead><tbody><tr><td>Body</td></tr></tbody></table>",
        "<style>p::before{content:'X' / 'first'} p::after{content:'Y' / 'last'}</style><p>Here <b>bold</b></p>",
        "Before<p>Middle</p>After",
    ] {
        assert_eq!(
            outline(&stream_pdf(html)),
            outline(&tagged_pdf(html, &tagged())),
            "{html}"
        );
    }
}

#[test]
fn native_stream_repeated_headers_and_fixed_text() {
    let rows: String = (0..40)
        .map(|i| format!("<tr><td>Row {i}</td></tr>"))
        .collect();
    let html = format!(
        "<style>@page{{size:300px 200px;margin:10px}}body{{margin:0}}</style><div style='position:fixed;top:0;left:200px'><span>Fixed</span></div><table><thead><tr><th>Head</th></tr></thead><tbody>{rows}</tbody></table>"
    );
    let pdf = stream_pdf(&html);
    assert!(pdf.get_pages().len() > 1);
    assert_eq!(elements(&pdf, b"TD").len(), 40);
    for role in [&b"TH"[..], b"Span"] {
        let nodes = elements(&pdf, role);
        assert_eq!(nodes.len(), 1);
        let mut marks = String::new();
        kids(&pdf, nodes[0].get(b"K").unwrap(), &mut marks);
        assert_eq!(marks, "#");
    }
}

#[test]
fn native_stream_opacity() {
    let html = "<section style='opacity:0.7'><p>Visible</p><p>Text</p></section>";
    assert_eq!(
        outline(&stream_pdf(html)),
        outline(&tagged_pdf(html, &tagged()))
    );
}

const INLINE_IMAGE_SRC: &str = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='8' height='8'><rect width='8' height='8'/></svg>";

#[test]
fn native_stream_image_order_and_alt() {
    let image = INLINE_IMAGE_SRC;
    let pdf = stream_pdf(&format!(
        "<style>p::before{{content:'Start ' url(\"{image}\") ' end '}}</style><p>Body</p>"
    ));
    assert_eq!(paragraph_leaves(&pdf), "TITT");
    let pdf = stream_pdf(&format!(
        "<p><img src=\"{image}\" alt='Logo'><img src=\"{image}\" alt=''></p>"
    ));
    assert_eq!(outline(&pdf), "Document[P[Figure[#]]]");
    assert_eq!(text(elements(&pdf, b"Figure")[0], b"Alt"), "Logo");
}

#[test]
fn native_stream_preserves_cross_page_paragraph() {
    let html = format!(
        "<style>@page{{size:300px 160px;margin:10px}}p{{line-height:24px}}</style><p>{}</p>",
        "Text<br>".repeat(80)
    );
    let pdf = stream_pdf(&html);
    assert!(pdf.get_pages().len() > 2);
    assert_eq!(elements(&pdf, b"P").len(), 1);
    let marks = elements(&pdf, b"P")[0]
        .get(b"K")
        .unwrap()
        .as_array()
        .unwrap();
    let pages: std::collections::HashSet<_> = marks
        .iter()
        .map(|m| {
            m.as_dict()
                .unwrap()
                .get(b"Pg")
                .unwrap()
                .as_reference()
                .unwrap()
        })
        .collect();
    assert_eq!(pages.len(), pdf.get_pages().len());
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn native_stream_external_structure() {
    let html = "<html lang='en'><style>@page{size:320px 200px;margin:12px;@bottom-center{content:counter(pages)}}.box{opacity:0.75}</style><h1>Report</h1><p>Start <a href='#x'>details</a></p><div class='box' style='break-before:page'><p id=x>Finish</p></div>";
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.html");
    std::fs::write(&input, html).unwrap();
    let data =
        crate::render_streaming(&input, &tagged(), &crate::RenderOptions::default()).unwrap();
    let path = dir.path().join("tagged.pdf");
    std::fs::write(&path, data).unwrap();
    let checked = std::process::Command::new("qpdf")
        .args(["--suppress-recovery", "--check"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    let out = std::process::Command::new("pdfinfo")
        .arg("-struct-text")
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let structure = String::from_utf8(out.stdout).unwrap();
    for key in [
        "Document", "H1", "Report", "Start", "Link", "details", "Finish",
    ] {
        assert!(structure.contains(key), "{structure}");
    }
}

#[test]
fn native_stream_after_inside_unclassified_inline() {
    let html = r#"<style>b::after{content:url("data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='8' height='8'><rect width='8' height='8'/></svg>")}</style><p><b>bold</b> next</p>"#;
    assert_eq!(paragraph_leaves(&stream_pdf(html)), "TIT");
}

#[test]
fn native_stream_preserves_attributes_on_sparse_elements() {
    let pdf = stream_pdf(
        "<p>Plain</p><p lang=fr>Bonjour</p><p>Plain again</p>\
        <table><tr><th scope=col colspan=2>Header</th></tr>\
        <tr><td rowspan=2>Left</td><td>Right</td></tr><tr><td>More</td></tr></table>",
    );
    let paragraphs = elements(&pdf, b"P");
    assert_eq!(paragraphs.iter().filter(|p| p.has(b"Lang")).count(), 1);
    let translated = paragraphs.iter().find(|p| p.has(b"Lang")).unwrap();
    assert_eq!(text(translated, b"Lang"), "fr");
    let cell = |key: &[u8]| {
        let cells = elements(&pdf, key);
        let with_attrs: Vec<_> = cells.iter().filter_map(|c| c.get(b"A").ok()).collect();
        assert_eq!(with_attrs.len(), 1);
        resolve(&pdf, &with_attrs[0].as_array().unwrap()[0])
            .as_dict()
            .unwrap()
    };
    let head = cell(b"TH");
    assert_eq!(head.get(b"Scope").unwrap().as_name().unwrap(), b"Column");
    assert_eq!(head.get(b"ColSpan").unwrap().as_i64().unwrap(), 2);
    assert_eq!(cell(b"TD").get(b"RowSpan").unwrap().as_i64().unwrap(), 2);
}

#[test]
fn image_accessible_names_follow_explicit_labelling() {
    let image = INLINE_IMAGE_SRC;
    let html = format!(
        r#"<html lang="en"><title>Report</title><p id="a">Chart</p><p id="b">one</p>
        <p><img src="{image}" alt="Other" aria-label="Label" aria-labelledby="a missing b">
        <a href="https://example.com/"><img src="{image}" aria-label="Series"></a>
        <img src="{image}" alt="Fallback" aria-labelledby="missing" aria-label=" ">
        <img src="{image}" alt="" aria-label="Explicit">
        <img src="{image}" alt="" aria-labelledby="missing"></p></html>"#
    );
    for pdf in [stream_pdf(&html), tagged_pdf(&html, &tagged())] {
        let mut names: Vec<_> = elements(&pdf, b"Figure")
            .into_iter()
            .map(|d| text(d, b"Alt"))
            .collect();
        names.sort();
        assert_eq!(names, ["Chart one", "Explicit", "Fallback", "Series"]);
        let page = pdf.get_dictionary(pdf.get_pages()[&1]).unwrap();
        let annotations = page.get_deref(b"Annots", &pdf).unwrap().as_array().unwrap();
        let link = resolve(&pdf, &annotations[0]).as_dict().unwrap();
        assert_eq!(text(link, b"Contents"), "Series");
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn checked_ua_image_label_in_streamed_link() {
    let image = INLINE_IMAGE_SRC;
    let html = format!(
        r#"<html lang="en"><title>Report</title><p id="caption">Chart</p>
        <p><a href="https://example.com/"><img src="{image}" aria-labelledby="caption"></a></p></html>"#
    );
    let program = std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into());
    let renderer = crate::Renderer::new(Default::default())
        .unwrap()
        .with_verapdf(program, None);
    let config = Config::builder().pdf_ua(true).build();
    let bytes = renderer
        .render_generated_streaming(None, &config, |w| {
            w.write_all(html.as_bytes())?;
            Ok(())
        })
        .unwrap();
    let pdf = Document::load_mem(&bytes).unwrap();
    assert_eq!(text(elements(&pdf, b"Figure")[0], b"Alt"), "Chart");
}

#[test]
fn native_table_headers_resolve_across_pages_in_token_order() {
    let rows = "<tr><td>Filler</td><td>Filler</td></tr>".repeat(45);
    let html = format!("<style>@page {{ size: 250px 200px; margin: 10px }}</style>
        <table><tr><th id='year' scope='colgroup' colspan='2'>Year</th></tr>
        <tr><td headers='month year month missing foreign' colspan='2'>Total</td></tr>
        {rows}<tr><th id='month' scope='rowgroup' headers='month year'>Month</th><td>End</td></tr></table>
        <table><tr><th id='foreign'>Other</th><td headers='year'>Unrelated</td></tr></table>");
    for pdf in [stream_pdf(&html), tagged_pdf(&html, &tagged())] {
        assert!(pdf.get_pages().len() > 1);
        let attributes = |cell: &Dictionary| {
            cell.get(b"A").ok()?.as_array().ok()?[0]
                .as_dict()
                .ok()
                .cloned()
        };
        let heads = elements(&pdf, b"TH");
        let id_for = |scope: &[u8]| {
            heads
                .iter()
                .find(|h| {
                    attributes(h)
                        .unwrap()
                        .get(b"Scope")
                        .unwrap()
                        .as_name()
                        .unwrap()
                        == scope
                })
                .unwrap()
                .get(b"ID")
                .unwrap()
                .clone()
        };
        let year = id_for(b"Column");
        let month = id_for(b"Row");
        assert_ne!(year, month);
        let headers = |role: &[u8]| {
            elements(&pdf, role)
                .iter()
                .filter_map(|c| {
                    attributes(c)?
                        .get(b"Headers")
                        .ok()?
                        .as_array()
                        .ok()
                        .cloned()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(headers(b"TD"), [vec![month, year.clone()]]);
        assert_eq!(headers(b"TH"), [vec![year]]);
        let root = pdf
            .catalog()
            .unwrap()
            .get_deref(b"StructTreeRoot", &pdf)
            .unwrap()
            .as_dict()
            .unwrap();
        let ids = root.get_deref(b"IDTree", &pdf).unwrap().as_dict().unwrap();
        assert_eq!(ids.get(b"Names").unwrap().as_array().unwrap().len(), 4);
    }
}

#[test]
fn native_table_summary_obeys_document_version() {
    let html =
        "<table summary='  Rows by year  '><caption>Sales</caption><tr><td>A</td></tr></table>
        <table summary='  '><tr><td>B</td></tr></table>";
    for version in [
        crate::PdfVersion::V1_6,
        crate::PdfVersion::V1_7,
        crate::PdfVersion::V2_0,
    ] {
        let renderer = crate::Renderer::new(Default::default())
            .unwrap()
            .with_pdf_settings(crate::PdfSettings {
                version,
                ..Default::default()
            });
        let bytes = renderer
            .render_generated_streaming(None, &tagged(), |w| {
                w.write_all(html.as_bytes())?;
                Ok(())
            })
            .unwrap();
        let raw = String::from_utf8_lossy(&bytes);
        let enabled = version >= crate::PdfVersion::V1_7;
        assert_eq!(raw.matches("/Summary ").count(), usize::from(enabled));
        assert_eq!(raw.contains("/Summary (Rows by year)"), enabled);
    }
}

#[test]
fn native_table_headers_obey_document_version() {
    let html = "<table><tr><th id='group' scope='colgroup' colspan='2'>Total</th></tr><tr><td headers='group'>A</td><td headers='group'>B</td></tr></table>";
    for version in [
        crate::PdfVersion::V1_4,
        crate::PdfVersion::V1_5,
        crate::PdfVersion::V1_6,
        crate::PdfVersion::V2_0,
    ] {
        let renderer = crate::Renderer::new(Default::default())
            .unwrap()
            .with_pdf_settings(crate::PdfSettings {
                version,
                ..Default::default()
            });
        let bytes = renderer
            .render_generated_streaming(None, &tagged(), |w| {
                w.write_all(html.as_bytes())?;
                Ok(())
            })
            .unwrap();
        let raw = String::from_utf8_lossy(&bytes);
        assert!(raw.contains("/Scope /Column"));
        for key in ["/Headers [", "/IDTree "] {
            assert_eq!(raw.contains(key), version >= crate::PdfVersion::V1_6);
        }
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn checked_ua_table_headers() {
    let html = "<html lang='en'><title>Report</title><table>
        <thead><tr><th id='group' colspan='2' scope='colgroup'>Total</th></tr>
        <tr><th headers='group' id='first' scope='col'>First</th><th headers='group' id='last' scope='col'>Last</th></tr></thead>
        <tbody><tr><td headers='group first'>A</td><td headers='group last'>B</td></tr></tbody></table></html>";
    let program = std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into());
    let renderer = crate::Renderer::new(Default::default())
        .unwrap()
        .with_verapdf(program, None);
    let config = Config::builder().pdf_ua(true).build();
    let bytes = renderer
        .render_generated_streaming(None, &config, |w| {
            w.write_all(html.as_bytes())?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&bytes)
            .matches("/Headers [")
            .count(),
        4
    );
}

const RUNNING_LINKS: &str = "<html lang=en><title>Report</title><style>
    @page {size:300px 200px; margin:40px; @top-center {content:element(hdr)}}
    body,p {margin:0} .hdr {position:running(hdr)}</style>
    <div class='hdr'><a href='https://example.com/'>Home</a> <a href='#end'>End</a></div>
    <p>Body</p><p style='break-before:page'>Two</p><p style='break-before:page' id=end>Tail</p></html>";

#[test]
fn native_running_links_keep_header_paint_as_artifact() {
    // The last destination arrives in a later read than the header.
    let html = RUNNING_LINKS.replace("Two</p>", &format!("Two</p><!--{}-->", " ".repeat(70_000)));
    for pdf in [stream_pdf(&html), tagged_pdf(RUNNING_LINKS, &tagged())] {
        assert_eq!(pdf.get_pages().len(), 3);
        for page in pdf.get_pages().values() {
            let content = pdf.get_page_content(*page);
            assert!(String::from_utf8_lossy(&content).contains("/Header"));
            let page = pdf.get_dictionary(*page).unwrap();
            let annotations = page.get_deref(b"Annots", &pdf).unwrap().as_array().unwrap();
            assert_eq!(annotations.len(), 2);
            let mut names = Vec::new();
            for annotation in annotations {
                let dict = resolve(&pdf, annotation).as_dict().unwrap();
                assert!(dict.has(b"StructParent"));
                names.push(text(dict, b"Contents"));
            }
            names.sort();
            assert_eq!(names, ["End", "Home"]);
        }
        let links = elements(&pdf, b"Link");
        assert_eq!(links.len(), 2);
        for link in links {
            let mut marks = String::new();
            kids(&pdf, link.get(b"K").unwrap(), &mut marks);
            assert_eq!(marks, "@ @ @");
        }
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn native_running_links_checked_ua() {
    let program = std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into());
    let renderer = crate::Renderer::new(Default::default())
        .unwrap()
        .with_verapdf(program, None);
    let config = Config::builder().pdf_ua(true).build();
    renderer
        .render_generated_streaming(None, &config, |w| {
            w.write_all(RUNNING_LINKS.as_bytes())?;
            Ok(())
        })
        .unwrap();
}

#[test]
fn streamed_zero_rowspan_counts_rows_across_pages_once() {
    let rows = "<tr><td>continued</td></tr>".repeat(45);
    let html = format!(
        "<style>@page {{size:250px 200px;margin:10px}}</style>
        <table><thead><tr><th>Group</th><th>Value</th></tr></thead>
        <tbody><tr><th scope=rowgroup rowspan=0>Group</th><td>First</td></tr>
        {rows}</tbody><tbody><tr><td>Next</td><td>Last</td></tr></tbody></table>"
    );
    for pdf in [stream_pdf(&html), tagged_pdf(&html, &tagged())] {
        assert!(pdf.get_pages().len() > 1);
        let spans: Vec<_> = elements(&pdf, b"TH")
            .iter()
            .filter_map(|cell| {
                cell.get(b"A").ok()?.as_array().ok()?[0]
                    .as_dict()
                    .ok()?
                    .get(b"RowSpan")
                    .ok()?
                    .as_i64()
                    .ok()
            })
            .collect();
        assert_eq!(spans, [46]);
    }
}

#[test]
fn zero_rowspan_includes_empty_cells_in_the_structure() {
    let html = "<table><tbody><tr><th rowspan=0>Group</th><td>A</td></tr>
                <tr><td></td></tr><tr><td>C</td></tr></tbody></table>";
    for pdf in [stream_pdf(html), tagged_pdf(html, &tagged())] {
        assert_eq!(elements(&pdf, b"TR").len(), 3);
        assert_eq!(elements(&pdf, b"TD").len(), 3);
        let head = elements(&pdf, b"TH")[0];
        assert_eq!(
            head.get(b"A").unwrap().as_array().unwrap()[0]
                .as_dict()
                .unwrap()
                .get(b"RowSpan")
                .unwrap()
                .as_i64()
                .unwrap(),
            3
        );
    }
}

#[test]
fn native_body_links_precede_running_links_when_targets_are_deferred() {
    let html = RUNNING_LINKS.replace("<p>Body</p>",
        "<p><a href='#end'>Body</a> <a href='#missing'>Skip</a> <a href='https://example.org/'>Site</a></p>")
        .replace("Two</p>", &format!("Two</p><!--{}-->", " ".repeat(70_000)));
    for pdf in [stream_pdf(&html), tagged_pdf(&html, &tagged())] {
        let pages = pdf.get_pages();
        let page = pdf.get_dictionary(pages[&1]).unwrap();
        let annotations = page.get_deref(b"Annots", &pdf).unwrap().as_array().unwrap();
        let names: Vec<_> = annotations
            .iter()
            .map(|object| {
                let dict = resolve(&pdf, object).as_dict().unwrap();
                assert!(dict.has(b"StructParent"));
                text(dict, b"Contents")
            })
            .collect();
        assert_eq!(names, ["Body", "Site", "Home", "End"]);
    }
}

#[test]
fn streamed_notes_keep_links_and_list_structure() {
    let html = "<p id=ref>Source <a role=doc-noteref href='#fn'>1</a></p>
        <aside style='break-before:page' role='doc-footnote note' id=fn><p>Footnote <a role=doc-backlink href='#ref'>Back</a></p></aside>
        <ol><li role=doc-endnote>Endnote</li><li>Item</li></ol><p role=note>Other</p>";
    let pdf = stream_pdf(html);
    assert_eq!(pdf.get_pages().len(), 2);
    assert_eq!(outline(&pdf), outline(&tagged_pdf(html, &tagged())));
    assert_eq!(elements(&pdf, b"Note").len(), 2);
    assert_eq!(elements(&pdf, b"Link").len(), 2);
    assert!(
        outline(&pdf).contains("LBody[Note[#]]"),
        "{}",
        outline(&pdf)
    );
}

#[test]
fn visible_named_headings_survive_without_text_runs() {
    let html = "<p id=title>Overview</p><h1 aria-labelledby=title></h1>
        <h2 aria-label='Details' style='break-before:page'></h2>
        <h3 style='visibility:hidden'>Hidden</h3>
        <img style='visibility:hidden' alt='Hidden' src='missing.png' width=10 height=10>";
    for pdf in [tagged_pdf(html, &tagged()), stream_pdf(html)] {
        assert_eq!(pdf.get_pages().len(), 2);
        assert_eq!(elements(&pdf, b"H1").len(), 1);
        assert_eq!(text(elements(&pdf, b"H1")[0], b"T"), "Overview");
        assert_eq!(elements(&pdf, b"H2").len(), 1);
        assert_eq!(text(elements(&pdf, b"H2")[0], b"T"), "Details");
        assert!(elements(&pdf, b"H3").is_empty());
        assert!(elements(&pdf, b"Figure").is_empty());
    }
}

#[test]
fn streamed_grouping_spans_pages() {
    let html = "<article><section><blockquote><p>Quote</p><p style='break-before:page'>More</p></blockquote></section></article>";
    let pdf = stream_pdf(html);
    assert_eq!(pdf.get_pages().len(), 2);
    assert_eq!(outline(&pdf), "Document[Art[Sect[BlockQuote[P[#] P[#]]]]]");
    assert_eq!(outline(&pdf), outline(&tagged_pdf(html, &tagged())));
}

#[test]
fn streamed_figure_caption_spans_pages_without_repeating_the_image() {
    let html = r#"<figure><img alt="Chart" src="data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='8' height='8'><rect width='8' height='8'/></svg>"><figcaption style="break-before:page">Summary</figcaption></figure>"#;
    let pdf = stream_pdf(html);
    assert_eq!(pdf.get_pages().len(), 2);
    assert_eq!(outline(&pdf), "Document[Div[Figure[#] Caption[#]]]");
    assert_eq!(text(elements(&pdf, b"Figure")[0], b"Alt"), "Chart");
    assert_eq!(outline(&pdf), outline(&tagged_pdf(html, &tagged())));
}

const INLINE_ROLES: &str = "<!doctype html><html lang=en><title>Terms</title>\
<style>code{font-family:inherit}q::before,q::after{content:none}</style>\
<p>Start <q lang=fr>voir <code lang=en>main</code></q> end</p>\
<p style='break-before:page'><em lang=es>Hola</em> <a href='#next'><code>go</code></a></p>\
<p id=next><i lang=''>Finish</i></p></html>";

#[test]
fn inline_roles_preserve_local_language_and_reading_order() {
    for pdf in [
        tagged_pdf(INLINE_ROLES, &tagged()),
        stream_pdf(INLINE_ROLES),
    ] {
        assert_eq!(pdf.get_pages().len(), 2);
        assert_eq!(elements(&pdf, b"Code").len(), 2, "{}", outline(&pdf));
        assert_eq!(text(elements(&pdf, b"Quote")[0], b"Lang"), "fr");
        assert_eq!(elements(&pdf, b"Span").len(), 1);
        assert_eq!(text(elements(&pdf, b"Span")[0], b"Lang"), "es");
        assert!(
            elements(&pdf, b"Code")
                .iter()
                .any(|e| e.has(b"Lang") && text(e, b"Lang") == "en")
        );
        let tree = outline(&pdf);
        assert!(tree.contains("P[# Quote[# Code[#]] #]"), "{tree}");
        assert!(
            tree.contains("Span[#]") && tree.contains("Link[Code[#] @]"),
            "{tree}"
        );
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn inline_roles_pass_pdf_ua() {
    let config = Config::builder().pdf_ua(true).title("Terms").build();
    let pdf = tagged_pdf(INLINE_ROLES, &config);
    assert_eq!(elements(&pdf, b"Code").len(), 2);
}

#[test]
fn inline_roles_ignore_blank_languages_and_keep_non_link_anchors() {
    let html = "<html lang=en><body lang=de><p><a lang=fr>Bonjour</a> <b lang=' '>End</b></p></body></html>";
    for pdf in [tagged_pdf(html, &tagged()), stream_pdf(html)] {
        assert!(elements(&pdf, b"Link").is_empty());
        assert_eq!(elements(&pdf, b"Span").len(), 1);
        assert_eq!(text(elements(&pdf, b"Span")[0], b"Lang"), "fr");
        assert_eq!(text(elements(&pdf, b"Div")[0], b"Lang"), "de");
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn inline_roles_validate_language_in_streaming_mode() {
    let config = Config::builder().pdf_ua(true).title("Terms").build();
    let renderer = crate::Renderer::new(Default::default())
        .unwrap()
        .with_verapdf(
            std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
            None,
        );
    let render = |html: &str, output: &mut Vec<u8>| {
        renderer.render_generated_streaming_to(None, &config, output, |w| {
            w.write_all(html.as_bytes())?;
            Ok(())
        })
    };
    let mut good = Vec::new();
    render(INLINE_ROLES, &mut good).unwrap();
    let pdf = Document::load_mem(&good).unwrap();
    assert_eq!(text(elements(&pdf, b"Span")[0], b"Lang"), "es");
    let mut invalid = Vec::new();
    let err = render(&INLINE_ROLES.replace("lang=es", "lang=es_ES"), &mut invalid).unwrap_err();
    let fulgur_core::Error::Io(err) = err else {
        panic!("{err}")
    };
    let rejection = err
        .get_ref()
        .unwrap()
        .downcast_ref::<crate::validation::Rejected>()
        .unwrap();
    assert!(rejection.0.iter().any(|d| d.rule == "yuba.tag-language"));
    assert!(!String::from_utf8_lossy(&invalid).contains("pdfuaid:part"));
}

#[test]
fn svg_names_separate_words_without_splitting_inline_text() {
    let html = "<h1>Re<span>ad</span><svg width='16' height='16'><title> report </title></svg>now</h1>\
        <h2>Read <svg width='16' height='16' aria-label='report'></svg> now</h2>\
        <h3>A<svg role='none' width='16' height='16'><title>Decorative</title></svg>B</h3>";
    for pdf in [tagged_pdf(html, &tagged()), stream_pdf(html)] {
        assert_eq!(text(elements(&pdf, b"H1")[0], b"T"), "Read report now");
        assert_eq!(text(elements(&pdf, b"H2")[0], b"T"), "Read report now");
        assert_eq!(text(elements(&pdf, b"H3")[0], b"T"), "AB");
    }
}

#[test]
fn inline_svg_names_respect_visibility_and_replace_descendant_text() {
    let html = "<h1>Map <span hidden>Secret</span>\
        <svg width='15' height='15' aria-label='East'><title>Old</title><desc>Legend</desc>\
        <rect width='15' height='15'><title>Bar</title></rect></svg> today</h1>\
        <h2>Only<svg width='15' height='15' role='presentation'><title>Decoration</title></svg>\
        <svg width='15' height='15' style='visibility:hidden'><title>Hidden</title></svg></h2>\
        <h3>See <svg width='15' height='15' aria-labelledby='name'><title>Old</title></svg></h3>\
        <span id='name' hidden>West</span>";
    for pdf in [tagged_pdf(html, &tagged()), stream_pdf(html)] {
        for (level, name) in [
            (b"H1", "Map East today"),
            (b"H2", "Only"),
            (b"H3", "See West"),
        ] {
            assert_eq!(text(elements(&pdf, level)[0], b"T"), name);
        }
    }
}

#[test]
fn implicit_names_skip_hidden_descendants_but_explicit_labels_can_be_hidden() {
    let html = "<h1>Part<span hidden>Secret</span> One</h1>
        <h2><span style='display:none'>Hidden</span>Title<span hidden style='display:inline'>!</span></h2>
        <h3><span style='visibility:hidden'>Hide<b style='visibility:visible'>Show</b></span></h3>
        <h4 aria-labelledby='label'>Body</h4><div hidden id=label>Label</div>
        <h5>Start<span aria-hidden='TRUE'>Decoration</span><br>End</h5>
        <h6 title='Fallback'><img hidden alt='Secret' src='missing.png'></h6>
        <p><a href='https://example.com/'>Open<span hidden>Secret</span></a></p>";
    for pdf in [tagged_pdf(html, &tagged()), stream_pdf(html)] {
        for (level, name) in [
            (b"H1", "Part One"),
            (b"H2", "Title!"),
            (b"H3", "Show"),
            (b"H4", "Label"),
            (b"H5", "Start End"),
            (b"H6", "Fallback"),
        ] {
            assert_eq!(text(elements(&pdf, level)[0], b"T"), name);
        }
        let page = pdf.get_dictionary(pdf.get_pages()[&1]).unwrap();
        let annotation = resolve(
            &pdf,
            &page.get_deref(b"Annots", &pdf).unwrap().as_array().unwrap()[0],
        )
        .as_dict()
        .unwrap();
        assert_eq!(text(annotation, b"Contents"), "Open");
    }
}

#[test]
fn pdf2_preserves_deep_aria_headings_across_pages() -> Result<(), Box<dyn std::error::Error>> {
    use crate::{PdfSettings, PdfVersion, RenderOptions, Renderer};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("headings.html");
    std::fs::write(
        &path,
        "<html lang=en><h6>Six</h6>\
        <div role='heading' aria-level=' 7 ' lang='fr'>Sept</div>\
        <h2 style='break-before:page' aria-level='65535'>Deep</h2>\
        <p aria-level='8'>Body</p><h3 aria-level='0'>Three</h3>\
        <h1 aria-level='65536'>Overflow</h1></html>",
    )?;
    for version in [
        PdfVersion::V1_4,
        PdfVersion::V1_5,
        PdfVersion::V1_6,
        PdfVersion::V1_7,
        PdfVersion::V2_0,
    ] {
        let renderer = Renderer::new(RenderOptions::default())?.with_pdf_settings(PdfSettings {
            version,
            ..Default::default()
        });
        for bytes in [
            renderer.render(&path, &tagged())?,
            renderer.render_streaming(&path, &tagged())?,
        ] {
            let pdf = parse_without_repair(bytes);
            assert_eq!(pdf.get_pages().len(), 2);
            let tree = outline(&pdf);
            if version == PdfVersion::V2_0 {
                assert_eq!(tree, "Document[H6[#] H7[#] H65535[#] P[#] H3[#] H6[#]]");
                let seventh = elements(&pdf, b"H7")[0];
                let deep = elements(&pdf, b"H65535")[0];
                assert_eq!(text(seventh, b"Lang"), "fr");
                assert_eq!(text(seventh, b"T"), "Sept");
                assert_eq!(text(deep, b"T"), "Deep");
                let ns = seventh.get(b"NS")?.as_reference()?;
                assert_eq!(deep.get(b"NS")?.as_reference()?, ns);
                assert_eq!(
                    text(pdf.get_dictionary(ns)?, b"NS"),
                    "https://www.iso.org/pdf2/ssn"
                );
            } else {
                assert_eq!(tree, "Document[H6[#] H6[#] H6[#] P[#] H3[#] H6[#]]");
            }
        }
    }
    Ok(())
}

#[test]
fn pdf2_emphasis_keeps_nested_content_and_language() {
    use crate::{PdfSettings, PdfVersion, RenderOptions, Renderer};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("inline.html");
    std::fs::write(&path, "<html lang=en><p>Start <strong>important <em lang=fr>mot</em></strong> end</p><p style='break-before:page'><em>again</em></p></html>").unwrap();
    for version in [
        PdfVersion::V1_4,
        PdfVersion::V1_5,
        PdfVersion::V1_6,
        PdfVersion::V1_7,
        PdfVersion::V2_0,
    ] {
        let renderer = Renderer::new(RenderOptions::default())
            .unwrap()
            .with_pdf_settings(PdfSettings {
                version,
                ..Default::default()
            });
        for bytes in [
            renderer.render(&path, &tagged()).unwrap(),
            renderer.render_streaming(&path, &tagged()).unwrap(),
        ] {
            let pdf = Document::load_mem(&bytes).unwrap();
            assert_eq!(pdf.get_pages().len(), 2);
            if version != PdfVersion::V2_0 {
                assert_eq!(text(elements(&pdf, b"Span")[0], b"Lang"), "fr");
                assert!(elements(&pdf, b"Strong").is_empty());
                assert!(elements(&pdf, b"Em").is_empty());
                continue;
            }
            let tree = outline(&pdf);
            assert!(tree.contains("P[# Strong[# Em[#]] #]"), "{tree}");
            let emphasis = elements(&pdf, b"Em");
            assert_eq!(emphasis.len(), 2);
            let strong = elements(&pdf, b"Strong")[0];
            let ns = strong.get(b"NS").unwrap().as_reference().unwrap();
            assert_eq!(
                text(pdf.get_dictionary(ns).unwrap(), b"NS"),
                "https://www.iso.org/pdf2/ssn"
            );
            assert!(
                emphasis
                    .iter()
                    .all(|e| e.get(b"NS").unwrap().as_reference().unwrap() == ns)
            );
            assert!(
                emphasis
                    .iter()
                    .any(|e| e.has(b"Lang") && text(e, b"Lang") == "fr")
            );
        }
    }
}

const RUBY_HTML: &str = "<html lang=ja><title>読み</title>\
<p>前<ruby>東<rt>とう</rt>京<rt>きょう</rt></ruby>後</p>\
<p style='break-before:page'><ruby lang=ja><span>漢字</span><rp>（</rp><rt lang=en>kanji</rt><rp>）</rp></ruby></p></html>";

#[test]
fn ruby_pairs_group_base_text_and_readings_across_versions() {
    use crate::{PdfSettings, PdfVersion, RenderOptions, Renderer};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ruby.html");
    std::fs::write(&path, RUBY_HTML).unwrap();
    for version in [
        PdfVersion::V1_4,
        PdfVersion::V1_5,
        PdfVersion::V1_6,
        PdfVersion::V1_7,
        PdfVersion::V2_0,
    ] {
        let renderer = Renderer::new(RenderOptions::default())
            .unwrap()
            .with_pdf_settings(PdfSettings {
                version,
                ..Default::default()
            });
        for bytes in [
            renderer.render(&path, &tagged()).unwrap(),
            renderer.render_streaming(&path, &tagged()).unwrap(),
        ] {
            let pdf = Document::load_mem(&bytes).unwrap();
            let tree = outline(&pdf);
            assert_eq!(pdf.get_pages().len(), 2);
            if version == PdfVersion::V1_4 {
                for role in [b"Ruby".as_slice(), b"RB", b"RT", b"RP"] {
                    assert!(elements(&pdf, role).is_empty(), "{tree}");
                }
                continue;
            }
            assert_eq!(elements(&pdf, b"Ruby").len(), 2, "{tree}");
            assert_eq!(elements(&pdf, b"RB").len(), 2, "{tree}");
            assert_eq!(elements(&pdf, b"RT").len(), 2, "{tree}");
            assert!(tree.contains("P[# Ruby[RB[# #] RT[# #]] #]"), "{tree}");
            assert!(tree.contains("P[Ruby[RB[Span[#]] RT[#]]]"), "{tree}");
            assert!(
                elements(&pdf, b"RT")
                    .iter()
                    .any(|e| e.has(b"Lang") && text(e, b"Lang") == "en")
            );
            assert!(
                elements(&pdf, b"Ruby")
                    .iter()
                    .any(|e| e.has(b"Lang") && text(e, b"Lang") == "ja")
            );
        }
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn ruby_pairs_pass_pdf_ua() {
    let omitted = "<html lang='ja'><title>振り仮名</title><p><ruby>振<rt>ふ</rt>り<rt></rt>仮名<rt>がな</rt></ruby></p></html>";
    let pdf = tagged_pdf(omitted, &pdf_ua());
    assert_eq!(text(elements(&pdf, b"RT")[0], b"ActualText"), "ふりがな");
    let pdf = tagged_pdf(RUBY_HTML, &pdf_ua());
    assert_eq!(elements(&pdf, b"Ruby").len(), 2);
}

#[test]
fn ruby_incomplete_punctuation_preserves_original_order_as_spans() {
    let html = "<p><ruby>字<rp style='display:inline'>(</rp><rt>じ</rt></ruby></p>\
                <p><ruby>字<rt>じ</rt><rp style='display:inline'>)</rp></ruby></p>";
    for pdf in [tagged_pdf(html, &tagged()), stream_pdf(html)] {
        let tree = outline(&pdf);
        assert_eq!(
            tree.matches("P[Span[# Span[#] Span[#]]]").count(),
            2,
            "{tree}"
        );
    }
}

#[test]
fn ruby_empty_readings_use_the_corresponding_base_in_actual_text() {
    let html = "<p><ruby>振<rt>ふ</rt>り<rt></rt>仮名<rt>がな</rt></ruby></p>\
                <p><ruby>書<rt>か</rt>く<rt></rt></ruby></p>";
    for pdf in [tagged_pdf(html, &tagged()), stream_pdf(html)] {
        let mut readings: Vec<_> = elements(&pdf, b"RT")
            .into_iter()
            .map(|rt| text(rt, b"ActualText"))
            .collect();
        readings.sort();
        assert_eq!(readings, ["かく", "ふりがな"]);
        assert!(
            elements(&pdf, b"Ruby")
                .iter()
                .all(|ruby| !ruby.has(b"ActualText"))
        );
    }
}

fn ruby_fonts() -> fulgur_core::AssetBundle {
    let mut assets = fulgur_core::AssetBundle::new();
    assets
        .add_font_file(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/.fonts/NotoSansJP-Regular.otf"),
        )
        .unwrap();
    assets
}

fn ruby_renderer(assets: &fulgur_core::AssetBundle) -> crate::Renderer<'_> {
    crate::Renderer::new(crate::RenderOptions {
        assets: Some(assets),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap()
}

#[test]
fn ruby_generated_readings_are_not_replaced_with_base_text() {
    let assets = ruby_fonts();
    let renderer = ruby_renderer(&assets);
    for pseudo in ["before", "after"] {
        let html = format!(
            "<style>body{{font-family:'Noto Sans JP'}}rt::{pseudo}{{content:'じ'}}</style><p><ruby>字<rt></rt></ruby></p>"
        );
        let bytes = renderer.render_html(&html, None, &tagged()).unwrap();
        for pdf in [
            Document::load_mem(&bytes).unwrap(),
            stream_pdf_with(&renderer, &html),
        ] {
            let readings = elements(&pdf, b"RT");
            assert_eq!(readings.len(), 1, "{}", outline(&pdf));
            assert!(!readings[0].has(b"ActualText"), "{}", outline(&pdf));
            assert!(pdf.extract_text(&[1]).unwrap().contains("じ"));
        }
    }
}

#[test]
fn ruby_generated_text_preserves_an_unrelated_empty_reading() {
    let assets = ruby_fonts();
    let renderer = ruby_renderer(&assets);
    for pseudo in ["before", "after"] {
        let html = format!(
            "<style>body{{font-family:'Noto Sans JP'}}#a::{pseudo}{{content:'お'}}</style>\
            <p><ruby>振<rt id=a>ふ</rt>り<rt></rt>仮名<rt>がな</rt></ruby></p>"
        );
        let bytes = renderer.render_html(&html, None, &tagged()).unwrap();
        for pdf in [
            Document::load_mem(&bytes).unwrap(),
            stream_pdf_with(&renderer, &html),
        ] {
            let tree = outline(&pdf);
            assert!(elements(&pdf, b"Ruby").is_empty(), "{tree}");
            assert!(elements(&pdf, b"RT").is_empty(), "{tree}");
            let text = pdf.extract_text(&[1]).unwrap();
            for ch in "振おふり仮名がな".chars() {
                assert!(text.contains(ch), "{text}");
            }
        }
    }
}

#[test]
fn ruby_does_not_extend_readings_across_unmatched_bases() {
    let html = "<p><ruby>食<rt>た</rt>べる</ruby></p>\
                <p><ruby>東<rt style='display:none'>とう</rt>京<rt>きょう</rt></ruby></p>\
                <p><ruby><rt>よ</rt>読<rt>よみ</rt></ruby></p>\
                <p><ruby>字<rt>じ</rt><rt>あざ</rt></ruby></p>";
    for pdf in [tagged_pdf(html, &tagged()), stream_pdf(html)] {
        let tree = outline(&pdf);
        assert!(elements(&pdf, b"Ruby").is_empty(), "{tree}");
        assert!(elements(&pdf, b"RT").is_empty(), "{tree}");
        assert!(tree.contains("P[Span[# Span[#] #]]"), "{tree}");
    }
}

#[test]
fn ruby_does_not_infer_hidden_or_nested_readings() {
    let html = "<p><ruby>書<rt>か</rt>く<rt></rt>字<rt style='display:none'>secret</rt></ruby></p>\
                <p><ruby>東<rt>とう</rt><span>京</span><rt></rt></ruby></p>";
    for pdf in [tagged_pdf(html, &tagged()), stream_pdf(html)] {
        assert!(elements(&pdf, b"Ruby").is_empty(), "{}", outline(&pdf));
        assert!(elements(&pdf, b"RT").is_empty());
        assert!(
            elements(&pdf, b"Span")
                .iter()
                .all(|span| !span.has(b"ActualText"))
        );
    }
}

#[test]
fn ruby_keeps_inline_links_languages_and_visible_punctuation() {
    let html = "<html lang=ja><p><ruby>東<rt lang=en>to</rt>京<rt lang=fr>kyo</rt></ruby></p>\
    <p><ruby>字<rp style='display:inline'>(</rp><rt>じ</rt><rp style='display:inline'>)</rp></ruby></p>\
    <p><ruby>空<rt style='display:none'>から</rt></ruby></p>\
    <p><ruby><rt lang=ja>よみ</rt></ruby></p>\
    <p><ruby><a href='https://example.com'>日</a><rt>にち</rt></ruby></p></html>";
    for pdf in [tagged_pdf(html, &tagged()), stream_pdf(html)] {
        let tree = outline(&pdf);
        assert_eq!(elements(&pdf, b"Ruby").len(), 3, "{tree}");
        assert!(tree.contains("Ruby[RB[# #] RT[Span[#] Span[#]]]"), "{tree}");
        for lang in ["en", "fr", "ja"] {
            assert!(
                elements(&pdf, b"Span")
                    .iter()
                    .any(|e| e.has(b"Lang") && text(e, b"Lang") == lang)
            );
        }
        assert!(tree.contains("Ruby[RB[#] RP[#] RT[#] RP[#]]"), "{tree}");
        assert!(tree.contains("P[Span[#]] P[Span[Span[#]]]"), "{tree}");
        assert!(tree.contains("Ruby[RB[Link[# @]] RT[#]]"), "{tree}");
    }
}

const ABBR_HTML: &str = "<html lang=en><title>Terms</title>\
<p><abbr title=' Portable Document Format '>PDF</abbr> <abbr title=' '>x</abbr> <abbr>y</abbr></p>\
<p style='break-before:page'><a href='https://example.org/'><abbr lang=ja title='人工知能'>AI</abbr></a></p></html>";

#[test]
fn abbreviation_expansions_follow_pdf_version_and_preserve_language() {
    use crate::{PdfSettings, PdfVersion, RenderOptions, Renderer};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("abbr.html");
    std::fs::write(&path, ABBR_HTML).unwrap();
    for version in [
        PdfVersion::V1_4,
        PdfVersion::V1_5,
        PdfVersion::V1_6,
        PdfVersion::V1_7,
        PdfVersion::V2_0,
    ] {
        let renderer = Renderer::new(RenderOptions::default())
            .unwrap()
            .with_pdf_settings(PdfSettings {
                version,
                ..Default::default()
            });
        for bytes in [
            renderer.render(&path, &tagged()).unwrap(),
            renderer.render_streaming(&path, &tagged()).unwrap(),
        ] {
            let pdf = parse_without_repair(bytes);
            assert_eq!(pdf.get_pages().len(), 2);
            let spans = elements(&pdf, b"Span");
            let japanese = spans
                .iter()
                .find(|s| s.has(b"Lang") && text(s, b"Lang") == "ja")
                .unwrap();
            assert!(
                outline(&pdf).contains("Link[Span[#] @]"),
                "{}",
                outline(&pdf)
            );
            if version == PdfVersion::V1_4 {
                assert_eq!(spans.len(), 1);
                assert!(!japanese.has(b"E"));
                continue;
            }
            assert_eq!(spans.len(), 2);
            assert_eq!(text(japanese, b"E"), "人工知能");
            assert_eq!(
                text(spans.iter().find(|s| !s.has(b"Lang")).unwrap(), b"E"),
                "Portable Document Format"
            );
            assert!(
                spans
                    .iter()
                    .all(|s| !s.has(b"ActualText") && !s.has(b"Alt"))
            );
        }
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn abbreviation_expansions_pass_pdf_ua() {
    let pdf = tagged_pdf(&ABBR_HTML.replace("abbr", "acronym"), &pdf_ua());
    assert_eq!(
        elements(&pdf, b"Span")
            .iter()
            .filter(|s| s.has(b"E"))
            .count(),
        2
    );
}

#[test]
fn writing_modes_follow_css_and_share_layout_attributes() {
    let pdf = tagged_pdf(
        r#"<style>div {writing-mode:vertical-rl;height:180px} span {writing-mode:horizontal-tb;display:inline-block}</style>
        <div><p>日本語<span>ABC</span></p></div><div>東京</div><p style="direction:rtl">ABC</p>"#,
        &tagged(),
    );
    let layout = |element: &Dictionary| {
        let attrs = element.get(b"A").unwrap().as_array().unwrap();
        let id = attrs[0].as_reference().unwrap();
        let dict = pdf.get_dictionary(id).unwrap();
        assert_eq!(dict.get(b"O").unwrap().as_name().unwrap(), b"Layout");
        (id, dict.get(b"WritingMode").unwrap().as_name().unwrap())
    };
    let columns = elements(&pdf, b"Div");
    assert_eq!(columns.len(), 2);
    assert_eq!(layout(columns[0]).1, b"TbRl");
    assert_eq!(layout(columns[0]), layout(columns[1]));
    assert_eq!(layout(elements(&pdf, b"Span")[0]).1, b"LrTb");
    let paragraphs = elements(&pdf, b"P");
    assert_eq!(paragraphs.len(), 2);
    let overrides: Vec<_> = paragraphs.iter().filter(|p| p.has(b"A")).collect();
    assert_eq!(overrides.len(), 1);
    assert_eq!(layout(overrides[0]).1, b"RlTb");
}

#[test]
#[cfg(feature = "verapdf")]
#[ignore = "requires veraPDF and Japanese fonts"]
fn pdf_ua_vertical_writing_modes() {
    let pdf = tagged_pdf(
        "<meta charset=utf-8><title>縦書き</title><div style='writing-mode:vertical-rl;height:200px'><p>日本語</p></div>",
        &Config::builder().pdf_ua(true).lang("ja").build(),
    );
    assert!(elements(&pdf, b"Div")[0].has(b"A"));
}

#[test]
fn writing_modes_preserve_direction_changes_on_transparent_wrappers() {
    let pdf = tagged_pdf(
        "<p>left <b style='direction:rtl'>right</b></p><div style='writing-mode:vertical-lr'>ABC</div>",
        &tagged(),
    );
    let spans = elements(&pdf, b"Span");
    assert_eq!(spans.len(), 1);
    let attrs = spans[0].get(b"A").unwrap().as_array().unwrap();
    let layout = resolve(&pdf, &attrs[0]).as_dict().unwrap();
    assert_eq!(
        layout.get(b"WritingMode").unwrap().as_name().unwrap(),
        b"RlTb"
    );
    assert!(!elements(&pdf, b"Div")[0].has(b"A"));
}

fn inline_images() -> String {
    format!(
        r#"<!doctype html><html lang="en"><title>Report</title>
    <span hidden id="region">East</span>
    <h1>Map <span lang="fr"><img alt="Nord" src="{INLINE_IMAGE_SRC}" width="8" height="8"></span> today</h1>
    <h2 title="Fallback"><img alt="Logo" src="{INLINE_IMAGE_SRC}" width="8" height="8"></h2>
    <p>Note <span role="doc-footnote" lang="de"><a href="https://example.com/">Read <img
    alt="Old" aria-labelledby="region" src="{INLINE_IMAGE_SRC}" width="8" height="8"> and <img
    aria-label="West" alt="Other" src="{INLINE_IMAGE_SRC}" width="8" height="8"></a></span></p>
    </html>"#
    )
}

#[test]
fn inline_image_names_follow_text_order_and_preserve_note_language() {
    let html = inline_images();
    for pdf in [tagged_pdf(&html, &tagged()), stream_pdf(&html)] {
        assert_eq!(elements(&pdf, b"Figure").len(), 4, "{}", outline(&pdf));
        assert_eq!(text(elements(&pdf, b"Span")[0], b"Lang"), "fr");
        assert_eq!(text(elements(&pdf, b"H1")[0], b"T"), "Map Nord today");
        assert_eq!(text(elements(&pdf, b"H2")[0], b"T"), "Logo");
        assert_eq!(text(elements(&pdf, b"Note")[0], b"Lang"), "de");
        let page = pdf.get_dictionary(pdf.get_pages()[&1]).unwrap();
        let annotations = page.get_deref(b"Annots", &pdf).unwrap().as_array().unwrap();
        assert!(!annotations.is_empty());
        for item in annotations {
            let annotation = resolve(&pdf, item).as_dict().unwrap();
            assert_eq!(text(annotation, b"Contents"), "Read East and West");
        }
    }
}

#[test]
fn inline_image_names_exclude_hidden_artwork() {
    let image = INLINE_IMAGE_SRC;
    let html = format!(
        r#"<h1>Report<img src="{image}" aria-hidden="true" alt="Hidden"><img src="{image}" alt=""></h1>
        <h2 aria-label="Explicit">Old <img src="{image}" alt="Visible"></h2>"#
    );
    for pdf in [tagged_pdf(&html, &tagged()), stream_pdf(&html)] {
        let figures = elements(&pdf, b"Figure");
        assert_eq!(figures.len(), 1, "{}", outline(&pdf));
        assert_eq!(text(figures[0], b"Alt"), "Visible");
        assert_eq!(text(elements(&pdf, b"H1")[0], b"T"), "Report");
        assert_eq!(text(elements(&pdf, b"H2")[0], b"T"), "Explicit");
        // All three rectangles still paint, only the visible label gets a figure.
        let content = pdf.get_page_content(pdf.get_pages()[&1]);
        let ops = lopdf::content::Content::decode(&content)
            .unwrap()
            .operations;
        assert_eq!(
            ops.iter()
                .filter(|op| matches!(op.operator.as_str(), "f" | "f*" | "Do"))
                .count(),
            3
        );
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn inline_image_names_pass_pdf_ua() {
    let pdf = tagged_pdf(&inline_images(), &pdf_ua());
    assert_eq!(text(elements(&pdf, b"H1")[0], b"T"), "Map Nord today");
}

#[test]
fn block_image_names_preserve_word_boundaries() {
    let image = INLINE_IMAGE_SRC;
    let html = format!(
        r#"<style>img {{ display:block }}</style>
        <h1>First<img src="{image}" alt="">Second</h1>
        <h2>Map<img src="{image}" alt="North"><img src="{image}" alt="South">today</h2>
        <h3>A<img style="display:inline" src="{image}" alt="B">C</h3>
        <h4>See <img src="{image}" alt="Map"> now</h4>
        <p><a href="https://example.com/">Read<img src="{image}" alt="Map">now</a></p>"#
    );
    for pdf in [tagged_pdf(&html, &tagged()), stream_pdf(&html)] {
        assert_eq!(text(elements(&pdf, b"H1")[0], b"T"), "First Second");
        assert_eq!(
            text(elements(&pdf, b"H2")[0], b"T"),
            "Map North South today"
        );
        assert_eq!(text(elements(&pdf, b"H3")[0], b"T"), "ABC");
        assert_eq!(text(elements(&pdf, b"H4")[0], b"T"), "See Map now");
        let page = pdf.get_dictionary(pdf.get_pages()[&1]).unwrap();
        let annotations = page.get_deref(b"Annots", &pdf).unwrap().as_array().unwrap();
        assert!(!annotations.is_empty());
        for item in annotations {
            let annotation = resolve(&pdf, item).as_dict().unwrap();
            assert_eq!(text(annotation, b"Contents"), "Read Map now");
        }
    }
}

/// Links, headings and images can all repeat one long target. The limit
/// covers the whole PDF, including margin layouts and streamed pages.
#[test]
fn referenced_names_do_not_grow_with_every_use() {
    let target = "a".repeat(64 * 1024);
    let uses = [
        format!(
            "<a href='https://example.com/'>x{}</a>",
            "<img alt='' aria-labelledby='t'>".repeat(700)
        ),
        "<a href='https://example.com/' aria-labelledby='t'>x</a> ".repeat(700),
        "<h2 aria-labelledby='t'>x</h2>".repeat(700),
    ];
    for body in uses {
        let html = format!("<html lang='en'><title>t</title><p id='t'>{target}</p>{body}</html>");
        for pdf in [stream_pdf(&html), tagged_pdf(&html, &tagged())] {
            let mut total = 0;
            for dict in pdf.objects.values().filter_map(|o| o.as_dict().ok()) {
                for key in [&b"Alt"[..], b"T", b"Contents"] {
                    let Ok(value) = dict.get(key).and_then(lopdf::Object::as_str) else {
                        continue;
                    };
                    assert!(value.len() <= fulgur_core::tagging::MAX_NAME_BYTES);
                    total += value.len();
                }
            }
            // 700 names of 16,000 bytes would exceed 11 million.
            assert!(total > 0 && total <= 9 * 1024 * 1024, "{total}");
        }
    }
}

thread_local! {
    pub(super) static ID_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn label_index_is_lazy_and_shared_within_one_layout() {
    ID_SCANS.set(0);
    tagged_pdf("<h1>Plain</h1>", &tagged());
    assert_eq!(ID_SCANS.get(), 0);
    let pdf = tagged_pdf(
        "<div hidden id='a'>First</div><div hidden id='a'>Duplicate</div>
         <h1 aria-labelledby='a'>Fallback</h1>
         <h2 style='break-before:page' aria-labelledby='b a'>Fallback</h2>
         <div hidden id='b'>Second</div>",
        &tagged(),
    );
    assert_eq!(pdf.get_pages().len(), 2);
    assert_eq!(text(elements(&pdf, b"H1")[0], b"T"), "First");
    assert_eq!(text(elements(&pdf, b"H2")[0], b"T"), "Second First");
    assert_eq!(ID_SCANS.get(), 1);
}

#[test]
fn label_index_sees_ids_in_later_streaming_input() {
    let html = format!(
        "<div hidden id='early'>Early</div><h1 aria-labelledby='early'>Fallback</h1>
         <p style='break-before:page'>Page two</p><p style='break-before:page'>Page three</p>
         <!--{}--><div hidden id='late'>Late</div>
         <h2 style='break-before:page' aria-labelledby='late'>Fallback</h2>",
        "x".repeat(70 * 1024),
    );
    ID_SCANS.set(0);
    let pdf = stream_pdf(&html);
    assert_eq!(text(elements(&pdf, b"H1")[0], b"T"), "Early");
    assert_eq!(text(elements(&pdf, b"H2")[0], b"T"), "Late");
    assert!(ID_SCANS.get() >= 2);
}
