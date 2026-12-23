//! Page-local drawing targets. Errors are sticky until the dispatcher hands
//! the page back to the writer. No display list or previous page is retained.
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

// Solid sectors need no color interpolation. Plain paths also avoid
// renderer differences on Coons patches with one collapsed edge.
fn sector_radius(path: &Path, [cx, cy]: [f32; 2], stops: &[(f32, [u8; 4])]) -> Option<f32> {
    if stops.first()?.0 != 0.
        || stops.last()?.0 != 1.
        || !stops
            .windows(2)
            .all(|p| p[0].0 == p[1].0 || (p[0].0 < p[1].0 && p[0].1 == p[1].1))
    {
        return None;
    }
    let bounds = path.bounds();
    let dx = (bounds.left() - cx).abs().max((bounds.right() - cx).abs());
    let dy = (bounds.top() - cy).abs().max((bounds.bottom() - cy).abs());
    let radius = dx.hypot(dy) * 1.1;
    (radius + cx.abs().max(cy.abs()))
        .is_finite()
        .then_some(radius)
}

pub type Mark = yuba::ContentId;
pub trait Surface<'doc> {
    fn start_margins(&mut self) {}
    fn begin_span(&mut self) -> Option<Mark>;
    fn end_span(&mut self);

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
            mark = Some(s.page.begin_deferred_tag()?);
            s.marked = true;
            Ok(())
        });
        mark
    }
    fn end_span(&mut self) {
        self.marked = false;
        self.apply(|s| s.page.end_mark());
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
            if let Some(radius) = sector_radius(path, [cx, cy], &stops) {
                self.clip(path, FillRule::NonZero);
                for pair in stops.windows(2) {
                    let (from, color) = pair[0];
                    let to = pair[1].0;
                    if from == to {
                        continue;
                    }
                    let mut sector = yuba::geom::PathBuilder::new();
                    sector.move_to(cx, cy);
                    // Eight chords per turn stay outside the clip even at
                    // their midpoints with the radius inflated by 10%.
                    let steps = ((to - from) * 8.).ceil() as usize;
                    for i in 0..=steps {
                        let turn = if i == steps {
                            to
                        } else {
                            from + (to - from) * i as f32 / steps as f32
                        };
                        let (sin, cos) = (angle + turn * std::f32::consts::TAU).sin_cos();
                        sector.line_to(cx + radius * sin, cy - radius * cos);
                    }
                    sector.close();
                    if let Some(wedge) = sector.finish() {
                        self.fill(&wedge, color);
                    }
                }
                self.pop();
                return;
            }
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
            let tree = crate::svg::pdf_tree(tree)?;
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
