//! A short `aria-labelledby` can repeat a long target any number of times.
//! The names written to the PDF must not grow with every reference.

use fulgur::Engine;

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
