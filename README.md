# Fulgur

[![codecov](https://codecov.io/gh/fulgur-rs/fulgur/graph/badge.svg)](https://codecov.io/gh/fulgur-rs/fulgur)
[![Coverage](https://raw.githubusercontent.com/mitsuru/octocovs/main/badges/fulgur-rs/fulgur/coverage.svg)](https://github.com/mitsuru/octocovs)
[![Code to Test Ratio](https://raw.githubusercontent.com/mitsuru/octocovs/main/badges/fulgur-rs/fulgur/ratio.svg)](https://github.com/mitsuru/octocovs)
[![Test Execution Time](https://raw.githubusercontent.com/mitsuru/octocovs/main/badges/fulgur-rs/fulgur/time.svg)](https://github.com/mitsuru/octocovs)

A modern, lightweight alternative to wkhtmltopdf. Converts HTML/CSS to PDF without a browser engine.

Built in Rust for server-side workloads where memory footprint and startup time matter.

## Why Fulgur?

- **No browser required** — No Chromium, no WebKit, no headless browser. Single binary, instant cold start.
- **Low memory footprint** — Designed for server-side batch processing without blowing up your container's memory limits.
- **Deterministic output** — Same input always produces the same PDF, byte for byte. Safe for CI/CD and automated pipelines.
- **Template + JSON data** — Feed an HTML template and a JSON file to generate PDFs at scale. Built-in [MiniJinja](https://github.com/mitsuhiko/minijinja) engine.
- **Offline by design** — No network access. Bundle assets explicitly or use local files with Raikiri.

## Features

- HTML/CSS to PDF conversion with automatic page splitting
- CSS pagination control (`break-before`, `break-after`, `break-inside`, orphans/widows)
- CSS Generated Content for Paged Media (page counters, running headers/footers, margin boxes)
- Template engine with JSON data binding (MiniJinja)
- Image embedding (PNG / JPEG / GIF)
- Custom font bundling with subsetting (TTF / OTF / TTC / WOFF2)
- External CSS injection
- Page sizes (A4 / Letter / A3) with landscape support
- PDF metadata (title, author, keywords, language)
- PDF bookmarks from heading structure
- Tagged PDF / PDF/UA-1 for accessibility (structure tree, alt text, heading levels)
- [CSS property support reference](docs/css-support.md)

## Installation

Run directly with `npx` (no install needed):

```bash
npx @fulgur-rs/cli render -o output.pdf input.html
```

Or install globally via npm:

```bash
npm install -g @fulgur-rs/cli
fulgur render -o output.pdf input.html
```

Or via Cargo:

```bash
cargo install fulgur-cli
```

From source:

```bash
cargo install --path crates/fulgur-cli
```

## Choosing a layout engine

Blitz is the default. Starting with 0.45, the GitHub Release binaries and
npm packages also include the experimental Raikiri engine.

```bash
npx @fulgur-rs/cli render input.html --engine raikiri -o output.pdf
fulgur render input.html --engine raikiri -o output.pdf
```

For a Cargo installation, enable the feature explicitly with
`cargo install fulgur-cli --features raikiri` or
`cargo install --path crates/fulgur-cli --features raikiri` from this checkout.

Both CLI backends write PDFs with Yuba. Ordinary and tagged output run
without a validator and make no conformance claims. For development checks,
supply a trusted executable with `--verapdf /path/to/verapdf` and request
`--pdf-ua` or `--pdf-a`. Without that explicit verifier the CLI rejects
conformance requests before reading the input.

Use `--pdf-compress-fonts` or set `PdfSettings::compress_fonts` to `true`
to reduce the size of embedded outline fonts and Unicode maps. This option
adds CPU work when fonts are finalized. Pages can still be emitted
before the input ends. Page content compression is configured separately.

For long documents with many unique resources, try
`--pdf-image-cache-limit 256 --pdf-paint-cache-limit 256`.
In Rust, set `PdfSettings::image_cache_limit` and
`PdfSettings::paint_cache_limit` to `Some(256)` for the same behavior.

Raikiri applies the image limit separately to the PDF writer's image
index and the cross-page index of image handles. The latter prioritizes
directly embedded originals and uses the remaining slots for handles
registered from decoded pixels.
When a cache fills, new entries can evict earlier ones. Smaller limits
can increase output size when resources recur. Zero disables cross-page
reuse in that index. These limits count entries, not bytes, and do not
bound layout memory or decoded image sizes.

When the same decoded image appears again with the same interpolation
setting, Raikiri can reuse the PDF handle across display sizes without
reading the source or hashing the pixels again. Weak references let the
pixel buffers go when their owners release them. Layout can still reuse
images by URL when the PDF indexes are disabled.

Omit `--engine` or pass `--engine blitz` to switch back. A build without
the feature rejects `--engine raikiri` before reading input. Rendering
errors never trigger a retry with another engine.

With Raikiri, relative resources resolve against the HTML file's directory
or the current directory for `--stdin`. Keep local assets under that directory.
Use `--font` to supply fonts on minimal systems. For portable image references,
use the same name in HTML and the bundle, for example
`<img src="logo.png">` with `--image logo.png=logo.png`.

For Adobe CMYK or YCCK JPEGs, use `--cmyk-profile print.icc` to associate
the retained samples with a CMYK ICC profile. Use
`--max-cmyk-profile-bytes 4194304` to accept profile files up to 4 MiB.
This limit applies only to the explicit profile file. In Rust, set
`assets.cmyk_profile = Some(std::sync::Arc::new(icc_bytes))` on the
`AssetBundle`. This does not convert RGB artwork or set the output intent.
Raikiri can reuse the original JPEG, PNG or WebP with its embedded ICC
profile when the image orientation is supported. A local ICC-tagged image
larger than its decoded buffer may use an anonymous temporary file. Bundled
images share the caller’s original buffer.
Use checked output when combining a CMYK profile with PDF/UA.

For large HTML files such as fixed-layout tables, try incremental layout.

```bash
fulgur render rows.html --engine raikiri --stream -o rows.pdf
fulgur render --stdin --engine raikiri --stream -o - < rows.html > rows.pdf
fulgur render report.html --engine raikiri --stream --data rows.json -o report.pdf
```

Streaming paints pages as they become final. Plain HTML is read in chunks.
With `--data`, MiniJinja writes expanded HTML directly to layout. The
template source and JSON data still need to fit in memory.
With `-o -`, the first final page is flushed to stdout during layout.
If rendering fails, discard the incomplete stream. Regular files are published
by renaming a temporary file on success.
Add `--tagged` for a logical structure tree with reading order and link
annotations. With `--stdin`, relative assets resolve under the current directory.
For a template on stdin, pass a JSON file to `--data`.
For large or complex documents, adjust Raikiri's per-document DOM node
limit and per-cascade output budget independently. For example,
`--max-dom-nodes 200000 --max-cascade-output-bytes 536870912` allows
200,000 nodes and up to 512 MiB of computed CSS output per cascade run.
These options apply to HTML and expanded templates, with or without
streaming or verification. Omit either flag to keep that engine default.
Neither option caps total process memory.

Blitz and Raikiri both support strict validation. Only Raikiri supports
`--stream`. Omit `--stream`
to apply late styles to the whole document, including earlier pages. This
mode holds the input and layout in memory and writes PDF pages after layout.
For strict PDF/UA-1 validation, add `--pdf-ua --verapdf /path/to/verapdf`.
For PDF/A, use `--pdf-a` with `1a`, `1b`, `2a`, `2b`, `2u`, `3a`, `3b`, `3u`,
`4`, `4e`, or `4f`. Level A enables tagging. PDF/A-2 and PDF/A-3 can also
be checked against PDF/UA-1 in the same run.

```sh
fulgur render report.html --engine raikiri --stream --pdf-a 3a --pdf-ua \
  --verapdf /path/to/verapdf --attach data.json -o report.pdf
```

Use one `--attach` per data file with PDF/A-3 or PDF/A-4f. PDF/A-4f needs
at least one file. Each regular file must have a unique UTF-8 basename
and fit in 2,147,483,647 bytes. Use `--max-attachment-bytes 16777216` to
allow up to 16 MiB across all input files. The CLI checks the combined
size before writing PDF bytes. It opens the files before rendering
and streams their contents after the last page. Keep them unchanged during
generation. Files are associated as data with MIME type `application/octet-stream`.

The veraPDF executable must be trusted. It reads a temporary copy of the candidate
PDF at completion. Only successful validation publishes the conformance
declaration and final index. With stdout, check the exit status before
using the PDF. Authors must also check the reading order and descriptions.
Put styles in the document head. Streaming
ignores body style elements and fixed elements introduced after the first
page is delivered. See the [streaming limitations](crates/fulgur-raikiri/README.md).
Omit `--stream` for the default whole-document layout. Ordinary Blitz
and Raikiri output goes to a writer after layout. Tagged documents use this path too.
When overwriting an existing regular file in ordinary mode, the CLI stages output on disk before
copying into the original file to preserve permissions and links. New files
are published by rename. Check the exit status before using stdout.

For Rust, enable the `raikiri` feature on `fulgur` and import `EngineExt`.
Both Rust backends use Yuba by default.
Use `EngineBuilder::pdf_settings` to configure output and enable `verapdf`
to use the external verifier on both backends.
Use `engine.render_streaming_with(Backend::Raikiri, path)` with a `&Path`
to stream a file. For a reader such as a pipe, use
`engine.render_reader_streaming_to_with(Backend::Raikiri, reader, &mut output)?`.
Use `engine.render_reader_streaming_with(Backend::Raikiri, reader)?` to collect
the PDF in a `Vec<u8>`. Reader input is UTF-8 HTML. Relative assets resolve
under the engine's base path. Discard partial output on error.
If you already have JSON text, `.data_json(json)?` parses it directly into the
template context. Use `.data(value)` for a `serde_json::Value`. Both methods
prepare the data once for repeated expansions.
For a template configured with `.template(...)` and either data method,
use `engine.render_template_streaming_with(Backend::Raikiri)`. Relative
assets resolve under the engine's base path. For in-memory HTML, use the following API.

```rust
use fulgur::{Backend, Engine, EngineExt};

fn main() -> fulgur::Result<()> {
    let engine = Engine::builder().build();
    let html = "<p>Invoice</p>";
    let pages = engine.page_layout_with(Backend::Raikiri, html)?;
    println!("{} pages", pages.page_count());
    let mut file = std::fs::File::create("invoice.pdf")?;
    engine.render_html_to_with(Backend::Raikiri, html, &mut file)?;
    Ok(())
}
```

Both backends accept `render_html_to_with` and `render_template_to_with`
for complete layouts. Discard partial output on error. For a byte vector
use `render_html_with` or `render_template_with`. Use `render_batch_with`
for multiple HTML documents. Batch results follow input order. The existing
`Engine::render` and `Engine::layout` methods continue to use Blitz.

With `system_fonts(false)`, both backends can render graphics without bundled
fonts. Blitz may omit unavailable text. Raikiri returns `Error::Asset` for HTML
text with no usable face during PDF rendering, including individual batch
items. Add a matching font with `AssetBundle::add_font_file` for these documents.

Use `EngineBuilder::pdf_settings` for HTML, templates, batches and Raikiri
streaming. The default header is PDF 1.7. For example, to select PDF 1.6:

```rust
use fulgur::{Engine, PdfSettings, PdfVersion};

let engine = Engine::builder()
    .pdf_settings(PdfSettings {
        version: PdfVersion::V1_6,
        ..Default::default()
    })
    .build();
```

Use `pdf_settings` to replace a previous settings selection. Keep tagging
enabled for tagged output. For PDF/UA-1, select `pdf_ua(true)`, enable XMP
metadata, and configure a verifier. Ordinary and tagged output run without
a verifier. Raikiri supports ASCII-compatible output with rotated pages
and deferred margin content. Page breaks can differ between engines.
Check the [CSS comparison](docs/css-support.md) before migrating documents.

## CLI Usage

```bash
# Basic conversion
fulgur render -o output.pdf input.html

# Read from stdin
cat input.html | fulgur render --stdin -o output.pdf

# Page options
fulgur render -o output.pdf -s Letter -l --margin "20 30" input.html

# Custom fonts and CSS
fulgur render -o output.pdf -f fonts/NotoSansJP.ttf --css style.css input.html

# Images
fulgur render -o output.pdf -i logo.png=assets/logo.png input.html

# Template + JSON data
fulgur render -o invoice.pdf -d data.json template.html

# Tagged PDF (accessibility / PDF/UA-1)
fulgur render --tagged --language en -o report.pdf report.html
fulgur render --pdf-ua --verapdf /path/to/verapdf --language en -o report.pdf report.html
```

### Template Example

`template.html`:

```html
<h1>Invoice #{{ invoice_number }}</h1>
<p>{{ customer_name }}</p>
<table>
  {% for item in items %}
  <tr><td>{{ item.name }}</td><td>{{ item.price }}</td></tr>
  {% endfor %}
</table>
```

`data.json`:

```json
{
  "invoice_number": "2026-001",
  "customer_name": "Acme Corp",
  "items": [
    { "name": "Widget", "price": "$10.00" },
    { "name": "Gadget", "price": "$25.00" }
  ]
}
```

### Options

| Option | Description | Default |
|---|---|---|
| `-o, --output` | Output PDF file path (required, use `-` for stdout) | — |
| `-s, --size` | Page size (A4, Letter, A3) | A4 |
| `-l, --landscape` | Landscape orientation | false |
| `--margin` | Page margins in mm (CSS shorthand: `"20"`, `"20 30"`, `"10 20 30"`, `"10 20 30 40"`) | — |
| `--title` | PDF title metadata | — |
| `--language` | Document language tag (BCP 47, e.g. `en`, `ja`). Required for PDF/UA-1 unless the document sets `<html lang>`. | — |
| `-f, --font` | Font files to bundle (repeatable) | — |
| `--css` | CSS files to include (repeatable) | — |
| `-i, --image` | Image files to bundle as name=path (repeatable) | — |
| `-d, --data` | JSON data file for template mode (use `-` for stdin) | — |
| `--template-fuel <N>` | MiniJinja work budget per expansion (requires `--data`) | unlimited |
| `--bookmarks` | Generate PDF bookmarks (outline) from `h1`-`h6` headings | false |
| `--tagged` | Enable Tagged PDF output (structure tree for accessibility) | false |
| `--cmyk-profile` | CMYK ICC profile for retained ink samples | unset |
| `--max-cmyk-profile-bytes <N>` | Maximum size in bytes of the explicit CMYK profile file | unset |
| `--pdf-compress-fonts` | Compress embedded outline font subsets and Unicode maps. | off |
| `--pdf-image-cache-limit N` | Limit image deduplication entries in the PDF writer. | unlimited |
| `--pdf-paint-cache-limit N` | Limit entries in each PDF gradient, pattern and graphics state index. | unlimited |
| `--pdf-version` | Select 1.4, 1.5, 1.6, 1.7 or 2.0. Checked output requires the version selected by the profiles. | 1.7 or profile default |
| `--pdf-ua` | Requires `--verapdf` for PDF/UA-1 verification (implies `--tagged` and `--bookmarks`) | false |
| `--stdin` | Read HTML from stdin | false |
| `--engine <ENGINE>` | Layout engine (`blitz` or experimental `raikiri`) | blitz |
| `--pdf-a <PROFILE>` | Strict PDF/A validation with Raikiri | unset |
| `--attach <FILE>` | Embed a data file with PDF/A-3 or PDF/A-4f (repeatable) | unset |
| `--max-attachment-bytes <N>` | Maximum combined size of all attachment files in bytes | unset |
| `--verapdf` | Development check with a trusted executable. Required for PDF/A and PDF/UA | unset |
| `--stream` | Incrementally lay out HTML or MiniJinja output (Raikiri only) | false |
| `--max-dom-nodes N` | Limit DOM nodes per document (Raikiri only) | Engine default |
| `--max-cascade-output-bytes N` | Limit CSS output bytes per cascade run (Raikiri only) | Engine default |

## Library Usage

```rust
use fulgur::engine::Engine;
use fulgur::config::{PageSize, Margin};

// Basic conversion
let engine = Engine::builder().build();
let pdf = engine.render("<h1>Hello</h1>")?;

// With page options
let engine = Engine::builder()
    .page_size(PageSize::A4)
    .margin(Margin::uniform_mm(20.0))
    .title("My Document")
    .build();

let pdf = engine.render(html)?;
engine.render_file(html, "output.pdf")?;

// Template + JSON
let engine = Engine::builder()
    .template("invoice.html", template_str)
    .data(serde_json::json!({
        "invoice_number": "2026-001",
        "customer_name": "Acme Corp",
    }))
    .build();

let pdf = engine.render_template()?;

// Tagged PDF (accessibility / PDF/UA-1)
let engine = Engine::builder()
    .tagged(true)  // structure tree only
    .build();
// For PDF/UA-1, configure a verifier as shown below.

let pdf = engine.render(html)?;
```

### Verified output

Enable the `verapdf` feature to apply strict validation on both backends.
Supply a trusted executable path from your application configuration.
This example checks PDF/A-2a and PDF/UA-1 together.

```rust
use fulgur::{Backend, Engine, EngineExt, PdfSettings, validation::{PdfA, Profile}};

fn report(out: &mut dyn std::io::Write) -> fulgur::Result<()> {
    let engine = Engine::builder()
        .pdf_ua(true)
        .profiled_pdf_settings(PdfSettings::default(), Profile::Archive(PdfA::A2a))
        .verapdf("/opt/verapdf/verapdf", None)
        .build();
    let html = "<!doctype html><html lang=en><title>Report</title><h1>Report</h1></html>";
    engine.render_html_to_with(Backend::Raikiri, html, out)
}
```

The same policy applies to byte vectors, templates, batches and streaming input.
Each document gets a fresh verifier. The selected profiles determine the PDF
version. Validation failure stops generation before the final declarations and
index reach the writer. Discard any partial output on error. Use
`EngineBuilder::verifier` for a custom verifier. Explicit checked methods use
their own verifier and inherit the profile from `profiled_pdf_settings`.
A conflicting profile fails before output. Calling `pdf_settings` replaces
the required profile while keeping any configured verifier.
Accessibility also requires human review.

### Layout output (advanced)

`Engine::layout()` exposes the shared parse → style → layout stage as a
renderer-agnostic `LayoutOutput`, letting out-of-core consumers (image
rasterization, OCR label generation) reuse Fulgur's layout without pulling PDF
serialization into the core crate.

```rust
use fulgur::engine::{Engine, LayoutOutput};
use fulgur::config::PageSize;

let html = "<h1>Hello</h1>";
let engine = Engine::builder().page_size(PageSize::A4).build();
let out: LayoutOutput = engine.layout(html)?;

// `LayoutOutput` is `#[non_exhaustive]`: read its fields, do not destructure it.
let drawables = &out.drawables; // per-node draw payloads — coordinates in PDF pt
let geometry = &out.geometry;   // pagination fragments — coordinates in CSS px
```

`layout()` runs the same two-pass resolution as `render()`, so `target-counter()`
/ `target-text()` cross-references are already resolved in the returned
`drawables`.

**Limitations:** `LayoutOutput` carries **body** layout only. `@page` margin
boxes and `position: running()` headers/footers are painted render-side and are
not included, and the resolved page box (after `@page { size / margin }`
overrides) is not yet surfaced — a consumer must not assume `Engine::config()`
alone describes the canvas. See the design doc for the full contract and the
consumer split (core owns unit conversion; consumers own composition):
[`docs/plans/2026-06-27-engine-layout-api-design.md`](docs/plans/2026-06-27-engine-layout-api-design.md).

## Tagged PDF

Fulgur can embed a semantic structure tree in the PDF output, required for accessibility tools and PDF/UA-1 conformance.

### CLI

```bash
# Structure tree only (--tagged)
fulgur render --tagged --language en -o report.pdf report.html

# Full PDF/UA-1 conformance (implies --tagged and --bookmarks)
fulgur render --pdf-ua --verapdf /path/to/verapdf --language en -o report.pdf report.html
```

### Supported HTML elements

| HTML element | PDF structure tag |
|---|---|
| `h1`–`h6` | H1–H6 |
| `p`, `div` | P, Div |
| `span` | Span |
| `ul` | L (unordered) |
| `ol` | L (ordered) |
| `li` | LI → Lbl + LBody |
| `table` | Table |
| `thead` / `tbody` / `tfoot` | THead / TBody / TFoot |
| `tr` | TR |
| `th` | TH (scope: Row/Column/Both) |
| `td` | TD |
| `img` | Figure (alt text propagated) |
| `a` | Link |

### Limitations

- Alt text is propagated from `<img alt>` attributes only. CSS background images are not tagged.
- PDF/UA-1 requires a document language. Pass `--language` (CLI) or `.lang()` (Rust API), or set `<html lang>` in the document; rendering fails when neither is present.
- Python and Ruby bindings do not yet expose `tagged` / `pdf_ua`. Follow-up work is tracked separately.

## Architecture

Fulgur uses [Blitz](https://github.com/nickelpack/blitz) or Raikiri for HTML
and CSS layout. Both backends pass finalized pages to Yuba. The Rust API
accepts a forward-only writer or returns a byte vector.

```text
HTML or template input
  ↓
Blitz (complete layout) or Raikiri (complete or incremental layout)
  ↓
Finalized pages, drawing resources and document structure
  ↓
Yuba → PDF writer
```

## Project Structure

```text
crates/
├── fulgur/          # Rust API and backend selection
├── fulgur-core/     # Shared configuration and assets
├── fulgur-blitz/    # Blitz backend
├── fulgur-raikiri/  # Raikiri backend
├── fulgur-pdf/      # Shared PDF settings and output
└── fulgur-cli/      # CLI tool
```

## Development

```bash
# Build
cargo build

# Test
cargo test

# Run CLI directly
cargo run -p fulgur-cli -- render -o output.pdf input.html
```

## Versioning

Fulgur follows the [ZeroVer](https://0ver.org) convention while still in
the `0.x` line. The number after the leading zero — the **minor** — is
what we treat as a release boundary; the patch field exists only to ship
hotfixes between minors.

- **Each normal release bumps the minor** (`0.5.x` → `0.6` → `0.7`). We
  refer to it as "Fulgur 0.6" externally; internal artefacts (Cargo.toml,
  PyPI, RubyGems, npm, git tag) carry the full semver string `0.6.0`
  because those registries require it.
- **Patch numbers are reserved for hotfixes** off a previous minor
  (e.g. `0.6.1` to fix a regression in `0.6.0`). They are not used for
  routine releases.
- **`fulgur`, `fulgur-cli`, `fulgur-wasm`, `fulgur-ruby`, `pyfulgur` share
  the same version**. Independent binding versioning is tracked as future
  work.
- **API stability is not guaranteed in `0.x`**. Each minor may introduce
  breaking changes. The 1.0 line will be cut once the public surface
  stabilises (criteria TBD).

If you depend on Fulgur from another Rust crate or a binding, pin the
exact minor (`fulgur = "0.6"` resolves to `>=0.6.0, <0.7.0` under Cargo's
default caret behaviour) until you are ready to absorb a breaking change.

## Release

Releases are automated with [release-plz](https://release-plz.dev): a push to
`main` opens a Release PR (minor version bump + a PR-based changelog rendered
from `release-notes:*` labels). Approving and merging it publishes to crates.io,
creates the `vX.Y.Z` tag, and cascades to the platform binaries, npm, PyPI and
RubyGems. See [docs/RELEASE_SETUP.md](docs/RELEASE_SETUP.md) for the full flow
and PyPI / RubyGems Trusted Publisher setup.

## Determinism and fonts

Fulgur aims for byte-identical PDF output from identical input. The core pipeline
(Blitz → Taffy → Parley → Yuba) depends on the available font set.

- [Blitz `blitz-dom` 0.2.4](https://docs.rs/blitz-dom) uses a process-global
  `fontdb::Database::load_system_fonts()` call for parsing inline `<svg>`
  elements. Fulgur cannot currently override it, so the font chosen for
  `<text>` elements inside SVG — and the default fallback for HTML text when
  no bundled fonts are supplied — depends on which `.ttf`/`.otf` files are
  installed on the host. The same HTML can therefore produce *different*
  PDFs on two machines if their system font sets differ.

To get reproducible output today, pin the font environment via `fontconfig`:

```bash
# Point fontconfig at a controlled set of font files.
export FONTCONFIG_FILE="$PWD/my-fonts.conf"
fulgur render -o output.pdf input.html
```

The repository ships a pinned Noto Sans bundle under `examples/.fonts/`
together with a matching `examples/.fontconfig/fonts.conf`, which is what
`mise run update-examples` and the GitHub Actions regen workflows use to
keep `examples/*/index.pdf` byte-identical across environments. See
`examples/.fonts/README.md` for the exact font list and re-fetch
instructions. Making this configurable at the library API level (so
`fulgur::Engine` callers get determinism without touching fontconfig) is
tracked as a follow-up — once landed, library callers will be able to
supply their own font database directly.

## Security

To limit template expansion, use `Engine::builder().template_fuel(1_000_000)`
or `fulgur render report.html --data rows.json --template-fuel 1000000 -o report.pdf`.
The example budget resets on each expansion, including Raikiri streaming.
MiniJinja 3.1 charges for instructions, output bytes and work in built-in
filters. Exhaustion returns a template error. Writers may receive partial HTML.
The default is unlimited. Choose a budget using representative templates
and enforce memory and time limits separately for the entire PDF job.

If you plan to accept untrusted HTML templates or JSON data (e.g. in a
multi-tenant SaaS), see the
[threat model](docs/security/threat-model.md)
([日本語](docs/security/threat-model.ja.md)) for the full analysis of
attack vectors and mitigations.

## Contributing

Contributions are welcome! Please read the [Contributing Guide](CONTRIBUTING.md)
before opening a pull request. All contributors must sign the
[Contributor License Agreement](CLA.md) — a bot will guide you through the
one-time sign-off on your first PR.

## License

Fulgur is dual-licensed under either of:

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

at your option.
