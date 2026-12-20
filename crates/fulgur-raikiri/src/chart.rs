//! Charts written inline as data blocks.
//!
//! A `<script type="application/vnd.fulgur.chart+json">` element holds a
//! Chart.js-compatible JSON specification. The browser never runs or renders
//! a script whose type is not a JavaScript MIME type (HTML LS §4.12.1), so
//! before Raikiri parses the document each such block gets an `<img>` of the
//! chart that `fulgur-chart` draws, placed right after the block. The block
//! itself stays in the document and renders nothing.

use std::borrow::Cow;

use lol_html::html_content::ContentType;
use lol_html::{RewriteStrSettings, element, rewrite_str, text};
use std::cell::RefCell;
use std::rc::Rc;

/// The MIME type of a chart data block.
pub(crate) const CHART_MIME_TYPE: &str = "application/vnd.fulgur.chart+json";

/// Attributes the image takes over from the block, so that selectors, inline
/// style and the stated size apply to the picture.
const MOVED_ATTRIBUTES: [&str; 8] = [
    "id", "class", "style", "title", "lang", "dir", "width", "height",
];

/// What the rewriter has collected for the chart block it is inside.
#[derive(Default)]
struct Block {
    text: String,
    attributes: Vec<(String, String)>,
    alt: Option<String>,
}

/// `html` with an image after every chart block. A block whose
/// specification does not parse or draw gets no image. The input is
/// returned unchanged when it holds no chart block or is not UTF-8.
pub(crate) fn draw_charts(html: Cow<'_, [u8]>) -> Cow<'_, [u8]> {
    let Ok(source) = std::str::from_utf8(&html) else {
        return html;
    };
    if !source.to_ascii_lowercase().contains(CHART_MIME_TYPE) {
        return html;
    }
    let current: Rc<RefCell<Option<Block>>> = Rc::default();
    let settings = RewriteStrSettings::new()
        .append_element_content_handler(element!("script[type]", |el| {
            let is_chart = el
                .get_attribute("type")
                .is_some_and(|value| mime_essence(&value) == CHART_MIME_TYPE);
            if !is_chart {
                return Ok(());
            }
            let mut block = Block::default();
            for name in MOVED_ATTRIBUTES {
                if let Some(value) = el.get_attribute(name) {
                    el.remove_attribute(name);
                    block.attributes.push((name.to_owned(), value));
                }
            }
            block.alt = el.get_attribute("aria-label").or_else(|| {
                block
                    .attributes
                    .iter()
                    .find(|(name, _)| name == "title")
                    .map(|(_, value)| value.clone())
            });
            *current.borrow_mut() = Some(block);
            let current = Rc::clone(&current);
            el.on_end_tag(lol_html::end_tag!(move |end| {
                if let Some(block) = current.borrow_mut().take()
                    && let Some(image) = image_html(&block)
                {
                    end.after(&image, ContentType::Html);
                }
                Ok(())
            }))?;
            Ok(())
        }))
        .append_element_content_handler(text!("script[type]", |chunk| {
            if let Some(block) = current.borrow_mut().as_mut() {
                block.text.push_str(chunk.as_str());
            }
            Ok(())
        }));
    match rewrite_str(source, settings) {
        Ok(rewritten) => Cow::Owned(rewritten.into_bytes()),
        Err(_) => html,
    }
}

/// The type essence: ASCII-lowercased, without parameters or surrounding
/// whitespace.
fn mime_essence(value: &str) -> String {
    value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim_matches(|c: char| c.is_ascii_whitespace())
        .to_ascii_lowercase()
}

/// The `<img>` markup of the chart `block` describes, or `None` when its
/// specification does not parse, validate or draw.
fn image_html(block: &Block) -> Option<String> {
    let svg = render_svg(&block.text)?;
    let mut image = String::from("<img");
    for (name, value) in &block.attributes {
        push_attribute(&mut image, name, value);
    }
    if let Some(alt) = &block.alt {
        push_attribute(&mut image, "alt", alt);
    }
    push_attribute(&mut image, "src", &svg_data_url(&svg));
    image.push('>');
    Some(image)
}

/// The SVG `fulgur-chart` draws for `spec`, within its default limits.
fn render_svg(spec: &str) -> Option<String> {
    let limits = fulgur_chart::guard::InputLimits::default();
    let spec = fulgur_chart::frontend::chartjs::parse(spec, false).ok()?;
    fulgur_chart::guard::validate_spec(&spec, &limits).ok()?;
    fulgur_chart::render::render_chart_with_font_and_limits(
        &spec,
        fulgur_chart::font::DEFAULT_FONT,
        &limits,
    )
    .ok()
}

/// Appends ` name="value"`. Values read from the source are still in their
/// source form, character references included, so only a quote that would
/// end the attribute is escaped.
fn push_attribute(markup: &mut String, name: &str, value: &str) {
    markup.push(' ');
    markup.push_str(name);
    markup.push_str("=\"");
    markup.push_str(&value.replace('"', "&quot;"));
    markup.push('"');
}

/// A percent-encoded `data:image/svg+xml` URL of `svg`.
fn svg_data_url(svg: &str) -> String {
    const PREFIX: &str = "data:image/svg+xml,";
    let mut url = String::with_capacity(PREFIX.len() + svg.len());
    url.push_str(PREFIX);
    for byte in svg.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~!$'()*+,;=:@/?".contains(&byte) {
            url.push(char::from(byte));
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}

#[cfg(test)]
mod tests;
