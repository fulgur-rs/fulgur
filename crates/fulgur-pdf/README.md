# fulgur-pdf

Shared PDF output for the Blitz and Raikiri layout backends of
[fulgur](https://github.com/fulgur-rs/fulgur). Both backends use this crate
to configure Yuba, place shaped glyphs, tag tables and deliver page content
to forward-only writers.

Applications rendering HTML should use the `fulgur` crate. Its `PdfSettings`
type controls the PDF version, compression and resource indexes. Ordinary
and tagged documents need no external validator. A caller requesting
PDF/A or PDF/UA verification must supply a verifier.
