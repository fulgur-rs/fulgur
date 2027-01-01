# fulgur-dev

Unpublished development CLI for selecting Fulgur's layout backend.

```sh
cargo run -p fulgur-dev -- render input.html --engine blitz -o output.pdf
cargo run -p fulgur-dev -- render input.html --engine raikiri -o output.pdf
```

The default engine is `blitz`. Supply an input file or `--stdin`. Use
`-o -` for PDF bytes on standard output or `-o PATH` to write a file after
a successful render. Standard input resolves resources from the current
directory. Use `--data FILE` (`-d FILE`) to expand an HTML template using
JSON data. Only one of HTML and JSON can come from standard input.

```sh
fulgur-dev render invoice.html --engine raikiri -d data.json -o invoice.pdf
fulgur-dev render invoice.html --engine raikiri -d - -o - < data.json > invoice.pdf
fulgur-dev render --stdin --engine raikiri -o - < report.html > report.pdf
```

Both engines write finished pages to Yuba. With Raikiri, `--stream`
reads HTML incrementally from a file, named pipe or `--stdin`. With `--data`, the CLI
first loads the template source and JSON, then sends expanded HTML to
layout as MiniJinja produces it. Use `--template-fuel N` to limit MiniJinja
work per expansion on either engine. The default is unlimited. In streaming
mode, supply styles before the affected pages are delivered.

```sh
fulgur-dev render report.html --engine raikiri --stream -o - > report.pdf
fulgur-dev render invoice.html --engine raikiri --stream -d data.json -o invoice.pdf
fulgur-dev render report.html --engine raikiri --stream --pdf-ua --verapdf /opt/verapdf/verapdf -o report.pdf
```

Standard output and pipes can contain partial PDF data on failure. Check
the exit status before using the result. On Unix the two CLIs share a
stdout guard to keep diagnostics out of PDF streams. Regular file output
is published after rendering succeeds. Streaming replaces the destination
by rename and rejects symbolic links.

Relative resources resolve against the input file's parent directory.
Raikiri restricts local files to that directory. Both engines honor author
CSS when page settings are omitted.

This CLI is separate from the published `fulgur` CLI and bindings. It does not
add a shared backend trait or change the published facade.

Page settings can be supplied explicitly for either engine:

```sh
cargo run -p fulgur-dev -- render input.html --engine raikiri --size 200x300pt --margin "10 15" -o output.pdf
```

`--size` accepts page keywords or custom dimensions with mm/cm/in/pt/px
units. `--margin` accepts one to four non-negative millimetre values in CSS
shorthand order. Explicit settings override author page rules; omitted
settings preserve CSS priority. Invalid geometry fails before writing output.

`--landscape` (`-l`) alone orients CSS paper sizes before pagination.
Both engines keep already wide sheets in landscape. With `--size` (`-s`),
`-l` swaps the explicitly configured dimensions.

Additional CSS and fonts can be supplied in registration order:

```sh
cargo run -p fulgur-dev -- render input.html --engine raikiri --css print.css --font NotoSans-Regular.woff2 --no-system-fonts -o output.pdf
```

`--css` and `--font` are repeatable. Core asset loading enforces byte limits
and decodes WOFF2; the development CLI rejects invalid font files before
rendering. Font family names come from the font, not the file name. Raikiri
registers every face of a TTC/OTC collection under the family name it records.
With `--no-system-fonts`, Raikiri can draw images and shapes without fonts.
Use `--font` to provide a matching face for text. Raikiri registers bundle CSS as
user stylesheets based on the input document URL; a CSS argument's file path
is not retained as stylesheet provenance. Linked stylesheets resolve imports
from their own URLs.

`--image NAME=PATH` (`-i`, repeatable) bundles an image. A bare path
uses its filename as the name. Use `-f` for `--font`. With Raikiri the image is a
file at the URL NAME resolves to against the input file's directory, and
documents reach it with browser URL resolution: `--image img/logo.png=...`
serves `<img src="img/logo.png">` and a `url(img/logo.png)` in an inline
style, while `url(img/logo.png)` in `css/print.css` names `css/img/logo.png`.
Blitz looks images up by the authored reference instead, so the two engines
can differ for stylesheets outside the input directory. Raikiri draws `url()`
backgrounds with the same tile geometry as its own painter; an SVG background
is rasterized at its used size.

PDF metadata supports title, repeated authors and keywords, description,
language, creator, producer, and creation date. The development CLI exposes
`--title`, `--author`, `--description`, `--keyword` (alias `--keywords`),
`--language`, `--creator`, `--producer`, and `--creation-date` for both engines.
Raikiri validates dates in `YYYY`, `YYYY-MM`, `YYYY-MM-DD`, or
`YYYY-MM-DDThh:mm:ss` (optional `Z`) form, including calendar validity.
An omitted creation date does not insert the current time.

`--tagged` generates a tagged PDF and `--pdf-ua` validates the output as
PDF/UA-1 (implying `--tagged` and `--bookmarks`), for both engines. See the
`fulgur-raikiri` README for what the Raikiri backend tags.

For development checks use `--pdf-ua --verapdf PATH` with a trusted
executable. Both layout modes reject PDF/UA before reading the input if
the verifier is omitted. Ordinary and tagged output run without verification
and make no conformance claims.

Raikiri PDF links retain all quads supplied by the page API in one annotation
per link per page. Fragment links use
rendered anchors (including percent-encoded names and the first duplicate
anchor); missing targets are omitted. File-name and absolute URL links to the same document use internal
destinations too; links resolve against the effective document base URL,
including HTML `base`, then compare against the original input URL. Destinations and link rectangles convert CSS px to pt,
with the PDF coordinate transform applied once during output.

`--bookmarks` enables heading outlines. Raikiri receives resolved level and
label values through render-local consumer callbacks, then builds destinations
and hierarchy only after layout completes. Author CSS overrides the heading
defaults; supported labels are literal strings, `attr(...)`, and
`content(text)`. Invalid levels, empty labels, and non-rendered headings are
omitted. Empty or missing drawable boxes use the first rendered descendant.
A heading with
`display: contents` has no box and links to its first rendered descendant. CSS
bookmark-state and counter/string labels are not implemented in this backend.
Discard any partial output after a layout or callback error.

Raikiri follows `Page::paint_order_for_text_runs()` when its events cover all
page text lines, including generated text, anonymous text and ellipses. Each
line is emitted once, and opacity is composited as groups. The backend retains
its rounded and per-axis overflow geometry.

## Development validation

| Capability | Validation |
| --- | --- |
| Page settings and CSS priority | CLI/PDF MediaBox assertions |
| Bundle CSS, TTF/WOFF2, fixed fonts | CLI and resource tests |
| Metadata, links, anchors, heading outlines | Parsed PDF values and destinations |
| Paint order, group opacity, rounded/axis clips | PDF operations and fixed-color Linux raster assertions |
| Fixed-font/date reproducibility | Three separate CLI runs with identical PDF bytes |

Linux tests require Poppler's `pdftocairo`; CI installs `poppler-utils` and
runs these tests through the workspace test suite. They fail if the rasterizer
is missing. Run the focused checks with:

```sh
mise run check-dev-native
VERAPDF=/opt/verapdf/verapdf mise run check-dev-native -- --include-ignored
python3 -m unittest discover -s scripts -p compare_raikiri_dev_tests.py
```

The comparison tool writes development PDFs, PPMs, and `comparison.json` only
to the selected output directory. It records fixture/font/binary hashes,
revision, rasterizer versions, page counts, extracted text, per-page RGB
pixel differences, and repeated-run PDF hashes. Backend differences are
observations; the correctness assertions above supply independent expectations.
Production VRT goldens are not updated.

```sh
cargo build -p fulgur-dev
python3 scripts/compare-raikiri-dev.py \
  --binary target/debug/fulgur-dev \
  --font crates/fulgur-ruby/spec/fixtures/noto_sans.ttf \
  --output-dir "$HOME/tmp/fulgur-dev-comparison" \
  tests/fixtures/raikiri-dev/*.html
```

For same-condition performance measurements, pass `--measure --runs 3` and
`tests/fixtures/raikiri-dev/long-document.html`. This requires GNU
`/usr/bin/time -v` and records elapsed seconds and maximum RSS in KiB for each
engine/run. Compare the same build profile and revision; the debug command
above is a development baseline, not a release performance claim. The bundled
TTF's family name is `Noto Sans Mono`, as used by these fixtures. Record any
measurement conclusions before removing the temporary output directory.

## Comparing the two CLIs

Run `scripts/check-render-parity.sh` from the repository root on Linux.
It builds both CLIs, fixes the creation date, and compares the PDF bytes
for every VRT HTML fixture with Raikiri selected on both sides. A mismatch
or render failure returns a nonzero exit status. The script writes no PDFs.
To compare the two layout engines instead, use `scripts/compare-raikiri-dev.py`.

The development CLI rejects missing or invalid assets and invalid geometry.
The regular CLI can warn and continue with defaults. Use valid inputs when
comparing their output.
