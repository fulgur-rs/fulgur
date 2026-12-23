use super::*;
use fulgur_core::AssetBundle;

fn font_path(woff2: bool) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(if woff2 {
        "../fulgur-blitz/tests/fixtures/fonts/NotoSans-Regular.woff2"
    } else {
        "../fulgur-ruby/spec/fixtures/noto_sans.ttf"
    })
}

#[test]
fn bundled_family_is_used_without_system_fonts() {
    for woff2 in [false, true] {
        let family = if woff2 { "Noto Sans" } else { "Noto Sans Mono" };
        let (_dir, path) = input(&format!(
            "<style>body {{font-family:'{family}'}}</style><p>Hello bundled font</p>"
        ));
        let mut bundle = AssetBundle::new();
        bundle.add_font_file(font_path(woff2)).unwrap();
        let options = RenderOptions {
            assets: Some(&bundle),
            system_fonts: false,
            ..Default::default()
        };
        let bytes = render_with_options(&path, &Config::default(), &options).unwrap();
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        assert!(
            pdf.extract_text(&[1])
                .unwrap()
                .contains("Hello bundled font")
        );
        let names: Vec<_> = pdf
            .objects
            .values()
            .filter_map(|obj| obj.as_dict().ok())
            .filter_map(|dict| dict.get(b"BaseFont").ok())
            .filter_map(|name| name.as_name().ok())
            .collect();
        assert!(!names.is_empty());
        assert!(
            names
                .iter()
                .all(|name| String::from_utf8_lossy(name).contains("NotoSans"))
        );
    }
}

#[test]
fn fontless_documents_can_paint_images_and_backgrounds() {
    let mut assets = AssetBundle::new();
    assets.add_image("dot.png", dot_png());
    let options = RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    };
    let config = Config::default();
    let (_dir, path) = input("<body style='background:red'><img src='dot.png'>");
    for result in [
        render_with_options(&path, &config, &options),
        render_streaming(&path, &config, &options),
    ] {
        let pdf = lopdf::Document::load_mem(&result.unwrap()).unwrap();
        let ops = operations_of(&pdf);
        assert!(count(&ops, "Do") > 0);
        assert!(fill_colors(&ops).contains(&[255, 0, 0]));
    }
    std::fs::write(
        &path,
        "<style>@page { @top-center { content:'Report' } }</style><div></div>",
    )
    .unwrap();
    assert!(matches!(
        render_streaming(&path, &config, &options),
        Err(Error::Asset(_))
    ));
}

#[test]
fn text_without_system_or_bundled_fonts_errors() {
    let (_dir, path) = input("<p>Hello</p>");
    let result = render_with_options(
        &path,
        &Config::default(),
        &RenderOptions {
            assets: None,
            system_fonts: false,
            ..Default::default()
        },
    );
    assert!(matches!(result, Err(Error::Asset(_))));
}

pub(super) fn dot_png() -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/list-style-image/bullet.png"),
    )
    .unwrap()
}

/// How many times an image is drawn while rendering `html` with `bundle`.
///
/// These documents draw no opacity groups, so every XObject drawn is an image.
fn drawn_images(html: &str, bundle: &AssetBundle) -> usize {
    let options = RenderOptions {
        assets: Some(bundle),
        system_fonts: true,
        ..Default::default()
    };
    let (pdf, operations) = operations_with(html, &options);
    let forms = pdf
        .objects
        .values()
        .filter_map(|object| object.as_stream().ok())
        .filter(|stream| {
            stream
                .dict
                .get(b"Subtype")
                .is_ok_and(|subtype| subtype.as_name().is_ok_and(|name| name == b"Form"))
        })
        .count();
    assert_eq!(forms, 0, "an opacity group would also be drawn with Do");
    count(&operations, "Do")
}

const PAGE: &str = "<style>@page{size:200px 200px;margin:0}body{margin:0}</style>";

#[test]
fn bundled_images_resolve_by_path_relative_to_the_input() {
    let mut bundle = AssetBundle::new();
    bundle.add_image("img/dot.png", dot_png());
    for html in [
        "<img src='img/dot.png'>",
        "<img src='./img/dot.png'>",
        "<div style='width:8px;height:8px;background-image:url(img/dot.png)'></div>",
        "<ul><li style='list-style-image:url(img/dot.png)'>item</li></ul>",
        "<style>p::before{content:url(img/dot.png)}</style><p>item</p>",
        "<style>p::after{content:'a' url(img/dot.png) 'b'}</style><p>item</p>",
    ] {
        assert!(
            drawn_images(&format!("{PAGE}{html}"), &bundle) > 0,
            "no image drawn for {html}"
        );
    }
    // A name the bundle lacks, with no file on disk, draws nothing.
    assert_eq!(
        drawn_images(&format!("{PAGE}<img src='missing.png'>"), &bundle),
        0
    );
}

#[test]
fn bundled_images_match_percent_encoded_and_absolute_urls() {
    let mut bundle = AssetBundle::new();
    bundle.add_image("a b.png", dot_png());
    bundle.add_image("https://images.test/dot.png", dot_png());
    for html in [
        "<div style='width:8px;height:8px;background-image:url(\"a%20b.png\")'></div>",
        "<img src='https://images.test/dot.png'>",
    ] {
        assert_eq!(drawn_images(&format!("{PAGE}{html}"), &bundle), 1, "{html}");
    }
}

#[test]
fn stylesheet_urls_resolve_against_the_stylesheet_like_a_browser() {
    let (dir, path) = input(&format!(
        "{PAGE}<link rel=stylesheet href='css/print.css'><div class=bg></div>"
    ));
    std::fs::create_dir(dir.path().join("css")).unwrap();
    std::fs::write(
        dir.path().join("css/print.css"),
        ".bg { width:8px; height:8px; background-image:url(img/dot.png) }",
    )
    .unwrap();
    let render_with = |name: &str| {
        let mut bundle = AssetBundle::new();
        bundle.add_image(name, dot_png());
        let options = RenderOptions {
            assets: Some(&bundle),
            system_fonts: true,
            ..Default::default()
        };
        let bytes = render_with_options(&path, &Config::default(), &options).unwrap();
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        let content = pdf.get_page_content(pdf.get_pages()[&1]);
        let operations = lopdf::content::Content::decode(&content)
            .unwrap()
            .operations;
        count(&operations, "Do")
    };
    // `url(img/dot.png)` in css/print.css names css/img/dot.png.
    assert_eq!(render_with("css/img/dot.png"), 1);
    assert_eq!(render_with("img/dot.png"), 0);
}

#[test]
fn images_outside_the_input_directory_are_not_read_even_with_a_bundle() {
    let outer = tempfile::tempdir().unwrap();
    std::fs::write(outer.path().join("secret.png"), dot_png()).unwrap();
    let dir = outer.path().join("doc");
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("input.html");
    #[cfg(unix)]
    std::os::unix::fs::symlink(outer.path().join("secret.png"), dir.join("link.png")).unwrap();
    std::fs::write(
        &path,
        format!(
            "{PAGE}<img src='../secret.png'>\
             <div style='width:8px;height:8px;background-image:url(../secret.png)'></div>\
             <img src='link.png'>"
        ),
    )
    .unwrap();
    let mut bundle = AssetBundle::new();
    bundle.add_image("other.png", dot_png());
    let options = RenderOptions {
        assets: Some(&bundle),
        system_fonts: true,
        ..Default::default()
    };
    let bytes = render_with_options(&path, &Config::default(), &options).unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let content = pdf.get_page_content(pdf.get_pages()[&1]);
    let operations = lopdf::content::Content::decode(&content)
        .unwrap()
        .operations;
    assert_eq!(count(&operations, "Do"), 0);
}

#[test]
fn bundled_images_take_precedence_over_local_files() {
    let (dir, path) = input(&format!("{PAGE}<img src='dot.png' style='width:8px'>"));
    // The file on disk is not an image; the bundle's copy is drawn.
    std::fs::write(dir.path().join("dot.png"), b"not a png").unwrap();
    let mut bundle = AssetBundle::new();
    bundle.add_image("dot.png", dot_png());
    let options = RenderOptions {
        assets: Some(&bundle),
        system_fonts: true,
        ..Default::default()
    };
    let bytes = render_with_options(&path, &Config::default(), &options).unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert!(pdf.objects.values().any(|object| {
        object.as_stream().is_ok_and(|stream| {
            stream
                .dict
                .get(b"Subtype")
                .is_ok_and(|subtype| subtype.as_name().is_ok_and(|name| name == b"Image"))
        })
    }));
}

#[test]
fn background_url_tiles_follow_repeat_size_and_position() {
    let mut bundle = AssetBundle::new();
    bundle.add_image("dot.png", dot_png());
    let tiles = |style: &str| {
        drawn_images(
            &format!(
                "{PAGE}<div style='width:32px;height:16px;background-image:url(dot.png);{style}'></div>"
            ),
            &bundle,
        )
    };
    assert_eq!(tiles(""), 8);
    assert_eq!(tiles("background-repeat:no-repeat"), 1);
    assert_eq!(tiles("background-repeat:repeat-x"), 4);
    assert_eq!(tiles("background-size:16px 16px"), 2);
    assert_eq!(
        tiles("background-size:cover;background-repeat:no-repeat"),
        1
    );
    // An offset origin tile adds a partial column and row on each side.
    assert_eq!(tiles("background-position:4px 4px"), 15);
}

#[test]
fn unusable_background_urls_draw_nothing() {
    let mut bundle = AssetBundle::new();
    bundle.add_image("dot.png", dot_png());
    bundle.add_image("broken.png", b"not an image".to_vec());
    let tiles = |style: &str| {
        drawn_images(
            &format!("{PAGE}<div style='width:32px;height:16px;{style}'></div>"),
            &bundle,
        )
    };
    assert_eq!(tiles("background-image:url(#frag)"), 0);
    assert_eq!(tiles("background-image:url(missing.png)"), 0);
    assert_eq!(tiles("background-image:url(broken.png)"), 0);
    assert_eq!(
        tiles("background-image:url(dot.png);background-size:0 0"),
        0
    );
    // More than 10,000 tiles on one axis leaves no tile origins at all.
    assert_eq!(
        tiles("background-image:url(dot.png);background-size:0.001px 0.001px"),
        0
    );
}

#[test]
fn background_url_clip_boxes_bound_the_tiles() {
    let mut bundle = AssetBundle::new();
    bundle.add_image("dot.png", dot_png());
    let tiles = |style: &str| {
        drawn_images(
            &format!(
                "{PAGE}<div style='width:16px;height:8px;padding:4px;border:4px solid red;\
                 background-image:url(dot.png);{style}'>x</div>"
            ),
            &bundle,
        )
    };
    // 8px tiles start at the padding box origin. The 24px x 16px padding box
    // holds 3 x 2; the border box adds a partial tile on each side (5 x 4).
    assert_eq!(tiles("background-clip:border-box"), 20);
    assert_eq!(tiles("background-clip:padding-box"), 6);
    // `text` clips inside the border box, so tiles cover all of it.
    assert_eq!(tiles("background-clip:text"), 20);
}

#[test]
fn margin_box_background_url_follows_origin_and_clip() {
    let mut bundle = AssetBundle::new();
    bundle.add_image("dot.png", dot_png());
    let tiles = |style: &str| {
        let html = format!(
            "<style>@page{{size:200px 200px;margin:40px;@top-center{{content:'Header';\
             padding:4px;background-image:url(dot.png);background-repeat:no-repeat;{style}}}}}</style>\
             <p>Body</p>"
        );
        drawn_images(&html, &bundle)
    };
    assert_eq!(tiles("background-origin:content-box"), 1);
    assert_eq!(tiles("background-clip:padding-box"), 1);
    // Margin boxes have no glyph clip, so a `text` clip draws nothing.
    assert_eq!(tiles("background-clip:text"), 0);
}

#[test]
fn background_url_reads_local_files_without_a_bundle() {
    let (dir, path) = input(&format!(
        "{PAGE}<div style='width:8px;height:8px;background-image:url(dot.png)'></div>"
    ));
    std::fs::write(dir.path().join("dot.png"), dot_png()).unwrap();
    let bytes = render(&path, &Config::default()).unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let content = pdf.get_page_content(pdf.get_pages()[&1]);
    let operations = lopdf::content::Content::decode(&content)
        .unwrap()
        .operations;
    assert_eq!(count(&operations, "Do"), 1);
}

#[test]
fn margin_box_background_url_is_drawn() {
    let mut bundle = AssetBundle::new();
    bundle.add_image("dot.png", dot_png());
    let html = "<style>@page{size:200px 200px;margin:40px;@top-center{content:'Header';\
                background-image:url(dot.png);background-repeat:no-repeat}}</style><p>Body</p>";
    assert_eq!(drawn_images(html, &bundle), 1);
}

#[test]
fn invalid_bundled_font_errors() {
    let (_dir, path) = input("<p>Hello</p>");
    let mut bundle = AssetBundle::new();
    bundle.fonts.push(std::sync::Arc::new(vec![0, 1, 2, 3]));
    let result = render_with_options(
        &path,
        &Config::default(),
        &RenderOptions {
            assets: Some(&bundle),
            system_fonts: true,
            ..Default::default()
        },
    );
    assert!(matches!(result, Err(Error::Asset(_))));
}

#[test]
fn bundle_css_preserves_registration_order() {
    let (_dir, path) = input("<p>Hello</p>");
    let mut bundle = AssetBundle::new();
    bundle.add_css("@page {size: 200pt 300pt; margin:0}");
    bundle.add_css("@page {size: 250pt 350pt; margin:0}");
    let bytes = render_with_options(
        &path,
        &Config::default(),
        &RenderOptions {
            assets: Some(&bundle),
            system_fonts: true,
            ..Default::default()
        },
    )
    .unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let rect = pdf
        .get_dictionary(pdf.get_pages()[&1])
        .unwrap()
        .get(b"MediaBox")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(rect[2].as_float().unwrap(), 250.0);
    assert_eq!(rect[3].as_float().unwrap(), 350.0);
}

#[test]
fn external_css_import_resolves_from_stylesheet_directory() {
    let (dir, path) = input("<link rel=stylesheet href='styles/main.css'><p>Hello</p>");
    std::fs::create_dir(dir.path().join("styles")).unwrap();
    std::fs::write(dir.path().join("styles/main.css"), "@import 'page.css';").unwrap();
    std::fs::write(
        dir.path().join("styles/page.css"),
        "@page {size: 250pt 350pt; margin:0}",
    )
    .unwrap();
    let document = completed(&path);
    let geometry = document.page(0).unwrap().geometry();
    assert!((geometry.page_box.width * 0.75 - 250.0).abs() < 0.01);
    assert!((geometry.page_box.height * 0.75 - 350.0).abs() < 0.01);
}

/// A TTC holding `fonts`, whose table offsets are made absolute in the file.
fn collection(fonts: &[&[u8]]) -> Vec<u8> {
    let header = 12 + 4 * fonts.len();
    let mut out = b"ttcf".to_vec();
    out.extend(0x0001_0000_u32.to_be_bytes());
    out.extend(u32::try_from(fonts.len()).unwrap().to_be_bytes());
    let mut offset = header;
    for font in fonts {
        out.extend(u32::try_from(offset).unwrap().to_be_bytes());
        offset += font.len();
    }
    let mut start = header;
    for font in fonts {
        let mut font = font.to_vec();
        let tables = u16::from_be_bytes(font[4..6].try_into().unwrap());
        for table in 0..usize::from(tables) {
            let at = 12 + table * 16 + 8;
            let value = u32::from_be_bytes(font[at..at + 4].try_into().unwrap());
            let shifted = value + u32::try_from(start).unwrap();
            font[at..at + 4].copy_from_slice(&shifted.to_be_bytes());
        }
        start += font.len();
        out.extend(font);
    }
    out
}

#[test]
fn bundled_font_collection_registers_every_face_by_its_family() {
    let mono = std::fs::read(font_path(false)).unwrap();
    // The bundle decodes WOFF2, so its first font is the TTF behind it.
    let mut sans_bundle = AssetBundle::new();
    sans_bundle.add_font_file(font_path(true)).unwrap();
    let sans = sans_bundle.fonts[0].as_slice();
    let file_bytes = collection(&[&mono, sans]);
    let file = skrifa::raw::FileRef::new(&file_bytes).unwrap();
    assert_eq!(file.fonts().filter_map(|face| face.ok()).count(), 2);

    let (_dir, path) = input(
        "<style>p {margin:0}</style>\
         <p style=\"font-family:'Noto Sans Mono'\">Hello mono face</p>\
         <p style=\"font-family:'Noto Sans'\">Hello sans face</p>",
    );
    let mut bundle = AssetBundle::new();
    bundle.fonts.push(std::sync::Arc::new(file_bytes));
    let options = RenderOptions {
        assets: Some(&bundle),
        system_fonts: false,
        ..Default::default()
    };
    let bytes = render_with_options(&path, &Config::default(), &options).unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let text = pdf.extract_text(&[1]).unwrap();
    assert!(text.contains("Hello mono face") && text.contains("Hello sans face"));
    let names: Vec<String> = pdf
        .objects
        .values()
        .filter_map(|obj| obj.as_dict().ok())
        .filter_map(|dict| dict.get(b"BaseFont").ok())
        .filter_map(|name| name.as_name().ok())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect();
    assert!(names.iter().any(|name| name.contains("NotoSansMono")));
    assert!(
        names
            .iter()
            .any(|name| name.contains("NotoSans") && !name.contains("NotoSansMono")),
        "the second face is drawn with its own font: {names:?}"
    );
}

/// `font` with the record count of its name table zeroed: it records no
/// family name any more.
fn without_family_names(font: &[u8]) -> Vec<u8> {
    let mut out = font.to_vec();
    let tables = usize::from(u16::from_be_bytes([out[4], out[5]]));
    let name = (0..tables)
        .map(|table| 12 + 16 * table)
        .find(|&record| &out[record..record + 4] == b"name")
        .map(|record| u32::from_be_bytes(out[record + 8..record + 12].try_into().unwrap()) as usize)
        .expect("a name table");
    out[name + 2..name + 4].copy_from_slice(&0u16.to_be_bytes());
    out
}

#[test]
fn bundled_font_collection_keeps_working_with_a_face_that_records_no_family() {
    let mono = std::fs::read(font_path(false)).unwrap();
    let mut sans_bundle = AssetBundle::new();
    sans_bundle.add_font_file(font_path(true)).unwrap();
    let nameless = without_family_names(sans_bundle.fonts[0].as_slice());
    let (_dir, path) =
        input("<p style=\"margin:0;font-family:'Noto Sans Mono'\">Hello mono face</p>");
    let mut bundle = AssetBundle::new();
    bundle
        .fonts
        .push(std::sync::Arc::new(collection(&[&mono, &nameless])));
    let options = RenderOptions {
        assets: Some(&bundle),
        system_fonts: false,
        ..Default::default()
    };
    let bytes = render_with_options(&path, &Config::default(), &options).unwrap();
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    assert!(pdf.extract_text(&[1]).unwrap().contains("Hello mono face"));
}

#[test]
fn bundled_font_collection_without_a_face_is_an_asset_error() {
    let (_dir, path) = input("<p>Hello</p>");
    let mut empty = b"ttcf".to_vec();
    for value in [0x0001_0000_u32, 0] {
        empty.extend(value.to_be_bytes());
    }
    let mut bundle = AssetBundle::new();
    bundle.fonts.push(std::sync::Arc::new(empty));
    let result = render_with_options(
        &path,
        &Config::default(),
        &RenderOptions {
            assets: Some(&bundle),
            system_fonts: false,
            ..Default::default()
        },
    );
    assert!(matches!(result, Err(Error::Asset(_))));
}

#[test]
fn html_string_bundles_resolve_against_the_base_directory_or_absolute_urls() {
    let mut bundle = AssetBundle::new();
    bundle.add_image("dot.png", dot_png());
    bundle.add_image("https://images.test/dot.png", dot_png());
    let options = RenderOptions {
        assets: Some(&bundle),
        system_fonts: true,
        ..Default::default()
    };
    let drawn = |src: &str, base_dir: Option<&Path>| {
        let html = format!("{PAGE}<img src='{src}' style='width:8px;height:8px'>");
        let bytes =
            render_html_with_options(&html, base_dir, &Config::default(), &options).unwrap();
        let pdf = lopdf::Document::load_mem(&bytes).unwrap();
        let content = pdf.get_page_content(pdf.get_pages()[&1]);
        let operations = lopdf::content::Content::decode(&content)
            .unwrap()
            .operations;
        count(&operations, "Do")
    };
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(drawn("dot.png", Some(dir.path())), 1);
    assert_eq!(drawn("https://images.test/dot.png", None), 1);
    // Without a base directory the document is about:blank, so a relative
    // name matches nothing.
    assert_eq!(drawn("dot.png", None), 0);
}

#[test]
fn bundle_names_for_the_same_file_resolve_deterministically() {
    let mut bundle = AssetBundle::new();
    bundle.add_image("a b.png", dot_png());
    bundle.add_image("a%20b.png", b"not an image".to_vec());
    // "a b.png" sorts first, so the valid image is the one served.
    assert_eq!(
        drawn_images(
            &format!("{PAGE}<img src='a%20b.png' style='width:8px;height:8px'>"),
            &bundle
        ),
        1
    );
}

#[test]
fn bundled_files_ignore_the_query_like_local_files() {
    let mut bundle = AssetBundle::new();
    bundle.add_image("dot.png", dot_png());
    assert_eq!(
        drawn_images(
            &format!("{PAGE}<img src='dot.png?v=1' style='width:8px;height:8px'>"),
            &bundle
        ),
        1
    );
}

#[test]
fn dense_raster_grid_above_the_old_cutoff_is_one_pattern() {
    let mut bundle = AssetBundle::new();
    bundle.add_image("dot.png", dot_png());
    let html = format!(
        "{PAGE}<div style='width:200px;height:200px;background-image:url(dot.png);background-size:.1px .1px'></div>"
    );
    let options = RenderOptions {
        assets: Some(&bundle),
        ..Default::default()
    };
    let (pdf, ops) = operations_with(&html, &options);
    assert_eq!(count(&ops, "Do"), 0);
    assert_eq!(
        pdf.objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .filter(|s| s
                .dict
                .get(b"PatternType")
                .and_then(lopdf::Object::as_i64)
                .ok()
                == Some(1))
            .count(),
        1
    );
}

const SQUARE_SVG: &[u8] =
    b"<svg xmlns='http://www.w3.org/2000/svg' width='8' height='8'><rect width='8' height='8'/></svg>";

#[test]
fn round_background_svgs_decode_at_the_rescaled_tile_size() {
    let mut bundle = AssetBundle::new();
    bundle.add_image("square.svg", SQUARE_SVG.to_vec());
    // `round` shrinks the huge tile to the 32px box: one tile, decoded small.
    let html = format!(
        "{PAGE}<div style='--raikiri-svg-rendering:raster;width:32px;height:32px;\
         background-image:url(square.svg);\
         background-size:100000px 100000px;background-repeat:round'></div>"
    );
    assert_eq!(drawn_images(&html, &bundle), 1);
}

#[test]
fn bundled_files_are_typed_by_the_decoded_url_path() {
    let mut bundle = AssetBundle::new();
    bundle.add_image("square%2Esvg", SQUARE_SVG.to_vec());
    bundle.add_image("https://images.test/icon%2Esvg", SQUARE_SVG.to_vec());
    let html = format!(
        "{PAGE}<div style='--raikiri-svg-rendering:raster;width:8px;height:8px;\
         background-image:url(square%2Esvg)'></div>\
         <div style='--raikiri-svg-rendering:raster;width:8px;height:8px;\
         background-image:url(https://images.test/icon%2Esvg)'></div>"
    );
    assert_eq!(drawn_images(&html, &bundle), 2);
}

#[test]
fn svg_images_and_backgrounds_share_the_bundled_font_with_html() {
    let mut bundle = AssetBundle::new();
    bundle.add_font_file(font_path(true)).unwrap();
    let options = RenderOptions {
        assets: Some(&bundle),
        system_fonts: false,
        ..Default::default()
    };
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="40"><text x="5" y="26" font-size="18" font-family="Noto Sans">EXT</text></svg>"#;
    let img = "<img src='ext.svg'>";
    let bg = "<div style='width:120px;height:40px;background:url(ext.svg)'></div>";
    for body in [format!("{img}{bg}"), format!("{bg}{img}")] {
        let (_dir, path) = input(&format!(
            "<style>body{{font-family:'Noto Sans'}}</style><p>ABC</p>{svg}{body}"
        ));
        std::fs::write(path.with_file_name("ext.svg"), svg).unwrap();
        for render in [render_with_options, crate::render_streaming] {
            let bytes = render(&path, &Config::default(), &options).unwrap();
            let pdf = lopdf::Document::load_mem(&bytes).unwrap();
            let text = pdf.extract_text(&[1]).unwrap();
            assert!(text.contains("ABC"));
            assert_eq!(text.matches("EXT").count(), 3, "{text}");
            let files = pdf
                .objects
                .values()
                .filter_map(|obj| obj.as_dict().ok())
                .filter(|dict| dict.has(b"FontFile2") || dict.has(b"FontFile3"))
                .count();
            assert_eq!(files, 1);
        }
    }
}

#[test]
fn a_reusable_renderer_keeps_document_fonts_private() {
    let mut bundle = AssetBundle::new();
    bundle.add_font_file(font_path(false)).unwrap();
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&bundle),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap();
    let config = Config::default();
    let (_dir, path) = input("<style>body{font-family:Private}</style>second");
    let dir = path.parent().unwrap();
    std::fs::copy(font_path(true), dir.join("private.woff2")).unwrap();
    let first = renderer
        .render_html(
            concat!(
                "<style>@font-face{font-family:Private;src:url(private.woff2)}",
                "body{font-family:Private}</style>first"
            ),
            Some(dir),
            &config,
        )
        .unwrap();
    let is_mono = |bytes: &[u8]| {
        let pdf = lopdf::Document::load_mem(bytes).unwrap();
        let names: Vec<_> = pdf
            .objects
            .values()
            .filter_map(|o| o.as_dict().ok()?.get(b"BaseFont").ok()?.as_name().ok())
            .collect();
        assert!(!names.is_empty());
        names
            .iter()
            .any(|n| String::from_utf8_lossy(n).contains("NotoSansMono"))
    };
    assert!(!is_mono(&first));
    std::thread::scope(|scope| {
        let stream = scope.spawn(|| renderer.render_streaming(&path, &config).unwrap());
        assert!(is_mono(&renderer.render(&path, &config).unwrap()));
        assert!(is_mono(&stream.join().unwrap()));
    });
}
