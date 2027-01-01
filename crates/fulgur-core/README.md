# fulgur-core

Backend-independent building blocks for [fulgur](https://crates.io/crates/fulgur),
an HTML/CSS to PDF converter: page and PDF configuration, the asset bundle,
unit newtypes, the error type, image format handling, and PDF inspection.

Most users should depend on the [`fulgur`](https://crates.io/crates/fulgur)
crate instead, which re-exports these items under stable paths.

## Image API migration

The removal of `ImageFormat::to_krilla_image` is a breaking change for callers
that construct backend image objects. Applications rendering HTML can register
the encoded bytes with `AssetBundle::add_image(name, bytes)` and use the same
name in the HTML. For custom rendering, use `ImageRender::detect_format` and
pass the original bytes to the selected PDF library's image decoder. The
`ImageFormat` variants and `ImageRender::decode_dimensions` remain available.
