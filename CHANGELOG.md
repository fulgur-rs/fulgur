# Changelog

All notable changes to this project will be documented in this file.

## [0.50.0] - 2027-01-02

<!-- release-notes:auto:begin -->
<!-- Release notes generated using configuration in .github/release.yml at main -->

### Bug Fixes
* fix(ruby): ship precompiled gems for Ruby 4.0 and 4.1 by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1193


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.49.0...v0.50.0
<!-- release-notes:auto:end -->

## [0.49.0] - 2026-12-31

<!-- release-notes:auto:begin -->
<!-- Release notes generated using configuration in .github/release.yml at main -->



**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.48.0...v0.49.0
<!-- release-notes:auto:end -->

## [0.48.0] - 2026-12-31

<!-- release-notes:auto:begin -->
<!-- Release notes generated using configuration in .github/release.yml at main -->

### Bug Fixes
* ci(release): build Linux GNU binaries on Ubuntu 22.04 and check compatibility by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1182
### Other Changes
* chore: release v0.47.0 by @fulgur-release-bot[bot] in https://github.com/fulgur-rs/fulgur/pull/1175


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.47.0...v0.48.0
<!-- release-notes:auto:end -->

## [0.47.0] - 2026-12-30

<!-- release-notes:auto:begin -->
<!-- Release notes generated using configuration in .github/release.yml at main -->

### Security
* Limit accessible names copied from aria-labelledby targets by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1178
### Features
* feat(pdf): migrate native output to Yuba and stream finalized Raikiri pages by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1083
* feat(pdf): Strengthen PDF structure checks, template streaming and deferred navigation [2/5] by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1147
* feat(pdf): Preserve PDF semantics and render CSS and SVG gradients with Yuba [3/5] by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1148
* feat(pdf): Stream reader and stdin input through Raikiri and preserve table summaries [4/5] by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1149
* feat(pdf): Bound PDF resources and validate profile, attachment and verifier inputs [5/5] by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1150
### Other Changes
* Keep Japanese text selection aligned with font metrics and refresh PDF fixtures by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1151
* Reuse accessible label IDs across completed Raikiri layouts by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1153
* Update Yuba to remove ttf-parser from the Raikiri backend by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1154
* Use Yuba 0.1.0 from crates.io for PDF output by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1157
* Embed one system font subset for the body and page margin boxes by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1170
* Avoid decoding repeated images in the Blitz PDF backend by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1173
* Compress image samples at Flate level 2 by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1174
* Deliver the first PDF page after fragmented HTML comments by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1159
* Reuse Raikiri image handles across PDF pages by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1160
* Test that streamed margins use the complete named string by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1162


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.46.0...v0.47.0
<!-- release-notes:auto:end -->

## [0.46.0] - 2026-12-30

<!-- release-notes:auto:begin -->
<!-- Release notes generated using configuration in .github/release.yml at main -->

### Features
* feat: support per-render template fuel with MiniJinja 3.1 by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1080
### Bug Fixes
* fix(raikiri): draw vertical text runs down the page by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1075
* fix(raikiri): evaluate print media queries against the selected paper size by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1077
* fix(raikiri): preserve physical sheet dimensions for print media queries by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1078
* fix(raikiri): clip page content and paint resolved collapsed cell borders by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1079
* fix(raikiri): paint whole borders on repeated table headers and footers by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1102
* fix(cli): report stdin read errors without panicking by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1143
* fix(blitz): resolve bundled image dimensions before layout by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1142
* fix(cli): keep parser diagnostics out of Windows PDF pipes by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1144
* fix(raikiri): keep repeating gradients accurate at distant stops by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1145
### Documentation
* docs: repair the public Rust API references for core and Blitz by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1146
### Other Changes
* chore: release v0.45.0 by @fulgur-release-bot[bot] in https://github.com/fulgur-rs/fulgur/pull/1053
* perf(blitz): reuse the last Krilla font across shaped runs by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1072
* feat(raikiri): stream MiniJinja output into layout with --stream --data by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1071
* Update Raikiri to 0.0.22 and Shodo to 0.0.63 by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1163
* Pin the development toolchain to Rust 1.101.0 by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1166
* Update Raikiri to 0.0.23 and Shodo to 0.0.69 for alternating page sizes by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1169


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.45.0...v0.46.0
<!-- release-notes:auto:end -->

## [0.45.0] - 2026-12-21

<!-- release-notes:auto:begin -->
<!-- Release notes generated using configuration in .github/release.yml at main -->

### Bug Fixes
* fix(gcpm): bound margin-box layout work and cache retention by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1066
### Other Changes
* chore: release v0.44.0 by @fulgur-release-bot[bot] in https://github.com/fulgur-rs/fulgur/pull/1048
* perf(raikiri): project table lines directly with per-chunk fallback by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1052
* ci: verify Raikiri CLI distributions outside the regular PR matrix by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1054
* build(release): enable Raikiri in the shared npm and GitHub CLI binaries by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1055
* build(release): strip symbols from distributed CLI binaries by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1056
* perf(fonts): reuse the backends’ WOFF2 decoder for bundled fonts by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1057
* feat(cli): stream HTML files through the Raikiri backend by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1059
* perf(raikiri): draw compatible script runs as one PDF text object by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1062
* perf(raikiri): use 0.0.17 for table pagination and streaming by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1067
* perf(raikiri): reuse validated text assignments when painting pages by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1070


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.44.0...v0.45.0
<!-- release-notes:auto:end -->

## [0.44.0] - 2026-12-20

<!-- release-notes:auto:begin -->
<!-- Release notes generated using configuration in .github/release.yml at main -->

### Other Changes
* chore: release v0.43.0 by @fulgur-release-bot[bot] in https://github.com/fulgur-rs/fulgur/pull/1046
* build(deps): share skrifa 0.48 across both backends and fulgur-dev by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1047
* build(deps): align Fulgur with Raikiri 0.0.15 and Skrifa 0.50 by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1049
* build(deps): update Raikiri to 0.0.16 for Shodo 0.0.54 by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1051


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.43.0...v0.44.0
<!-- release-notes:auto:end -->

## [0.43.0] - 2026-12-19

<!-- release-notes:auto:begin -->
<!-- Release notes generated using configuration in .github/release.yml at main -->

### Other Changes
* fix(pyfulgur): require Python 3.11 and test source builds on 3.11 and 3.15 by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1043
* fix(ruby): bump ext magnus to 0.9 so the gem builds on Ruby 4.0 by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1028
* fix(release): look up the shared version tag for git-only bindings by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1044


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.42.0...v0.43.0
<!-- release-notes:auto:end -->

## [0.42.0] - 2026-12-19

<!-- release-notes:auto:begin -->
<!-- Release notes generated using configuration in .github/release.yml at main -->

### Bug Fixes
* fix(release): install fontconfig headers before publishing by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/943
### Other Changes
* ストリーミングPDF出力で大きな表のページを逐次描画する by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/992
* Reuse uniform table pages in streaming PDF output by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/993
* Shape fixed table cells by column in streaming PDF output by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1014
* perf(raikiri): preserve script boundaries in fixed-table page reuse by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1017
* perf(raikiri): reuse fixed table ranges with wrapped cells by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1019
* perf(raikiri): overlap page shaping with painting and reuse repeating row heights by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1021
* perf(raikiri): paginate nonperiodic fixed rows from shaped cell lines by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1022
* perf(raikiri): derive variable row heights from shaped lines and overlap batches by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1025
* perf(raikiri): paginate eligible fixed tables before scanning for exceptions by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1027
* feat(raikiri): reuse fonts across renders and share PDF instances with SVG by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1029
* Add opt-in Raikiri selection to the Rust API and CLI (FULGUR-19) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1033
* Paint page-margin text decorations in Raikiri (FULGUR-30) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1034
* Honor landscape on CSS paper sizes before pagination (FULGUR-31) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1035
* Keep wide CSS paper sizes in landscape in Blitz (FULGUR-31) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1036
* Render graphics without system or bundled fonts in Raikiri (FULGUR-34) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1037
* Honor CSS gradient transition hints in Raikiri PDFs (FULGUR-32) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1038
* feat(raikiri): honor PDF serialization settings (FULGUR-33) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1039
* ci: require team approval for changelog changes and retire the release approval workflow by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/1040


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.41.0...v0.42.0
<!-- release-notes:auto:end -->

## [0.41.0] - 2026-11-01

<!-- release-notes:auto:begin -->
<!-- Release notes generated using configuration in .github/release.yml at main -->

### Security
* harden(config): reject non-finite/negative/collapsing page size and margin by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/687
* harden(asset): cap unbounded CSS/image asset registration by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/688
* harden(examples): scope wasm-demo HTTP server to examples/, not repo root by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/696
* harden(asset): cap unbounded raw font-byte registration by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/697
* fix(asset): stop echoing caller-supplied image keys in rejection messages by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/785
### Features
* feat(pagination): repeat table headers by @vsevolod in https://github.com/fulgur-rs/fulgur/pull/710
* feat(raikiri): add the unpublished Raikiri DocumentLayout backend and dev CLI selection by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/809
* feat(raikiri): draw Raikiri pages into PDF with Krilla by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/810
* feat(raikiri): apply Config page settings and load stylesheets next to the input by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/813
* feat(raikiri): draw rounded corners, gradients, overflow clips, and border styles by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/814
* feat(dev): connect backend config, assets, and PDF metadata by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/818
* feat(raikiri): add PDF links and bookmark outlines by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/819
* feat(raikiri): paint pages in event order with group opacity by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/821
* feat(raikiri): render PDF text decorations with per-line paint order by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/825
* feat(raikiri): preserve group opacity for generated text and ellipses by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/827
* feat(raikiri): render elliptical corners in PDF output by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/826
* feat: render inline SVG in Raikiri PDF output by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/831
* feat(raikiri): paint prepared PNG list markers in PDF by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/840
* feat(raikiri): use shared paragraph column balancing by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/845
* feat(raikiri): integrate constrained multicol wrappers into PDF by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/846
* feat(raikiri): paint multicol column rules by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/847
* feat(raikiri): render full-width multicol spanners across pages by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/848
* feat(raikiri): paint page-margin boxes from Raikiri's layout by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/850
* feat(raikiri): accept HTML strings with an optional base directory by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/853
* feat(raikiri): draw running elements in page-margin boxes by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/851
* feat(raikiri): bookmark-state and counter/string bookmark labels by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/857
* feat(raikiri): paint text shadows by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/859
* feat(raikiri): tagged PDF and PDF/UA output by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/856
* feat(fulgur-raikiri): stream pages into the PDF as they are laid out by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/860
* feat(raikiri): paint box-shadow in the Raikiri backend by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/865
* feat(raikiri): paint inline element opacity groups by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/866
* feat(raikiri): paint transformed boxes and text through paint-order transforms by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/868
* feat(raikiri): paint border-image by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/867
* feat(raikiri): draw ::before and ::after content: url() images by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/872
* feat(raikiri): paint the root/body background as the canvas background by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/870
* feat(wpt): measure the Raikiri backend in fulgur-wpt by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/896
* feat(raikiri): accept TTC/OTC collections as bundled fonts by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/911
* feat(raikiri): place canvas images in the root box and move the page by the root transform by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/912
* feat(raikiri): draw SVG pictures as vector scenes by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/914
* feat(vrt): compare the Raikiri backend with the Blitz goldens by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/923
* feat(vrt): generate Chromium goldens and compare both engines against them by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/924
* feat(raikiri): depend on the crates.io raikiri crates and publish fulgur-raikiri by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/942
### Bug Fixes
* fix(gradient): harden stop resolution against non-finite geometry by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/684
* fix: bump workspace MSRV to 1.89.0 to match dependency floor by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/701
* fix(pagination): drop phantom header pages from trailing forced breaks by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/728
* fix(pagination): address review findings on repeating table headers by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/721
* fix(pagination): split nested inline-root paragraphs at line boundaries by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/741
* fix(ci): stop rust-cache from corrupting the wpt checkout via target/wpt by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/761
* fix(gcpm): specificity-aware, document-order-consistent GCPM selector cascade by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/768
* fix(convert): convert colors to sRGB before reading components by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/772
* fix(config): support the full CSS page-size keyword set by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/773
* fix(security): pin release-plz manual recovery to default branch by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/803
* fix: preserve padded multicol geometry in Raikiri PDFs by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/843
* fix(raikiri): connect fixed-height multicol wrappers by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/844
* fix(raikiri): paint percentage padding from the layout's content box by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/854
* fix(raikiri): honor @page size: auto and orientation-only sizes by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/855
* fix(blitz): require a document language for PDF/UA output by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/861
* fix(raikiri): place link annotations and bookmarks where content is painted by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/885
* fix(svg): stop usvg from reading local files for SVG image hrefs by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/887
* fix(raikiri): paint split inline boxes, rotate pages and blank display:none roots by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/891
* fix(inspect): bound decompression via lopdf 0.45 limits by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/892
* fix(fulgur-raikiri): return a paint error instead of panicking in the Krilla surface drop by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/918
* fix(fulgur-raikiri): tile gradient background layers by their size, position and repeat by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/932
* fix(fulgur-raikiri): default unstyled text and margin boxes to sans-serif like blitz by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/933
* fix(gcpm)!: resolve margin-box counters in the page context by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/934
* fix(examples): make the pinned fontconfig independent of the working directory and host fonts by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/936
### Documentation
* docs(examples): write the header-footer footer without mixing element() by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/871
* docs(css-support): add a Blitz vs Raikiri feature parity table by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/937
* docs(css-support): mark Raikiri pagination as supported now that border widths snap by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/941
### Other Changes
* Crop inset PDF ellipses and intersect diagonal corners by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/829
* Use resolved Raikiri overflow clips across page cuts by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/832
* Paint standalone Raikiri list markers in PDFs by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/833
* Connect HTML table defaults to Raikiri PDFs by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/834
* Connect corrected paged table cell coordinates to PDF by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/836
* Connect Raikiri table header repetition to PDF painting by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/837
* Paint ordinary PNG and JPEG images in Raikiri PDFs by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/838
* Paint Raikiri before/after inline backgrounds and borders by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/841
* Render multicolumn placements with producer clipping events by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/842
* Raikiri backend: serve bundled images and draw url() backgrounds by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/858
* fulgur-raikiri: tag generated content in content-list order and keep legacy content images with their transforms by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/894
* fulgur-raikiri: tag generated content by its alternative text by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/895
* Bound the VRT job and its apt step with timeouts by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/926
* Snap border widths to whole CSS pixels in the Raikiri backend by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/940

## New Contributors
* @vsevolod made their first contribution in https://github.com/fulgur-rs/fulgur/pull/710

**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.40.0...v0.41.0
<!-- release-notes:auto:end -->

## [0.40.0] - 2026-07-28

<!-- release-notes:auto:begin -->
<!-- Release notes generated using configuration in .github/release.yml at main -->

### Bug Fixes
* fix(render): skip inline-box subtrees in clip/opacity descendant walks by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/677
* fix(render): narrow the scope-walk inline-box skip to paragraph-owned boxes by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/679


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.39.0...v0.40.0
<!-- release-notes:auto:end -->

## [0.39.0] - 2026-07-26

<!-- release-notes:auto:begin -->
<!-- Release notes generated using configuration in .github/release.yml at main -->

### Security
* harden(link): clip body-collected link annotations to content area by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/661
* fix(inspect): bound content, nesting and output in the PDF inspect path by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/663
* harden(gcpm): re-escape text nodes when serializing running elements by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/666


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.38.0...v0.39.0
<!-- release-notes:auto:end -->

## [0.38.0] - 2026-07-22

<!-- release-notes:auto:begin -->
<!-- Release notes generated using configuration in .github/release.yml at main -->

### Security
* fix(security): sanitize element tag prefix in CounterPass-generated CSS by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/657


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.37.0...v0.38.0
<!-- release-notes:auto:end -->

## [0.37.0] - 2026-07-20

<!-- release-notes:auto:begin -->
<!-- Release notes generated using configuration in .github/release.yml at main -->

### Security
* harden(tagged): drop invisible heading /T and figure /Alt from tag tree by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/652
### Bug Fixes
* fix(gradient): fold per-tile fallback into Tiling Pattern for linear/radial/conic by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/654


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.36.0...v0.37.0
<!-- release-notes:auto:end -->

## [0.36.0] - 2026-07-19

<!-- release-notes:auto:begin -->
<!-- Release notes generated using configuration in .github/release.yml at main -->

### Bug Fixes
* fix(convert): guard font_size divisions against font-size:0 NaN (#639) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/641


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.35.0...v0.36.0
<!-- release-notes:auto:end -->

## [0.35.0] - 2026-07-10

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Security
* harden(tagged): guard nested marked-content sequences in tagged PDF path by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/619


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.34.0...v0.35.0

## [0.34.0] - 2026-07-08

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Bug Fixes
* fix(convert): fold intrinsic device px→pt in resolve_image_dimensions (fulgur-t82j) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/607


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.33.0...v0.34.0

## [0.33.0] - 2026-07-07

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Bug Fixes
* perf(convert): read cb_padding_box borders from final_layout directly by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/602
* fix(inspect): cap Parent-chain traversal to break cyclic loops by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/604


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.32.0...v0.33.0

## [0.32.0] - 2026-07-07

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Security
* harden: gate PyPI/RubyGems publish on a semver release tag by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/600
### Bug Fixes
* fix(column_css): linear-time adjacent-sibling matching in cascade walk by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/601


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.31.0...v0.32.0

## [0.31.0] - 2026-07-06

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Security
* harden(fixed/absolute): reduce subtree fragment budget to aggregate cap only by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/595


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.30.0...v0.31.0

## [0.30.0] - 2026-07-06

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Security
* harden(tagged): avoid panic on CSS list-item link runs by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/592
* harden: bound attacker-controllable layout-metadata multipliers (multicol/gradient/page-name/fixed/absolute) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/594


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.29.0...v0.30.0

## [0.29.0] - 2026-07-05

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Security
* harden(gcpm): bound StringSetPass running-map memory and cache content(text) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/584


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.28.0...v0.29.0

## [0.28.0] - 2026-07-05

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Bug Fixes
* harden(gcpm): bound string-set snapshot + store memory (DoS) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/582
### Documentation
* docs(changelog): backfill 0.27.0 security note (GHSA-395p-pj7r-jm42) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/581


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.27.0...v0.28.0

## [0.27.0] - 2026-07-04

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Security
* Fixes an availability (denial-of-service) vulnerability: unbounded CSS `counters()` expansion in generated content could exhaust CPU/memory when rendering untrusted HTML/CSS that uses CSS counters / `bookmark-label` (GCPM). Advisory: [GHSA-395p-pj7r-jm42](https://github.com/fulgur-rs/fulgur/security/advisories/GHSA-395p-pj7r-jm42) (High, CVSS 7.5, CWE-400). Affected: `>= 0.15.0, < 0.27.0`; fixed in 0.27.0.

**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.26.0...v0.27.0

## [0.26.0] - 2026-07-04

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Bug Fixes
* fix(fulgur): collapse tall non-painting replaced elements to close blank-page DoS by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/575
### Documentation
* docs: add security vulnerability disclosure policy by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/576


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.25.0...v0.26.0

## [0.25.0] - 2026-07-04

<!-- Release notes generated using configuration in .github/release.yml at main -->



**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.24.0...v0.25.0

## [0.24.0] - 2026-07-04

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Features
* feat(engine): expose public Engine::layout() + LayoutOutput (fulgur-2map.10) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/566
### Documentation
* docs(readme): document Engine::layout() API and link design doc (fulgur-2map.11) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/568


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.23.0...v0.24.0

## [0.23.0] - 2026-07-04

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Features
* feat(cli): accept custom WxH dimensions in --size by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/552
### Bug Fixes
* fix(pagination): revert MAX_PAGES to 10k and collapse pathological childless tall blocks by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/553
* fix(cli): make --size authoritative over CSS @page orientation by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/556
* fix(gcpm): inject static pseudo content per selector to remove render DoS by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/557

## New Contributors
* @fulgur-release-bot[bot] made their first contribution in https://github.com/fulgur-rs/fulgur/pull/545
* @claude[bot] made their first contribution in https://github.com/fulgur-rs/fulgur/pull/554

**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.22.0...v0.23.0

## [0.22.0] - 2026-07-03

<!-- Release notes generated using configuration in .github/release.yml at v0.22.0 -->

### Bug Fixes
* fix(gcpm): bound target-text first-letter allocation to matched prefix by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/544
### Documentation
* docs(release): document single-gate approval model and flag missing v* tag ruleset by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/546
### Other Changes
* chore: release v0.21.0 by @github-actions[bot] in https://github.com/fulgur-rs/fulgur/pull/537


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.21.0...v0.22.0

## [0.21.0] - 2026-07-02

<!-- Release notes generated using configuration in .github/release.yml at v0.21.0 -->

### Bug Fixes
* fix(column_css): make module pub, keep parser internals pub(crate) (P3a) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/532
* fix: remove invalid no_increment_regex from release-plz.toml by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/534
* fix(release-plz): set publish=false on fulgur-vrt/fulgur-wpt to match Cargo.toml by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/539
### Other Changes
* release-plz: add base workspace config (fulgur-7b3l) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/528
* P2a: Remove type Pt=f32 alias (incl. Rect) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/530
* Fix 4/3 over-translation for absolute-length CSS transform translate/matrix/origin by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/531
* release-plz: force minor-only bumps via custom_minor_increment_regex by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/533


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.20.0...v0.21.0

## [0.20.0] - 2026-06-28

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Features
* feat(units): add Px/Pt newtype coordinate units (P0 of layout() epic) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/508
* feat(engine): add render_batch; optional rayon parallel feature by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/512


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.19.0...v0.20.0

## [0.19.0] - 2026-06-26

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Features
* feat(table): render <caption> via pre-layout DOM restructure pass by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/487
### Bug Fixes
* fix(pagination): extend page count for absolute elements with in-flow content (fulgur-xa9q) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/498
* fix(pagination): cap unbounded page slicing from tall CSS height (DoS guard) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/501


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.18.0...v0.19.0

## [0.18.0] - 2026-06-14

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Bug Fixes
* fix(multicol): clear Taffy subtree cache before column re-layout by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/460
* fix(pagination): nested-abs page generation + end-side margin (fulgur-puml) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/471
* fix(deps): bump pyo3 to 0.29 and smallbitvec to 2.6.1 for security advisories by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/480

## New Contributors
* @cristi-boboc made their first contribution in https://github.com/fulgur-rs/fulgur/pull/474

**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.17.0...v0.18.0

## [0.17.0] - 2026-06-02

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Features
* feat(gcpm): cascade-safe capture of pseudo content for target-text by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/425
### Bug Fixes
* fix(gcpm): render all items of multi-item element pseudo content by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/431
* fix(pagination): slice tall in-flow body-direct children across pages by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/422
* fix(gcpm): out-specify surviving author rules in CounterPass injection by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/434
* fix(pdf): assign per-cluster text_range so PDF text selection works by @Fxlr8 in https://github.com/fulgur-rs/fulgur/pull/442
### Documentation
* docs+config(beads): modernize for bd 1.0.3 (bd dolt push, sync.remote) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/449

## New Contributors
* @Fxlr8 made their first contribution in https://github.com/fulgur-rs/fulgur/pull/442

**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.16.0...v0.17.0

## [0.16.0] - 2026-05-13

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Features
* feat(cli): git-style plugin dispatch (PATH lookup, fulgur plugins) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/418
### Bug Fixes
* fix(wpt): preserve break-before top margin by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/408
* fix(multicol): keep generic inline-root blocks atomic by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/410
### Other Changes
* Fix fixedpos absolute bottom page stride by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/406


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.15.0...v0.16.0

## [0.15.0] - 2026-05-08

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Features
* feat(gcpm): support CSS counters() with spec-compliant scope tracking (fulgur-vsv) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/393
* feat(gcpm): GCPM target-counter() / target-counters() / target-text() 対応 by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/395
* feat(gcpm): wire implicit-href for margin-box target-* by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/396
* feat(gcpm): support literal target URLs by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/399
* feat(gcpm): support target-text fragments by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/397
### Bug Fixes
* fix(fixpos): align fixed bottom rounding with Taffy by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/400
* fix(render): correct Y-origin for continuation pages in @page :left/:right by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/398
### Other Changes
* Resolve target-* content() attributes via arbitrary attr(name) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/402


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.14.0...v0.15.0

## [0.14.0] - 2026-05-06

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Features
* feat(gcpm): support content: leader() in margin boxes by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/383
* feat(bookmark-label): resolve counter() and string() (fulgur-70c) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/388
### Bug Fixes
* fix(asset): resolve content: url() images when CSS is loaded via NetProvider by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/385
### Documentation
* docs(plans): add implementation and design plans by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/387


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.13.0...v0.14.0

## [0.13.0] - 2026-05-05

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Features
* feat(tagging): add semantic layer for Tagged PDF (fulgur-izp.3) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/349
* feat(multicol): split single inline-root paragraph across columns by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/351
* feat(gcpm): support longhand margin in @page rules by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/352
* feat: add --tagged and --pdf-ua flags for Tagged PDF / PDF/UA output by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/362
* feat(tagging): build hierarchical StructTree from semantics.parent (fulgur-izp.5) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/366
* feat(tagging): propagate img alt text to Figure /Alt entry in Tagged PDF (fulgur-izp.6) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/368
* feat(tagged): implement L/LI/Lbl/LBody structure tags for list elements (fulgur-izp.7) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/369
* feat(tagging): implement table structure tags (Table/THead/TBody/TFoot/TR/TH/TD) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/372
* feat(tagged): wire link annotations into PDF structure tree (fulgur-izp.9) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/377
* feat(tagged): wire link_run_node_id in clip/opacity/list/multicol dispatch paths by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/378
* feat(engine): extract HTML <title> for PDF metadata in all render modes (fulgur-sa54) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/381
* feat(tagged): auto-extract HTML <title> for PDF/UA-1 document title (fulgur-izp.10) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/380
* feat(background): box-shadow blur via gradient 9-slice (PDF/A-1 compatible) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/379
### Bug Fixes
* fix(pagination): walk layout_children + emit parent fragments on recursion-cross-page by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/354
* fix(pagination): paginate absolute body overflow across multiple pages by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/363
* fix(pagination): align grid/flex parallel sibling recursion entry to row y by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/365
* fix(pagination): grid/flex row cross-page co-split via RowState (fulgur-ysms) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/370
### Documentation
* docs(pyfulgur): mirror docstrings into __init__.pyi for mkdocstrings by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/348
* docs: add Tagged PDF / PDF/UA-1 documentation and example by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/382
### Other Changes
* fix pagination for absolute body overflow by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/361


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.12.0...v0.13.0

## [0.12.0] - 2026-05-03

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Features
* feat(gradient): CSS Images 3 §3.5.3 interpolation hint (linear/radial) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/256
* feat(pagination_layout): resolve @page size / margin before driving spike (fulgur-s67g Phase 2.6) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/279
* feat(pagination_layout): mid-element split for oversized blocks (fulgur-g9e3.1 Phase 3.1) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/283
* feat(pagination_layout): forced-break-below recursion + break-* in fragment_block_subtree (fulgur-a36m Phase 3.1.5b) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/285
* feat(pagination_layout): in-place mid-element split + multicol skip + would_split pre-flight (fulgur-7hf5 Phase 3.1.5c) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/286
* feat(pageable): partition helper core + slice_for_page for plain types (fulgur-r6we Phase 3.2.a) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/287
* feat(pageable): slice_for_page for wrappers and special-split impls (fulgur-3vwx Phase 3.2.b) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/288
* feat(render): partition_pageable_by_geometry replaces paginate() in render_to_pdf_with_gcpm (fulgur-4ltp Phase 3.2.c) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/291
* feat(render_v2): Phase 4 PR 5 — Table / ListItem + body offset propagation (fulgur-9t3z.2) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/304
* feat(render_v2): Phase 4 PR 4 — Block migration (fulgur-9t3z.1) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/303
* feat(render_v2): Phase 4 PR 2 — Image / SVG / Bookmark draw migration (fulgur-w9bs) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/301
* feat(render): Phase 4 PR 1 — Drawables skeleton + render_v2 + shadow harness (fulgur-s9qd) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/300
* feat(render_v2): Phase 4 PR 3-6 — Pageable migration stack (paragraph → block → table/list-item → transform/multicol → GCPM margin box → overflow clip) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/302
* feat(render_v2): per-page repetition for position:fixed by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/319
* feat(render_v2): overflow:hidden|clip support for tables by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/320
* feat(engine): flip render_html default to v2 path (Phase 4 PR 7) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/321
* feat(render): inline-box draw migration to Drawables (Phase 4 PR 8g) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/329
* feat: replace Pageable pagination with Taffy-driven fragmenter (epic fulgur-z2mg) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/290
* feat(page-css): implement CSS `page` property for named-page forced breaks by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/336
* feat(pyfulgur): add PEP 561 type stubs and Google-style docstrings by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/346
### Bug Fixes
* fix(pageable): hoist non-pseudo position:absolute children out of flow by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/260
* fix(layout): relayout position:fixed against the viewport by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/262
* fix(pagination_layout): zero-height body-direct child honours break-before/after (fulgur-p3uf Phase 3.1.5a) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/284
* fix(pagination_layout): grid/flex parallel siblings share page-local y in fragment_block_subtree (fulgur-kv0r) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/292
* fix(pagination_layout): admit multicol with column-span:all to recursion gate (fulgur-916y) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/293
* fix(render): wire no-GCPM render_html through partition (fulgur-frmj) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/294
* fix(fragmenter): walk body.layout_children for anonymous-block siblings (fulgur-bq6i:wasm-demo) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/318
* fix(render_v2): per-slice block height for split fragments (fulgur-bq6i:break-inside) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/316
* fix(fragmenter): walk layout_children for anonymous-block descendants (fulgur-bq6i) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/315
* fix(render_v2): cross-node_id opacity grouping (fulgur-gdb9) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/314
* fix(parity): document f32 chain non-associativity (fulgur-g7a1) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/312
* fix(viewport): resolve vh/vw against @page-resolved content area by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/338
* fix(pagination): viewport-CB resolution for body-direct abs/fixed (fulgur-a8m5) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/339
* fix(pagination): emit per-page fragments for fixed-root descendants (fulgur-4m16) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/341
* fix(layout): shrink-to-fit position:fixed auto-width with end-side inset (fulgur-6wap) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/342
* fix(background): align corner gradient angles by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/345
### Documentation
* docs: Phase 4 Pageable inventory (fulgur-9t3z prerequisite) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/298
* docs: Phase 4 architecture design (fulgur-9t3z) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/299
* docs(plans): Phase 4 PR 8g design — inline-box draw migration to Drawables by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/328
### Other Changes
* Phase 4 PR 6 follow-up — html / body background pre-pass by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/307
* Phase 4 PR 6 follow-up — overflow clip scope tracking via BlockEntry.clip_descendants by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/310
* Phase 4 PR 6 follow-up — drop InlineBox recurse to prevent double-paint by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/308
* Phase 4 PR 6 — Transform + MulticolRule migration by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/305
* Phase 4 PR 6 follow-up — port GCPM @page margin box rendering to render_v2 by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/309
* Fix review pagination footer overlap by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/344


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.11.0...v0.12.0

## [0.11.0] - 2026-04-27

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Bug Fixes
* fix(release-prepare): refresh fulgur-ruby Gemfile.lock on version bump by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/254


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.10.0...v0.11.0

## [0.10.0] - 2026-04-27

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Features
* feat(gradient): radial-gradient() support (Phase 2 child of fulgur-yax4) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/238
* feat(gradient): integrate background-size/position/repeat with gradient rendering by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/239
* feat(gradient): support length-typed stop position in linear/radial gradients by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/241
* feat(gradient): allow CSS out-of-range stop positions (fulgur-n3zk) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/243
* feat(gradient): support repeating-linear-gradient and repeating-radial-gradient by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/244
* feat(gradient): conic-gradient via path wedge decomposition by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/249


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.9.0...v0.10.0

## [0.9.0] - 2026-04-26

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Features
* feat(gradient): CSS linear-gradient Phase 1 by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/235
### Bug Fixes
* fix(vrt): respect CSS @page margin in runner by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/219
* fix(fulgur-zsn8): force-enable image png feature for build determinism by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/236


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.8.0...v0.9.0

## [0.8.0] - 2026-04-25

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Bug Fixes
* fix(release-ruby): bump rb-sys-dock tag to 0.9.127 (host version drift) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/220


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.7.0...v0.8.0

## [0.7.0] - 2026-04-25

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Bug Fixes
* fix(bindings): handle fulgur::Error::Other in pyfulgur and fulgur-ruby by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/217
### Other Changes
* ci(cache): consolidate dev shared-keys + scope save-if to main by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/216


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.6.0...v0.7.0

## [0.6.0] - 2026-04-25

<!-- Release notes generated using configuration in .github/release.yml at main -->

### Features
* feat(fulgur-wasm): wasm-bindgen wrapper crate + browser demo (scope 3 B-1) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/208
* feat(fulgur-wasm): add Engine builder mirror with add_font (B-2) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/209
* feat(fulgur-wasm): CSS / image bridge (B-3a) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/210
* feat(fulgur-wasm): pass page size / metadata from JS via Engine.configure (B-3c) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/211
* feat(wasm-demo): preview rendered PDF in-page via pdf.js by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/212
### Bug Fixes
* fix(convert): correct y-coordinate for display:inline-block (fulgur-z2ho) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/190
* fix(pageable): honour break-before:page in inline-root blocks (WPT content-004/005/006) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/194
* fix(fulgur): paint position:absolute pseudo-elements at their CSS-resolved position by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/192
* fix(fulgur-lje5): wire CSS page-break-after/before to BreakAfter/BreakBefore by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/188
* fix(pageable): keep grid cell backgrounds/borders across page breaks (fulgur-86fo) by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/205
### Documentation
* docs: coordinate system and unit conversion rules by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/191
* docs: record tagged PDF Krilla API design by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/143
* docs(release): document ZeroVer policy + skip_bindings + release-notes labels by @mitsuru in https://github.com/fulgur-rs/fulgur/pull/214


**Full Changelog**: https://github.com/fulgur-rs/fulgur/compare/v0.5.14...v0.6.0

## [0.5.14] - 2026-04-23

### Bug Fixes

- replace postinstall with checked-in bin shim

## [0.5.13] - 2026-04-23

### Bug Fixes

- apply CTM stack to image/text positions in inspect
- collapse nested if-let to fix clippy::collapsible_match
- use match guards to fix clippy::collapsible_match on Rust 1.95
- correct Td/TD text-space transform and add BT reset
- address AI review feedback (10 items)

### CI

- add Dependabot config for cargo, actions, npm, pip, bundler
- use uv ecosystem for website
- drop semver-*-days for github-actions ecosystem
- set default contents:read permissions on workflows

### Documentation

- add npx installation as primary option for CLI
- fix Japanese 'local install' wording to 'global install'
- add README for @fulgur-rs/cli meta and platform packages
- add inspect implementation plan

### Features

- add inspect module — extract text, images, metadata from PDF
- add inspect subcommand

### Miscellaneous

- bump rand in the cargo group across 1 directory
- bump the cargo-minor-patch group with 3 updates
- bump cssparser from 0.35.0 to 0.36.0
- bump actions/setup-node in the actions-minor-patch group
- bump actions/cache from 4 to 5
- bump chromiumoxide from 0.7.0 to 0.8.0
- bump dirs from 5.0.1 to 6.0.0
- bump skrifa from 0.37.0 to 0.40.0
- bump DavidAnson/markdownlint-cli2-action
- bump magnus from 0.7.1 to 0.8.2
- bump actions/create-github-app-token from 2 to 3
- bump actions/setup-python from 5 to 6
- bump actions/checkout from 4 to 6
- bump toml from 0.8.23 to 1.1.2+spec-1.1.0
- add lopdf and serde dependencies for inspect

### Refactor

- fix code quality issues in inspect module
- simplify and fix graphics state restore

### Styling

- cargo fmt for inspect module
- cargo fmt

### Testing

- add coverage for pure logic functions
- add inspect subcommand integration tests
- improve inspect coverage — helpers, images, error paths

### Release

- v0.5.13

## [0.5.12] - 2026-04-22

### Bug Fixes

- clear NODE_AUTH_TOKEN to enable npm OIDC trusted publishing
- upgrade npm and avoid _authToken injection for OIDC trusted publishing
- use Node.js 24 (npm 11+) for npm OIDC trusted publishing

### Miscellaneous

- remove redundant PDF regeneration from release-prepare
- regenerate example PDFs

### Release

- v0.5.12

## [0.5.11] - 2026-04-22

### Bug Fixes

- isolate coverage cache key to prevent artifact contamination
- add non-coverage ubuntu-latest row to populate ubuntu-latest-fulgur cache

### Miscellaneous

- speed up CI with mold linker, nextest, shared cache, and concurrency
- use lld-link on Windows to speed up linking
- add cargo cache and mold linker to release-prepare and update-examples
- add cargo cache and fast linker to release.yml
- add cargo cache and lld-link to Python/Ruby release workflows

### Release

- v0.5.11

## [0.5.10] - 2026-04-22

### Release

- v0.5.10

## [0.5.9] - 2026-04-22

### Bug Fixes

- read fulgur.args in update-examples CI workflow
- disable glob expansion when splitting fulgur.args lines
- add registry-url to setup-node for npm trusted publishing

### Miscellaneous

- regenerate example PDFs

### Release

- v0.5.9

## [0.5.8] - 2026-04-22

### Bug Fixes

- remove version number from default PDF producer metadata
- update CLI help text for --producer default value
- remove registry-url from setup-node to unblock npm OIDC auth

### Miscellaneous

- regenerate example PDFs

### Testing

- assert default producer contains no version number

### Release

- v0.5.8

## [0.5.7] - 2026-04-22

### Bug Fixes

- improve install.js error handling and Windows compat
- make npm publish idempotent (skip already-published versions)
- add Windows JS shim for bin/fulgur and meta package files field
- filter release artifact download to fulgur-* only
- cross-compile darwin-x64 on macos-latest instead of deprecated macos-13

### CI

- add darwin-x64 build and npm publish to release.yml
- use npm Trusted Publishing (OIDC) instead of automation token

### Documentation

- add npm distribution implementation plan

### Features

- add landing page content (index.en.md + index.ja.md)
- hero and header styling
- add npm package scaffolding for @fulgur-rs/cli

### Miscellaneous

- disable MD041 for frontmatter+HTML landing pages

### Release

- v0.5.7

## [0.5.6] - 2026-04-21

### Bug Fixes

- byte-wise scan in content_stream helper (fulgur-0ls)
- honor @page inside inline <style> blocks (fulgur-mq5)
- extract_vertical_align returns pt, not CSS px (fulgur-o8t)
- convert parley px → pt in extract_paragraph
- address CodeRabbit review on multicol PR
- address CodeRabbit review on column-span: all (fulgur-0vd)
- address CodeRabbit review on PR #127 (fulgur-qkg Phase A)
- honour container padding/border and preserve child insets
- address coderabbit review on PR #129
- double < 3px falls back to solid in rect fast path
- double < 3px falls back to solid in per-edge path
- accept rgb/rgba/hsl functional-notation colors
- thread container padding into column rule geometry
- address CodeRabbit review on PR #133
- address 2nd-round CodeRabbit review on PR #133
- update remote URL on rerun, harden SHA read, document placeholder (2foo.2)
- canonicalize test path, capture pdftocairo stderr (2foo.3)
- tighten judge signature, expose comment accessor (2foo.6)
- FuzzyTolerance::strict for absent meta, doc clarifications (2foo.5)
- error on rel=match without href, document plan drift (2foo)
- address coderabbit review feedback
- add push_error, tighten TestResult visibility (2foo.7)
- address coderabbit review on PR #135
- address code review on Phase 3 seed + nightly
- address coderabbit review on PR #136
- gate CI panic on FULGUR_WPT_REQUIRED not GITHUB_ACTIONS
- render inline-box (inline-block/flex/grid/table)
- address coderabbit review on PR #137

### CI

- install poppler-utils on Linux for fulgur-wpt pdftocairo tests
- add wpt-css-page job + integration test vs expectations (2foo.9)
- add nightly workflow with artifact + regression issue (2foo.9)
- use steps.run.outcome for nightly regression detection
- matrix over [css-page, css-multicol], reporting-only (2foo.11)
- matrix + regression detection via regressions.json (2foo.11)
- revert WPT fetch in coverage job to keep PR fast

### Documentation

- CSS multi-column layout design plan (fulgur-qkg)
- revise multicol design to Taffy custom-layout-hook direction
- add examples/multicol sample for Taffy-hook renderer
- note column-span: all segmentation in multicol_layout (fulgur-0vd)
- add multicol-span-all example + implementation plan (fulgur-0vd)
- add CSS paged media reftest runner design
- detail fuzzy meta spec variants (CodeRabbit feedback)
- add border double hairline fallback plan (fulgur-xca)
- note Double fallback contract in apply_border_style
- fix test count in Task 2 Step 4 (3 → 4)
- implementation plan for column-rule + column-fill
- add WPT runner phase 1 core plan (2foo)
- escape nested code fence in WPT runner plan
- document expectations seed and promotion workflow (2foo.8)
- add WPT runner phase 1 finish plan + escape nested fences
- document reporting-only CI model (2foo.11)
- add WPT Phase 3 + matrix CI plan
- MkDocs Material setup implementation plan (fulgur-35m)
- design + impl plan for rel=mismatch support
- note rel=mismatch support in README
- note probe test limitations + Task 5 as real acceptance
- fix stale line refs + document split-fragment propagate contract
- address coderabbit review on PR #138
- soften break-inside avoid wording — fallback on oversized block

### Features

- extract_gcpm_from_inline_styles helper (fulgur-mq5)
- expose multicol props via blitz_adapter (fulgur-hcg)
- Taffy custom layout hook scaffold for multicol (fulgur-jvx)
- compute_multicol_layout body + ancestor propagation (fulgur-ltu)
- wire multicol layout hook into render pipeline (fulgur-ltu)
- add Segment type + partition for multicol (fulgur-0vd)
- column-span: all segment layout in multicol hook (fulgur-0vd)
- custom CSS sniffer for column-rule / column-fill
- harvest column styles from DOM into side-table
- record per-ColumnGroup geometry from the Taffy hook
- MulticolRulePageable draws rules + survives split
- render column rules and honour column-fill: auto
- add crate scaffolding (2foo.1)
- add WPT shallow-clone fetch script with SHA pin (2foo.2)
- add fuzzy meta parser with full WPT variant coverage (2foo.4)
- classify reftests from HTML (rel=match, fuzzy meta) (2foo.4)
- add multi-page render with pdftocairo (2foo.3)
- add expectations file parser and judge() (2foo.6)
- end-to-end reftest harness with multi-page diff (2foo.5)
- add run_one example for manual reftest invocation
- add wptreport.json emitter (2foo.7)
- seed css-page expectations with initial harness run (2foo.8)
- extract shared phase runner (2foo.11 infra)
- seed css-multicol expectations (Phase 3, 2foo.11)
- scaffold MkDocs Material site for fulgur.dev (fulgur-35m)
- classify rel=mismatch as Mismatch variant
- flip verdict for rel=mismatch reftests
- parse break-inside in column_css
- wire break-inside through convert.rs
- fall back to split when avoid block exceeds page

### Miscellaneous

- regenerate example PDFs
- regenerate example PDFs after px→pt text layout fixes
- regenerate example PDFs
- regenerate example PDFs
- bump scraper 0.20 -> 0.26
- pin to real WPT SHA 97ea26e2 (2foo.8 prep)
- wire website into mise tasks + lint ignores (fulgur-35m)
- clippy + fmt polish + page-size comments
- regenerate example PDFs
- regenerate example PDFs

### Performance

- stroke uniform borders as a single rect (fulgur-0ls)
- consolidate dashed/dotted uniform borders into rect stroke (fulgur-0ls)
- consolidate double borders into 2 concentric rect strokes (fulgur-0ls)

### Refactor

- add build_rect_path and stroke_rect helpers (fulgur-0ls)
- DRY inset/opacity helpers and trim stale comments (fulgur-0ls)
- simplify multicol_layout (code review feedback)
- extract layout_column_group helper (fulgur-0vd)
- wpt_css_page uses shared runner, reporting-only (2foo.11)
- drop dead Option from convert_inline_box_node

### Testing

- add content-stream operator count helper for fulgur-0ls
- add failing regression test for rect-based borders (fulgur-0ls)
- tighten rect-border regression thresholds with measured numbers (fulgur-0ls)
- use tempdir + plain paths in count_ops for Windows portability (fulgur-0ls)
- panic on qpdf exec failure, not just on NotFound (fulgur-0ls)
- failing regression for @page in inline <style> (fulgur-mq5)
- expand multicol_layout coverage (fulgur-ltu follow-up)
- integration test for page-spanning SpanAll (fulgur-0vd)
- update goldens for multicol Taffy hook + text px→pt fixes
- failing test for double < 3px fast path fallback
- failing test for double < 3px per-edge fallback
- pixel-sampling probe for column-rule + column-fill
- verify fulgur-vrt diff reachable as dev-dep (2foo.5)
- add Phase 3 css-multicol integration test (2foo.11)
- promote rel=mismatch tests from SKIP in css-page expectations
- lock in break-inside: avoid in multicol
- break-inside roundtrip via extract_column_style_table

### Examples

- add break-inside example (avoid promoting callout to next page)

### Release

- v0.5.6

### Revert

- keep dashed/dotted on per-edge path for CSS conformance (fulgur-0ls)

## [0.5.5] - 2026-04-19

### Release

- v0.5.5

## [0.5.4] - 2026-04-18

### Bug Fixes

- drop remote-* config to use default GITHUB_TOKEN
- store signatures on dedicated cla-signatures branch

### Documentation

- add Contributor License Agreement and contributing guide
- set Lutom LLC. as the CLA contracting party
- address review feedback from coderabbit and Devin
- add draft Corporate Contributor License Agreement (CCLA)
- apply opportunistic hardening to CLA v1.0
- fix jurisdiction to Osaka District Court
- address CodeRabbit review — bilingual completeness and operational contacts
- align ICLA moral rights wording with CCLA
- require CCLA for employed contributors in ICLA 3(c)
- elaborate CCLA signing procedure and Schedule A rules
- refine design principles — drop fd 1 line, add 3 from memory
- note possible re-sign on v2.0 CLA/CCLA revision

### Miscellaneous

- update repository URLs to fulgur-rs/fulgur
- merge main into docs/add-cla — resolve README badge conflict
- migrate crates.io publish to Trusted Publisher
- use App token for tag push (workflows permission)

### Release

- v0.5.3
- v0.5.4

## [0.5.2] - 2026-04-18

### CI

- upload coverage to Codecov alongside octocov
- use OIDC auth instead of tokenless upload
- enable Codecov Test Analytics via nextest JUnit output

### Deps

- upgrade pyo3 0.22 → 0.28
- bump minimum maturin to 1.9.4 for pyo3 0.28

### Release

- v0.5.2

## [0.5.1] - 2026-04-18

### CI

- publish GitHub Release with App token
- gate publish jobs with environment approvals
- add --clobber to gh release upload for re-run idempotency

### Documentation

- clarify fd 1 policy per crate, document stdout noise in pyfulgur
- clarify blitz noise fires on recoverable parse errors

### Release

- v0.5.1

## [0.5.0] - 2026-04-18

### Bug Fixes

- use license table syntax for PyPI compatibility
- address AI review feedback on placeholder packages
- address coderabbit review feedback
- convert viewport input from pt to CSS px (fulgur-9ul)
- convert Taffy layout output from CSS px to pt (fulgur-9ul)
- convert border/padding layout values from CSS px to pt (fulgur-9ul)
- convert get_body_child_dimension to pt (fulgur-9ul)
- close remaining pt/px boundary gaps from AI review
- address Task 1 review feedback
- address AI review feedback (coderabbit + devin + gemini)
- address CodeRabbit re-review
- use RbSys::ExtensionTask for cross-compile
- make cross-compile work in cross-gem-action mount
- single-platform cross_platform + gemspec injection
- use fulgur::asset::AssetBundle full path
- address CodeRabbit/Devin review feedback on PR #103
- defer Windows precompile, fix source gem smoke
- strip rb_sys dep from native gem spec

### CI

- sync pyfulgur and fulgur-ruby versions
- add release-python.yml for PyPI OIDC publish
- fix critical boolean input and harden install steps
- add release-ruby.yml for RubyGems OIDC publish
- restore Ruby 3.1 and 3.4 smoke-test coverage
- switch to RubyGems Trusted Publishers (no role-to-assume)
- address CodeRabbit review on release workflows
- fix missed fromJSON(inputs.dry_run) on publish job
- smoke-test sdist and source gem before publish
- address CodeRabbit review (round 3) — supply chain + musl + ref scoping
- smoke-test sdist/source-gem on minimum supported versions
- migrate to oxidize-rb/actions/cross-gem@v1
- restore ruby/setup-ruby for cross-gem action

### Documentation

- add not-available note above planned API examples
- update README for MVP release and CHANGELOG
- add pyfulgur binding MVP implementation plan
- add viewport pt/px fix plan (fulgur-9ul)
- add entry for pt/px unit fix (fulgur-9ul)
- fix broken placeholder link in pt/px entry
- add README + CHANGELOG
- clarify write_to_path description (no binmode concept)
- flag placeholder and dry_run limitation inline
- add RELEASE_SETUP.md for Trusted Publisher config
- link release setup guide
- record PyPI/RubyGems publish CI implementation plan

### Features

- wire PyO3 extension crate into workspace
- add PageSize class with A4/LETTER/A3 + custom/landscape
- add Margin class with uniform/symmetric/uniform_mm
- add AssetBundle with css/font/image registration
- add RenderError and map_fulgur_error helper
- add EngineBuilder with chainable config methods
- add Engine.render_html with GIL release
- add Engine.render_html_to_file
- add Engine(**kwargs) Pythonic constructor
- add __version__ and integration tests
- scaffold gem + crate skeleton
- add error mapping (Fulgur::{Error,RenderError,AssetError} + Errno::ENOENT)
- add PageSize wrapper (A4/LETTER/A3 + custom + landscape)
- add Margin wrapper (positional + kwargs + factory)
- add AssetBundle wrapper + long/short aliases
- add Engine + EngineBuilder (kwargs + chain)
- add Pdf result object (to_s/bytesize/to_base64/to_data_uri) + render_html
- add Pdf#write_to_path + #write_to_io (64KB chunked, binmode)
- release GVL during render_html
- add render_html_to_file + integration specs
- enable abi3-py39 for single wheel across Python 3.9+

### Miscellaneous

- add placeholder packages for PyPI (pyfulgur) and RubyGems (fulgur)
- fix fmt + silence pyo3 0.22 macro lints
- regenerate example PDFs
- loosen required_ruby_version to 3.1.0

### Refactor

- add layout_in_pt helper (no behavior change) (fulgur-9ul)
- remove dead viewport fields from PassContext (fulgur-9ul)
- simplify code after review

### Testing

- scaffold unit semantics integration tests (fulgur-9ul)
- add oracle tests for layout unit semantics (RED) (fulgur-9ul)
- regenerate goldens after pt/px unit fix (fulgur-9ul)
- update transform integration test + regenerate example PDFs (fulgur-9ul)
- sync __version__ assertion to pyproject.toml dynamically

### Build

- switch to maturin, add smoke test

### Release

- v0.5.0

## [0.4.5] - 2026-04-16

### Bug Fixes

- keep sharp corners sharp and round color components
- clip shadow to exclude border-box so transparent elements render correctly
- forward pagination through HeadingMarkerWrapperPageable
- suppress collector during margin-box draws
- descend into HeadingMarkerWrapperPageable in walkers
- harden WOFF2 decoding and assert font embedding
- reject oversized WOFF2 header before invoking decoder
- gate font file size before reading into memory
- escape form feed in escape_css_url; cover \r and \f in tests
- guard element_text recursion depth and resolve per-page margins in GCPM destination pre-pass
- insert space at block/br boundaries in element_text
- add MAX_DOM_DEPTH guard to resolve_enclosing_anchor
- capture id on TablePageable for anchor destinations
- skip outline entry when resolved label is empty
- resolve rebase conflicts with main's link feature
- emit orphan marker for flattened / zero-size elements
- escape comment pattern in mise.toml for TOML compatibility
- address coderabbit review feedback on PR #94
- address code review feedback on transform tracking
- reject degenerate quads after transform in push_rect
- collapse nested if into match guard (clippy::collapsible_match)
- inject inside marker for non-inline-root <li> elements
- address code review feedback on inside marker implementation
- handle injection failures and empty paragraph edge case
- use per-character text_range in shape_marker_with_skrifa
- apply content_inset to empty <li> and support list-style-image

### Documentation

- add box-shadow v0.4.5 implementation plan
- add CSS property support reference with box-shadow
- clarify that inset shadows are excluded upstream, not filtered
- note blur rect expansion requirement for future blur impl
- replace branch reference with PR number
- document --bookmarks CLI flag in README
- add PDF bookmarks implementation plan (fulgur-6e6)
- document WOFF2 font support
- add WOFF2 font support implementation plan
- add fulgur-2ai link-media rewrite implementation plan
- add link-media example for <link media=print>
- rework link-media example to reflect current screen-media behaviour
- note <link media> handling and GCPM double-count limit (fulgur-2ai)
- satisfy markdownlint (blanks around lists/fences, code lang)
- note Engine builder API, pdftocairo helper, and fulgur --lib split
- implementation plan for fulgur-d5k
- clarify pseudo-element handling in GCPM parser
- add implementation plan for fulgur-yqi
- add bookmark CSS property example

### Features

- add BoxShadow type and BlockStyle.box_shadows field
- extract box-shadow from stylo computed values
- render outer box-shadow behind background layer
- add HeadingMarkerPageable and HeadingCollector
- derive PartialEq on HeadingEntry
- add HeadingMarkerWrapperPageable
- wrap h1-h6 with HeadingMarkerWrapperPageable
- add Config.bookmarks flag and builder method
- add outline tree builder
- wire HeadingCollector into render paths and emit outline
- add --bookmarks CLI flag
- add detect_font_format helper with magic byte detection
- add add_font_bytes API with format auto-detection
- decode WOFF2 fonts to TTF at ingestion
- collect <link rel=stylesheet media=X> candidates from DOM
- add escape_css_url helper for @import URL safety
- rewrite <link media=X> to <style>@import url() X;</style>
- wire LinkMediaRewrite into parse_html_with_local_resources
- add LinkTarget/LinkSpan types and link field on text items
- attach LinkSpan to glyph runs inside <a href>
- collect block id→(page,y) registry for destinations
- capture id on paragraph-level headings for destinations
- LinkCollector collects per-page link rects during draw
- emit URI actions and XYZ destinations as PDF link annotations
- add BookmarkLevel / BookmarkMapping types
- parse bookmark-level (integer | none)
- parse bookmark-label (content-list)
- add FULGUR_UA_CSS for h1-h6 default bookmarks
- add BookmarkPass for DOM → outline resolution
- plumb bookmark_by_node through ConvertContext
- wrap CSS-driven bookmark elements in convert_node
- wire FULGUR_UA_CSS and BookmarkPass into engine
- add Affine2D::transform_point
- add Quad type and Affine2D::transform_rect
- add transform stack to LinkCollector, use Quad instead of Rect
- add transform stack to DestinationRegistry, store x+y coords
- wire transform push/pop in TransformWrapperPageable

### Miscellaneous

- regenerate example PDFs
- regenerate example PDFs
- regenerate example PDFs
- regenerate example PDFs
- regenerate example PDFs

### Performance

- LinkCollector take_page API avoids O(P×L) filter

### Refactor

- hardcode box-shadow inset=false since inset shadows are filtered above
- reuse gcpm::string_set::extract_text_content
- drop unused img fixture and document soft-pin semantics
- skip tests when pdftocairo missing; pin blitz version in doc
- address coderabbit — drop duplicate fs imports, dead write, format CSS
- rename Heading* types to Bookmark* (fulgur-yqi)
- remove h1-h6 hardcode path, rely on UA stylesheet

### Styling

- apply cargo fmt
- fix formatting

### Testing

- add box-shadow fixture, golden, and example
- fix box-shadow fixture to use block-level boxes
- update box-shadow golden after EvenOdd clip fix
- use tempfile::TempDir for CLI tests
- add WOFF2 integration test via PDF render
- pin CSS-relative url() resolution against stylesheet directory
- add failing test for <link media=print> exclusion
- cover comma-separated media attribute in collector
- pin fulgur-owa GCPM duplication with #[ignore] and doc note
- cover nested @import under a print-only <link>
- pin rewrite-path liveness with media=screen
- multi-line anchor emits /QuadPoints and page-crossing emits per-page annotation
- verify GCPM render path and anchor-wrapping image behavior
- cover combined / level-only / label-only / absent rule cases
- cover BookmarkPass cascade, suppression, and label resolution
- verify h1 auto-bookmarks via UA stylesheet (e2e)
- cover suppression, custom CSS, mixed outline, counter graceful skip, label fallback

### Build

- support per-example fulgur.args for CLI flags
- bump thin-vec in the cargo group across 1 directory

### Deps

- add woff2-patched crate and error variants for WOFF support

### Release

- v0.4.5

## [0.4.4] - 2026-04-12

### Bug Fixes

- use bash shebang in mise update-examples task
- regenerate example PDFs in release-prepare workflow
- wrap left/right margin box content in div for height measurement
- include height in render cache key for left/right margin boxes
- update docstring and add defensive first-except handling
- propagate pagination from child in maybe_prepend_string_set
- address coderabbit review on PR #56
- avoid eating style rule closing brace after string-set
- preserve string-set on zero-size elements and skip script/style
- propagate Taffy coordinates to orphan string-set markers
- address coderabbit review on PR #57
- address second-pass review on PR #57
- address code review — remove dead code, handle margin:0, reject negative size
- address AI review feedback on @page settings
- address second-round AI review feedback
- use config.page_size for `size: auto` keyword instead of hardcoded A4
- case-insensitive CSS units and reject trailing tokens
- path traversal defense, panic-safe fd handling, recursion limits
- broader .env gitignore + depth guard in collect_positioned_children
- serialize concurrent access via static BLITZ_LOCK mutex
- gate engine.rs DomPass calls via apply_single_pass
- revert BLITZ_LOCK, remove suppress_stdout fd 1 race
- retry StdoutIsolator::write_all on EINTR
- address coderabbit review on #62
- address AI review — counter edge cases and consistency
- remove duplicate PageSizeDecl/PageSettingsRule definitions in mod.rs
- address AI review on counter-reset PR
- route CounterPass/InjectCssPass through apply_single_pass
- flush stdout buffer in StdoutIsolator::Drop
- push parent GcpmContext after nested @import fetches
- address AI review feedback on PR #68
- sort read_dir output before passing --image args
- add lang attribute and title to VRT fixtures
- wire overflow clip through convert + TablePageable
- address AI review feedback on PR #70
- 0x0 block leaf with pseudo image no longer dropped
- defer zero-size check until after axis expansion
- address integration test review issues
- address AI review feedback
- broaden Point2 doc + cover non-zero draw position
- SVG px→pt conversion and decode_dimensions fallback
- update stale doc comment and reject invalid URLs early
- match background-image pattern for ComputedUrl::Invalid
- guard resolve_list_marker against zero line_height
- address AI review feedback
- use per-line font metrics for vertical-align
- split y_acc for correct multi-line baseline rebase
- add log::warn for SVG background-image parse and draw failures
- correct off-by-one in page count byte scan
- revert off-by-one change that introduced index out-of-bounds risk
- align comment with >= 2 assertion in page-spanning test
- honour explicit line-height in image-only list marker fallback
- correct @media double-wrapping in rewrite_marker_content_url
- handle statement at-rules and quoted URL parens in marker rewrite
- guard against empty selector from bare ::marker rewrite
- skip ListItemPageable for inside-positioned list markers
- shift existing x_offsets when injecting inside image marker
- inject pseudo images before inside marker to preserve CSS order
- exclude inside-positioned items from list-item fallback guard
- use is_none_or instead of map_or(true, ...) for clippy

### CI

- run fulgur-vrt visual regression tests in a dedicated job
- add manual workflow skeleton for chrome golden updates

### Documentation

- add implementation plan for GCPM string-set/string()
- clarify ElementPolicy semantics and add Default derive
- document Start/First equivalence, invalid policy asymmetry, and marker split limitation
- add implementation plan for GCPM element() 4-policy support
- align resolve_element_policy docstring with Start split
- mark blitz thread-safety action items A-D as completed
- fix markdownlint errors in plan file
- add examples/svg with shapes, chart, gradient, opacity
- link stylesheet in examples/svg/index.html
- direct callers to parse_html_with_local_resources, harden test
- unify <link rel=stylesheet> across all examples
- correct font-update checklist (no golden hashes exist)
- add crate README with workflow instructions
- record VRT infrastructure implementation plan
- add overflow-hidden example
- record overflow:hidden implementation plan
- add CSS transform example
- CSS transform implementation plan
- fix markdownlint violations in CSS transform plan
- correct matrix_test_util visibility comment
- add list-style-image example with PNG/SVG bullets
- record list-style-image implementation plan (fulgur-507)
- fix markdownlint command to use repo-standard glob
- add threat model for SaaS multi-tenant use case (en + ja)
- add implementation plan for content: url() Phase 3
- document inside marker limitation for non-inline-root <li>

### Features

- add height measurement for left/right margin boxes
- integrate left/right margin boxes into rendering pipeline
- add StringSet data types and StringRef content item for GCPM string-set support
- parse string-set property and string() function in GCPM parser
- add StringSetStore and StringSetPass for GCPM string-set extraction
- add StringSetPageable zero-size marker for string-set tracking
- insert StringSetPageable markers during DOM-to-Pageable conversion
- collect per-page string set states during pagination
- resolve string() references in counter content resolution
- wire string-set states into margin box rendering
- wire StringSetPass into render_html pipeline
- add ElementPolicy enum and restructure ContentItem::Element
- parse element() policy second argument
- rewrite RunningElementStore with instance-list storage
- record node_id when registering running element instances
- add RunningElementMarkerPageable zero-size marker
- emit RunningElementMarkerPageable at running element source positions
- add collect_running_element_states for per-page instance tracking
- add resolve_element_policy and wire into resolve_content_to_html
- wire per-page running element states through rendering pipeline
- add parse_css_length helper for CSS unit to pt conversion
- add PageSettingsRule, PageSizeDecl, and PageMarginDecl types
- parse @page size/margin declarations into PageSettingsRule
- add ConfigOverrides to track explicit CLI/API settings
- add resolve_page_settings with CLI-priority override logic
- apply resolved @page size/margin per page in GCPM pipeline
- CSS counter-reset / counter-increment / counter-set support
- add SvgPageable skeleton with unit tests
- implement SvgPageable::draw via krilla-svg
- wire inline <svg> elements through convert_svg
- FulgurNetProvider for <link> / @import GCPM parity
- pin font environment for byte-deterministic PDFs
- scaffold dev-only VRT crate
- manifest.toml parser with tolerance defaults
- pixel diff engine with diff image output
- render fulgur PDF to RGBA via pdftocairo
- scaffold chrome-golden screenshot adapter stub
- runner with fulgur golden compare and update modes
- add Overflow enum and BlockStyle overflow fields
- compute_overflow_clip_path helper
- apply overflow clipping in BlockPageable::draw
- read CSS overflow-x/y from stylo in convert
- add extract_pseudo_image_url helper
- emit block-display pseudo content: url() images
- add Affine2D value type for CSS transform
- add TransformWrapperPageable with atomic split
- compute_transform helper reading stylo transform/origin
- wire TransformWrapperPageable into convert_node
- add clamp_marker_size helper for list-style-image
- AssetKind::detect for raster/SVG classification
- list-style-image raster marker support
- list-style-image SVG marker support
- draw inline images in shaped lines
- vertical-align line box recalculation
- inject inline pseudo content: url() images
- support SVG rendering in draw_background_layer via BgImageContent
- detect SVG in background-image via AssetKind and build Svg layer
- support content: url() on normal elements (Phase 3)
- support list-style-image when list-style-type is none
- add rewrite_marker_content_url CSS transformer
- integrate marker content url rewrite into render pipeline
- inject inline image marker for inside list-style-image

### Miscellaneous

- regenerate example PDFs
- regenerate example PDFs
- regenerate example PDFs
- silence pre-existing clippy warnings under -D warnings
- regenerate example PDFs
- regenerate example PDFs
- regenerate example PDFs
- loosen log pin to 0.4
- regenerate example PDFs
- regenerate example PDFs
- fix rustfmt formatting in convert.rs and background_test.rs

### Refactor

- rename distribute_widths to distribute_sizes for axis-independence
- extract axis-independent slot layout in compute_edge_layout
- simplify margin box code with edge() method and unified helpers
- simplify after string-set review
- extract shared parse_policy_ident helper
- tighten RunningElementStore API per review
- conditionally compute running_states matching string_set_states pattern
- cleanup per simplify review
- replace PageMarginDecl with Margin, fix measure_cache key
- use std::mem::discriminant for counter ops dedupe
- extract wrap_replaced_in_block_style helper
- address AI review feedback on PR #66
- remove dead GenericImageView import from diff.rs
- extract make_image_pageable sizing helper
- single-walk pseudo image lookup, avoid O(n) insert
- simplify per code review
- extract_marker_lines returns line_height
- ListItemMarker enum (Text/None)
- replace glyph_runs with LineItem enum
- extract resolve_image_dimensions, clean up review items
- introduce BgImageContent enum for Raster/SVG background layers
- deduplicate background-layer attribute computation
- narrow compute_overflow_clip_path visibility to pub(crate)
- rename extract_pseudo_image_url to extract_content_image_url
- extract list-item body builder and clean up fallback path
- use PX_TO_PT constant and eliminate redundant style lookups

### Styling

- fix rustfmt and revert clippy-redundant guard
- fix rustfmt formatting
- fix rustfmt import ordering for CI
- fix rustfmt long-string wrapping in counter ops test
- add PartialEq, Debug, Copy derives per review

### Testing

- add integration tests for left/right margin boxes
- add regression test for asymmetric side margin boxes
- add integration tests for GCPM string-set/string() pipeline
- integration tests for element() policy across multiple pages
- add integration tests for @page size/margin declarations
- verify border and padding wrapping for <svg>
- strengthen border/padding assertion via plain-SVG baseline
- verify multiple SVGs render on same page
- verify SVG is atomic (no page split)
- verify opacity and visibility propagation
- gate committed PDF match check to Linux
- add initial fixture set and fulgur goldens
- add overflow-hidden VRT fixtures
- end-to-end integration tests for CSS transform
- split keeps image marker on first list fragment only
- tighten list-style-image SVG assertion
- add unit test for SVG background layer resolve_size
- add integration test for SVG background-image rendering
- add page-spanning overflow:hidden integration test
- add edge case tests for content: url() normal element
- add integration tests for marker content url with image asset
- add integration tests for list-style-position: inside
- add integration test for inside position + list-style-image
- add mixed-mode regression tests for list-style-position

### Deps

- bump krilla to 0.7, add krilla-svg and usvg

### Example

- add block pseudo content: url() example
- add inline pseudo and vertical-align cases

### Release

- v0.4.4

## [0.4.3] - 2026-04-04

### Bug Fixes

- rename format filter to numformat, add built-in filter list to help
- correct zero-padding for negative numbers in numformat filter

### Documentation

- add template filter reference to render --help

### Features

- add Python-style format filter to MiniJinja templates

### Release

- v0.4.3

## [0.4.2] - 2026-04-04

### Bug Fixes

- avoid double opacity and add opacity to ListItemPageable
- correct visibility semantics and add TablePageable opacity support
- propagate visibility to synthetic children in styled wrappers
- resolve Stylo absolute URLs for background-image asset lookup
- correct JPEG SOF offset and add border-radius clip to background images
- guard against infinite loop on malformed JPEG segment length
- suppress clippy result_unit_err warning on to_krilla_image
- early return on non-positive clip box in draw_background_layer
- compute inner border-radii for background-image clip
- correct modulo operand order in background repeat tiling
- address code review issues in schema extraction
- suppress large_enum_variant clippy warning on Commands enum
- address AI review feedback on schema extraction
- recurse into GetAttr base expr when path resolution fails
- address coderabbit review round 3
- independent if-branch scoping and List/Map expression collection
- process remaining stmts with each if-branch scope independently

### Documentation

- add MiniJinja and template schema hint to --data help

### Features

- add opacity and visible fields to ParagraphPageable
- add opacity and visible fields to ImagePageable
- add opacity and visible fields to BlockPageable
- extract opacity and visibility from CSS computed styles
- add background image data structures to pageable module
- extract CSS background-image properties from Stylo computed styles
- add background.rs with image layer rendering (size, position, repeat, clip)
- enable minijinja unstable_machinery for AST access
- add AST-based schema extraction from MiniJinja templates
- add sample JSON data matching for precise type inference
- add fulgur template schema CLI command
- support stdin for --data in template schema command

### Miscellaneous

- regenerate example PDFs

### Refactor

- extract draw_with_opacity helper and merge extract functions

### Styling

- fix formatting in convert.rs
- fix formatting in pageable.rs draw_background calls
- apply cargo fmt to compute_inner_radii

### Testing

- add integration tests for opacity and visibility
- verify PDF Transparency Group presence in opacity tests
- add regression tests for visibility propagation to synthetic children
- add transparency group assertion to list item visibility test

### Release

- v0.4.2

## [0.4.1] - 2026-04-02

### Bug Fixes

- remove invalid diff datastore from octocov config
- pin third-party Actions to commit SHAs
- fail on missing lcov artifact, run octocov on main push for baseline
- remove duplicate test execution in coverage path
- remove cross-repo push, use artifact-only for central mode
- address review feedback on update-examples workflow
- pass --image flags when regenerating example PDFs
- skip non-visual elements in RunningElementPass walk
- fallback to cwd when input has no parent dir, add http:// test
- use case-insensitive token matching for rel="stylesheet"
- address code review feedback
- correct template API usage in README example

### CI

- add workflow to auto-update example PDFs on PRs

### Documentation

- add octocov coverage badges to README
- add running element DomPass implementation plan
- add link-stylesheet example demonstrating <link> CSS loading
- add template engine example with invoice template
- add template engine design and implementation plan
- add generated PDF for template example
- update README with template engine and improved positioning
- add 3-value margin shorthand to options table

### Features

- add octocov for PR coverage comments
- add detailed octocov reporting (code-to-test ratio, diff coverage)
- send coverage report to octocovs central repo for badge generation
- add RunningElementPass to DomPass pipeline
- integrate RunningElementPass into DomPass pipeline
- add base_path field to Engine for resolving relative stylesheet paths
- add LinkStylesheetPass to resolve local <link> stylesheets
- integrate LinkStylesheetPass into Engine pipeline
- auto-set base_path in CLI for resolving linked stylesheets
- add minijinja and serde_json dependencies for template engine
- add Template error variant
- add template.rs with MiniJinja render_template function
- add template/data support to Engine and EngineBuilder
- add --data flag for template mode in CLI

### Miscellaneous

- regenerate example PDFs
- regenerate example PDFs

### Refactor

- separate build and test steps in CI for clearer timing
- remove running element detection from convert.rs
- remove unnecessary Vec clone in walk_tree
- extract get_attr and inject_style_node helpers in blitz_adapter
- simplify template engine code

### Testing

- add template engine integration tests
- add error handling tests for template engine

### Release

- v0.4.1

## [0.4.0] - 2026-03-25

### Bug Fixes

- correct text overlap caused by double-counted baseline in draw_shaped_lines
- correct text overlap caused by double-counted baseline in draw_shaped_lines
- register injected CSS with Stylo via upsert_stylesheet_for_node
- rebase absolute baselines in ParagraphPageable::split second fragment
- add default split_boxed impl and table split_boxed regression test

### Features

- add DomPass trait and parse/resolve split to blitz_adapter
- implement InjectCssPass for DOM-based CSS injection
- add font data cache to ConvertContext for Arc sharing
- add split_boxed to Pageable trait for zero-copy page splitting

### Miscellaneous

- exclude CHANGELOG.md from markdownlint (auto-generated by git-cliff)

### Refactor

- replace text-matching CSS injection with DomPass pipeline
- deduplicate parse_and_layout by delegating to parse + resolve
- address code review feedback for font cache
- extract find_split_point to deduplicate split/split_boxed logic

### Release

- v0.4.0

## [0.3.1] - 2026-03-22

### Bug Fixes

- wire --language to EngineBuilder, validate margin tokens
- strict parsing in parse_datetime, reject invalid components
- address code review feedback on markdownlint setup
- address code review feedback
- preserve Taffy-computed height for styled container nodes
- address second round of code review feedback

### Documentation

- add CLI expansion implementation plan
- update README with image support and deterministic output

### Features

- add metadata fields to Config (description, keywords, creator, producer, creation_date)
- add metadata setters to EngineBuilder
- add --margin, metadata flags, and stdout output to CLI
- implement creation_date parsing for PDF metadata
- add image key normalization to AssetBundle
- detect <img> elements and create ImagePageable from AssetBundle
- add --image CLI flag and image rendering example

### Miscellaneous

- disable markdownlint for docs/plans/ in CodeRabbit
- add Claude Code settings with worktree sparse-checkout hook
- add markdownlint-cli2 with CI integration
- add Claude Code rule for markdownlint

### Refactor

- extract build_metadata helper, add new metadata fields to PDF output
- introduce ConvertContext to bundle conversion state
- extract get_attr helper, simplify image key normalization

### Testing

- add integration tests for <img> rendering

### Release

- v0.3.1

## [0.3.0] - 2026-03-22

### Bug Fixes

- use --unreleased instead of --latest for release notes generation
- correct crate name in README (fulgur_core → fulgur)
- use imported Engine instead of fully-qualified path in README
- address PR review — stray } in cleaned_css, case-insensitive at-rules
- reject compound/group selectors, add regression tests and PDF header checks
- skip running extraction for unsupported selectors to prevent stale display:none

### Documentation

- add cssparser rewrite implementation plan

### Features

- add ParsedSelector and RunningMapping types, replace running_names in GcpmContext

### Miscellaneous

- stop tracking .beads/issues.jsonl
- enable beads sync-branch config
- add cssparser as direct dependency for GCPM parser

### Refactor

- rewrite GCPM parser to use cssparser crate
- simplify QualifiedRuleParser prelude type and remove dead code
- switch convert.rs DOM matching from class names to ParsedSelector

### Styling

- apply cargo fmt

### Testing

- add edge case tests for cssparser-based GCPM parser
- add integration tests for ID and tag selector running elements

### Release

- v0.3.0

## [0.2.0] - 2026-03-21

### Bug Fixes

- adjust decoration line positions using cap_height and font_size ratio
- address PR review feedback
- offset inline root children by padding+border in styled blocks
- use cached width for background/border drawing, handle empty styled elements
- proportional radius scaling per CSS spec, darken example backgrounds
- separate layout_size from cached_size, guard non-uniform border widths
- BlockPageable::height() now respects layout_size
- recursive child split in BlockPageable and re-wrap after split
- address PR review — table borders, running elements, split edge cases
- preserve table width across splits, use width field instead of avail_width
- snap table split to row boundary instead of cell boundary
- use strict > 0.0 instead of is_sign_positive for child_avail guard
- correct groove/ridge normal direction per side
- correct groove/ridge normal direction for all four border sides

### Documentation

- add text-decoration example
- add text-align example

### Features

- add TextDecoration types and skrifa dependency
- extract text-decoration from Stylo computed values
- draw text-decoration lines with font metrics
- extract border-radius from Stylo into BlockStyle
- draw rounded rectangle backgrounds and borders
- add TablePageable with header repeat on page split
- detect table elements and build TablePageable with header/body groups
- border-style support (dashed, dotted, double, none)
- 3D border styles (groove, ridge, inset, outset)

### Miscellaneous

- regenerate example PDFs
- add mise task for regenerating example PDFs

### Refactor

- extract shared helpers and eliminate duplication
- extract draw_block_border helper, regenerate examples

### Styling

- add margins to border-radius example for better spacing

### Testing

- add text-decoration visual test fixture
- add border-radius integration tests and example
- add table header repeat tests and example

### Release

- v0.2.0

## [0.1.1] - 2026-03-21

### Bug Fixes

- use full text range for glyph text_range to avoid multi-byte boundary panic
- correct glyph positioning, Taffy layout coordinates, and table rendering
- suppress Blitz HTML parser noise and fix unused variable warning
- recursive page splitting for single-child overflow
- apply border/background styles to inline root nodes (th, td, p)
- drop macOS amd64 from CI matrix (macos-13 deprecated)
- resolve clippy warnings (collapsible_if, field_reassign_with_default)
- handle list items that are inline roots (marker was lost)
- update test files to use renamed fulgur crate
- handle non-ASCII CSS, skip comments/strings in parser, apply page_selector
- inject CSS into margin boxes, apply @page selector specificity
- center margin box positioning when left is undefined
- measure max-content width with inline-block, escape declarations
- deterministic margin box rendering order
- layout margin boxes at confirmed width, not content_width
- escape HTML attributes fully, update design doc
- extract git-cliff to /tmp to avoid committing tarball contents

### CI

- add release workflow with crates.io publish and binary distribution
- create draft GitHub Release in prepare, publish on merge
- validate semver input, retry fulgur-cli publish
- fix script injection, add tag guard, update docs
- use prebuilt git-cliff, handle re-runs, add release fallback
- pass all inputs via env vars to prevent script injection
- fix git-cliff download URL, validate version in release.yml

### Documentation

- add fulgur design document and implementation plan
- add README with usage, API, and architecture overview
- add list marker rendering design document
- add list marker design and implementation plan
- add margin box width distribution design
- update CLAUDE.md with gcpm module and gotchas

### Features

- scaffold cargo workspace with core types and pagination
- add PDF rendering, Engine API, and CLI render subcommand
- integrate Blitz for HTML parsing and layout, CLI accepts HTML input
- add ParagraphPageable with text rendering via Parley->Krilla bridge
- add background/border rendering, ImagePageable, and AssetBundle
- support bundled fonts via AssetBundle and CLI --font flag
- add ListItemPageable struct with wrap/split/draw
- add extract_marker_lines for list marker glyph extraction
- wire ListItemPageable into DOM conversion for li elements
- add margin box types, GcpmContext, and ContentItem
- implement page counter resolution
- implement CSS parser for @page margin boxes and running()
- add RunningElementStore and DOM serializer
- add running element detection and exclusion in convert.rs
- integrate 2-pass rendering pipeline with margin box support
- implement flex-based margin box width distribution
- integrate flex-based margin box layout into render pipeline
- flex-based margin box width distribution + declarations support

### Miscellaneous

- add CI, licenses, and CLAUDE.md for OSS setup
- initialize beads issue tracking
- add .gitignore with target, tmp, and worktrees
- prepare packages for crates.io publishing
- remove unused header_html/footer_html from Config

### Refactor

- extract draw_shaped_lines from ParagraphPageable

### Styling

- apply cargo fmt across codebase
- fix indentation after collapsible_if refactor
- apply cargo fmt formatting
- apply cargo fmt formatting

### Testing

- add integration tests for list marker rendering
- add integration tests for header/footer with GCPM
- add deterministic output test for GCPM margin boxes

### Release

- v0.1.1
