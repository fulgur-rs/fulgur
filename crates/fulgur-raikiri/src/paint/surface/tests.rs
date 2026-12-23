use super::*;
#[cfg(feature = "legacy")]
use krilla::mask::MaskType;
#[cfg(feature = "legacy")]
use krilla::page::PageSettings;
#[cfg(feature = "legacy")]
use yuba::geom::{Path, PathBuilder, Rect};
#[cfg(feature = "legacy")]
use yuba::paint::FillRule;

#[cfg(feature = "legacy")]
fn clip() -> Path {
    let mut builder = PathBuilder::new();
    builder.push_rect(Rect::from_xywh(0.0, 0.0, 10.0, 10.0).unwrap());
    builder.finish().unwrap()
}

/// A mask over an empty stream, which is enough for the push to be counted.
#[cfg(feature = "legacy")]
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
#[cfg(feature = "legacy")]
fn a_surface_with_every_push_closed_finishes() {
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(20.0, 20.0).unwrap());
    let mut surface = Surface::new(page.surface());
    surface.push_transform(&Transform::identity());
    surface.clip(clip(), FillRule::NonZero);
    surface.pop();
    surface.pop();
    surface.finish();
    page.finish();
    assert!(pdf.finish().is_ok());
}

#[test]
#[cfg(feature = "legacy")]
fn unwind_closes_every_kind_of_push() {
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(20.0, 20.0).unwrap());
    let mut surface = Surface::new(page.surface());
    surface.push_transform(&Transform::identity());
    surface.clip(clip(), FillRule::NonZero);
    surface.push_opacity(NormalizedF32::new(0.5).unwrap());
    surface.push_mask(mask());
    surface.fill_path(clip(), FillRule::NonZero, crate::paint::CssColor::BLACK);
    // Krilla panics when a surface with an open push is dropped.
    surface.unwind();
    surface.finish();
    page.finish();
    assert!(pdf.finish().is_ok());
}

#[test]
#[cfg(feature = "legacy")]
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
#[cfg(feature = "legacy")]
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
    let mut ops = Vec::new();
    let mut surface = Surface::record(&mut ops);
    let alpha = yuba::geom::NormalizedF32::new(0.25).unwrap();
    let size = yuba::geom::Size::from_wh(30., 40.).unwrap();
    surface.push_opacity(alpha);
    let pixels = std::sync::Arc::new(raikiri_traits::DecodedImage::new(1, 1, vec![0, 0, 0, 255]));
    surface.picture(&pixels, size, false).unwrap();
    surface.pop();
    surface.finish();
    assert!(
        matches!(ops.as_slice(),[Op::Opacity(a), Op::Raster {size:s,pixels:p,..},Op::Pop] if *a==alpha && *s==size && std::sync::Arc::ptr_eq(p,&pixels))
    );
}

#[test]
fn rejected_glyphs_never_materialize_a_compatibility_page() {
    use crate::paint::CssColor;
    let data = std::sync::Arc::new(
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/.fonts/NotoSans-Regular.ttf"),
        )
        .unwrap(),
    );
    for (id, range, offset) in [
        (1, 0..1, 0.),
        (65536, 0..3, 0.),
        (65535, 0..3, 0.),
        (1, 0..3, f32::NAN),
        (1, 0..3, f32::MAX),
    ] {
        let mut ops = Vec::new();
        let mut surface = Surface::record(&mut ops);
        let run = Text {
            data: data.clone(),
            index: 0,
            axes: Vec::new(),
            size: 16.,
            start: (0., 0.),
            stroke: None,
            gradient: None,
            color: CssColor {
                r: 0,
                g: 0,
                b: 0,
                a: 255,
            },
            text: "水".into(),
            outlined: false,
            glyphs: vec![PlacedGlyph {
                id,
                text_range: range,
                x_advance: 1.,
                x_offset: offset,
                y_offset: 0.,
            }],
        };
        assert!(surface.capture_placed(run, &Default::default()).is_none());
        assert!(matches!(
            surface.paint_error,
            Some(fulgur_core::Error::PdfGeneration(_))
        ));
        surface.finish();
        assert!(ops.is_empty());
    }
}

#[test]
fn consecutive_runs_share_face_inspection_but_validate_each_placement() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    struct CountingFont(AtomicUsize);
    impl AsRef<[u8]> for CountingFont {
        fn as_ref(&self) -> &[u8] {
            self.0.fetch_add(1, Ordering::Relaxed);
            include_bytes!("../../../../../examples/.fonts/NotoSans-Regular.ttf")
        }
    }
    let data = Arc::new(CountingFont(AtomicUsize::new(0)));
    let make = |index, id| Text {
        data: data.clone(),
        index,
        axes: vec![],
        size: 16.,
        start: (0., 0.),
        stroke: None,
        gradient: None,
        color: crate::paint::CssColor::BLACK,
        text: "A".into(),
        outlined: false,
        glyphs: vec![PlacedGlyph {
            id,
            text_range: 0..1,
            x_advance: 1.,
            x_offset: 0.,
            y_offset: 0.,
        }],
    };
    let fonts = crate::paint::PdfFonts::default();
    let mut ops = Vec::new();
    let mut surface = Surface::record(&mut ops);
    for _ in 0..128 {
        surface.placed_text(make(0, 1), &fonts);
    }
    assert!(surface.paint_error.is_none());
    assert_eq!(data.0.load(Ordering::Relaxed), 1);
    surface.placed_text(make(0, 65535), &fonts);
    assert!(surface.paint_error.take().is_some());
    surface.placed_text(make(1, 1), &fonts);
    assert!(surface.paint_error.take().is_some());
    let mut other = make(0, 1);
    other.data = Arc::new(Vec::<u8>::new());
    surface.placed_text(other, &fonts);
    assert!(surface.paint_error.take().is_some());
    surface.finish();
    assert_eq!(ops.len(), 128);
    #[cfg(feature = "legacy")]
    assert_eq!(fonts.len(), 0);
    #[cfg(feature = "legacy")]
    assert!(fonts.0.lock().unwrap().legacy.is_none());
    let mut doc = yuba::Document::new(Vec::new()).unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    for (index, op) in ops.into_iter().enumerate() {
        if index == 64 {
            page.flush_content().unwrap();
        }
        let Op::Text(run) = op else {
            panic!("expected a text run")
        };
        run.emit(&mut page, Transform::identity()).unwrap();
    }
    page.finish().unwrap();
    assert_eq!(doc.stats().fonts, 1);
    doc.finish().unwrap();
    assert_eq!(Arc::strong_count(&data), 1);
}

#[test]
#[cfg(feature = "legacy")]
fn malformed_pictures_fail_before_cache_or_recording() {
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(20., 20.).unwrap());
    let mut immediate = Surface::new(page.surface());
    let mut ops = Vec::new();
    let mut recording = Surface::record(&mut ops);
    let size = yuba::geom::Size::from_wh(2., 2.).unwrap();
    for (w, h, len) in [(2, 2, 15), (1, 1, 5), (0, 1, 0), (u32::MAX, u32::MAX, 4)] {
        let pixels = std::sync::Arc::new(raikiri_traits::DecodedImage::new(w, h, vec![0; len]));
        assert!(recording.picture(&pixels, size, true).is_err());
        assert!(immediate.picture(&pixels, size, true).is_err());
    }
    assert_eq!(immediate.converted_pictures(), 0);
    assert_eq!(recording.converted_pictures(), 0);
    recording.finish();
    assert!(ops.is_empty());
    immediate.finish();
    page.finish();
}

#[test]
fn raster_urls_are_shared_only_until_the_surface_closes() {
    use std::rc::Rc;
    let cache = crate::paint::raster::RasterCache::for_tests(None);
    let mut ops = Vec::new();
    let mut surface = Surface::record(&mut ops);
    let raw = format!("data:image/png;base64,{}", "A".repeat(65536));
    let first = cache.resolve_cached(&mut surface, &raw).unwrap();
    let second = cache.resolve_cached(&mut surface, &raw).unwrap();
    assert!(Rc::ptr_eq(&first, &second));
    let weak = Rc::downgrade(&first);
    drop((first, second));
    assert!(weak.upgrade().is_some());
    surface.finish();
    assert!(weak.upgrade().is_none());
}

#[test]
fn recording_surface_does_not_embed_a_second_renderer() {
    // One target pointer and a discriminant, regardless of backend size.
    assert!(size_of::<Output>() <= size_of::<[usize; 2]>());
}
