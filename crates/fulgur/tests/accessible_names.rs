//! A short `aria-labelledby` can repeat a long target any number of times.
//! The names written to the PDF must not grow with every reference.

use std::collections::{BTreeMap, BTreeSet};

use fulgur::{AssetBundle, Engine};

const TARGET: usize = 64 * 1024;
const USES: usize = 400;

fn render(body: &str, tagged: bool) -> Vec<u8> {
    let html = format!(
        "<html lang=en><head><title>t</title></head><body><p id=t>{}</p>{body}</body></html>",
        "a".repeat(TARGET)
    );
    Engine::builder()
        .tagged(tagged)
        .build()
        .render(&html)
        .unwrap()
}

#[test]
fn images_in_one_link_share_a_bounded_name() {
    let images = r#"<img alt="" aria-labelledby=t>"#.repeat(USES);
    let body = format!(r#"<a href="https://example.org">x{images}</a>"#);
    for tagged in [false, true] {
        let size = render(&body, tagged).len();
        // Without a limit each link name alone is 25 MiB.
        assert!(size < 9 * 1024 * 1024, "tagged {tagged}: {size}");
    }
}

#[test]
fn many_links_to_one_label_share_a_document_limit() {
    let body = r#"<a href="https://example.org" aria-labelledby=t>x</a> "#.repeat(1200);
    for tagged in [false, true] {
        let size = render(&body, tagged).len();
        // 1200 names of 16,000 bytes would take 18 MiB.
        assert!(size < 10 * 1024 * 1024, "tagged {tagged}: {size}");
    }
}

#[test]
fn short_references_are_kept_in_full() {
    let html = r#"<html lang=en><body><p id=a>Annual</p><p id=b>Report</p>
        <a href="https://example.org" aria-labelledby="b a">x</a></body></html>"#;
    let pdf = Engine::builder().build().render(html).unwrap();
    let pdf = lopdf::Document::load_mem(&pdf).unwrap();
    let names: Vec<_> = pdf
        .objects
        .values()
        .filter_map(|object| object.as_dict().ok())
        .filter_map(|dict| dict.get(b"Contents").ok()?.as_str().ok())
        .collect();
    assert_eq!(names, [b"Report Annual"]);
}

/// The limit runs out part way through these links. Each link must still have
/// one name for its text and its generated image.
#[test]
fn text_and_generated_image_of_a_link_have_the_same_name() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let mut assets = AssetBundle::new();
    assets.add_image("dot.png", png.into_inner());
    assets.add_css("li::before { content: url(dot.png); width: 8px; height: 8px }");
    let links: String = (0..600)
        .map(|i| {
            format!("<a href='https://example.org/{i}' aria-labelledby=t><ul><li>x</li></ul></a>")
        })
        .collect();
    let html = format!(
        "<html lang=en><body><p id=t>{}</p>{links}</body></html>",
        "a".repeat(TARGET)
    );
    let pdf = Engine::builder()
        .assets(assets)
        .build()
        .render(&html)
        .unwrap();
    let pdf = lopdf::Document::load_mem(&pdf).unwrap();
    let mut names = BTreeMap::<Vec<u8>, BTreeSet<Vec<u8>>>::new();
    for dict in pdf.objects.values().filter_map(|o| o.as_dict().ok()) {
        let Ok(action) = dict.get_deref(b"A", &pdf).and_then(|a| a.as_dict()) else {
            continue;
        };
        let uri = action.get(b"URI").unwrap().as_str().unwrap().to_vec();
        let name = dict.get(b"Contents").unwrap().as_str().unwrap().to_vec();
        names.entry(uri).or_default().insert(name);
    }
    assert_eq!(names.len(), 600);
    assert!(names.values().all(|names| names.len() == 1));
    // One charge per link, so 8 MiB covers the first 524.
    let long = names
        .values()
        .filter(|names| names.iter().all(|name| name.len() > 1))
        .count();
    assert_eq!(long, 524);
}
