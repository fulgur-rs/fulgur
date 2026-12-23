//! Page-local drawing targets. Errors are sticky until the dispatcher hands
//! the page back to the writer. No display list or previous page is retained.
#[cfg(feature = "legacy")]
use crate::stroke::legacy_path;
use crate::{
    draw_primitives::Affine2D,
    paragraph::ShapedGlyphRun,
    stroke::{PageStrokes, Stroke, StrokeTarget},
};
use std::io::{self, Write};
use yuba::{
    PageBox, Transparency,
    geom::{Path, Rect, Transform},
    paint::{self, FillRule},
};

type Tile = (f32, f32, f32, f32);

pub enum Mark {
    #[cfg(feature = "legacy")]
    Legacy(krilla::tagging::Identifier),
    Native(yuba::ContentId),
}

pub trait Surface<'doc> {
    fn start_margins(&mut self) {}
    fn is_native(&self) -> bool {
        true
    }
    fn begin_span(&mut self) -> Option<Mark>;
    fn end_span(&mut self);

    #[cfg(feature = "legacy")]
    fn legacy(&mut self) -> Option<&mut krilla::surface::Surface<'doc>>;
    fn conic(
        &mut self,
        path: &Path,
        geometry: [f32; 3],
        stops: Vec<(f32, [u8; 4])>,
        repeating: bool,
    );
    fn gradient(
        &mut self,
        path: &Path,
        shape: yuba::Gradient,
        transform: Transform,
        stops: &[(f32, [u8; 4])],
        interval: Option<std::ops::Range<f32>>,
    );
    fn tile(&mut self, grid: crate::background::UniformGrid, draw: &mut PaintCell<'_>);
    fn shadow(&mut self, path: &Path, color: [u8; 4], mask: &mut PaintCell<'_>);
    fn transform(&mut self, m: Affine2D);
    fn clip(&mut self, path: &Path, rule: FillRule);
    fn opacity(&mut self, value: f32);
    fn pop(&mut self);
    fn fill(&mut self, path: &Path, rgba: [u8; 4]);
    fn line(&mut self, path: &Path, line: Stroke);
    fn text(&mut self, run: &ShapedGlyphRun, baseline: [f32; 2]);
    fn images(
        &mut self,
        data: &std::sync::Arc<Vec<u8>>,
        format: crate::image::ImageFormat,
        tiles: &[Tile],
    );
    fn svgs(&mut self, tree: &usvg::Tree, tiles: &[Tile]);
    fn image(
        &mut self,
        data: &std::sync::Arc<Vec<u8>>,
        format: crate::image::ImageFormat,
        [x, y, w, h]: [f32; 4],
    ) {
        self.images(data, format, &[(x, y, w, h)]);
    }
    fn svg(&mut self, tree: &usvg::Tree, [x, y, w, h]: [f32; 4]) {
        self.svgs(tree, &[(x, y, w, h)]);
    }
}

#[cfg(feature = "legacy")]
impl<'doc> Surface<'doc> for krilla::surface::Surface<'doc> {
    fn begin_span(&mut self) -> Option<Mark> {
        use krilla::tagging::{ContentTag, SpanTag};
        Some(Mark::Legacy(
            self.start_tagged(ContentTag::Span(SpanTag::empty())),
        ))
    }
    fn end_span(&mut self) {
        self.end_tagged();
    }
    fn is_native(&self) -> bool {
        false
    }
    fn legacy(&mut self) -> Option<&mut Self> {
        Some(self)
    }
    fn conic(
        &mut self,
        path: &Path,
        geometry: [f32; 3],
        stops: Vec<(f32, [u8; 4])>,
        repeating: bool,
    ) {
        crate::background::conic_wedges(self, path, geometry, &stops, repeating);
    }
    fn gradient(
        &mut self,
        path: &Path,
        shape: yuba::Gradient,
        t: Transform,
        stops: &[(f32, [u8; 4])],
        interval: Option<std::ops::Range<f32>>,
    ) {
        use krilla::paint::{LinearGradient, RadialGradient, SpreadMethod};
        let transform = krilla::geom::Transform::from_row(t.sx, t.ky, t.kx, t.sy, t.tx, t.ty);
        debug_assert!(interval.is_none());
        let stops = legacy_stops(stops);
        let paint = match shape {
            yuba::Gradient::Linear([x1, y1, x2, y2]) => LinearGradient {
                x1,
                y1,
                x2,
                y2,
                transform,
                stops,
                spread_method: SpreadMethod::Pad,
                anti_alias: false,
            }
            .into(),
            yuba::Gradient::Radial([fx, fy, fr, cx, cy, cr]) => RadialGradient {
                fx,
                fy,
                fr,
                cx,
                cy,
                cr,
                transform,
                stops,
                spread_method: SpreadMethod::Pad,
                anti_alias: false,
            }
            .into(),
            yuba::Gradient::Sweep(_) => unreachable!("legacy conic gradients use wedges"),
        };
        self.set_fill(Some(krilla::paint::Fill {
            paint,
            ..Default::default()
        }));
        self.set_stroke(None);
        self.draw_path(&legacy_path(path));
        self.set_fill(None);
    }
    fn tile(&mut self, grid: crate::background::UniformGrid, draw: &mut PaintCell<'_>) {
        let mut sb = self.stream_builder();
        {
            let mut ps = sb.surface();
            draw(&mut ps);
            ps.finish();
        }
        let pattern = krilla::paint::Pattern {
            stream: sb.finish(),
            transform: krilla::geom::Transform::from_translate(grid.origin.0, grid.origin.1),
            width: grid.step.0,
            height: grid.step.1,
        };
        if let Some(rect) = grid.rect() {
            self.set_fill(Some(krilla::paint::Fill {
                paint: pattern.into(),
                ..Default::default()
            }));
            self.set_stroke(None);
            self.draw_path(&legacy_path(&yuba::geom::PathBuilder::from_rect(rect)));
            self.set_fill(None);
        }
    }
    fn shadow(&mut self, path: &Path, color: [u8; 4], mask: &mut PaintCell<'_>) {
        let mut sb = self.stream_builder();
        {
            let mut ms = sb.surface();
            mask(&mut ms);
            ms.finish();
        }
        let stream = sb.finish();
        self.push_mask(krilla::mask::Mask::new(
            stream,
            krilla::mask::MaskType::Luminosity,
        ));
        Surface::fill(self, path, color);
        self.set_fill(None);
        self.pop();
    }
    fn transform(&mut self, m: Affine2D) {
        self.push_transform(&m.to_krilla());
    }
    fn clip(&mut self, path: &Path, rule: FillRule) {
        let rule = match rule {
            FillRule::NonZero => Default::default(),
            FillRule::EvenOdd => krilla::paint::FillRule::EvenOdd,
        };
        self.push_clip_path(&legacy_path(path), &rule);
    }
    fn opacity(&mut self, value: f32) {
        self.push_opacity(
            krilla::num::NormalizedF32::new(value).unwrap_or(krilla::num::NormalizedF32::ONE),
        );
    }
    fn pop(&mut self) {
        self.pop()
    }
    fn fill(&mut self, path: &Path, [r, g, b, a]: [u8; 4]) {
        self.set_fill(Some(krilla::paint::Fill {
            paint: krilla::color::rgb::Color::new(r, g, b).into(),
            opacity: crate::draw_primitives::alpha_to_opacity(a),
            rule: Default::default(),
        }));
        self.set_stroke(None);
        self.draw_path(&legacy_path(path));
    }
    fn line(&mut self, path: &Path, line: Stroke) {
        self.stroke(path, line);
    }
    fn text(&mut self, _: &ShapedGlyphRun, _: [f32; 2]) {
        unreachable!("legacy text uses RunFonts")
    }
    fn images(
        &mut self,
        data: &std::sync::Arc<Vec<u8>>,
        format: crate::image::ImageFormat,
        tiles: &[Tile],
    ) {
        let Some(image) = crate::draw_primitives::decode_raster(format, data) else {
            return;
        };
        for &(x, y, w, h) in tiles {
            let Some(size) = krilla::geom::Size::from_wh(w, h) else {
                continue;
            };
            self.push_transform(&krilla::geom::Transform::from_translate(x, y));
            self.draw_image(image.clone(), size);
            self.pop();
        }
    }
    fn svgs(&mut self, tree: &usvg::Tree, tiles: &[Tile]) {
        use krilla_svg::{SurfaceExt, SvgSettings};
        for &(x, y, w, h) in tiles {
            let Some(size) = krilla::geom::Size::from_wh(w, h) else {
                continue;
            };
            self.push_transform(&krilla::geom::Transform::from_translate(x, y));
            let _ = self.draw_svg(tree, size, SvgSettings::default());
            self.pop();
        }
    }
}

enum Scope {
    Transform(Transform),
    Clip,
    Opacity(f32, Transform),
}

pub(crate) struct Native<'a, 'doc, W: Write> {
    page: &'a mut yuba::Page<'doc, W>,
    bounds: Rect,
    transform: Transform,
    scopes: Vec<Scope>,
    error: Option<io::Error>,
    artifact: Option<yuba::ArtifactType>,
    marked: bool,
}

impl<'a, 'doc, W: Write> Native<'a, 'doc, W> {
    pub fn new(
        page: &'a mut yuba::Page<'doc, W>,
        w: f32,
        h: f32,
        tagged: bool,
    ) -> io::Result<Self> {
        let bounds = Rect::from_xywh(0., 0., w, h)
            .ok_or_else(|| io::Error::other("invalid page dimensions"))?;
        page.content()
            .save_state()
            .transform([1., 0., 0., -1., 0., h]);
        Ok(Self {
            page,
            bounds,
            transform: Transform::identity(),
            scopes: vec![],
            error: None,
            artifact: tagged.then_some(yuba::ArtifactType::Layout),
            marked: false,
        })
    }
    pub fn finish(self) -> io::Result<()> {
        if let Some(err) = self.error {
            return Err(err);
        }
        if !self.scopes.is_empty() {
            return Err(io::Error::other("unclosed drawing state"));
        }
        self.page.content().restore_state();
        Ok(())
    }
    // Only decorations and margin boxes can be artifacts. Unowned body
    // text and images must remain visible to the conformance verifier.
    fn paint(&mut self, decoration: bool, draw: impl FnOnce(&mut Self) -> io::Result<()>) {
        self.apply(|s| {
            let mark = s.artifact.filter(|kind| {
                !s.marked && (decoration || *kind == yuba::ArtifactType::Pagination)
            });
            if let Some(kind) = mark {
                s.page.begin_artifact(kind)?;
            }
            draw(s)?;
            if mark.is_some() {
                s.page.end_mark()?;
            }
            Ok(())
        });
    }

    fn apply(&mut self, f: impl FnOnce(&mut Self) -> io::Result<()>) {
        if self.error.is_none()
            && let Err(error) = f(self)
        {
            self.error = Some(error);
        }
    }
}

impl<'doc, W: Write> Surface<'doc> for Native<'_, '_, W> {
    fn start_margins(&mut self) {
        self.artifact = self.artifact.map(|_| yuba::ArtifactType::Pagination);
    }
    fn begin_span(&mut self) -> Option<Mark> {
        let mut mark = None;
        self.apply(|s| {
            mark = Some(Mark::Native(s.page.begin_deferred_tag()?));
            s.marked = true;
            Ok(())
        });
        mark
    }
    fn end_span(&mut self) {
        self.marked = false;
        self.apply(|s| s.page.end_mark());
    }
    #[cfg(feature = "legacy")]
    fn legacy(&mut self) -> Option<&mut krilla::surface::Surface<'doc>> {
        None
    }
    fn conic(
        &mut self,
        path: &Path,
        [cx, cy, angle]: [f32; 3],
        mut stops: Vec<(f32, [u8; 4])>,
        repeating: bool,
    ) {
        let shape = yuba::Gradient::Sweep([cx, cy, angle.to_degrees() - 90.]);
        let interval = if repeating {
            Some(crate::background::normalize_period(&mut stops))
        } else {
            stops = crate::background::renormalize_stops_to_unit_range(stops);
            None
        };
        self.paint(true, |s| {
            gradient(s.page, path, shape, Transform::identity(), &stops, interval)
        });
    }
    fn gradient(
        &mut self,
        path: &Path,
        shape: yuba::Gradient,
        t: Transform,
        stops: &[(f32, [u8; 4])],
        interval: Option<std::ops::Range<f32>>,
    ) {
        self.paint(true, |s| {
            if t.is_identity() {
                return gradient(s.page, path, shape, t, stops, interval);
            }
            let p = t
                .invert()
                .and_then(|inv| path.clone().transform(inv))
                .ok_or_else(|| io::Error::other("invalid gradient transform"))?;
            gradient(s.page, &p, shape, t, stops, interval)
        });
    }
    fn tile(&mut self, grid: crate::background::UniformGrid, draw: &mut PaintCell<'_>) {
        let Some(rect) = grid.rect() else { return };
        let (w, h) = grid.cell;
        self.apply(|s| s.page.begin_group(PageBox::new(0., 0., w, h)));
        draw(self);
        self.apply(|s| {
            let mut t = s.transform.pre_translate(grid.origin.0, grid.origin.1);
            if let Some(parent) = s.scopes.iter().rev().find_map(|scope| match scope {
                Scope::Opacity(_, matrix) => Some(*matrix),
                _ => None,
            }) {
                if let Some(inv) = parent.invert() {
                    t = inv.pre_concat(t);
                }
            } else {
                t = Transform::from_row(1., 0., 0., -1., 0., s.bounds.height()).pre_concat(t);
            }
            let pat = s.page.end_group_as_pattern([grid.step.0, grid.step.1], t)?;
            s.paint(true, |s| s.page.fill_pattern_rect(&pat, rect));
            Ok(())
        });
    }
    fn shadow(&mut self, path: &Path, [r, g, b, _]: [u8; 4], mask: &mut PaintCell<'_>) {
        let bounds = path.bounds();
        self.apply(|s| {
            s.page.begin_group(PageBox::new(
                bounds.left(),
                bounds.top(),
                bounds.right(),
                bounds.bottom(),
            ))
        });
        mask(self);
        self.apply(|s| {
            let group = s.page.end_group(Default::default())?;
            s.paint(true, |s| {
                s.page.with_transparency(
                    Transparency {
                        mask: Some((group, yuba::MaskType::Luminosity)),
                        ..Default::default()
                    },
                    |p| {
                        paint::fill_path(p.content(), path, paint::Color::Rgb(r, g, b).into());
                        Ok(())
                    },
                )
            });
            Ok(())
        });
    }
    fn transform(&mut self, m: Affine2D) {
        self.apply(|s| {
            let t = Transform::from_row(m.a, m.b, m.c, m.d, m.e.to_f32(), m.f.to_f32());
            let next = s.transform.pre_concat(t);
            if !next.is_finite() {
                return Err(io::Error::other("invalid transform"));
            }
            s.scopes.push(Scope::Transform(s.transform));
            s.transform = next;
            s.page
                .content()
                .save_state()
                .transform([t.sx, t.ky, t.kx, t.sy, t.tx, t.ty]);
            Ok(())
        });
    }
    fn clip(&mut self, path: &Path, rule: FillRule) {
        self.apply(|s| {
            s.scopes.push(Scope::Clip);
            s.page.content().save_state();
            paint::clip_path(s.page.content(), path, rule);
            Ok(())
        });
    }
    fn opacity(&mut self, value: f32) {
        self.apply(|s| {
            let bounds = s
                .transform
                .invert()
                .and_then(|t| s.bounds.transform(t))
                .unwrap_or(s.bounds);
            s.page.begin_group(PageBox::new(
                bounds.left(),
                bounds.top(),
                bounds.right(),
                bounds.bottom(),
            ))?;
            s.scopes.push(Scope::Opacity(value, s.transform));
            Ok(())
        });
    }
    fn pop(&mut self) {
        self.apply(|s| {
            match s
                .scopes
                .pop()
                .ok_or_else(|| io::Error::other("drawing stack underflow"))?
            {
                Scope::Opacity(value, _) => {
                    let group = s.page.end_group(Default::default())?;
                    s.page
                        .with_transparency(Transparency::opacity(value), |p| {
                            p.draw_group(&group)
                        })?;
                }
                Scope::Transform(t) => {
                    s.transform = t;
                    s.page.content().restore_state();
                }
                Scope::Clip => {
                    s.page.content().restore_state();
                }
            }
            Ok(())
        });
    }
    fn fill(&mut self, path: &Path, [r, g, b, a]: [u8; 4]) {
        self.paint(true, |s| {
            let draw = |p: &mut yuba::Page<'_, W>| {
                paint::fill_path(p.content(), path, paint::Color::Rgb(r, g, b).into());
                Ok(())
            };
            if a == 255 {
                draw(s.page)
            } else {
                s.page
                    .with_transparency(Transparency::opacity(f32::from(a) / 255.), draw)
            }
        });
    }
    fn line(&mut self, path: &Path, line: Stroke) {
        self.paint(true, |s| {
            PageStrokes::draw(s.page, |target| target.stroke(path, line))
        });
    }
    fn text(&mut self, run: &ShapedGlyphRun, [x, y]: [f32; 2]) {
        self.paint(false, |s| {
            // Reflect around the baseline to keep layout coordinates in Tm.
            if !(2. * y).is_finite() {
                return Err(io::Error::other("invalid glyph baseline"));
            }
            run.draw_with_transform(s.page, [x, y], Some([1., 0., 0., -1., 0., 2. * y]))
        });
    }
    fn images(
        &mut self,
        data: &std::sync::Arc<Vec<u8>>,
        _: crate::image::ImageFormat,
        tiles: &[Tile],
    ) {
        if tiles.is_empty() {
            return;
        }
        self.paint(false, |s| {
            let (image, _, _) =
                s.page
                    .register_sized_image(data, Default::default(), Default::default())?;
            for &(x, y, w, h) in tiles {
                if w <= 0. || h <= 0. {
                    continue;
                }
                s.page
                    .content()
                    .save_state()
                    .transform([1., 0., 0., -1., x, y + h]);
                s.page.draw_image(image, PageBox::new(0., 0., w, h))?;
                s.page.content().restore_state();
            }
            Ok(())
        });
    }
    fn svgs(&mut self, tree: &usvg::Tree, tiles: &[Tile]) {
        if tiles.is_empty() {
            return;
        }
        self.paint(false, |s| {
            // The legacy renderer pins a different usvg version. Only convert
            // an already resolved tree, never open external resources here.
            use yuba::svg::usvg as resolved;
            let options = resolved::Options {
                image_href_resolver: resolved::ImageHrefResolver {
                    resolve_string: Box::new(|_, _| None),
                    ..Default::default()
                },
                ..Default::default()
            };
            let tree = resolved::Tree::from_str(&tree.to_string(&Default::default()), &options)
                .map_err(io::Error::other)?;
            let shared = (tiles.len() > 1)
                .then(|| s.page.register_svg(&tree, &Default::default()))
                .transpose()?;
            for &(x, y, w, h) in tiles {
                if w <= 0. || h <= 0. {
                    continue;
                }
                s.page
                    .content()
                    .save_state()
                    .transform([1., 0., 0., -1., x, y + h]);
                let area = PageBox::new(0., 0., w, h);
                if let Some(svg) = &shared {
                    s.page.draw_registered_svg(svg, area)?;
                } else {
                    s.page.draw_svg(&tree, area, &Default::default())?;
                }
                s.page.content().restore_state();
            }
            Ok(())
        });
    }
}

type PaintCell<'a> = dyn FnMut(&mut dyn Surface<'_>) + 'a;
#[cfg(feature = "legacy")]
fn legacy_stops(stops: &[(f32, [u8; 4])]) -> Vec<krilla::paint::Stop> {
    stops
        .iter()
        .map(|&(p, [r, g, b, a])| krilla::paint::Stop {
            offset: krilla::num::NormalizedF32::new(p).expect("normalized CSS stop"),
            color: krilla::color::rgb::Color::new(r, g, b).into(),
            opacity: crate::draw_primitives::alpha_to_opacity(a),
        })
        .collect()
}

fn gradient<W: Write>(
    page: &mut yuba::Page<'_, W>,
    path: &Path,
    shape: yuba::Gradient,
    transform: Transform,
    stops: &[(f32, [u8; 4])],
    interval: Option<std::ops::Range<f32>>,
) -> io::Result<()> {
    if stops.len() < 2 {
        return Ok(());
    }
    // Clamp endpoint hard stops to the color on the inside of the interval.
    let mut stops = stops;
    while stops.len() > 1 && stops[1].0 == 0. {
        stops = &stops[1..];
    }
    while stops.len() > 1 && stops[stops.len() - 2].0 == 1. {
        stops = &stops[..stops.len() - 1];
    }
    let first = stops[0].1;
    let last = stops[stops.len() - 1].1;
    let mut colors = Vec::with_capacity(stops.len() + 2);
    let mut alpha = Vec::new();
    let varying = stops.iter().any(|(_, c)| c[3] != first[3]);
    let mut add = |t, [r, g, b, a]: [u8; 4]| {
        colors.push((t, paint::Color::Rgb(r, g, b)));
        if varying {
            alpha.push((t, paint::Color::Gray(a)));
        }
    };
    if stops[0].0 > 0. {
        add(0., first)
    }
    for &(t, c) in stops {
        add(t, c)
    }
    if stops[stops.len() - 1].0 < 1. {
        add(1., last)
    }
    let mut register = |stops: &[_]| match &interval {
        Some(range) => page.register_repeating_gradient(shape, range.clone(), stops),
        None => page.register_gradient(shape, stops),
    };
    let color = register(&colors)?;
    let mut params = Transparency::default();
    if varying {
        let alpha = register(&alpha)?;
        let bounds = path.bounds();
        page.begin_group(PageBox::new(
            bounds.left(),
            bounds.top(),
            bounds.right(),
            bounds.bottom(),
        ))?;
        page.fill_gradient(alpha, path, FillRule::NonZero)?;
        params.mask = Some((
            page.end_group(Default::default())?,
            yuba::MaskType::Luminosity,
        ));
    } else if first[3] != 255 {
        params.fill = Some(f32::from(first[3]) / 255.);
    }
    page.content().save_state().transform([
        transform.sx,
        transform.ky,
        transform.kx,
        transform.sy,
        transform.tx,
        transform.ty,
    ]);
    let draw = |p: &mut yuba::Page<'_, W>| p.fill_gradient(color, path, FillRule::NonZero);
    let result = if varying || first[3] != 255 {
        page.with_transparency(params, draw)
    } else {
        draw(page)
    };
    page.content().restore_state();
    result
}
