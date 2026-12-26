use super::super::*;
use raikiri_traits::DecodedImage;
use std::sync::Arc;

fn sink<'a>(
    resources: &'a crate::images::Resources<'a>,
    url: &'a url::Url,
    config: &'a Config,
    limit: Option<usize>,
) -> PdfSink<'a, 'a> {
    let settings = PdfSettings {
        image_cache_limit: limit,
        ..Default::default()
    };
    let mut sink = PdfSink::new(
        resources,
        url,
        config,
        settings,
        None,
        Vec::new(),
        Default::default(),
    )
    .unwrap();
    // A second registration must produce a second XObject. Otherwise the
    // writer's content hash would hide a missed instance lookup in the sink.
    sink.doc.set_image_cache_limit(Some(0));
    sink
}

fn with_sink(limit: Option<usize>, test: impl FnOnce(&mut PdfSink<'_, '_>)) {
    let resources = crate::images::Resources {
        inner: RenderResources::new(),
        cmyk_profile: None,
        originals: &Default::default(),
    };
    let url = url::Url::parse("file:///images.html").unwrap();
    test(&mut sink(&resources, &url, &Config::default(), limit));
}

fn dot() -> Arc<DecodedImage> {
    Arc::new(DecodedImage::new(1, 1, vec![255, 0, 0, 255]))
}

fn raster(pixels: Arc<DecodedImage>, interpolate: bool, width: f32) -> Op {
    Op::Raster {
        pixels,
        size: yuba::geom::Size::from_wh(width, 12.).unwrap(),
        grid: Default::default(),
        interpolate,
    }
}

fn page(sink: &mut PdfSink<'_, '_>, ops: Vec<Op>) -> Result<()> {
    let bounds = PaintRect::new(0., 0., 100., 100.);
    sink.write_paint(bounds, ops, Default::default(), None)?;
    Ok(())
}

fn paint(sink: &mut PdfSink<'_, '_>, pixels: &Arc<DecodedImage>, interpolate: bool) {
    let small = raster(pixels.clone(), interpolate, 12.);
    let large = raster(pixels.clone(), interpolate, 24.);
    page(sink, vec![small, large]).unwrap();
}

#[test]
fn shared_rgba_skips_reregistration_without_retaining_pixels() {
    with_sink(None, |sink| {
        let pixels = dot();
        let weak = Arc::downgrade(&pixels);
        paint(sink, &pixels, true);
        paint(sink, &pixels, true);
        assert_eq!(sink.doc.stats().images, 1);
        paint(sink, &pixels, false);
        paint(sink, &dot(), true);
        assert_eq!(sink.doc.stats().images, 3);
        drop(pixels);
        assert!(weak.upgrade().is_none());
    });
}

#[test]
fn streaming_reuses_one_png_across_sizes_within_the_configured_limit() -> flpdf::Result<()> {
    let mut icon = tiny_skia::Pixmap::new(4, 4).unwrap();
    icon.fill(tiny_skia::Color::BLACK);
    let mut assets = fulgur_core::AssetBundle::new();
    assets.add_image("https://images.test/dot.png", icon.encode_png().unwrap());
    let renderer = crate::Renderer::new(RenderOptions {
        assets: Some(&assets),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap();
    let html =
        "<base href='https://images.test/'><style>div{break-before:page}img{display:block}</style>
        <div><img src='dot.png' width=12><img src='dot.png' width=24></div>
        <div><img src='dot.png' width=36></div>
        <div><img src='dot.png' style='image-rendering:pixelated'></div>
        <div><img src='dot.png'></div>";
    let config = Config::default();
    let source = Source::Html {
        html,
        base_dir: None,
    };
    for (limit, expected) in [(Some(0), 4), (Some(1), 3), (Some(2), 2), (None, 2)] {
        let pdf = with_resources(source, &config, &renderer, |resources, url| {
            let sink = sink(resources, url, &config, limit);
            let delivery = sink.delivery.clone();
            drive(resources, &config, &renderer, sink, delivery, |w| {
                w.write_all(html.as_bytes())?;
                Ok(())
            })
        })
        .unwrap();
        let mut doc = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(pdf),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let pages = flpdf::PageDocumentHelper::new(&mut doc).get_all_pages()?;
        assert_eq!(pages.len(), 4);
        let mut ids = std::collections::HashSet::new();
        for page in pages {
            let images = page.try_get_key(b"/Resources")?.try_get_key(b"/XObject")?;
            let keys = images.try_get_keys()?;
            assert_eq!(keys.len(), 1);
            let image = images.try_get_key(keys.first().unwrap())?;
            assert!(image.try_is_stream()?);
            ids.insert(image.get_obj_gen());
        }
        assert_eq!(ids.len(), expected, "limit {limit:?}");
    }
    Ok(())
}

#[test]
fn discarding_staged_pages_invalidates_image_ids() {
    with_sink(None, |sink| {
        let pixels = dot();
        paint(sink, &pixels, true);
        sink.discard_staged_table_pages();
        assert_eq!(sink.doc.stats().images, 0);
        paint(sink, &pixels, true);
        assert_eq!(sink.doc.stats().images, 1);
    });
}

#[test]
fn transient_images_do_not_accumulate_or_evict_live_instances() {
    with_sink(None, |sink| {
        page(sink, vec![raster(dot(), false, 12.)]).unwrap();
        assert!(sink.image_ids.entries.is_empty());

        let live = dot();
        paint(sink, &live, true);
        for _ in 0..128 {
            paint(sink, &dot(), true);
        }
        assert!(sink.image_ids.entries.len() < 16);
        paint(sink, &live, true);
        assert_eq!(sink.doc.stats().images, 130);
    });
}

#[test]
fn eviction_does_not_invalidate_an_earlier_placement_on_the_same_page() {
    with_sink(Some(1), |sink| {
        let a = dot();
        let b = dot();
        let ops = vec![
            raster(a.clone(), true, 12.),
            raster(b.clone(), true, 12.),
            raster(a.clone(), true, 24.),
        ];
        page(sink, ops).unwrap();
        assert_eq!(sink.doc.stats().images, 2);
    });
}

#[test]
fn failed_registration_neither_installs_an_id_nor_evicts_a_live_one() {
    with_sink(Some(1), |sink| {
        let a = dot();
        paint(sink, &a, true);
        let bad = Arc::new(DecodedImage::new(1, 1, vec![]));
        assert!(page(sink, vec![raster(bad.clone(), true, 12.)]).is_err());
        let mut entries = sink.image_ids.entries.values();
        let (source, _) = entries.next().unwrap();
        assert!(Arc::ptr_eq(&source.upgrade().unwrap(), &a));
        assert!(entries.next().is_none());
    });
}
