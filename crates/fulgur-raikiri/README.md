# fulgur-raikiri

Raikiri backend for Fulgur, under development.

On Linux and FreeBSD, the default `fontconfig-dlopen` feature loads Fontconfig
at runtime so Raikiri and Blitz can share the same Fontconfig bindings.
By default the renderer writes with Yuba. Use `Renderer::with_pdf_settings`
and `Renderer::with_svg_glyph_renderer`. Ordinary and tagged documents
require no validator. PDF/A and PDF/UA require a verifier.
Enable `verapdf` to use `Renderer::with_verapdf` or supply a verifier factory
with `Renderer::with_verifier`. Tests use flpdf to read the generated PDF.

The backend accepts an HTML file path, or an HTML string with an optional base
directory, and a `fulgur_core::Config`, and returns
`Result<Vec<u8>>` with the PDF bytes. It reads, parses, and lays out the
document with Raikiri, then uses Yuba to draw page geometry, box
backgrounds and borders (including `url()` background images), text, text
decorations, PNG/JPEG images, and inline SVG. The completed layout includes styles
at the end of the document and already knows the final page count.
Drawing errors propagate to the caller, including in tagged documents. The renderer
never redraws earlier content to switch PDF writers.

`Renderer::render_to` and `Renderer::render_html_to` preserve complete
layout semantics and send PDF pages directly to a forward-only writer.
Discard partial output on error. Conformance targets require a verifier.

The config's page size and margins act as defaults that the document's own
`@page` rules override; fields the caller set explicitly (`Config::overrides`)
win over `@page`. Linked stylesheets, `@import`s, and other referenced files
are read from the input file's directory; files outside it are not read.
`render_html` and `render_html_with_options` take the HTML as `&str` and use
the base directory in the same way. Without a base directory the document is
treated as `about:blank`: no file is read and only same-document fragment
links resolve.
`render_with_options` accepts `RenderOptions { assets, system_fonts }`.
Bundle CSS is registered as user stylesheets in order. Fonts use core asset
loading (including WOFF2 decoding), then their family names are extracted
and registered with Raikiri. Parsing, layout, and painting retain the same
resources and local-file provider. With system fonts disabled, graphics-only
documents need no fonts. Supply a matching font for text. Unpaintable
HTML text with no usable face returns an asset error during PDF rendering. Invalid fonts return an asset error. Every face of a TTC/OTC collection
is registered under the family name it records. Each bundle image is a file at
the URL its name resolves to against the base directory (`img/logo.png`), or at
its name when that is an absolute URL; HTML without a base directory is
`about:blank`, so only absolute-URL names apply to it.
Documents reach bundle images with browser URL resolution: `<img src>`
against the document base URL, `url()` in a linked or imported stylesheet
against that stylesheet's URL. Bundle images are served ahead of the files in
the directory, for any resource kind.
Bundle CSS has document URL provenance; linked stylesheet imports retain
stylesheet URL provenance.

```rust
let pdf = fulgur_raikiri::render(
    std::path::Path::new("input.html"),
    &fulgur_core::Config::default(),
)?;
let pdf = fulgur_raikiri::render_html(
    "<p>Hello</p>",
    Some(std::path::Path::new("assets")),
    &fulgur_core::Config::default(),
)?;
```

`render_streaming` takes the same arguments and paints each page as soon as
Raikiri finalizes it, while the input file is still being read.
Readers and named pipes request the first page after each short read that
starts in the first 1 KiB, including reads crossing that boundary.
A long header can occupy that entire read. To reach the body, up to 16
more reads starting within the first 64 KiB can prompt layout. Exact
1 KiB and 64 KiB boundaries already trigger layout. Later input uses
the regular adaptive layout schedule.

Flushing the writing end of a pipe sends no layout
request to the reader. A pipe producer that waits for a page between
checkpoints can stall if the reader needs more input.

The callback passed to `Renderer::render_generated_streaming_to` can
call `flush()` directly on its supplied HTML writer at any input position
to request the first page before waiting for output. Avoid flushing
after every small write because each request can trigger layout. Open
elements and table selection can still prevent delivery until more
input arrives.
Without validation, both Vec and writer output defer final page counts and
link destinations through forward references. Delivered pages never change, so
`<style>` elements inside `<body>` are ignored, as is a `position: fixed`
element that starts after the first page was painted. A heading without its
own fragment gets no bookmark. Running elements in margin boxes on pages
that show the page count are rendered as text. The full PDF is returned in
memory once rendering finishes.

For forward-only PDF delivery use `Renderer::render_streaming_to` for paths,
`Renderer::render_reader_streaming_to` for UTF-8 readers or
`Renderer::render_generated_streaming_to`, or the facade methods
`EngineExt::render_streaming_to_with` and `render_template_streaming_to_with`.
These methods and the CLI use Yuba with deferred margin forms and annotations.
Page counters in deferred margin forms share the document font subset
with body text, including digits first used after the body has been written.
Yuba writes the information dictionary and XMP directly. It can render
horizontal and vertical text, text decorations, backgrounds, mixed border
styles, column rules, box and text shadows, placed raster images, tiled
raster backgrounds and rounded clips on each page.

For placed raster images and raster backgrounds, the inherited CSS
`image-rendering` property controls the PDF interpolation hint. Both
`pixelated` and `crisp-edges` disable interpolation. The default `auto`,
`smooth` and `high-quality` request smoothing. The PDF viewer chooses the
scaling algorithm, so fractional zoom may differ from a browser. Vector
paths are unaffected.
Transformed canvas layers use the page clip. Border images reuse one image
or gradient group across all nine slices. Uniform tile grids share a PDF
pattern for each repeated slice.
The writer accepts positioned glyphs directly, including sideways runs and
translucent text. It uses ActualText for each multi-glyph cluster so that
right-to-left runs retain their visual glyph order. Yuba's optional text
shaper is disabled for this backend. When one line crosses a page
boundary only its owning page contains extractable text. Other pages draw
the clipped glyph outlines. Bitmap-only CBDT fonts such as Noto Color Emoji
use shared PNG glyphs. Clipped copies reuse the image without repeating the
text. Bitmap-only glyphs have no contour to stroke. The writer
uses their intrinsic colors and the visible paint's opacity or mask.
Solid and stroked SVG text share positioned glyphs and font subsets with HTML
text. Stroke-first runs draw outlines under the text to avoid duplicate
extraction. Gradient text shares the path shading resources. Patterned strokes
use outlines, with an invisible text run for stroke-only labels.
The writer draws solid SVG fills and strokes, transforms and single-shape clips
directly. SVG scenes can embed raster images. When Raikiri rasterizes a
masked SVG, the writer shares those pixels with its image pipeline.
Linear and radial SVG fills and strokes share the CSS shading pipeline.
Repeat and reflect use a PDF calculator function for the visible range,
including stroke caps and joins. Repeating radial gradients with increasing
radii support interior, tangent and exterior foci. At internal tangency,
a function shading covers the half-plane swept by the circles. The writer combines the shapes of a clip
with an alpha mask. Nested masks intersect through isolated groups.
Sharp shadows use filled outlines. Blurred shadows reuse the raster image
pipeline with interpolation disabled. The writer borrows RGBA samples from the decoded image
and shares matching image objects across pages. CSS opacity groups use nested forms with their own
resources. Linear and radial gradients use PDF shadings and a
luminosity mask for variable alpha. Conic gradients use a mesh that
pads or repeats the specified stops over one turn. Rendering can differ
near the center and the edge. Uniform grids of five
or more gradient tiles use a PDF tiling pattern. Smaller or irregular grids
place tiles individually. Background layers clipped to text
or the border ring share one outline per box. Uniform raster and SVG grids above 64 tiles use one
pattern. Vector SVG backgrounds keep a single vector cell, including
its gradients and opacity groups. Explicit raster rendering still uses
pixels. Regular background grids release the coordinates
as soon as the pattern is recorded. Irregular grids retain their axes
and return an error if they require over 100,000 individual draws.
On pages the writer can split individual raster draws every 1,024 tiles.
Groups and deferred forms require one continuous stream.
Text output is split every 1,024 glyphs without closing the text object.
The renderer retains the current page's commands until it emits the page.
Page references, navigation, tagging and shared font state can grow
with the document. Discard partial output on error.

Use `Renderer::with_render_limits` to pass a `RenderLimits` value to both
the HTML parser and the layout engine. Each document gets fresh counters.
For example, set `max_dom_nodes` to bound the node count and
`max_cascade_output_bytes` to bound computed style data. Streaming can retain
the input tree even after the writer has emitted a page. Size these budgets
for the entire document. Unspecified limits follow Raikiri's defaults.

For checked output, use
`Renderer::render_checked_streaming_to` for files,
`Renderer::render_reader_checked_streaming_to` for readers or
`Renderer::render_generated_checked_streaming_to` for generated HTML.
For full layout, use `Renderer::render_checked_to` for a file or
`Renderer::render_html_checked_to` for an HTML string. These methods hold the
layout in memory so that late styles can affect earlier pages. They write
the PDF to a forward-only writer. `Renderer::render_checked` and
`Renderer::render_html_checked` return the PDF bytes and diagnostics as a
pair. Strict rejection returns an error without the PDF bytes.

All checked methods take a `Validation` with a trusted verifier, a mode, an optional
PDF/A profile and attachment readers. Set `Config::pdf_ua` for PDF/UA-1.
The profiles select the PDF version. Checked output requires binary PDF
and XMP. Attachments are streamed after page delivery. PDF/A-4f needs an
embedded file. The optional `verapdf` feature provides
`validation::VeraPdf`, which spools the candidate to a temporary file
and invokes the supplied veraPDF executable for each profile.
For PDF/A-1, opaque conic gradients use the path clip alone. Other
profiles also mask the rim for antialiasing. Translucent stops retain
their alpha and fail PDF/A-1 validation.

To keep existing Vec and writer calls, configure the renderer once with
`renderer.with_verifier(Some(PdfA::A2u), create)`. The factory returns
a fresh trusted `validation::Verifier` for each document. This works with
default features. With the `verapdf` feature, use
`renderer.with_verapdf(program, Some(PdfA::A2u))` for a trusted executable.
The six ordinary render methods then require strict validation on
every call. For PDF/UA-1 alone, pass `None` and enable `Config::pdf_ua`.
A PDF/A profile in serialization settings carries over to checked output.
Conflicting profiles or missing targets fail before any PDF bytes are sent.
If the verifier fails, discard partial output. There is no unchecked retry.
Methods with `checked` in their name use the explicit `Validation` argument
instead of the renderer's verifier factory.

With the `verapdf` feature, the following example returns a validated
PDF/A-2u document from a completed layout.

```rust
use fulgur_core::Config;
use fulgur_raikiri::{RenderOptions, Renderer, Validation};
use fulgur_raikiri::validation::{Mode, PdfA, VeraPdf};

fn report(html: &str, program: &std::path::Path) -> fulgur_core::Result<Vec<u8>> {
    let renderer = Renderer::new(RenderOptions::default())?;
    let check = Validation {
        archive: Some(PdfA::A2u),
        mode: Mode::Strict,
        verifier: VeraPdf::new(program)?,
        attachments: vec![],
    };
    let (pdf, _) = renderer.render_html_checked(html, None, &Config::default(), check)?;
    Ok(pdf)
}
```

Only the final metadata and index wait for verification. In strict mode,
rejection leaves an incomplete PDF. Report mode finishes the PDF without
conformance declarations and returns diagnostics. Verifier failures are
errors in both modes. Discard all partial output on error. Authors still
need to check reading order and the accuracy of text alternatives.

Use `fulgur render input.html --engine raikiri --stream -o output.pdf` in a
Raikiri-enabled CLI or `EngineExt::render_streaming_with` in the Rust facade.
Add `--data data.json` to send MiniJinja output directly to layout.
In Rust, use `engine.render_template_streaming_to_with(Backend::Raikiri, &mut output)?`
to write to a sink or `EngineExt::render_template_streaming_with` to collect
the PDF in a byte vector. Other HTML producers can use
`Renderer::render_generated_streaming` with a writer callback.
Add `--tagged` to include the structure tree. Use `--stdin` in place of
the input path to read from a pipe and resolve assets from the working directory.
With `--data`, the CLI first reads the full template and JSON into memory.
A template read from stdin has the name `template.html`, so a link such as
`template.html#end` targets the current document.
Page content can reach stdout while MiniJinja is still expanding the template.
A later template error can leave a partial PDF on the pipe. Check the exit
status before using the result.
To validate the stream against PDF/UA-1,
add `--pdf-ua --verapdf /path/to/verapdf`. To validate against PDF/A,
use `--pdf-a 2u --verapdf /path/to/verapdf` or another supported profile.
Omit `--stream` to validate after full layout, including late styles.
PDF/A-2 and PDF/A-3 allow both flags. Use `--attach FILE` to associate
data files with PDF/A-3 or PDF/A-4f. Validation is strict. A failed
check reports the rule on stderr and preserves the previous output file.
When streaming to stdout, discard partial output on any failure.

Both tagged streaming APIs use Yuba. They emit page content and local
marked-content IDs as layout advances. After the final page, the renderer
orders content by source node and generated text position, attaches link
annotations, and writes the structure tree. Metadata for structure elements,
link names, and unresolved parent references grows with the number of
elements and marked sequences. Text runs and drawing operations are released
after each page. Only nodes encountered in the layout windows contribute to
the structure. Images use the first available name from `aria-labelledby`,
`aria-label`, and `alt`, in that order. An empty `alt` with no resolved
ARIA name marks a decorative image. An accessible name that references a
later window can fall back to the text available when the heading, link
or image first appears.
For PDF 1.6 and later, HTML `headers` tokens reference tagged `th` cells
in the same table, including later pages. Repeated tokens, self references
and missing targets are skipped. The PDF uses generated identifiers.
Earlier versions retain cell scope and spans without explicit header links.
A visible HTML `<caption>` becomes a `Caption` child of its `Table` in source
order, including when CSS places the caption below the table.
An HTML `<figure>` groups its contents in a `Div` across page breaks.
A `<figcaption>` becomes a `Caption` in source order. Each nondecorative
image retains its own `Figure` tag and accessible name.

Unsupported drawing operations or settings produce an error. Discard partial
output on failure. PDF/UA streaming requires a verifier.

Raikiri comes from its crates.io releases (`raikiri-html`, `raikiri-net`,
`raikiri-traits`). The `raikiri` feature of `fulgur` and
`fulgur-cli` exposes this backend through `Backend::Raikiri` and
`fulgur render --engine raikiri`. Language bindings still use Blitz.

PDF metadata supports title, repeated authors and keywords, description,
language, creator, producer, and creation date. The development CLI exposes
`--title`, `--author`, `--description`, `--keyword` (alias `--keywords`),
`--language`, `--creator`, `--producer`, and `--creation-date` for both engines.
Raikiri validates dates in `YYYY`, `YYYY-MM`, `YYYY-MM-DD`, or
`YYYY-MM-DDThh:mm:ss` (optional `Z`) form, including calendar validity.
An omitted creation date does not insert the current time.
Yuba derives XMP instance and document IDs incrementally from the serialized
objects and metadata. Buffer flushes do not affect the IDs.

Tagged PDF (`Config::enable_tagging`) builds the structure tree from the DOM.
The shared HTML mapping in `fulgur_core::tagging` covers headings with
their text as title, paragraphs, generic containers as `Div`, lists with
`Lbl`/`LBody` items, tables with header scope, images as `Figure` with their
`alt`, and `<a href>` as `Link` holding its content and its tagged link
annotation. Raikiri also maps `<q>` to `Quote` and `<code>` to `Code`.
From PDF 1.5, a nonblank `title` on `<abbr>` or `<acronym>` supplies the
expanded form (`/E`) on a `Span`. Text extraction keeps the abbreviation.
In PDF 2.0, `<strong>` and `<em>` use the standard `Strong` and `Em` roles.
In PDF 1.x their text stays in the enclosing element unless a language
override needs a separate tag. A nonempty `lang` on an otherwise unclassified wrapper creates a `Span` for inline text
or a `Div` for block content. Each language override applies to its own subtree.
From PDF 1.5, a word written with `<ruby>` groups its base text in one
`RB` and its direct `<rt>` readings in one `RT` under a single `Ruby`.
For example, `<ruby>東<rt>とう</rt>京<rt>きょう</rt></ruby>` gives the
base 東京 and the reading とうきょう. Visible fallback parentheses use
`RP`. Incomplete pairs use ordinary spans. PDF 1.4 keeps the original
inline content without ruby roles.
Text, images and list markers belong to their element in document order.
Text outside any classified element gets its own `P`.
Backgrounds, borders, text decorations, column rules and margin boxes
are artifacts, as are the
repeated copies of table headers and `position: fixed` boxes after the page
that first shows them. Yuba keeps the paint of running headers and footers
as an artifact while associating their link annotations with the original
anchor across pages. Configure a verifier for `Config::pdf_ua`.
PDF/UA enables tagging and bookmarks. The title and language come from
`Config`, falling back to `<title>` and `<html lang>`. Strict validation
fails when the document has no language.

The streaming writer emits external links when their page is committed.
Tagged links reserve their structure element at that point. Repeated
fragments share the reservation across pages. The structure tree places
the annotation references after the link content. Internal links keep
their positions in the annotation array until their targets are known.

For horizontal inline links containing only text and line breaks, the writer
uses the positioned text width when it can match each line to a page
fragment. Single-line links include resolved horizontal padding and borders.
Links with unresolved padding or horizontal decorations split across lines
keep their layout regions, as do transformed text, nested elements, images
and running elements. PDF 1.4 and 1.5 use one rectangular annotation per
region. PDF 1.6 and later can group multiple regions in one annotation using
`QuadPoints`. All regions of a tagged link share one logical `Link` element.

Fragment links use
rendered anchors (including percent-encoded names and the first duplicate
anchor); missing targets are omitted. Other links are resolved against the
document base URL. The writer converts destinations and link rectangles from CSS pixels to
PDF points in the page coordinate system.

`--bookmarks` enables heading outlines. Raikiri receives resolved level and
label values through render-local consumer callbacks, then builds destinations
and hierarchy only after layout completes. Author CSS overrides the heading
defaults; supported labels are literal strings, `attr(...)`,
`content(text)`, counters and named strings. Invalid levels, empty labels, and non-rendered headings are
omitted. Empty or missing drawable boxes use the first rendered descendant.
`bookmark-state: open | closed` sets each entry's initial expansion and
defaults to `open` as in CSS GCPM 3, unlike the Blitz backend, whose outline
always starts collapsed. Labels may also use `counter()`, `counters()` and
`string()`: counters take their value at the heading, and `string()` takes the
latest `string-set` assignment at or before it in document order. A heading
with `display: contents` has no box of its own and links to its first rendered
descendant. Page counters are not implemented in this backend. Aborted layout
or callback errors return no PDF.

Raikiri pages use paint order with one text event per paragraph line from the
page's positioned runs. Source text, generated content and ellipses share their
ancestor opacity groups, which composite overlapping descendants once. Rounded
and axis-aware clips retain the existing geometry. Duplicate, unknown or missing
line events and unknown run sources use fragment order for the entire page.
A non-atomic inline element with opacity below one is its own group: its inline
boxes, text, atomic inlines and nested groups composite together after the rest
of its paragraph, and Raikiri tells which group draws each run. An element with
`display: contents` has no box, so it paints no background or border and its
opacity forms no group. Other replaced content remains unsupported. Generated
text and ellipses have no decoration segments in this API version.

Multi-column rules use Raikiri's physical rectangles, used widths, styles,
colors, and complete pattern extents. Solid, double, dotted, dashed, ridge,
groove, inset and outset rules paint above the owner's background and below
its content and outside markers. Rules share ancestor clips, owner overflow
and opacity, while retaining their pattern phase across page slices.

Ordinary inline-formatting `::before` and `::after` backgrounds and borders
use the generated line pieces and pseudo styles, including split inline edges
and glyph clipping. Their text, counters and attributes retain the resolved
positioned runs and share the originating element's opacity and overflow.
Pseudo-element opacity, anonymous table pseudo cells and legacy generated
overlays remain unsupported.

Ordinary PNG/JPEG images use the layout-resolved URL, intrinsic dimensions,
`object-fit` and `object-position` from Raikiri. The PDF painter reads the
same cached pixels without fetching resources, and clips the object to its
content box and active ancestor overflow while sharing opacity groups.
Relative local URLs retain the input-directory boundary and resource limits.
The painter shares parsed CSS background and border URLs within each drawing
surface and releases them when that surface closes. Raikiri 0.0.18 has two
separate document-wide limits.
CSS image preloading allows 256 requests. The replaced-image resolver
accepts up to 256 sources within a 128 MiB budget that includes URL keys,
RGBA pixels and SVG source bytes. Distinct URLs can exhaust either limit
even when the decoded pixels would match an earlier image. Exceeding these
limits returns a layout error. CSS warnings can arrive at the end of layout,
so discard all partial output on error. Missing or malformed optional
images still use the layout fallback. Repeated sources share one PDF image
resource. PNG list markers reuse the same cache at Raikiri's outside or
inline atomic placement, with first-fragment
ownership, ancestor clipping, and item opacity. Missing marker sources retain
text fallback, and explicit `::marker` content takes priority. Image bundle URLs
remain unsupported.

Inline SVG is drawn as PDF vector content from the scene that Raikiri builds
for it: paths, strokes with dashes, linear and radial gradients, clip paths,
opacity groups, and selectable text. A clip of several shapes is drawn through
a mask. Its viewport uses Raikiri's resolved content box, including border,
padding, fixed repeats, and page cuts. SVG text is set in the faces the page was
laid out with, so it follows the same bundled-font and system-font options as
the HTML text and shares its embedded fonts. Resolved root font sizes and
complete family candidate lists preserve relative sizing and fallback. When Raikiri supplies raster pixels instead of a vector
scene, the writer clips the image to the same viewport and uses the
configured SVG raster scale.
Parent and SVG-root
opacity composite once while explicit inherited descendant opacity is retained.
Source preparation preserves selector matches before rewriting the root viewport
and color. The supported SVG subset follows Raikiri's admission checks; external
references and filter effects return errors rather than fetching resources or
silently dropping the SVG.

Used text decorations come directly from Raikiri's glyph runs, including
ancestor propagation, line endpoints, color, thickness, and the unsplit pattern
extent. Insets apply before font and color run slicing.
Underline and overline paint before glyphs, and line-through paints after
them. Solid, double, dotted, dashed, and wavy styles retain their pattern
phase across font and color run boundaries. Decorations share the text's
active clip and opacity group; transparent glyphs can still have visible
colored decorations. Margin-box decorations are not drawn.

Text shadows come from the glyph runs' used `text-shadow` list and paint below
the line's decorations and glyphs, the first declared shadow on top; each
shadow layer covers the whole line before the next, and neighboring runs that
share a shadow are drawn as one shape, so font and color changes leave no seam.
A sharp shadow is drawn as filled glyph outlines, so extracted text is not
repeated. PDF has no blur, so a blurred shadow is rasterized at three pixels
per CSS px (a Gaussian of half the blur radius, approximated by three box
blurs) and drawn as an image with a soft mask; the shadow rasters of a document
share a budget of 64M pixels. Shadows are not applied to text decorations,
page-margin box text has no shadows, and glyphs without outlines (bitmap, SVG
and color-only emoji glyphs) cast no shadow.

Box shadows come from the computed `box-shadow` list, with `currentcolor`
resolved against the element's color, and are painted last declared first so
the first one is on top. Outer shadows paint below the background and show
only outside the border box; `inset` shadows paint between the background and
the border, inside the padding box. The spread distance grows or shrinks the
corner radii as CSS Backgrounds 3 §7.1.1 describes, keeping sharp corners
sharp. A sharp shadow is a filled path. A blurred shadow is rasterized like a
blurred text shadow, at up to three pixels per CSS px and fewer for wide blurs
(down to one per CSS px, keeping each step of the blurred edge under 7% of
its alpha), from a separate 64M-pixel document budget. Each box fragment
casts its own shadow; at a page or line break the shadow is cut at the
broken edge. In the collapsing border model, which a cell or row takes from
its table, internal table boxes cast no outer shadow and the table and its
boxes have square corners (CSS Backgrounds 3). Page-margin boxes have no box
shadows.

Decoration phases apply to each paragraph line independently. Raikiri's
line identities keep coincident lines distinct and join font/color slices
of the same line, so earlier decorations cannot cover later overlapping
text merely because both are in one paint batch.

Page-margin boxes come from Raikiri's per-page layout (`Page::margin_boxes`):
the sixteen slots with their used rectangles, resolved generated content
(`counter(page)`, `counter(pages)`, quotes, `string()` and `element()`), and
glyph runs of their text. Each box paints below the page body: background
color and `url()` image, solid borders, then its content clipped to the
border box. A box whose `content` has `element()` draws the running element the page selects
(`Page::margin_box_running_element`), laid out at the box's content width
and drawn like a page body, with its links clipped to the box. Other boxes,
including those that combine `element()` with other values, draw their text.
Vertical-writing text in margin boxes is not drawn yet.

Corner radii retain separate horizontal and vertical axes from Raikiri,
including slash shorthand, two-value corner longhands, and percentages of
the border box. Both painters use the shared used-value calculation, with
one scale factor when adjacent corners overlap. PDF backgrounds, borders,
and overflow clips follow the resulting ellipses; insets subtract their
adjacent border widths and fragment breaks keep their corners square.

Inner corner curves preserve the outer radius minus adjacent border or padding
widths. Thick opposite borders crop the ellipse at the padding/content rectangle;
they do not rescale it. An entirely excluded inner shape paints no background,
hides descendants when used as an overflow clip, and leaves the full outer
border ring.
When cropped diagonal inner arcs intersect, their common outline is computed
with adaptive vector segments (0.05px control-hull tolerance, bounded to 1024
segments per corner for extreme coordinates). Single-corner crops and ordinary
rounded rectangles retain cubic curves.

### Reproducing the streaming table PDF comparison

Build the release driver once. Run the resulting binary directly so the
elapsed time and peak RSS cover HTML input through the final PDF write.
Both modes use the supplied font with system fonts disabled.

```sh
cargo build --release --locked -p fulgur-raikiri --example table_probe
/usr/bin/time -f '%e s, %M KiB' target/release/examples/table_probe rows.html streaming.pdf Ahem.ttf streaming
/usr/bin/time -f '%e s, %M KiB' target/release/examples/table_probe rows.html batch.pdf Ahem.ttf batch
```

With a custom Cargo target directory, use the binary in its
`release/examples` directory. The large-table fixture and measurements are
described in the Raikiri checkout under `crates/raikiri-bench/README.md`.
