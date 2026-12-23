use super::*;
use krilla::geom::PathBuilder;
use krilla::mask::MaskType;
use krilla::page::PageSettings;
use krilla::paint::Fill;

fn clip() -> Path {
    let mut builder = PathBuilder::new();
    builder.push_rect(krilla::geom::Rect::from_xywh(0.0, 0.0, 10.0, 10.0).unwrap());
    builder.finish().unwrap()
}

/// A mask over an empty stream, which is enough for the push to be counted.
fn mask() -> Mask {
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(20.0, 20.0).unwrap());
    let mut surface = page.surface();
    let mut builder = surface.stream_builder();
    builder.surface().finish();
    let stream = builder.finish();
    surface.finish();
    page.finish();
    Mask::new(stream, MaskType::Alpha)
}

#[test]
fn a_surface_with_every_push_closed_finishes() {
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(20.0, 20.0).unwrap());
    let mut surface = Surface::new(page.surface());
    surface.push_transform(&Transform::identity());
    surface.clip(
        yuba::geom::PathBuilder::from_rect(yuba::geom::Rect::from_xywh(0., 0., 10., 10.).unwrap()),
        yuba::paint::FillRule::NonZero,
    );
    surface.pop();
    surface.pop();
    surface.finish();
    page.finish();
    assert!(pdf.finish().is_ok());
}

#[test]
fn unwind_closes_every_kind_of_push() {
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(20.0, 20.0).unwrap());
    let mut surface = Surface::new(page.surface());
    surface.push_transform(&Transform::identity());
    surface.clip(
        yuba::geom::PathBuilder::from_rect(yuba::geom::Rect::from_xywh(0., 0., 10., 10.).unwrap()),
        yuba::paint::FillRule::NonZero,
    );
    surface.push_opacity(NormalizedF32::new(0.5).unwrap());
    surface.push_mask(mask());
    surface.set_fill(Some(Fill::default()));
    surface.draw_path(&clip());
    // Krilla panics when a surface with an open push is dropped.
    surface.unwind();
    surface.finish();
    page.finish();
    assert!(pdf.finish().is_ok());
}

#[test]
fn unwind_with_nothing_open_does_nothing() {
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(20.0, 20.0).unwrap());
    let mut surface = Surface::new(page.surface());
    surface.unwind();
    surface.finish();
    page.finish();
    assert!(pdf.finish().is_ok());
}

#[test]
fn materialized_surface_tracks_transforms() {
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(20.0, 20.0).unwrap());
    let mut surface = Surface::new(page.surface());
    let before = surface.compatibility().ctm();
    surface.push_transform(&Transform::from_scale(2.0, 2.0));
    assert_ne!(surface.compatibility().ctm(), before);
    surface.pop();
    assert_eq!(surface.compatibility().ctm(), before);
    surface.finish();
    page.finish();
}

#[test]
fn recorded_rasters_and_opacity_use_native_values() {
    let mut ops = Some(Vec::new());
    let mut surface = Surface::record(
        || panic!("unexpected page replay"),
        &mut ops,
        Default::default(),
    );
    let alpha = yuba::geom::NormalizedF32::new(0.25).unwrap();
    let size = yuba::geom::Size::from_wh(30., 40.).unwrap();
    surface.push_opacity(alpha);
    let pixels = std::sync::Arc::new(raikiri_traits::DecodedImage::new(1, 1, vec![0, 0, 0, 255]));
    assert!(surface.capture_raster(&pixels, size, None, false));
    surface.pop();
    surface.finish();
    assert!(
        matches!(ops.as_deref(),Some([Op::Opacity(a), Op::Raster {size:s,pixels:p,..},Op::Pop]) if *a==alpha && *s==size && std::sync::Arc::ptr_eq(p,&pixels))
    );
}
