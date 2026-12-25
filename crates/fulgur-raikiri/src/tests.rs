use super::*;
use fulgur_core::{Config, Error, Margin, PageSize};
use raikiri_html::{DocumentLayout, DomView, FragmentKind, LayoutConfig, LayoutStatus, NodeId};
use raikiri_traits::AbortController;
use std::path::{Path, PathBuf};

const PAGE_AREA: [f32; 4] = [20.0, 20.0, 280.0, 180.0];
const CSS: &str = "<style>@page { size: 300px 200px; margin: 20px } body { margin:0 } p { margin:0; height:30px }</style>";

// Exercise the same UA fixtures against the external verifier when the
// standalone build has no implicit validator.
pub(crate) fn render_tag_fixture(path: &Path, config: &Config) -> Result<Vec<u8>> {
    #[cfg(feature = "verapdf")]
    if config.pdf_ua {
        let program = std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into());
        return Renderer::new(Default::default())?
            .with_verapdf(program, None)
            .render(path, config);
    }
    render(path, config)
}

#[test]
fn ua_requires_verifier_before_opening_input() {
    let config = Config::builder().pdf_ua(true).build();
    let path = tempfile::tempdir().unwrap().path().join("missing.html");
    let error = render(&path, &config).unwrap_err();
    assert!(error.to_string().contains("verifier"), "{error}");
}

fn input(html: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.html");
    std::fs::write(&path, html).unwrap();
    (dir, path)
}

fn completed(path: &Path) -> DocumentLayout {
    match layout_file(path, &Config::default(), LayoutConfig::default()).unwrap() {
        LayoutStatus::Completed(result) => result,
        _ => panic!("expected a completed layout"),
    }
}

fn find_id(view: DomView<'_>, node: NodeId, id: &str) -> Option<NodeId> {
    if view.attr(node, "id") == Some(id) {
        return Some(node);
    }
    view.children(node)
        .find_map(|child| find_id(view, child, id))
}

#[test]
fn single_page_geometry_and_fragment_origin() {
    let (_dir, path) = input(&format!("{CSS}<p>Hello</p>"));
    let result = completed(&path);
    assert_eq!(result.page_count(), 1);
    let page = result.page(0).unwrap();
    let geometry = page.geometry();
    let r = geometry.page_box;
    assert_eq!((r.x, r.y, r.width, r.height), (0.0, 0.0, 300.0, 200.0));
    let r = geometry.content_box;
    assert_eq!((r.x, r.y, r.width, r.height), (20.0, 20.0, 260.0, 160.0));
    let m = geometry.margins;
    assert_eq!((m.top, m.right, m.bottom, m.left), (20.0, 20.0, 20.0, 20.0));
    let paragraph = page
        .fragments()
        .find(|f| page.dom().local_name(f.node()) == Some("p"))
        .unwrap();
    assert_eq!((paragraph.rect().x, paragraph.rect().y), (20.0, 20.0));
    assert!(
        page.fragments()
            .any(|f| f.kind() == FragmentKind::Text && f.line_range().is_some())
    );
}

#[test]
fn explicit_break_creates_second_page() {
    let (_dir, path) = input(&format!(
        "{CSS}<p id=first>Hello</p><p id=second style='break-before:page'>World</p>"
    ));
    let result = completed(&path);
    assert_eq!(result.page_count(), 2);
    for (index, id) in [(0, "first"), (1, "second")] {
        let page = result.page(index).unwrap();
        assert_eq!(page.index(), index);
        assert!(
            page.fragments()
                .any(|f| page.dom().attr(f.node(), "id") == Some(id))
        );
        assert!(!page.fragments().any(|f| page.dom().attr(f.node(), "id")
            == Some(if index == 0 { "second" } else { "first" })));
    }
}

#[test]
fn border_widths_snap_to_whole_css_pixels() {
    // Browsers floor a used border width to whole CSS pixels and keep one pixel
    // for any visible border, so `1pt` (1.333px) is `1px`, `0.5pt` is `1px`,
    // `1.5pt` (2px) is `2px`, `thin` is `1px` and `2.4px` is `2px`.
    let cases = [
        ("a", "border:1pt solid", 12.0),
        ("b", "border:0.5pt solid", 12.0),
        ("c", "border:1.5pt solid", 14.0),
        ("d", "border:thin solid", 12.0),
        ("e", "border:2.4px solid", 14.0),
        // A sub-pixel width still shows one pixel, but no border style or a
        // zero width leaves nothing to snap.
        ("f", "border:0.1px solid", 12.0),
        ("g", "border:0 solid", 10.0),
        ("h", "border:5px none", 10.0),
    ];
    let boxes: String = cases
        .iter()
        .map(|(id, border, _)| {
            format!("<div id={id} style='{border}; width:10px; height:10px'></div>")
        })
        .collect();
    let (_dir, path) = input(&format!("{CSS}{boxes}"));
    let result = completed(&path);
    let page = result.page(0).unwrap();
    for (id, border, outer) in cases {
        let fragment = page
            .fragments()
            .find(|f| page.dom().attr(f.node(), "id") == Some(id))
            .unwrap_or_else(|| panic!("no fragment for #{id}"));
        let rect = fragment.rect();
        assert_eq!((rect.width, rect.height), (outer, outer), "{border}");
    }
}

/// Three cards of 53px (a 21px line, 15px padding above and below, and `1pt`
/// borders that snap to 1px) end at 159px of the 160px page content, and a
/// heading forces a second page. With the fractional 1.333px borders the cards
/// would be 53.67px high and end at 161px, so the third would not fit and
/// would move to a second page of its own, leaving the heading on a third.
fn bordered_cards() -> String {
    let cards: String = (1..=3)
        .map(|n| format!("<div class=card><p>Card {n}</p></div>"))
        .collect();
    format!(
        "{CSS}<style>\
         .card {{ border: 1pt solid; padding: 15px 0 }}\
         .card p {{ height: auto; line-height: 21px }}\
         h2 {{ margin: 0; break-before: page }}\
         </style>{cards}<h2>Next</h2>"
    )
}

#[test]
fn bordered_cards_break_pages_like_a_browser() {
    let (_dir, path) = input(&bordered_cards());
    let result = completed(&path);
    assert_eq!(result.page_count(), 2);
    let page = result.page(0).unwrap();
    let cards_on_first_page = page
        .fragments()
        .filter(|f| page.dom().attr(f.node(), "class") == Some("card"))
        .count();
    assert_eq!(cards_on_first_page, 3);
}

#[test]
fn bordered_cards_make_the_same_pdf_pages_when_batched_and_streamed() {
    let (_dir, path) = input(&bordered_cards());
    let batch = render(&path, &Config::default()).expect("batch PDF");
    let streamed = render_streaming(&path, &Config::default(), &RenderOptions::default())
        .expect("streamed PDF");
    for pdf in [batch, streamed] {
        let pdf = lopdf::Document::load_mem(&pdf).expect("a readable PDF");
        assert_eq!(pdf.get_pages().len(), 2);
    }
}

#[test]
fn hidden_element_has_no_fragment() {
    let (_dir, path) = input("<div id=hidden style='display:none'>Hidden</div><p>Visible</p>");
    let result = completed(&path);
    let view = result.page(0).unwrap().dom();
    let hidden = find_id(view, view.root(), "hidden").unwrap();
    assert!(!result.is_rendered(hidden));
    assert!(
        result
            .pages()
            .all(|page| page.fragments().all(|f| f.node() != hidden))
    );
}

#[test]
fn already_aborted_layout_returns_aborted() {
    let (_dir, path) = input("<p>Hello</p>");
    let controller = AbortController::new();
    controller.abort();
    let config = LayoutConfig::builder()
        .signal(Some(controller.signal.clone()))
        .build();
    let status = layout_file(&path, &Config::default(), config).unwrap();
    assert!(matches!(status, LayoutStatus::Aborted));
    // An aborted layout has nothing to draw.
    assert!(matches!(
        draw(
            status,
            &crate::images::Resources {
                inner: RenderResources::new(),
                cmyk_profile: None,
                originals: &Default::default()
            },
            &Config::default(),
            bookmarks::BookmarkCollector::default(),
            &url::Url::from_file_path(path.canonicalize().unwrap()).unwrap(),
            Default::default(),
            None,
        ),
        Err(Error::Layout(_))
    ));
}

#[test]
fn render_writes_one_pdf_page_per_layout_page() {
    let (_dir, path) = input(&format!(
        "{CSS}<p style=\"background-color: rgb(0, 128, 0); border: 2px solid red\">one</p>\
         <p style=\"break-before: page\">two</p>"
    ));
    let bytes = render(&path, &Config::default()).expect("PDF bytes");
    let pdf = lopdf::Document::load_mem(&bytes).expect("a readable PDF");
    let pages = pdf.get_pages();
    assert_eq!(pages.len(), 2);
    // 300 x 200 CSS px is 225 x 150 pt.
    let first = pdf.get_object(*pages.get(&1).unwrap()).unwrap();
    let media_box = first.as_dict().unwrap().get(b"MediaBox").unwrap();
    let media_box: Vec<f32> = media_box
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_float().unwrap())
        .collect();
    assert_eq!(media_box, vec![0.0, 0.0, 225.0, 150.0]);
}

#[test]
fn render_preserves_input_io_error() {
    let dir = tempfile::tempdir().unwrap();
    match render(&dir.path().join("missing.html"), &Config::default()) {
        Err(Error::Io(error)) => assert_eq!(error.kind(), std::io::ErrorKind::NotFound),
        other => panic!("expected IO error, got {other:?}"),
    }
}

// macOS file systems (APFS) only accept UTF-8 file names, so a path with a
// non-UTF-8 byte cannot be created there; other Unix systems store raw bytes.
#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn non_utf8_input_filename_is_accepted() {
    use std::os::unix::ffi::OsStringExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir
        .path()
        .join(std::ffi::OsString::from_vec(b"input-\xff.html".to_vec()));
    std::fs::write(&path, "<p>Hello</p>").unwrap();
    assert_eq!(completed(&path).page_count(), 1);
    assert!(render(&path, &Config::default()).is_ok_and(|bytes| bytes.starts_with(b"%PDF")));
}

#[test]
fn render_draws_extractable_text_with_one_font_per_face() {
    let (_dir, path) = input(&format!(
        "{CSS}<p>Hello <b>bold</b> world</p><p style=\"color: rgb(200, 0, 0)\">second line</p>"
    ));
    let bytes = render(&path, &Config::default()).expect("PDF bytes");
    let pdf = lopdf::Document::load_mem(&bytes).expect("a readable PDF");
    let text = pdf.extract_text(&[1]).expect("extractable text");
    let words: Vec<&str> = text.split_whitespace().collect();
    assert_eq!(words, ["Hello", "bold", "world", "second", "line"]);
    // The regular face is shared by both paragraphs; bold is a second face.
    let fonts = pdf
        .objects
        .values()
        .filter(|object| {
            object.as_dict().is_ok_and(|dict| {
                dict.get(b"Type")
                    .is_ok_and(|t| t.as_name().is_ok_and(|n| n == b"Font"))
            }) && object.as_dict().is_ok_and(|dict| {
                dict.get(b"Subtype")
                    .is_ok_and(|t| t.as_name().is_ok_and(|n| n == b"Type0"))
            })
        })
        .count();
    assert_eq!(fonts, 2);
}

#[test]
fn hidden_boxes_and_transparent_text_draw_nothing() {
    let (_dir, path) = input(&format!(
        "{CSS}<p>kept</p>\
         <p style=\"visibility: hidden; background-color: red; border: 3px solid red\">hidden</p>\
         <p style=\"color: transparent\">clear</p>"
    ));
    let bytes = render(&path, &Config::default()).expect("PDF bytes");
    let pdf = lopdf::Document::load_mem(&bytes).expect("a readable PDF");
    let text = pdf.extract_text(&[1]).expect("extractable text");
    assert_eq!(text.split_whitespace().collect::<Vec<_>>(), ["kept"]);
    // Nothing red is filled: the hidden box draws no background or border.
    let content = pdf.get_page_content(*pdf.get_pages().get(&1).unwrap());
    let content = String::from_utf8_lossy(&content);
    assert!(!content.contains("1 0 0 rg"), "{content}");
}

/// The decoded content of each transparency group Form XObject.
fn group_forms(pdf: &lopdf::Document) -> Vec<String> {
    pdf.objects
        .values()
        .filter_map(|object| object.as_stream().ok())
        .filter(|stream| {
            stream.dict.has(b"Group")
                && stream
                    .dict
                    .get(b"Subtype")
                    .is_ok_and(|t| t.as_name().is_ok_and(|n| n == b"Form"))
        })
        .map(|stream| {
            String::from_utf8_lossy(
                &stream
                    .decompressed_content()
                    .unwrap_or_else(|_| stream.content.clone()),
            )
            .into_owned()
        })
        .collect()
}

/// Whether some graphics state sets the fill opacity to `alpha`.
fn has_fill_opacity(pdf: &lopdf::Document, alpha: f32) -> bool {
    pdf.objects
        .values()
        .filter_map(|object| object.as_dict().ok())
        .any(|dict| dict.get(b"ca").ok().and_then(|value| value.as_float().ok()) == Some(alpha))
}

#[test]
fn inline_element_opacity_composites_its_text_and_box_as_a_group() {
    let (_dir, path) = input(&format!(
        "{CSS}<p>kept <span style=\"opacity: 0.5; background: rgb(0, 0, 255)\">faded</span> kept</p>"
    ));
    let bytes = render(&path, &Config::default()).expect("PDF bytes");
    let pdf = lopdf::Document::load_mem(&bytes).expect("a readable PDF");
    // The page itself shows only the paragraph's own text; the span's
    // text is in the group.
    let text = pdf.extract_text(&[1]).expect("extractable text");
    assert_eq!(
        text.split_whitespace().collect::<Vec<_>>(),
        ["kept", "kept"]
    );
    assert!(has_fill_opacity(&pdf, 0.5));
    // The span's background and glyphs are drawn inside one group.
    let forms = group_forms(&pdf);
    assert!(
        forms.iter().any(|form| form.contains("0 0 1 rg")
            && form
                .split_whitespace()
                .any(|word| matches!(word, "Tj" | "TJ"))),
        "{forms:?}"
    );
}

#[test]
fn display_contents_opacity_has_no_box_to_apply_to() {
    let (_dir, path) = input(&format!(
        "{CSS}<div style=\"display: contents; opacity: 0.5\"><p>block</p></div>\
         <p>a<span style=\"display: contents; opacity: 0.5\">b</span>c</p>"
    ));
    let bytes = render(&path, &Config::default()).expect("PDF bytes");
    let pdf = lopdf::Document::load_mem(&bytes).expect("a readable PDF");
    let text = pdf.extract_text(&[1]).expect("extractable text");
    assert_eq!(text.split_whitespace().collect::<String>(), "blockabc");
    assert!(!has_fill_opacity(&pdf, 0.5));
    assert!(group_forms(&pdf).is_empty());
}

#[test]
fn margin_boxes_draw_the_running_element_of_each_page() {
    let (_dir, path) = input(
        "<style>@page { size: 300px 200px; margin: 40px; @top-center { content: element(hdr) } } \
         body { margin: 0 } p { margin: 0 } \
         .hdr { position: running(hdr); background: rgb(0, 128, 0) }</style>\
         <div class=\"hdr\">Alpha</div><p>one</p>\
         <div class=\"hdr\">Beta</div><p style=\"break-before: page\">two</p>",
    );
    let bytes = render(&path, &Config::default()).expect("PDF bytes");
    let pdf = lopdf::Document::load_mem(&bytes).expect("a readable PDF");
    let words = |page: u32| {
        let text = pdf.extract_text(&[page]).expect("extractable text");
        text.split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    // Each page shows its own header, drawn before the page body, instead of
    // the document-wide text of the last header.
    assert_eq!(words(1), ["Alpha", "one"]);
    assert_eq!(words(2), ["Beta", "two"]);
    // The element is drawn as laid out, with its background.
    let content = pdf.get_page_content(*pdf.get_pages().get(&1).unwrap());
    let operations = lopdf::content::Content::decode(&content)
        .unwrap()
        .operations;
    assert!(fill_colors(&operations).contains(&[0, 128, 0]));
}

fn combined_running_header() -> Vec<u8> {
    let (_dir, path) = input(
        "<style>@page { size: 300px 200px; margin: 40px; \
         @top-center { content: \"Chapter: \" element(hdr) } } \
         body { margin: 0 } p { margin: 0 } .hdr { position: running(hdr) }</style>\
         <div class=\"hdr\">Alpha</div><p>one</p>",
    );
    render(&path, &Config::default()).expect("PDF bytes")
}

#[test]
fn an_element_combined_with_other_content_draws_the_box_text() {
    let bytes = combined_running_header();
    let pdf = lopdf::Document::load_mem(&bytes).expect("a readable PDF");
    let text = pdf.extract_text(&[1]).expect("extractable text");
    // `element()` cannot be combined with other values (CSS GCPM 3 §1.2.1):
    // the box keeps its flattened text rather than losing the literal.
    // lopdf adds a space after every TJ array, even within a word.
    assert_eq!(
        text.split_whitespace().collect::<String>(),
        "Chapter:Alphaone"
    );
}

#[test]
#[ignore = "requires pdftotext"]
fn combined_running_header_preserves_word_spacing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("header.pdf");
    std::fs::write(&path, combined_running_header()).unwrap();
    let output = std::process::Command::new("pdftotext")
        .arg("-layout")
        .arg(path)
        .arg("-")
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        text.split_whitespace().collect::<Vec<_>>(),
        ["Chapter:", "Alpha", "one"]
    );
}

/// Render `html` and decode the drawing operations of every content stream:
/// page contents and Form XObjects, including transparency groups.
fn operations(html: &str) -> (lopdf::Document, Vec<lopdf::content::Operation>) {
    operations_with(html, &RenderOptions::default())
}

fn operations_with(
    html: &str,
    options: &RenderOptions<'_>,
) -> (lopdf::Document, Vec<lopdf::content::Operation>) {
    let (_dir, path) = input(html);
    let bytes = render_with_options(&path, &Config::default(), options).expect("PDF bytes");
    let pdf = lopdf::Document::load_mem(&bytes).expect("a readable PDF");
    let operations = operations_of(&pdf);
    (pdf, operations)
}

// For exact text assertions, decode the string operands with the font's
// ToUnicode mapping. lopdf extract_text inserts a space after every TJ array,
// including a kerning adjustment in the middle of a word.
fn first_page_text_runs(pdf: &lopdf::Document) -> String {
    let page = pdf.get_pages()[&1];
    let fonts = pdf.get_page_fonts(page).unwrap();
    let mut encoding = None;
    let mut text = String::new();
    for op in pdf.get_and_decode_page_content(page).unwrap().operations {
        let items = match op.operator.as_str() {
            "Tf" => {
                encoding = Some(
                    fonts[op.operands[0].as_name().unwrap()]
                        .get_font_encoding(pdf)
                        .unwrap(),
                );
                continue;
            }
            "ET" => {
                text.push('\n');
                continue;
            }
            "Tj" | "'" | "\"" => &op.operands,
            "TJ" => op.operands[0].as_array().unwrap(),
            _ => continue,
        };
        for item in items {
            if let lopdf::Object::String(bytes, _) = item {
                encoding
                    .as_ref()
                    .unwrap()
                    .write_to_string(bytes, &mut text)
                    .unwrap();
            }
        }
    }
    text
}

/// The drawing operations of every content stream of `pdf`: page contents
/// and Form XObjects.
pub(crate) fn operations_of(pdf: &lopdf::Document) -> Vec<lopdf::content::Operation> {
    let mut operations = Vec::new();
    for page in pdf.get_pages().values() {
        let content = pdf.get_page_content(*page);
        operations.extend(
            lopdf::content::Content::decode(&content)
                .unwrap()
                .operations,
        );
    }
    for object in pdf.objects.values() {
        let Ok(stream) = object.as_stream() else {
            continue;
        };
        let is_form = stream
            .dict
            .get(b"Subtype")
            .is_ok_and(|subtype| subtype.as_name().is_ok_and(|name| name == b"Form"));
        if is_form {
            let content = stream.get_plain_content().unwrap();
            operations.extend(
                lopdf::content::Content::decode(&content)
                    .unwrap()
                    .operations,
            );
        }
    }
    operations
}

pub(crate) fn count(operations: &[lopdf::content::Operation], operator: &str) -> usize {
    operations
        .iter()
        .filter(|operation| operation.operator == operator)
        .count()
}

/// Whether any dictionary in the document, at any depth, has
/// `/ShadingType shading_type`.
pub(crate) fn has_shading(pdf: &lopdf::Document, shading_type: i64) -> bool {
    fn in_dict(dict: &lopdf::Dictionary, shading_type: i64) -> bool {
        dict.iter().any(|(key, value)| {
            (key == b"ShadingType" && value.as_i64().is_ok_and(|t| t == shading_type))
                || in_object(value, shading_type)
        })
    }
    fn in_object(object: &lopdf::Object, shading_type: i64) -> bool {
        match object {
            lopdf::Object::Dictionary(dict) => in_dict(dict, shading_type),
            lopdf::Object::Stream(stream) => in_dict(&stream.dict, shading_type),
            lopdf::Object::Array(items) => items.iter().any(|item| in_object(item, shading_type)),
            _ => false,
        }
    }
    pdf.objects
        .values()
        .any(|object| in_object(object, shading_type))
}

/// Compose PDF graphics state transforms in content stream order.
pub(crate) fn transforms(ops: &[lopdf::content::Operation]) -> impl Iterator<Item = [f32; 6]> + '_ {
    let mut matrix = [1., 0., 0., 1., 0., 0.];
    let mut stack = Vec::new();
    ops.iter().map(move |op| {
        match op.operator.as_str() {
            "q" => stack.push(matrix),
            "Q" => matrix = stack.pop().unwrap(),
            "cm" => {
                let [a, b, c, d, e, f] = matrix;
                let [x, y, u, v, h, k]: [f32; 6] =
                    std::array::from_fn(|i| op.operands[i].as_float().unwrap());
                matrix = [
                    a * x + c * y,
                    b * x + d * y,
                    a * u + c * v,
                    b * u + d * v,
                    a * h + c * k + e,
                    b * h + d * k + f,
                ];
            }
            _ => {}
        }
        matrix
    })
}

/// Bounds of each clipping path in CSS pixels for a 200px tall page.
fn path_bounds(ops: &[lopdf::content::Operation], clip: &str) -> Vec<[f32; 4]> {
    let mut bounds = Vec::new();
    let empty = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    let mut bbox = empty;
    for (op, [a, b, c, d, e, f]) in ops.iter().zip(transforms(ops)) {
        let mut point = |x: f32, y: f32| {
            let x_pt = a * x + c * y + e;
            let y_pt = b * x + d * y + f;
            let (x, y) = (x_pt / 0.75, (150. - y_pt) / 0.75);
            bbox = [
                bbox[0].min(x),
                bbox[1].min(y),
                bbox[2].max(x),
                bbox[3].max(y),
            ];
        };
        match op.operator.as_str() {
            "re" => {
                let [x, y, w, h]: [f32; 4] =
                    std::array::from_fn(|i| op.operands[i].as_float().unwrap());
                point(x, y);
                point(x + w, y);
                point(x + w, y + h);
                point(x, y + h);
            }
            "m" | "l" | "c" | "v" | "y" => {
                for [x, y] in op.operands.as_chunks::<2>().0 {
                    point(x.as_float().unwrap(), y.as_float().unwrap());
                }
            }
            name if name == clip => bounds.push(std::mem::replace(&mut bbox, empty)),
            "n" | "f" | "f*" | "S" | "s" | "B" | "B*" | "b" | "b*" => bbox = empty,
            _ => {}
        }
    }
    bounds
}

fn clip_bounds(operations: &[lopdf::content::Operation]) -> Vec<[f32; 4]> {
    path_bounds(operations, "W")
}

/// RGB fill colors set with `rg`, in 0-255.
fn fill_colors(operations: &[lopdf::content::Operation]) -> Vec<[u8; 3]> {
    operations
        .iter()
        .filter(|operation| operation.operator == "rg")
        .map(|operation| {
            let channel = |index: usize| {
                (operation.operands[index].as_float().unwrap() * 255.0).round() as u8
            };
            [channel(0), channel(1), channel(2)]
        })
        .collect()
}

#[test]
fn rounded_corners_draw_curves_and_square_ones_do_not() {
    let (_, square) = operations(&format!(
        "{CSS}<p style=\"background-color: rgb(0, 128, 0); border: 2px solid red\">x</p>"
    ));
    assert_eq!(count(&square, "c"), 0);
    let (_, rounded) = operations(&format!(
        "{CSS}<p style=\"background-color: rgb(0, 128, 0); border: 2px solid red; \
         border-radius: 10px\">x</p>"
    ));
    // The background and the outer and inner outline of the border ring
    // each have four corners.
    assert_eq!(count(&rounded, "c"), 12, "{rounded:?}");
    // The ring is one even-odd fill.
    assert_eq!(count(&rounded, "f*"), 1);
}

#[test]
fn percentage_radius_draws_an_ellipse() {
    let (_, operations) = operations(&format!(
        "{CSS}<p style=\"background-color: rgb(0, 128, 0); width: 80px; border-radius: 50%\"></p>"
    ));
    // 80 x 30 with 50%: radii of 40 x 15, so the curve from the top edge
    // to the right edge spans that much.
    let curve = operations.iter().find(|op| op.operator == "c").unwrap();
    let end: Vec<f32> = curve.operands[4..6]
        .iter()
        .map(|value| value.as_float().unwrap())
        .collect();
    let start = operations
        .iter()
        .find(|op| op.operator == "m")
        .map(|op| op.operands[0].as_float().unwrap())
        .unwrap();
    assert!((start - 60.0).abs() < 0.01, "{start}");
    assert_eq!(end, [100.0, 35.0]);
}

#[test]
fn gradients_produce_axial_and_radial_shadings() {
    let (pdf, _) = operations(&format!(
        "{CSS}<p style=\"background-image: linear-gradient(45deg, red, blue)\"></p>"
    ));
    assert!(has_shading(&pdf, 2));
    assert!(!has_shading(&pdf, 3));
    let (pdf, _) = operations(&format!(
        "{CSS}<p style=\"background-image: radial-gradient(circle, red, blue)\"></p>"
    ));
    assert!(has_shading(&pdf, 3));
    // A single calculator function repeats the authored stops.
    let (pdf, _) = operations(&format!(
        "{CSS}<p style=\"background-image: \
         repeating-linear-gradient(red 0px, red 5px, blue 5px, blue 10px)\"></p>"
    ));
    assert!(has_shading(&pdf, 2));
    assert_one_period(&pdf);
}

fn assert_one_period(pdf: &lopdf::Document) {
    let shading = shadings(pdf);
    assert_eq!(shading.len(), 1);
    let id = shading[0].get(b"Function").unwrap().as_reference().unwrap();
    let function = pdf.get_object(id).unwrap().as_stream().unwrap();
    assert_eq!(
        function
            .dict
            .get(b"FunctionType")
            .unwrap()
            .as_i64()
            .unwrap(),
        4
    );
    let bytes = function.get_plain_content().unwrap();
    assert_eq!(String::from_utf8_lossy(&bytes).matches("floor").count(), 1);
}

#[test]
fn border_images_replace_the_border_styles() {
    let blue_fill = |operations: &[lopdf::content::Operation]| {
        operations.iter().any(|operation| {
            operation.operator == "rg"
                && operation
                    .operands
                    .iter()
                    .map(|operand| operand.as_float().unwrap_or(-1.0))
                    .eq([0.0, 0.0, 1.0])
        })
    };
    let border = "border: 10px solid rgb(0, 0, 255)";
    let (pdf, plain) = operations(&format!("{CSS}<p style=\"{border}\"></p>"));
    assert!(blue_fill(&plain));
    assert!(!has_shading(&pdf, 2));
    let (pdf, imaged) = operations(&format!(
        "{CSS}<p style=\"{border}; border-image: linear-gradient(red, green) 30% round\"></p>"
    ));
    assert!(!blue_fill(&imaged));
    assert!(has_shading(&pdf, 2));
}

#[test]
fn page_clip_precedes_positioned_content() {
    for position in ["static", "relative", "absolute", "fixed"] {
        let (_, ops) = operations(&format!(
            "{CSS}<div style='position:{position};margin-left:-20px;width:100px;height:40px;background:red'></div>"
        ));
        assert_eq!(clip_bounds(&ops), [PAGE_AREA], "{position}");
        let clip = ops.iter().position(|op| op.operator == "W").unwrap();
        assert!(fill_colors(&ops[clip..]).contains(&[255, 0, 0]));
    }
}

#[test]
fn collapsed_dots_are_clipped_to_the_cell_edge() {
    let (_, ops) = operations(&format!(
        "<!doctype html>{CSS}<table style='margin-left:40px;border-collapse:collapse;\
         width:120px;table-layout:fixed'><tr><td style='height:40px;padding:0;\
         border-top:8px dotted red'></td></tr></table>"
    ));
    let stroke = ops.iter().position(|op| op.operator == "S").unwrap();
    assert_eq!(
        clip_bounds(&ops[..stroke]),
        [PAGE_AREA, [60.0, 20.0, 180.0, 28.0]]
    );
    assert_eq!(count(&ops, "q"), count(&ops, "Q"));
}

#[test]
fn collapsed_cells_paint_the_winning_line_between_the_side_borders() {
    let table = |top: &str| {
        operations(&format!(
            "<!doctype html>{CSS}<style>table {{border-collapse:collapse;width:240px;table-layout:fixed;border:solid blue;border-width:0 40px 0 20px}}
             td {{height:40px;padding:0}}</style><table><tr><td style='border-bottom:4px solid red'></td></tr>
             <tr><td style='border-top:{top}'></td></tr></table>"
        )).1
    };
    let ops = table("8px solid lime");
    let colors = fill_colors(&ops);
    assert!(!colors.contains(&[255, 0, 0]));
    let start = ops
        .iter()
        .position(|op| {
            op.operator == "rg"
                && op
                    .operands
                    .iter()
                    .map(|v| v.as_float().unwrap())
                    .eq([0.0, 1.0, 0.0])
        })
        .unwrap();
    // The 240px table starts at x=20. Its 20px and 40px side borders
    // leave x=40..220 for the 8px rule below the first 40px row.
    let end = start
        + ops[start..]
            .iter()
            .position(|op| matches!(op.operator.as_str(), "f" | "f*"))
            .unwrap();
    assert_eq!(
        path_bounds(&ops[..=end], &ops[end].operator).last(),
        Some(&[40., 60., 220., 68.])
    );
    assert!(!fill_colors(&table("hidden")).contains(&[255, 0, 0]));
}

#[test]
fn collapsed_table_cells_keep_their_border_styles() {
    let cell = |collapse: &str| {
        let (pdf, _) = operations(&format!(
            "{CSS}<table style=\"border-collapse: {collapse}\"><tr>\
             <td style=\"border: 10px solid rgb(0, 0, 255); \
             border-image: linear-gradient(red, green) 30% round\">a</td></tr></table>"
        ));
        has_shading(&pdf, 2)
    };
    assert!(!cell("collapse"));
    assert!(cell("separate"));
}

#[test]
fn overflow_hidden_clips_descendants_to_the_padding_box() {
    let child = "<div style=\"height: 100px; background-color: blue\">text</div>";
    let (_, visible) = operations(&format!(
        "{CSS}<div style=\"height: 40px; border: 5px solid black\">{child}</div>"
    ));
    assert_eq!(clip_bounds(&visible), [PAGE_AREA]);
    let (_, hidden) = operations(&format!(
        "{CSS}<div style=\"height: 40px; border: 5px solid black; overflow: hidden\">{child}</div>"
    ));
    // The child's background and its text are painted in separate phases
    // (CSS 2 Appendix E), each under the clip at the padding box: the border
    // box at (20, 20) inset by the 5px border, 40px high.
    assert_eq!(count(&hidden, "W"), 3, "{hidden:?}");
    assert_eq!(
        clip_bounds(&hidden),
        [
            PAGE_AREA,
            [25.0, 25.0, 275.0, 65.0],
            [25.0, 25.0, 275.0, 65.0]
        ]
    );
}

#[test]
fn overflow_clip_on_one_axis_clips_only_that_axis() {
    let html = |overflow: &str| {
        format!(
            "{CSS}<div style=\"width: 50px; height: 40px; {overflow}\">\
             <div style=\"width: 200px; height: 100px; background-color: blue\"></div></div>"
        )
    };
    // `clip` beside `visible`: clipped to the 50px width, open over the
    // whole page height.
    let (_, clip) = operations(&html("overflow-x: clip"));
    assert_eq!(clip_bounds(&clip), [PAGE_AREA, [20.0, 0.0, 70.0, 200.0]]);
    // `hidden` beside `visible`: the visible axis computes to `auto`
    // (CSS Overflow 3 §3.1), so both axes clip.
    let (_, hidden) = operations(&html("overflow-x: hidden; overflow-y: visible"));
    assert_eq!(clip_bounds(&hidden), [PAGE_AREA, [20.0, 20.0, 70.0, 60.0]]);
}

#[test]
fn rounded_overflow_clip_follows_the_padding_curve() {
    let (_, operations) = operations(&format!(
        "{CSS}<div style=\"height: 40px; border-radius: 10px; overflow: hidden\">\
         <div style=\"height: 100px; background-color: blue\"></div></div>"
    ));
    let clip_index = operations
        .iter()
        .rposition(|op| op.operator == "W")
        .unwrap();
    let clip_path = &operations[..clip_index];
    let last_move = clip_path.iter().rposition(|op| op.operator == "m").unwrap();
    assert_eq!(count(&clip_path[last_move..], "c"), 4);
}

#[test]
fn body_overflow_does_not_clip_the_document() {
    let (_, operations) = operations(
        "<style>@page { size: 300px 200px; margin: 20px } body { margin: 0; overflow: hidden; \
         height: 10px }</style><p style=\"background-color: blue; height: 50px\"></p>",
    );
    assert_eq!(clip_bounds(&operations), [PAGE_AREA]);
}

#[test]
fn dashed_and_dotted_borders_set_dash_patterns() {
    let dash_arrays = |style: &str| {
        let (_, operations) = operations(&format!(
            "{CSS}<p style=\"width: 100px; border: 4px {style} rgb(0, 0, 255)\"></p>"
        ));
        operations
            .iter()
            .filter(|op| op.operator == "d")
            .map(|op| {
                op.operands[0]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|value| value.as_float().unwrap())
                    .collect::<Vec<f32>>()
            })
            .collect::<Vec<_>>()
    };
    let dashed = dash_arrays("dashed");
    // One pattern per side; each is a dash of three widths and a gap.
    assert_eq!(dashed.len(), 4, "{dashed:?}");
    assert!(
        dashed
            .iter()
            .all(|array| array.len() == 2 && array[0] == 12.0)
    );
    let dotted = dash_arrays("dotted");
    assert_eq!(dotted.len(), 4, "{dotted:?}");
    // Zero-length dashes with round caps make dots.
    assert!(dotted.iter().all(|array| array[0] == 0.0 && array[1] > 0.0));
    assert!(dash_arrays("solid").is_empty());
}

#[test]
fn double_and_three_d_borders_split_the_border_area() {
    let (_, double) = operations(&format!(
        "{CSS}<p style=\"border: 9px double rgb(0, 0, 255)\"></p>"
    ));
    // Two lines, each an even-odd ring.
    assert_eq!(count(&double, "f*"), 2);
    let (_, inset) = operations(&format!(
        "{CSS}<p style=\"border: 4px inset rgb(200, 200, 200)\"></p>"
    ));
    let colors = fill_colors(&inset);
    // Top and left are shaded, bottom and right lit.
    assert!(colors.contains(&[100, 100, 100]), "{colors:?}");
    assert!(colors.contains(&[227, 227, 227]), "{colors:?}");
    let (_, groove) = operations(&format!(
        "{CSS}<p style=\"border: 4px groove rgb(200, 200, 200)\"></p>"
    ));
    // Each side has an outer and an inner half.
    assert_eq!(count(&groove, "f*"), 8);
}

/// Every shading dictionary in the document.
fn shadings(pdf: &lopdf::Document) -> Vec<&lopdf::Dictionary> {
    pdf.objects
        .values()
        .filter_map(|object| match object {
            lopdf::Object::Dictionary(dict) => Some(dict),
            lopdf::Object::Stream(stream) => Some(&stream.dict),
            _ => None,
        })
        .filter(|dict| dict.has(b"ShadingType"))
        .collect()
}

fn floats(object: &lopdf::Object) -> Vec<f32> {
    object
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_float().unwrap())
        .collect()
}

fn assert_close(got: &[f32], want: &[f32]) {
    assert_eq!(got.len(), want.len(), "{got:?} vs {want:?}");
    for (g, w) in got.iter().zip(want) {
        assert!((g - w).abs() < 0.01, "{got:?} vs {want:?}");
    }
}

/// Render one 260 x 30 px paragraph at (20, 20) with `style` and return the
/// document and the `/Coords` of its only shading, if any.
fn gradient_box(
    style: &str,
) -> (
    lopdf::Document,
    Vec<lopdf::content::Operation>,
    Option<Vec<f32>>,
) {
    let (pdf, operations) = operations(&format!("{CSS}<p style=\"{style}\"></p>"));
    let all = shadings(&pdf);
    assert!(all.len() <= 1, "{all:?}");
    let coords = all
        .first()
        .and_then(|dict| dict.get(b"Coords").ok())
        .map(floats);
    (pdf, operations, coords)
}

/// The stop colors of a shading's function, in 0-255: include both sides
/// of a discontinuity between adjacent stitched segments.
fn stop_colors(pdf: &lopdf::Document, shading: &lopdf::Dictionary) -> Vec<[u8; 3]> {
    let resolve = |object: &lopdf::Object| -> lopdf::Dictionary {
        match object {
            lopdf::Object::Reference(id) => match pdf.get_object(*id).unwrap() {
                lopdf::Object::Stream(stream) => stream.dict.clone(),
                other => other.as_dict().unwrap().clone(),
            },
            other => other.as_dict().unwrap().clone(),
        }
    };
    let color = |dict: &lopdf::Dictionary, key: &[u8]| {
        let values = floats(dict.get(key).unwrap());
        [0, 1, 2].map(|index| (values[index] * 255.0).round() as u8)
    };
    let function = resolve(shading.get(b"Function").unwrap());
    let parts: Vec<lopdf::Dictionary> = match function.get(b"Functions") {
        Ok(functions) => functions.as_array().unwrap().iter().map(resolve).collect(),
        Err(_) => vec![function],
    };
    let mut colors = Vec::new();
    for part in &parts {
        let start = color(part, b"C0");
        if colors.last() != Some(&start) {
            colors.push(start);
        }
        colors.push(color(part, b"C1"));
    }
    colors
}

/// Position of `point` along the gradient line `[x1, y1, x2, y2]`, as a
/// fraction of the line.
fn along(line: &[f32], point: (f32, f32)) -> f32 {
    let (dx, dy) = (line[2] - line[0], line[3] - line[1]);
    ((point.0 - line[0]) * dx + (point.1 - line[1]) * dy) / (dx * dx + dy * dy)
}

#[test]
fn linear_gradient_lines_follow_sides_angles_and_corners() {
    // Sides: the line spans the box from edge to edge through the center.
    for (direction, want) in [
        ("to right", [20.0, 35.0, 280.0, 35.0]),
        ("to left", [280.0, 35.0, 20.0, 35.0]),
        ("to top", [150.0, 50.0, 150.0, 20.0]),
        ("180deg", [150.0, 20.0, 150.0, 50.0]),
    ] {
        let (_, _, coords) = gradient_box(&format!(
            "background-image: linear-gradient({direction}, red, blue)"
        ));
        assert_close(&coords.unwrap(), &want);
    }
    // Corners and angles (CSS Images 3 §3.1.1): the corner the line points
    // to is at 100% and the opposite one at 0%.
    for (direction, start, end) in [
        ("to top right", (20.0, 50.0), (280.0, 20.0)),
        ("to bottom left", (280.0, 20.0), (20.0, 50.0)),
        ("45deg", (20.0, 50.0), (280.0, 20.0)),
        ("135deg", (20.0, 20.0), (280.0, 50.0)),
    ] {
        let (_, _, coords) = gradient_box(&format!(
            "background-image: linear-gradient({direction}, red, blue)"
        ));
        let line = coords.unwrap();
        assert!(along(&line, start).abs() < 1e-3, "{direction}: {line:?}");
        assert!(
            (along(&line, end) - 1.0).abs() < 1e-3,
            "{direction}: {line:?}"
        );
    }
    // A magic corner makes the 50% line join the two other corners, so the
    // line is perpendicular to that diagonal (it is not 45 degrees here).
    let (_, _, coords) = gradient_box("background-image: linear-gradient(to top right, red, blue)");
    let line = coords.unwrap();
    let (dx, dy) = (line[2] - line[0], line[3] - line[1]);
    assert!((dx * 260.0 + dy * 30.0).abs() < 1e-2, "{line:?}");
}

#[test]
fn linear_gradient_stop_positions_move_the_shading_ends() {
    // 25% and 75% of the 260px line.
    let (pdf, _, coords) =
        gradient_box("background-image: linear-gradient(to right, red 25%, blue 75%)");
    assert_close(&coords.unwrap(), &[85.0, 35.0, 215.0, 35.0]);
    assert_eq!(
        stop_colors(&pdf, shadings(&pdf)[0]),
        [[255, 0, 0], [0, 0, 255]]
    );
    // Both stops at one point: a hard edge there, red before and blue after.
    let (pdf, _, coords) =
        gradient_box("background-image: linear-gradient(to right, red 50%, blue 50%)");
    let coords = coords.unwrap();
    assert_close(&coords, &[20., 35., 280., 35.]);
    let shading = shadings(&pdf)[0];
    let function = pdf
        .dereference(shading.get(b"Function").unwrap())
        .unwrap()
        .1
        .as_dict()
        .unwrap();
    assert_eq!(floats(function.get(b"Bounds").unwrap()), [0.5]);
    assert_eq!(
        stop_colors(&pdf, shading),
        [[255, 0, 0], [255, 0, 0], [0, 0, 255], [0, 0, 255]]
    );
    // A calc() of a percentage and a length: 10% + 20px and 90% - 20px.
    let (_, _, coords) = gradient_box(
        "background-image: linear-gradient(to right, red calc(10% + 20px), blue calc(90% - 20px))",
    );
    assert_close(&coords.unwrap(), &[66.0, 35.0, 234.0, 35.0]);
}

#[test]
fn gradient_stops_resolve_currentcolor() {
    let (pdf, _, _) = gradient_box(
        "color: rgb(0, 128, 0); background-image: linear-gradient(currentcolor, blue)",
    );
    assert_eq!(
        stop_colors(&pdf, shadings(&pdf)[0]),
        [[0, 128, 0], [0, 0, 255]]
    );
}

#[test]
fn wide_repeating_gradients_keep_shading_geometry_inside_the_tile() {
    let (_, _, coords) = gradient_box(
        "background-image: repeating-linear-gradient(red -100000000000%, blue 100000000000%)",
    );
    assert_close(&coords.unwrap(), &[150., 20., 150., 50.]);
    let (_, _, coords) = gradient_box(
        "background-image: repeating-radial-gradient(circle, red -100000000000%, blue 100000000000%)",
    );
    assert_close(
        &coords.unwrap(),
        &[150., 35., 0., 150., 35., 130f32.hypot(15.)],
    );
}

#[test]
fn zero_length_repeating_gradient_draws_its_last_color() {
    let (pdf, operations, _) =
        gradient_box("background-image: repeating-linear-gradient(red 10px, blue 10px)");
    assert!(shadings(&pdf).is_empty());
    assert!(fill_colors(&operations).contains(&[0, 0, 255]));
}

#[test]
fn gradient_on_an_empty_box_draws_nothing() {
    let (pdf, operations, _) =
        gradient_box("height: 0; background-image: linear-gradient(red, blue)");
    assert!(shadings(&pdf).is_empty());
    assert_eq!(count(&operations, "f"), 0);
    // A painting area with an empty positioning area: no gradient box.
    let (pdf, _, _) = gradient_box(
        "height: 0; padding: 10px; background-origin: content-box; \
         background-image: linear-gradient(red, blue)",
    );
    assert!(shadings(&pdf).is_empty());
}

/// `/Coords` of a radial gradient on the test paragraph and the vertical
/// scale its ellipse applies (`ry / rx`).
fn radial(gradient: &str) -> (Vec<f32>, f32) {
    let (_, ops, coords) = gradient_box(&format!("background-image: {gradient}"));
    let coords = coords.unwrap_or_else(|| panic!("no shading for {gradient}"));
    assert_eq!(coords.len(), 6, "{coords:?}");
    let matrix = ops
        .iter()
        .zip(transforms(&ops))
        .find(|(op, _)| op.operator == "sh")
        .unwrap()
        .1;
    (coords, matrix[3] / -matrix[0])
}

#[test]
fn radial_gradient_sizes_follow_the_extent_keywords() {
    // Center at (30, 10) in the 260 x 30 box: sides 30 / 230 px away
    // horizontally and 10 / 20 px vertically.
    let at = "at 30px 10px";
    let center = [50.0, 30.0];
    let corner = 30f32.hypot(10.0);
    let far_corner = 230f32.hypot(20.0);
    let root2 = std::f32::consts::SQRT_2;
    for (shape, radius, scale) in [
        ("circle closest-side", 10.0, 1.0),
        ("circle farthest-side", 230.0, 1.0),
        ("circle closest-corner", corner, 1.0),
        ("circle farthest-corner", far_corner, 1.0),
        ("closest-side", 30.0, 10.0 / 30.0),
        ("farthest-side", 230.0, 20.0 / 230.0),
        ("closest-corner", 30.0 * root2, 10.0 / 30.0),
        ("farthest-corner", 230.0 * root2, 20.0 / 230.0),
    ] {
        let (coords, got_scale) = radial(&format!("radial-gradient({shape} {at}, red, blue)"));
        assert_close(
            &coords,
            &[center[0], center[1], 0.0, center[0], center[1], radius],
        );
        assert!((got_scale - scale).abs() < 1e-3, "{shape}: {got_scale}");
    }
}

#[test]
fn radial_gradient_explicit_sizes_and_positions() {
    let (coords, scale) = radial("radial-gradient(circle 10px, red, blue)");
    assert_close(&coords, &[150.0, 35.0, 0.0, 150.0, 35.0, 10.0]);
    assert_eq!(scale, 1.0);
    let (coords, scale) = radial("radial-gradient(20px 10px, red, blue)");
    assert_eq!(coords[5], 20.0);
    assert!((scale - 0.5).abs() < 1e-4);
    // Percentages refer to the box: 50% of 260 and 25% of 30.
    let (coords, scale) = radial("radial-gradient(50% 25%, red, blue)");
    assert_eq!(coords[5], 130.0);
    assert!((scale - 7.5 / 130.0).abs() < 1e-4);
    // A calc() radius adds its length to the percentage of the box.
    let (coords, scale) = radial("radial-gradient(calc(10% + 10px) calc(50% + 5px), red, blue)");
    assert_eq!(coords[5], 36.0);
    assert!((scale - 20.0 / 36.0).abs() < 1e-4);
    // Offsets from the right and bottom edges.
    let (coords, _) = radial("radial-gradient(at right 10px bottom 5px, red, blue)");
    assert_close(&coords[..2], &[270.0, 45.0]);
}

#[test]
fn degenerate_radial_gradients_draw_their_last_color() {
    // A zero-size ending shape (CSS Images 3 §3.2.3): flat stops of the
    // last color.
    let (pdf, ops, _) = gradient_box("background-image: radial-gradient(circle 0px, red, blue)");
    assert!(shadings(&pdf).is_empty());
    assert!(fill_colors(&ops).contains(&[0, 0, 255]));
    // Its alpha is kept: half-transparent blue gets an opacity shading;
    // a transparent last color draws nothing.
    let (pdf, _) = operations(&format!(
        "{CSS}<p style=\"background-image: \
         radial-gradient(circle 0px, red, rgba(0, 0, 255, 0.5))\"></p>"
    ));
    assert_eq!(
        stop_colors(&pdf, color_shading(&pdf)),
        [[0, 0, 255], [0, 0, 255]]
    );
    assert!(shadings(&pdf).len() > 1, "an opacity shading");
    let (pdf, operations, _) =
        gradient_box("background-image: radial-gradient(circle 0px, red, transparent)");
    assert!(shadings(&pdf).is_empty());
    assert_eq!(count(&operations, "f"), 0);
    // Every stop before the center, where no radius reaches: only the last color remains.
    let (pdf, operations, _) =
        gradient_box("background-image: radial-gradient(red -20px, blue -10px)");
    assert!(shadings(&pdf).is_empty());
    assert!(fill_colors(&operations).contains(&[0, 0, 255]));
}

#[test]
fn repeating_radial_gradient_repeats_to_the_farthest_corner() {
    let (pdf, _, coords) =
        gradient_box("background-image: repeating-radial-gradient(circle, red 0px, blue 10px)");
    let coords = coords.unwrap();
    // The farthest corner is hypot(130, 15) px from the center; the stops
    // repeat every 10px up to it.
    assert!(coords[5] >= 130f32.hypot(15.0), "{coords:?}");
    assert_one_period(&pdf);
}

#[test]
fn conic_gradients_sweep_from_the_start_angle_around_the_center() {
    // Inspect the outer corners of the RGB Coons patches in CSS space.
    // Each flag-zero patch has twelve 16-bit coordinate pairs and four colors.
    let sweep = |gradient: &str, center: [f32; 2]| {
        // Transparent sweeps still use a mesh with a separate alpha mask.
        let gradient = gradient
            .replace("red", "rgba(255,0,0,.5)")
            .replace("blue", "rgba(0,0,255,.5)");
        let (pdf, mut ops) = operations(&format!(
            r#"{CSS}<p style="background-image:{gradient}"></p>"#
        ));
        // Follow the painted color form at its invocation so the page CTM
        // applies to the mesh. The separate mask also contains a shading.
        let page = pdf.get_dictionary(pdf.get_pages()[&1]).unwrap();
        let resource = |dict: &lopdf::Dictionary, kind: &[u8], op: &lopdf::content::Operation| {
            let name = op.operands[0].as_name().unwrap();
            let resources = dict
                .get_deref(b"Resources", &pdf)
                .unwrap()
                .as_dict()
                .unwrap();
            let group = resources.get_deref(kind, &pdf).unwrap().as_dict().unwrap();
            pdf.get_object(group.get(name).unwrap().as_reference().unwrap())
                .unwrap()
                .as_stream()
                .unwrap()
        };
        let call = ops.iter().position(|op| op.operator == "Do").unwrap();
        let form = resource(page, b"XObject", &ops[call]);
        assert!(!form.dict.has(b"Matrix"));
        ops.truncate(call);
        ops.extend(
            lopdf::content::Content::decode(&form.get_plain_content().unwrap())
                .unwrap()
                .operations,
        );
        let (paint, [a, b, c, d, e, f]) = ops
            .iter()
            .zip(transforms(&ops))
            .find(|(op, _)| op.operator == "sh")
            .unwrap();
        let mesh = resource(&form.dict, b"Shading", paint);
        assert_eq!(mesh.dict.get(b"ShadingType").unwrap().as_i64().unwrap(), 6);
        assert_eq!(
            mesh.dict.get(b"ColorSpace").unwrap().as_name().unwrap(),
            b"DeviceRGB"
        );
        assert_close(&[e / 0.75, (150. - f) / 0.75], &center);
        let data = mesh.get_plain_content().unwrap();
        let (patches, remainder) = data.as_chunks::<61>();
        assert!(remainder.is_empty());
        let mut corners = Vec::new();
        for patch in patches {
            assert_eq!(patch[0], 0);
            for (index, color) in [(13, 52), (25, 55)] {
                let component = |i: usize| {
                    f32::from(u16::from_be_bytes([patch[i], patch[i + 1]])) / 32767.5 - 1.
                };
                let (x, y) = (component(index), component(index + 2));
                let angle = (a * x + c * y)
                    .atan2(b * x + d * y)
                    .to_degrees()
                    .rem_euclid(360.);
                corners.push((angle, patch[color + 2]));
            }
        }
        corners
    };
    let check = |(angle, blue): (f32, u8), expected: f32, value: u8| {
        assert!(
            ((angle - expected + 180.).rem_euclid(360.) - 180.).abs() < 0.01,
            "{angle} vs {expected}"
        );
        assert!(blue.abs_diff(value) <= 1, "{blue} vs {value}");
    };
    let corners = sweep(
        "conic-gradient(from 45deg at 25% 50%, red 10%, blue 90deg)",
        [85., 35.],
    );
    check(corners[0], 45., 0);
    check(
        *corners.iter().take_while(|(_, b)| *b == 0).last().unwrap(),
        81.,
        0,
    );
    check(*corners.iter().find(|(_, b)| *b == 255).unwrap(), 135., 255);
    check(*corners.last().unwrap(), 45., 255);
    for (gradient, start, end) in [
        ("conic-gradient(red, blue)", 0, 255),
        ("conic-gradient(red -90deg, blue 450deg)", 43, 213),
    ] {
        let corners = sweep(gradient, [150., 35.]);
        check(corners[0], 0., start);
        check(*corners.last().unwrap(), 360., end);
    }
    let (pdf, _, _) =
        gradient_box("background-image: repeating-conic-gradient(red 0deg, blue 30deg)");
    assert!(has_shading(&pdf, 1));
    assert_one_period(&pdf);
}

#[test]
fn background_clip_selects_the_painting_area() {
    let fills = |clip: &str| {
        let (_, operations) = operations(&format!(
            "{CSS}<p style=\"border: 5px solid transparent; padding: 10px; \
             background-color: rgb(0, 128, 0); background-clip: {clip}\"></p>"
        ));
        // The background is the only fill: its path is the clip box.
        let bounds = path_bounds(&operations, "f");
        assert_eq!(bounds.len(), 1);
        [bounds[0][0], bounds[0][1]]
    };
    // The border box starts at (20, 20).
    assert_eq!(fills("border-box"), [20.0, 20.0]);
    assert_eq!(fills("padding-box"), [25.0, 25.0]);
    assert_eq!(fills("content-box"), [35.0, 35.0]);
    // A percentage padding refers to the containing block's width: 10% of
    // the 260px page area is 26px, read back from the layout's content box.
    let (_, operations) = operations(&format!(
        "{CSS}<p style=\"border: 5px solid transparent; padding: 5px 10%; \
         background-color: rgb(0, 128, 0); background-clip: content-box\"></p>"
    ));
    assert_eq!(path_bounds(&operations, "f"), [[51., 30., 249., 60.]]);
}

/// Dash arrays of every `d` operator.
fn dash_patterns(operations: &[lopdf::content::Operation]) -> Vec<Vec<f32>> {
    operations
        .iter()
        .filter(|op| op.operator == "d")
        .map(|op| floats(&op.operands[0]))
        .collect()
}

#[test]
fn rounded_dashed_and_dotted_borders_fit_the_outline() {
    for style in ["dotted", "dashed"] {
        let (_, operations) = operations(&format!(
            "{CSS}<p style=\"border: 4px {style} rgb(0, 0, 255); border-radius: 10px\"></p>"
        ));
        // Four identical sides: one stroke of the whole center line.
        let patterns = dash_patterns(&operations);
        assert_eq!(patterns.len(), 1, "{style}: {patterns:?}");
        assert_eq!(count(&operations, "S"), 1);
        assert_eq!(count(&operations, "c"), 4);
        // The center line is the 260 x 38 border box inset by 2px, with 8px
        // corners: 2 * (256 + 34) - 8 * 8 + 2 * pi * 8 px around.
        let perimeter = 2.0 * (256.0 + 34.0) - 64.0 + 2.0 * std::f32::consts::PI * 8.0;
        let period = patterns[0][0] + patterns[0][1];
        let repeats = perimeter / period;
        assert!(
            (repeats - repeats.round()).abs() < 1e-2,
            "{style}: {repeats}"
        );
        if style == "dotted" {
            assert_eq!(patterns[0][0], 0.0);
        } else {
            assert_eq!(patterns[0][0], patterns[0][1]);
        }
    }
    // Sides that differ are each stroked inside their own region and the
    // border ring.
    let (_, operations) = operations(&format!(
        "{CSS}<p style=\"border: 4px dashed rgb(0, 0, 255); border-left-color: red; \
         border-radius: 10px\"></p>"
    ));
    assert_eq!(dash_patterns(&operations).len(), 4);
    assert_eq!(count(&operations, "W*"), 4);
}

#[test]
fn a_dashed_side_too_short_for_two_dashes_is_one_dash() {
    let (_, operations) = operations(&format!(
        "{CSS}<p style=\"width: 4px; height: 4px; border: 2px dashed rgb(0, 0, 255)\"></p>"
    ));
    // Each side is 8px long and a dash is 6px: one dash over the whole side.
    let patterns = dash_patterns(&operations);
    assert_eq!(patterns.len(), 4);
    assert!(
        patterns.iter().all(|array| array == &[8.0, 0.0]),
        "{patterns:?}"
    );
}

#[test]
fn sides_with_different_colors_are_painted_in_their_own_regions() {
    let (_, operations) = operations(&format!(
        "{CSS}<p style=\"border: 4px solid rgb(255, 0, 0); border-top-color: rgb(0, 0, 255); \
         border-bottom-style: none\"></p>"
    ));
    // Three visible sides, each clipped to its corner-mitred region.
    assert_eq!(count(&operations, "W"), 4);
    assert_eq!(count(&operations, "f*"), 3);
    let colors = fill_colors(&operations);
    assert_eq!(colors.iter().filter(|c| **c == [0, 0, 255]).count(), 1);
    assert_eq!(colors.iter().filter(|c| **c == [255, 0, 0]).count(), 2);
    // The top region runs from the outer corners to the inner ones.
    assert_eq!(clip_bounds(&operations)[1], [20.0, 20.0, 280.0, 24.0]);
}

#[test]
fn double_borders_are_solid_below_three_pixels_and_split_per_side() {
    let (_, thin) = operations(&format!(
        "{CSS}<p style=\"border: 2px double rgb(0, 0, 255)\"></p>"
    ));
    assert_eq!(count(&thin, "f*"), 1);
    // Sides that differ in color: two lines per side, in four regions.
    let (_, mixed) = operations(&format!(
        "{CSS}<p style=\"border: 9px double rgb(0, 0, 255); border-top-color: red\"></p>"
    ));
    assert_eq!(count(&mixed, "W"), 5);
    assert_eq!(count(&mixed, "f*"), 8);
}

#[test]
fn three_d_borders_shade_by_side() {
    let colors = |style: &str| {
        let (_, operations) = operations(&format!(
            "{CSS}<p style=\"border: 4px {style} rgb(200, 200, 200)\"></p>"
        ));
        fill_colors(&operations)
    };
    let (dark, light) = ([100, 100, 100], [227, 227, 227]);
    // Sides are painted top, right, bottom, left.
    assert_eq!(colors("outset"), [light, dark, dark, light]);
    assert_eq!(colors("inset"), [dark, light, light, dark]);
    // Groove: outer half then inner half of each side.
    assert_eq!(
        colors("groove"),
        [dark, light, light, dark, light, dark, dark, light]
    );
    assert_eq!(
        colors("ridge"),
        [light, dark, dark, light, dark, light, light, dark]
    );
}

#[test]
fn clip_switches_between_sibling_overflow_boxes() {
    let child = "<div style=\"height: 60px; background-color: blue\">x</div>";
    let (_, operations) = operations(&format!(
        "{CSS}<div style=\"height: 20px; overflow: hidden\">{child}</div>\
         <div style=\"height: 20px; overflow: hidden\">{child}</div>\
         <p style=\"background-color: green\">after</p>"
    ));
    let bounds = clip_bounds(&operations);
    // The block backgrounds of both subtrees are painted before their text
    // (CSS 2 Appendix E), so each phase switches from the first clip to the
    // second after popping the first.
    assert_eq!(
        bounds,
        [
            PAGE_AREA,
            [20.0, 20.0, 280.0, 40.0],
            [20.0, 40.0, 280.0, 60.0],
            [20.0, 20.0, 280.0, 40.0],
            [20.0, 40.0, 280.0, 60.0],
        ]
    );
    // Every pushed clip is popped: the graphics states balance.
    assert_eq!(count(&operations, "q"), count(&operations, "Q"));
}

#[test]
fn overflow_clip_on_the_vertical_axis_leaves_the_horizontal_open() {
    let (_, operations) = operations(&format!(
        "{CSS}<div style=\"width: 50px; height: 40px; overflow-y: clip\">\
         <div style=\"width: 200px; height: 100px; background-color: blue\"></div></div>"
    ));
    assert_eq!(
        clip_bounds(&operations),
        [PAGE_AREA, [0.0, 20.0, 300.0, 60.0]]
    );
}

#[test]
fn an_empty_overflow_box_hides_its_content() {
    let (_, operations) = operations(&format!(
        "{CSS}<div style=\"height: 0; overflow: hidden\">\
         <div style=\"height: 50px; background-color: blue\"></div></div>"
    ));
    // The clip still exists, around no area at all.
    let bounds = clip_bounds(&operations);
    assert_eq!(bounds.len(), 2);
    assert_eq!(bounds[0], PAGE_AREA);
    assert!(bounds[1][2] <= bounds[1][0] || bounds[1][3] <= bounds[1][1]);
}

#[test]
fn generated_content_is_clipped_by_its_element() {
    let (pdf, operations) = operations(
        "<style>@page { size: 300px 200px; margin: 20px } body { margin: 0 } \
         div::before { content: 'gen' }</style>\
         <div style=\"height: 20px; overflow: hidden\"></div>",
    );
    let text = pdf.extract_text(&[1]).unwrap();
    assert_eq!(text.split_whitespace().collect::<Vec<_>>(), ["gen"]);
    let clip = operations
        .iter()
        .rposition(|op| op.operator == "W")
        .unwrap();
    let text_start = operations
        .iter()
        .position(|op| op.operator == "BT")
        .unwrap();
    assert!(clip < text_start);
}

/// The `/ColorSpace /DeviceRGB` shading of a translucent gradient (the
/// opacity goes to a separate gray shading in a soft mask).
fn color_shading(pdf: &lopdf::Document) -> &lopdf::Dictionary {
    let color: Vec<_> = shadings(pdf)
        .into_iter()
        .filter(|dict| {
            dict.get(b"ColorSpace")
                .is_ok_and(|space| space.as_name().is_ok_and(|name| name == b"DeviceRGB"))
        })
        .collect();
    assert_eq!(color.len(), 1);
    color[0]
}

#[test]
fn translucent_gradients_interpolate_in_premultiplied_alpha() {
    // Toward `transparent` (transparent black) the color stays red while
    // only the opacity fades: no dark fringe.
    let (pdf, _) = operations(&format!(
        "{CSS}<p style=\"background-image: linear-gradient(to right, red, transparent)\"></p>"
    ));
    assert_eq!(
        stop_colors(&pdf, color_shading(&pdf)),
        [[255, 0, 0], [255, 0, 0]]
    );
    assert!(shadings(&pdf).len() > 1, "an opacity shading");
    // A transparent stop between two colors takes each neighbor's color on
    // its side.
    let (pdf, _) = operations(&format!(
        "{CSS}<p style=\"background-image: \
         linear-gradient(to right, red, transparent, blue)\"></p>"
    ));
    assert_eq!(
        stop_colors(&pdf, color_shading(&pdf)),
        [[255, 0, 0], [255, 0, 0], [0, 0, 255], [0, 0, 255]]
    );
    // Two partial opacities: the color between them is sampled.
    let (pdf, _) = operations(&format!(
        "{CSS}<p style=\"background-image: linear-gradient(to right, \
         rgba(255, 0, 0, 1), rgba(0, 0, 255, 0.2))\"></p>"
    ));
    let colors = stop_colors(&pdf, color_shading(&pdf));
    assert_eq!(colors.len(), 9, "{colors:?}");
    // Halfway, red weighs 1 against blue's 0.2: 255 * 0.5 / 0.6 = 212.5
    // and 255 * 0.1 / 0.6 = 42.5.
    let [r, g, b] = colors[4];
    assert!(
        r.abs_diff(212) <= 1 && g == 0 && b.abs_diff(42) <= 1,
        "{colors:?}"
    );
}

#[test]
fn double_border_fallback_uses_each_side_width() {
    let (_, operations) = operations(&format!(
        "{CSS}<p style=\"border-style: double; border-width: 2px 6px 6px 6px; \
         border-color: rgb(0, 0, 255)\"></p>"
    ));
    // The 2px top side is one solid ring; the 6px sides two lines each.
    assert_eq!(count(&operations, "W"), 5);
    assert_eq!(count(&operations, "f*"), 1 + 3 * 2);
}

#[test]
fn body_overflow_clips_when_the_root_overflow_is_not_visible() {
    let html = |root: &str, height: &str| {
        format!(
            "<!doctype html><style>@page {{ size: 300px 200px; margin: 20px }} html {{ {root} }} \
             body {{ margin: 0; border: 5px solid black; overflow: hidden; {height} }}</style>\
             <p style=\"background-color: blue; height: 100px; margin: 0\"></p>"
        )
    };
    // With a visible root, the body's overflow goes to the page.
    let (_, propagated) = operations(&html("", ""));
    assert_eq!(clip_bounds(&propagated), [PAGE_AREA]);
    // Otherwise the root's goes to the page and the body clips its own
    // content to its padding box: its border box inset by the border.
    let body_and_clip = |height: &str| {
        let (_, clipped) = operations(&html("overflow: hidden", height));
        let (_dir, path) = input(&html("overflow: hidden", height));
        let layout = completed(&path);
        let page = layout.page(0).unwrap();
        let body = page
            .fragments()
            .find(|f| page.dom().local_name(f.node()) == Some("body"))
            .unwrap()
            .paint_rect();
        (body, clip_bounds(&clipped))
    };
    // The body is as tall as its 100px content plus its two 5px borders.
    let (body, clip) = body_and_clip("");
    assert_eq!(body, raikiri_html::PaintRect::new(20.0, 20.0, 260.0, 110.0));
    assert_eq!(clip, [PAGE_AREA, [25.0, 25.0, 275.0, 125.0]]);
    // A body taller than the page area (160px): the page cuts the visible
    // fragment, while the overflow clip keeps the whole padding box below the
    // page cut.
    let (body, clip) = body_and_clip("height: 200px");
    assert_eq!(body, raikiri_html::PaintRect::new(20.0, 20.0, 260.0, 160.0));
    assert_eq!(clip, [PAGE_AREA, [25.0, 25.0, 275.0, 225.0]]);
}

/// Decoded operations of one page's content stream.
fn page_operations(pdf: &lopdf::Document, page: u32) -> Vec<lopdf::content::Operation> {
    let id = *pdf.get_pages().get(&page).unwrap();
    lopdf::content::Content::decode(&pdf.get_page_content(id))
        .unwrap()
        .operations
}

/// The y coordinates of every curve point.
fn curve_ys(operations: &[lopdf::content::Operation]) -> Vec<f32> {
    operations
        .iter()
        .filter(|op| op.operator == "c")
        .flat_map(|op| {
            floats(&lopdf::Object::Array(op.operands.clone()))
                .into_iter()
                .skip(1)
                .step_by(2)
        })
        .collect()
}

#[test]
fn a_box_broken_across_pages_has_no_corners_or_borders_at_the_break() {
    let (_dir, path) = input(&format!(
        "{CSS}<div style=\"height: 250px; border: 6px solid black; border-radius: 20px; \
         background-color: rgb(0, 128, 0)\"></div>"
    ));
    let pdf = lopdf::Document::load_mem(&render(&path, &Config::default()).unwrap()).unwrap();
    assert_eq!(pdf.get_pages().len(), 2);
    let first = page_operations(&pdf, 1);
    let second = page_operations(&pdf, 2);
    // The first fragment fills the page area (y 20 to 180) and keeps only
    // its top corners; the second (from y 20) only its bottom ones.
    let ys = curve_ys(&first);
    assert!(!ys.is_empty() && ys.iter().all(|y| *y <= 40.0), "{ys:?}");
    let ys = curve_ys(&second);
    assert!(!ys.is_empty() && ys.iter().all(|y| *y >= 60.0), "{ys:?}");
    // Three bordered sides on each page: no border along the break.
    for operations in [&first, &second] {
        assert_eq!(count(operations, "W"), 4);
        assert_eq!(count(operations, "f*"), 3);
    }
}

fn first_page_geometry(path: &Path, config: &Config) -> (f32, f32, [f32; 4]) {
    let LayoutStatus::Completed(result) =
        layout_file(path, config, LayoutConfig::default()).unwrap()
    else {
        panic!("expected a completed layout");
    };
    let geometry = result.page(0).unwrap().geometry();
    let m = geometry.margins;
    (
        geometry.page_box.width,
        geometry.page_box.height,
        [m.top, m.right, m.bottom, m.left],
    )
}

fn assert_near(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 0.01,
        "expected {expected}, got {actual}"
    );
}

fn assert_margins(actual: [f32; 4], expected: [f32; 4]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert_near(actual, expected);
    }
}

/// 20mm, Fulgur's default margin, in CSS px.
const DEFAULT_MARGIN_PX: f32 = 20.0 * 96.0 / 25.4;

#[test]
fn print_queries_use_the_configured_sheet_in_both_render_modes() {
    for (size, landscape, query) in [
        (
            PageSize::A4,
            false,
            "(width: 21cm) and (height: 29.7cm) and (width < 794px)",
        ),
        (
            PageSize::custom(210.0, 297.0),
            false,
            "(min-width: 210mm) and (max-width: 210mm)",
        ),
        (
            PageSize::custom(80.0, 180.0),
            false,
            "(width: 80mm) and (height: 180mm)",
        ),
        (PageSize::A3, true, "(width: 420mm) and (height: 297mm)"),
        (
            PageSize::A3.landscape(),
            false,
            "(width: 420mm) and (height: 297mm)",
        ),
        (
            PageSize::A4.landscape(),
            false,
            "(width: 297mm) and (height: 210mm)",
        ),
        (
            PageSize::A4.landscape(),
            true,
            "(width: 210mm) and (height: 297mm)",
        ),
        (
            PageSize::LETTER,
            false,
            "(width: 8.5in) and (width: 21.59cm) and (width: 215.9mm)",
        ),
    ] {
        let config = Config::builder()
            .page_size(size)
            .landscape(landscape)
            .build();
        let (_dir, path) = input(&format!(
            "<style>@media print and {query} {{
                p {{ break-before: page }}
            }}</style><div>First</div><p>Second</p>"
        ));
        let batch = render(&path, &config).unwrap();
        let streamed = render_streaming(&path, &config, &RenderOptions::default()).unwrap();
        for (mode, bytes) in [("batch", batch), ("stream", streamed)] {
            let pdf = lopdf::Document::load_mem(&bytes).unwrap();
            assert_eq!(pdf.get_pages().len(), 2, "{mode} at {query}");
        }
    }
}

#[test]
fn config_supplies_page_size_and_margins_without_page_rules() {
    let (_dir, path) = input("<p>Hello</p>");
    let (width, height, margins) = first_page_geometry(&path, &Config::default());
    assert_near(width, 210.0 * 96.0 / 25.4);
    assert_near(height, 297.0 * 96.0 / 25.4);
    assert_margins(margins, [DEFAULT_MARGIN_PX; 4]);

    let config = Config {
        landscape: true,
        margin: Margin::symmetric(36.0, 18.0),
        ..Config::default()
    };
    let (width, height, margins) = first_page_geometry(&path, &config);
    assert_near(width, 297.0 * 96.0 / 25.4);
    assert_near(height, 210.0 * 96.0 / 25.4);
    assert_margins(margins, [48.0, 24.0, 48.0, 24.0]);
}

#[test]
fn document_page_rules_win_over_config_defaults() {
    let (_dir, path) = input(&format!("{CSS}<p>Hello</p>"));
    let (width, height, margins) = first_page_geometry(&path, &Config::default());
    assert_eq!((width, height), (300.0, 200.0));
    assert_margins(margins, [20.0; 4]);
}

#[test]
fn explicitly_set_config_fields_win_over_document_page_rules() {
    let (_dir, path) = input(&format!("{CSS}<p>Hello</p>"));
    let config = Config::builder()
        .page_size(PageSize::A5)
        .margin(Margin::uniform(30.0))
        .build();
    let (width, height, margins) = first_page_geometry(&path, &config);
    assert_near(width, 148.0 * 96.0 / 25.4);
    assert_near(height, 210.0 * 96.0 / 25.4);
    assert_margins(margins, [40.0; 4]);

    // Only the margin is set: the document's size still applies.
    let config = Config::builder().margin(Margin::uniform(30.0)).build();
    let (width, height, margins) = first_page_geometry(&path, &config);
    assert_eq!((width, height), (300.0, 200.0));
    assert_margins(margins, [40.0; 4]);
}

fn paragraph_height(path: &Path) -> f32 {
    let result = completed(path);
    let page = result.page(0).unwrap();
    page.fragments()
        .find(|f| page.dom().local_name(f.node()) == Some("p"))
        .unwrap()
        .rect()
        .height
}

#[test]
fn linked_and_imported_stylesheets_next_to_the_input_apply() {
    let (dir, path) = input(
        "<link rel=stylesheet href=style.css><link rel=stylesheet href='nested/more.css'><p>Hello</p>",
    );
    std::fs::write(dir.path().join("style.css"), "p { height: 41px }").unwrap();
    std::fs::create_dir(dir.path().join("nested")).unwrap();
    std::fs::write(
        dir.path().join("nested/more.css"),
        "@import url('../late.css');",
    )
    .unwrap();
    std::fs::write(dir.path().join("late.css"), "p { padding-top: 2px }").unwrap();
    let result = completed(&path);
    let page = result.page(0).unwrap();
    let paragraph = page
        .fragments()
        .find(|f| page.dom().local_name(f.node()) == Some("p"))
        .unwrap();
    assert_eq!(paragraph.rect().height, 43.0);
}

#[test]
fn stylesheets_outside_the_input_directory_are_not_read() {
    let outer = tempfile::tempdir().unwrap();
    std::fs::write(outer.path().join("secret.css"), "p { height: 77px }").unwrap();
    let inner = outer.path().join("doc");
    std::fs::create_dir(&inner).unwrap();
    let path = inner.join("input.html");
    let absolute = url::Url::from_file_path(outer.path().join("secret.css")).unwrap();
    std::fs::write(
        &path,
        format!(
            "<link rel=stylesheet href=../secret.css><link rel=stylesheet href='{absolute}'><p style='margin:0'>Hello</p>"
        ),
    )
    .unwrap();
    assert_ne!(paragraph_height(&path), 77.0);
}

#[test]
fn local_files_get_a_content_type_from_their_extension() {
    assert_eq!(files::content_type(Path::new("a/b.CSS")), Some("text/css"));
    assert_eq!(
        files::content_type(Path::new("x.woff2")),
        Some("font/woff2")
    );
    assert_eq!(
        files::content_type(Path::new("photo.jpeg")),
        Some("image/jpeg")
    );
    assert_eq!(files::content_type(Path::new("README")), None);
    assert_eq!(files::content_type(Path::new("data.bin")), None);
}

fn get(provider: &files::BaseDirectoryProvider, url: &str) -> std::result::Result<(), String> {
    use raikiri_traits::ResourceKind;
    use raikiri_traits::net::{NetworkProvider, Request};
    provider
        .fetch_one_hop(Request::new(
            url::Url::parse(url).unwrap(),
            ResourceKind::ExternalStylesheet,
        ))
        .map(drop)
        .map_err(|error| error.to_string())
}

#[test]
fn provider_refuses_other_schemes_and_hosted_file_urls() {
    let (_dir, path) = input("<p>Hello</p>");
    let provider = files::BaseDirectoryProvider::for_input(&path).unwrap();
    let document = provider.document_url(&path).unwrap();
    assert!(get(&provider, document.as_str()).is_ok());
    let error = get(&provider, "https://example.com/style.css").unwrap_err();
    assert!(error.contains("only file://"), "{error}");
    let error = get(&provider, "file://example.com/style.css").unwrap_err();
    assert!(error.contains("invalid file URL"), "{error}");
    let localhost = document.as_str().replacen("file://", "file://localhost", 1);
    assert!(get(&provider, &localhost).is_ok());
}

#[test]
fn provider_refuses_files_over_the_resource_limit() {
    let (dir, path) = input("<p>Hello</p>");
    let provider = files::BaseDirectoryProvider::for_input(&path)
        .unwrap()
        .with_max_bytes(4);
    std::fs::write(dir.path().join("small.css"), "p{}").unwrap();
    std::fs::write(dir.path().join("large.css"), "p { }").unwrap();
    let url = |name: &str| {
        url::Url::from_file_path(dir.path().canonicalize().unwrap().join(name)).unwrap()
    };
    assert!(get(&provider, url("small.css").as_str()).is_ok());
    let error = get(&provider, url("large.css").as_str()).unwrap_err();
    assert!(error.contains("exceeds 4 bytes"), "{error}");
}

#[test]
fn invalid_config_is_rejected_before_layout() {
    let (_dir, path) = input("<p>Hello</p>");
    let config = Config {
        margin: Margin::uniform(f32::NAN),
        ..Config::default()
    };
    assert!(render(&path, &config).is_err());
}

#[test]
fn landscape_only_override_keeps_the_document_page_size() {
    let (_dir, path) = input(&format!("{CSS}<p>Hello</p>"));
    let config = Config::builder().landscape(true).build();
    let (width, height, _) = first_page_geometry(&path, &config);
    assert_eq!((width, height), (300.0, 200.0));
}

#[test]
fn ua_chosen_page_sizes_use_the_configured_page_size() {
    let letter = Config {
        page_size: PageSize::LETTER,
        ..Config::default()
    };
    let landscape_letter = Config {
        landscape: true,
        ..letter.clone()
    };
    for (css, config, expected) in [
        ("auto", &letter, (816.0, 1056.0)),
        ("landscape", &letter, (1056.0, 816.0)),
        ("portrait", &letter, (816.0, 1056.0)),
        ("auto", &landscape_letter, (1056.0, 816.0)),
        ("portrait", &landscape_letter, (816.0, 1056.0)),
    ] {
        let (_dir, path) = input(&format!(
            "<style>@page {{ size: {css} }}</style><p>Hello</p>"
        ));
        let (width, height, _) = first_page_geometry(&path, config);
        assert_near(width, expected.0);
        assert_near(height, expected.1);
    }
}

#[test]
fn landscape_only_override_rotates_an_auto_page_size() {
    let (_dir, path) = input("<style>@page { size: auto }</style><p>Hello</p>");
    let config = Config::builder().landscape(true).build();
    let (width, height, _) = first_page_geometry(&path, &config);
    assert_near(width, 297.0 * 96.0 / 25.4);
    assert_near(height, 210.0 * 96.0 / 25.4);
}

#[test]
fn page_size_override_wins_over_document_orientation() {
    let (_dir, path) = input("<style>@page { size: landscape }</style><p>Hello</p>");
    let config = Config::builder().page_size(PageSize::A5).build();
    let (width, height, _) = first_page_geometry(&path, &config);
    assert_near(width, 148.0 * 96.0 / 25.4);
    assert_near(height, 210.0 * 96.0 / 25.4);
}

#[test]
fn input_path_without_a_file_name_is_a_layout_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("..");
    let provider = files::BaseDirectoryProvider::for_input(&dir.path().join("x.html")).unwrap();
    assert!(matches!(
        provider.document_url(&path),
        Err(Error::Layout(_))
    ));
}

/// Whether every straight segment of every filled path is horizontal or
/// vertical (clip paths, such as the mitred side regions, are skipped).
fn filled_segments_are_axis_aligned(operations: &[lopdf::content::Operation]) -> bool {
    let mut current = (0.0, 0.0);
    let mut diagonal = false;
    for op in operations {
        let values: Vec<f32> = op
            .operands
            .iter()
            .filter_map(|value| value.as_float().ok())
            .collect();
        match op.operator.as_str() {
            "m" => current = (values[0], values[1]),
            "l" => {
                let next = (values[0], values[1]);
                if (next.0 - current.0).abs() > 1e-3 && (next.1 - current.1).abs() > 1e-3 {
                    diagonal = true;
                }
                current = next;
            }
            "c" => current = (values[4], values[5]),
            "f" | "f*" if diagonal => return false,
            "f" | "f*" | "n" => diagonal = false,
            _ => {}
        }
    }
    true
}

#[test]
fn a_corner_with_one_zero_inner_radius_is_square() {
    // The 12px top border exceeds the 10px radius, so the inner top
    // corners have a zero vertical radius: square (CSS Backgrounds 3 §5.1),
    // not a diagonal cut across the padding area.
    let (_, operations) = operations(&format!(
        "{CSS}<p style=\"border-style: solid; border-width: 12px 2px 2px 2px; \
         border-color: rgb(0, 0, 255); border-radius: 10px; \
         background-color: rgb(0, 128, 0); background-clip: padding-box\"></p>"
    ));
    assert!(count(&operations, "c") > 0);
    assert!(
        filled_segments_are_axis_aligned(&operations),
        "{operations:?}"
    );
}

#[test]
fn background_clip_text_paints_inside_the_glyphs() {
    let (pdf, text_ops) = operations(&format!(
        "{CSS}<p style=\"background-image: linear-gradient(red, blue); \
         background-clip: text; color: transparent\">Ho</p>"
    ));
    assert!(has_shading(&pdf, 2));
    // The gradient fills glyph outlines (the curves of the `o` in any
    // typeface), not the 260 x 30 box.
    let fill = text_ops.iter().position(|op| op.operator == "sh").unwrap();
    let clip = text_ops.iter().position(|op| op.operator == "W").unwrap();
    let path = &text_ops[clip + 1..fill];
    let path = &path[..path.iter().rposition(|op| op.operator == "W").unwrap()];
    let start = path.iter().position(|op| op.operator == "m").unwrap();
    assert!(count(&path[start..], "c") > 4, "{path:?}");
    let xs: Vec<f32> = path[start..]
        .iter()
        .flat_map(|op| {
            floats(&lopdf::Object::Array(op.operands.clone()))
                .into_iter()
                .step_by(2)
        })
        .collect();
    let right = xs.iter().copied().fold(f32::MIN, f32::max);
    assert!(right < 60.0, "{right}");
    // Without text there is nothing to paint.
    let (_, empty) = operations(&format!(
        "{CSS}<p style=\"background-color: rgb(255, 0, 0); background-clip: text\"></p>"
    ));
    assert!(!fill_colors(&empty).contains(&[255, 0, 0]));
}

#[test]
fn background_clip_border_area_paints_under_the_border() {
    let (_, operations) = operations(&format!(
        "{CSS}<p style=\"border: 5px solid transparent; background-color: rgb(0, 128, 0); \
         background-clip: border-area\"></p>"
    ));
    assert!(fill_colors(&operations).contains(&[0, 128, 0]));
    // The ring between the border and padding edges, filled even-odd.
    assert_eq!(count(&operations, "f*"), 1);
    assert_eq!(count(&operations, "f"), 0);
}

#[test]
fn margin_box_background_color_follows_the_bottom_layer_clip() {
    // CSS Backgrounds 3 §2.2: the color is clipped like the bottom layer;
    // `border-area` fills the ring under the border, even-odd.
    let page = |clip: &str| {
        operations(&format!(
            "<style>@page {{ size: 300px 200px; margin: 40px; @top-center {{ content: 'H'; \
             border: 5px solid transparent; padding: 3px; background-color: rgb(0, 128, 0); \
             background-clip: {clip} }} }} body {{ margin: 0 }}</style><p>body</p>"
        ))
        .1
    };
    let ring = page("border-area");
    assert!(fill_colors(&ring).contains(&[0, 128, 0]));
    assert_eq!(count(&ring, "f*"), 1);
    // `text` has no glyph shape for margin boxes, so the color is skipped,
    // as Raikiri's own painter does.
    assert!(!fill_colors(&page("text")).contains(&[0, 128, 0]));
    assert!(fill_colors(&page("content-box")).contains(&[0, 128, 0]));
}

mod assets_tests;

mod metadata_tests;

mod navigation_tests;

mod html_input_tests;

mod bookmark_tests;

mod order_tests;

mod decoration_tests;

mod stream_tests;
mod text_shadow_tests;

mod box_shadow_tests;

mod canvas_tests;

mod svg_image_tests;

#[test]
fn margin_boxes_draw_their_backgrounds_borders_and_text_on_each_page() {
    let (pdf, operations) = operations(
        "<style>@page { size: 300px 200px; margin: 40px; \
           @bottom-center { content: 'p.' counter(page) } } \
         @page :first { @top-center { content: 'FIRST'; background-color: rgb(0, 0, 255); \
           border-bottom: 2px solid rgb(0, 255, 0) } @bottom-center { content: none } \
           @left-middle { content: ''; border: 1px solid rgb(255, 0, 0) } } \
         body { margin: 0 } div { height: 120px }</style>\
         <div>one</div><div>two</div>",
    );
    assert_eq!(pdf.get_pages().len(), 2);
    let colors = fill_colors(&operations);
    assert!(colors.contains(&[0, 0, 255]), "{colors:?}");
    assert!(colors.contains(&[0, 255, 0]), "{colors:?}");
    // The empty left-middle box still draws its four border sides.
    assert_eq!(
        colors.iter().filter(|color| **color == [255, 0, 0]).count(),
        4,
        "{colors:?}"
    );
    let first = pdf.extract_text(&[1]).expect("extractable text");
    assert_eq!(
        first.split_whitespace().collect::<Vec<_>>(),
        ["FIRST", "one"]
    );
    let second = pdf.extract_text(&[2]).expect("extractable text");
    assert_eq!(
        second.split_whitespace().collect::<Vec<_>>(),
        ["p.2", "two"]
    );
    // The margin box text is clipped to its border box (the 220 x 40 px
    // top-center strip of the first page).
    assert!(
        clip_bounds(&operations).iter().any(|bounds| bounds
            .iter()
            .zip([40.0, 0.0, 260.0, 40.0])
            .all(|(value, expected)| (value - expected).abs() < 0.01)),
        "{:?}",
        clip_bounds(&operations)
    );
}

/// Active page transform at each matching fill color.
fn fill_transforms(operations: &[lopdf::content::Operation], color: [f32; 3]) -> Vec<[f32; 6]> {
    operations
        .iter()
        .zip(transforms(operations))
        .filter_map(|(op, matrix)| {
            (op.operator == "rg" && floats(&lopdf::Object::Array(op.operands.clone())) == color)
                .then_some(matrix)
        })
        .collect()
}

fn close(actual: [f32; 6], expected: [f32; 6]) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(actual, expected)| (actual - expected).abs() < 1e-3)
}

#[test]
fn translated_boxes_move_their_background_with_their_text() {
    let (pdf, operations) = operations(&format!(
        "{CSS}<div style=\"height: 40px; background-color: blue; transform: translate(10px, 4px)\">\
         <p>moved</p></div>"
    ));
    // The page's px space (scaled by 0.75 with y flipped) moved by
    // (10px, 4px), for the background and the text alike.
    let moved = [0.75, 0.0, 0.0, -0.75, 7.5, 147.0];
    let backgrounds = fill_transforms(&operations, [0.0, 0.0, 1.0]);
    assert!(
        backgrounds.iter().any(|&cm| close(cm, moved)),
        "{backgrounds:?}"
    );
    let texts = fill_transforms(&operations, [0.0, 0.0, 0.0]);
    assert!(texts.iter().any(|&cm| close(cm, moved)), "{texts:?}");
    let text = pdf.extract_text(&[1]).unwrap();
    assert!(text.contains("moved"), "{text}");
}

#[test]
fn rotated_boxes_draw_their_background_and_text_turned() {
    let (pdf, operations) = operations(&format!(
        "{CSS}<div style=\"height: 40px; background-color: blue; transform: rotate(30deg)\">\
         <p>turned</p></div>"
    ));
    let (sin, cos) = 30f32.to_radians().sin_cos();
    let turned = |cm: [f32; 6]| {
        (cm[0] - 0.75 * cos).abs() < 1e-3
            && (cm[1] + 0.75 * sin).abs() < 1e-3
            && (cm[2] + 0.75 * sin).abs() < 1e-3
            && (cm[3] + 0.75 * cos).abs() < 1e-3
    };
    let backgrounds = fill_transforms(&operations, [0.0, 0.0, 1.0]);
    assert!(backgrounds.iter().copied().any(turned), "{backgrounds:?}");
    let texts = fill_transforms(&operations, [0.0, 0.0, 0.0]);
    assert!(texts.iter().copied().any(turned), "{texts:?}");
    let text = pdf.extract_text(&[1]).unwrap();
    assert!(text.contains("turned"), "{text}");
}

/// The `font-family` list of the element with `id`, as written in CSS.
fn families(page: &raikiri_html::Page<'_>, id: &str) -> Vec<String> {
    let node = page
        .fragments()
        .map(|f| f.node())
        .find(|&node| page.dom().attr(node, "id") == Some(id))
        .unwrap_or_else(|| panic!("no fragment for #{id}"));
    let computed = page.computed(node).expect("computed values");
    computed.font_family.iter().map(|f| f.to_string()).collect()
}

#[test]
fn unstyled_text_and_margin_boxes_default_to_sans_serif() {
    let (_dir, path) = input(
        "<style>@page { size: 300px 200px; margin: 40px; @top-center { content: 'Head' } } \
         body { margin: 0 }</style>\
         <p id=plain>plain</p><pre id=code>code</pre>",
    );
    let result = completed(&path);
    let page = result.page(0).unwrap();
    assert_eq!(families(&page, "plain"), ["sans-serif"]);
    // The user agent's own rules on descendants still apply.
    assert_eq!(families(&page, "code"), ["monospace"]);
    // Margin boxes inherit from the page context, which inherits from the
    // root element.
    let style = page.page_style();
    let rule = style.margin_boxes().first().expect("a margin box rule");
    let margin_box = style.margin_box_style(rule, None);
    let names: Vec<String> = margin_box
        .font_family
        .iter()
        .map(|f| f.to_string())
        .collect();
    assert_eq!(names, ["sans-serif"]);
}

#[test]
fn author_font_family_beats_the_default() {
    let (_dir, path) = input(
        "<style>html { font-family: serif } body { margin: 0 } \
         #own { font-family: 'Custom', monospace }</style>\
         <p id=inherited>a</p><p id=own>b</p>",
    );
    let result = completed(&path);
    let page = result.page(0).unwrap();
    assert_eq!(families(&page, "inherited"), ["serif"]);
    assert_eq!(families(&page, "own"), ["Custom", "monospace"]);
}

#[test]
fn bundled_css_beats_the_default_in_a_layer_or_at_zero_specificity() {
    for css in [
        "@layer theme { html { font-family: serif } }",
        ":where(html) { font-family: serif }",
        "html { font-family: serif }",
    ] {
        let (_dir, path) = input("<p id=plain>plain</p>");
        let mut bundle = fulgur_core::AssetBundle::new();
        bundle.add_css(css);
        let options = RenderOptions {
            assets: Some(&bundle),
            system_fonts: true,
            ..Default::default()
        };
        let names = with_layout(
            Source::File(&path),
            &Config::default(),
            &Renderer::new(options).unwrap(),
            LayoutConfig::default(),
            |status, _, _, _| {
                let LayoutStatus::Completed(result) = status else {
                    panic!("expected a completed layout");
                };
                Ok(families(&result.page(0).unwrap(), "plain"))
            },
        )
        .unwrap();
        assert_eq!(names, ["serif"], "{css}");
    }
}

/// The `(XStep, YStep)` of every tiling pattern (`PatternType 1`) in `pdf`.
fn tiling_steps(pdf: &lopdf::Document) -> Vec<(f32, f32)> {
    pdf.objects
        .values()
        .filter_map(|object| object.as_stream().ok())
        .filter(|stream| {
            stream
                .dict
                .get(b"PatternType")
                .is_ok_and(|kind| kind.as_i64().is_ok_and(|kind| kind == 1))
        })
        .map(|stream| {
            let step = |key: &[u8]| stream.dict.get(key).unwrap().as_float().unwrap();
            (step(b"XStep"), step(b"YStep"))
        })
        .collect()
}

#[test]
fn gradient_layers_tile_at_their_background_size() {
    // One gradient per 20 x 10 tile, repeated through a tiling pattern
    // instead of being stretched over the 260 x 30 box.
    let (pdf, _, coords) = gradient_box(
        "background-image: linear-gradient(to right, red, blue); background-size: 20px 10px",
    );
    assert_close(&coords.unwrap(), &[0.0, 5.0, 20.0, 5.0]);
    assert_eq!(tiling_steps(&pdf), [(20.0, 10.0)]);
    // `space` leaves a gap between tiles, which the pattern cell holds:
    // five 50px tiles in 260px are 52.5px apart.
    let (pdf, _, _) = gradient_box(
        "background-image: linear-gradient(red, blue); background-size: 50px 30px; \
         background-repeat: space no-repeat",
    );
    assert_eq!(tiling_steps(&pdf), [(52.5, 30.0)]);
}

#[test]
fn a_gradient_tile_that_does_not_repeat_keeps_its_place() {
    let (pdf, operations, coords) = gradient_box(
        "background-image: linear-gradient(to right, red, blue); background-size: 50px 10px; \
         background-position: 100px 10px; background-repeat: no-repeat",
    );
    // The box is at (20, 20); the tile at (120, 30) is 50 x 10.
    assert_close(&coords.unwrap(), &[120.0, 35.0, 170.0, 35.0]);
    assert!(tiling_steps(&pdf).is_empty());
    // The box clips the tile, which is filled instead of the whole box.
    let clips = clip_bounds(&operations);
    assert!(
        clips.iter().any(|clip| clip
            .iter()
            .zip([20.0, 20.0, 280.0, 50.0])
            .all(|(a, b)| (a - b).abs() < 0.01)),
        "{clips:?}"
    );
}

#[test]
fn repeated_gradient_tiles_are_at_least_one_pixel() {
    let (pdf, _, coords) = gradient_box(
        "background-image: linear-gradient(to right, red, blue); background-size: 0.25px 10px",
    );
    assert_close(&coords.unwrap(), &[0.0, 5.0, 1.0, 5.0]);
    assert_eq!(tiling_steps(&pdf), [(1.0, 10.0)]);
}

#[test]
fn gradient_tile_sizes_resolve_against_the_positioning_area() {
    // Percentages and `calc()` refer to the 260 x 30 positioning area.
    for (size, want, step) in [
        ("25% 50%", [0.0, 7.5, 65.0, 7.5], (65.0, 15.0)),
        ("calc(10% + 4px) 10px", [0.0, 5.0, 30.0, 5.0], (30.0, 10.0)),
    ] {
        let (pdf, _, coords) = gradient_box(&format!(
            "background-image: linear-gradient(to right, red, blue); background-size: {size}"
        ));
        assert_close(&coords.unwrap(), &want);
        assert_eq!(tiling_steps(&pdf), [step], "{size}");
    }
    // A gradient has no ratio to keep, so `contain` and `cover` fill the
    // area like `auto`.
    for size in ["contain", "cover"] {
        let (pdf, _, coords) = gradient_box(&format!(
            "background-image: linear-gradient(to right, red, blue); background-size: {size}"
        ));
        assert_close(&coords.unwrap(), &[20.0, 35.0, 280.0, 35.0]);
        assert!(tiling_steps(&pdf).is_empty(), "{size}");
    }
}

/// The `MediaBox` width and height of every page of `pdf`, in order.
fn pdf_page_sizes(pdf: &[u8]) -> Vec<(f32, f32)> {
    let doc = lopdf::Document::load_mem(pdf).expect("a readable PDF");
    doc.get_pages()
        .values()
        .map(|&id| {
            let page = doc.get_dictionary(id).expect("a page dictionary");
            let media_box = page
                .get(b"MediaBox")
                .and_then(lopdf::Object::as_array)
                .expect("a MediaBox");
            let n = |i: usize| media_box[i].as_float().expect("a number");
            (n(2) - n(0), n(3) - n(1))
        })
        .collect()
}

#[test]
fn page_layout_reports_the_pages_render_paints() {
    let html = format!(
        "<style>@page {{ size: 300px 200px; margin: 20px }} \
         @page :first {{ size: 400px 300px; margin: 10px 30px }} \
         body {{ margin:0 }} p {{ margin:0; height:30px }}</style>{}",
        "<p>line</p>".repeat(20)
    );
    let config = Config::default();
    let options = RenderOptions::default();
    let layout = page_layout_html_with_options(&html, None, &config, &options).expect("a layout");
    let pdf = render_html_with_options(&html, None, &config, &options).expect("PDF bytes");
    let sizes = pdf_page_sizes(&pdf);
    assert!(layout.page_count() >= 2, "needs several pages");
    assert_eq!(layout.page_count(), sizes.len());
    for (page, &(width, height)) in layout.pages.iter().zip(&sizes) {
        assert_eq!((page.size.width, page.size.height), (width, height));
    }
    // 400 x 300 CSS px is 300 x 225 pt; 10px is 7.5pt and 30px is 22.5pt.
    let first = layout.pages[0];
    assert_eq!((first.size.width, first.size.height), (300.0, 225.0));
    assert_eq!((first.margin.top, first.margin.left), (7.5, 22.5));
    let second = layout.pages[1];
    assert_eq!((second.size.width, second.size.height), (225.0, 150.0));
    assert_eq!(second.margin.top, 15.0);
}

#[test]
fn page_layout_uses_the_configured_page_size() {
    let config = Config::builder().page_size(PageSize::A5).build();
    let layout =
        page_layout_html_with_options("<p>x</p>", None, &config, &RenderOptions::default())
            .expect("a layout");
    assert_eq!(layout.page_count(), 1);
    let size = layout.pages[0].size;
    assert!((size.width - PageSize::A5.width).abs() < 0.01, "{size:?}");
    assert!((size.height - PageSize::A5.height).abs() < 0.01, "{size:?}");
}

#[test]
fn page_layout_rejects_an_invalid_config() {
    let mut config = Config::default();
    config.page_size.width = f32::NAN;
    assert!(
        page_layout_html_with_options("<p>x</p>", None, &config, &RenderOptions::default())
            .is_err()
    );
}

#[test]
fn page_layout_rejects_metadata_render_rejects() {
    let config = Config::builder().creation_date("not a date").build();
    let options = RenderOptions::default();
    assert!(render_html_with_options("<p>x</p>", None, &config, &options).is_err());
    assert!(page_layout_html_with_options("<p>x</p>", None, &config, &options).is_err());
}
mod checked_tests;
