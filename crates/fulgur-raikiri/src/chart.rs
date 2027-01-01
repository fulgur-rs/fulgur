//! Charts written inline as data blocks.
//!
//! A `<script type="application/vnd.fulgur.chart+json">` element holds a
//! Chart.js-compatible JSON specification. Raikiri calls [`ChartRenderer`]
//! for each such block it meets in the document; the renderer draws the
//! chart with fulgur-chart and hands the SVG back, and Raikiri puts the
//! picture where the block stands. A specification that does not parse,
//! validate or draw leaves the block hidden, with a warning from Raikiri.
//!
//! fulgur-chart measures its labels with the face it bundles and names that
//! face's family in the SVG. [`ChartSvgFonts`] answers that family for SVG
//! text only, so the chart is drawn with the face it was laid out with while
//! the document's own text keeps its fonts.

use std::sync::{Arc, OnceLock};

use raikiri_svg::{SvgFontFamily, SvgFontRequest, SvgFontSource};
use raikiri_traits::element_hook::HTML_NAMESPACE;
use raikiri_traits::vector::FontFace;
use raikiri_traits::{ElementHook, ElementHookError, ElementName, HookedContent, HookedElement};

/// The MIME type of a chart data block.
pub(crate) const CHART_MIME_TYPE: &str = "application/vnd.fulgur.chart+json";

/// Draws chart data blocks with fulgur-chart, within its default input
/// limits. Raikiri offers it every element; it takes the HTML `<script>`
/// elements whose `type` essence is [`CHART_MIME_TYPE`].
pub(crate) struct ChartRenderer;

impl ElementHook for ChartRenderer {
    fn element_names(&self) -> Option<Vec<ElementName>> {
        Some(vec![ElementName::html("script")])
    }

    fn matches(&self, element: &HookedElement<'_>) -> bool {
        element.namespace() == HTML_NAMESPACE
            && element.name() == "script"
            && element.attribute("type").is_some_and(is_chart_type)
    }

    fn render_svg(
        &self,
        _element: &HookedElement<'_>,
        content: &HookedContent<'_>,
    ) -> Result<String, ElementHookError> {
        let limits = fulgur_chart::guard::InputLimits::default();
        let spec = fulgur_chart::frontend::chartjs::parse(content.text(), false)
            .map_err(ElementHookError::new)?;
        fulgur_chart::guard::validate_spec(&spec, &limits).map_err(ElementHookError::new)?;
        fulgur_chart::render::render_chart_with_font_and_limits(
            &spec,
            fulgur_chart::font::DEFAULT_FONT,
            &limits,
        )
        .map_err(ElementHookError::new)
    }
}

/// Whether a `type` attribute names the chart MIME type: its essence,
/// without parameters or surrounding ASCII whitespace, matched ASCII
/// case-insensitively.
fn is_chart_type(value: &str) -> bool {
    value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim_matches(|c: char| c.is_ascii_whitespace())
        .eq_ignore_ascii_case(CHART_MIME_TYPE)
}

/// SVG fonts that answer the chart family with the face fulgur-chart
/// measured its labels with, and every other request from `inner`.
pub(crate) struct ChartSvgFonts {
    inner: Arc<dyn SvgFontSource>,
}

impl ChartSvgFonts {
    pub(crate) fn new(inner: Arc<dyn SvgFontSource>) -> Self {
        Self { inner }
    }
}

/// The bundled chart face, shared by every document without copying.
fn chart_face() -> &'static FontFace {
    static FACE: OnceLock<FontFace> = OnceLock::new();
    FACE.get_or_init(|| FontFace::new(Arc::new(fulgur_chart::font::DEFAULT_FONT), 0))
}

fn names_chart_family(request: &SvgFontRequest) -> bool {
    matches!(
        request.families.first(),
        Some(SvgFontFamily::Named(name))
            if name.eq_ignore_ascii_case(fulgur_chart::font::DEFAULT_FAMILY)
    )
}

impl SvgFontSource for ChartSvgFonts {
    fn select(&self, request: &SvgFontRequest) -> Option<FontFace> {
        if names_chart_family(request) {
            return Some(chart_face().clone());
        }
        self.inner.select(request)
    }

    fn fallback(&self, request: &SvgFontRequest, ch: char) -> Option<FontFace> {
        self.inner.fallback(request, ch)
    }
}

#[cfg(test)]
mod tests;
