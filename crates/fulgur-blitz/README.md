# fulgur-blitz

The [Blitz](https://github.com/DioxusLabs/blitz)-based layout and PDF rendering
backend for [fulgur](https://crates.io/crates/fulgur), an HTML/CSS to PDF
converter.

Most users should depend on the [`fulgur`](https://crates.io/crates/fulgur)
crate instead, which re-exports this backend under stable paths.

## Painting positioned text

`Engine::layout` exposes shaped runs through each paragraph's lines. Use
`ShapedGlyphRun::draw_on_page` to place a run on a Yuba page. This example
takes one line from layout and draws its text at a caller-selected baseline.

```rust
use fulgur_blitz::{PdfSettings, paragraph::{LineItem, ShapedLine}};
use std::io::{self, Write};

pub fn write_line(line: &ShapedLine, out: impl Write) -> io::Result<()> {
    let mut doc = PdfSettings::default().start(out)?;
    let mut page = doc.start_page(595., 842.)?;
    for item in &line.items {
        if let LineItem::Text(run) = item {
            run.draw_on_page(&mut page, [36., 780.])?;
        }
    }
    page.finish()?;
    doc.finish()?;
    Ok(())
}
```

The baseline uses PDF points with the origin at the bottom left. Each run
applies its own horizontal offset and RGBA color. Its font bytes are shared
with layout. This low-level call paints glyphs only. The caller handles
images, decorations, links and tags.

## Writing a document

`Engine::render_to(html, &mut writer)` lays out the complete HTML input,
then writes finished pages to a non-seekable destination. Discard the
partial PDF if the call fails. Use `EngineBuilder::pdf_settings` to configure
output. `Engine::render` collects the same output in a byte vector.

Yuba is the default PDF writer. Ordinary and tagged output run without a validator.
In tagged output, an HTML `<figure>` groups its contents in a `Div`.
A `<figcaption>` becomes a `Caption` in source order. Each nondecorative
image retains its own `Figure` tag and accessible name.
PDF/UA requires a verifier even for vector output.
Use `AssetBundle::cmyk_profile` for CMYK and
`EngineBuilder::svg_glyph_renderer` for custom SVG glyphs.

For checked output, call `Engine::render_html_checked_to` with a writer and
a `Validation`. Set `pdf_ua(true)` on the builder for PDF/UA-1, or choose
a PDF/A profile in `Validation::archive`. Level A requires tagging. The
verifier receives the complete candidate before the writer receives the
conformance declaration and final index. On rejection, strict mode returns
an error and leaves an incomplete stream. Report mode returns diagnostics
and completes the PDF without a conformance claim.

The optional `verapdf` feature enables a verifier that runs a trusted
veraPDF executable. The application must still check reading order and
alternative text.
