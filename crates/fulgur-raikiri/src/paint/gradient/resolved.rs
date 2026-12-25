//! Keep geometry and CSS stops until the page's output path is known.
use super::*;
use std::io::{Result, Write};
use yuba::{Gradient, GradientId, GradientSpread, RgbaStop as Stop};

type GradientIds = (GradientId, Option<GradientId>);
pub(super) enum Domain {
    Full,
    Period(std::ops::Range<f32>),
}

pub(in crate::paint) struct Resolved {
    pub(super) shape: Gradient,
    pub(super) spread: GradientSpread,
    pub(super) transform: Transform,
    pub(super) stops: Vec<Stop>,
    pub(super) domain: Domain,
}

impl Resolved {
    pub(in crate::paint) fn supported(&self) -> bool {
        self.transform.invert().is_some()
            && self
                .stops
                .first()
                .is_some_and(|s| s.offset == NormalizedF32::ZERO)
            && self
                .stops
                .last()
                .is_some_and(|s| s.offset == NormalizedF32::ONE)
            && self.stops.windows(2).all(|w| {
                w[0].offset.get() < w[1].offset.get()
                    || (w[0].offset == w[1].offset
                        && w[0].offset != NormalizedF32::ZERO
                        && w[0].offset != NormalizedF32::ONE)
            })
    }
}

pub(super) enum Placement {
    Fill,
    Grid(tiling::Grid),
    Stroke(crate::paint::surface::Line),
}
pub(crate) struct Layer {
    pub(super) gradient: Resolved,
    pub(super) area: Area,
    pub(super) placement: Placement,
}
impl Resolved {
    /// SVG interpolates straight color and opacity separately. Its first
    /// and last stops can be inside the unit interval.
    pub(in crate::paint) fn for_svg(
        shape: Gradient,
        transform: Transform,
        spread: GradientSpread,
        source: impl ExactSizeIterator<Item = (NormalizedF32, CssColor)>,
    ) -> Option<Self> {
        let mut stops: Vec<Stop> = Vec::with_capacity(source.len() + 2);
        for (offset, c) in source {
            let color = [c.r, c.g, c.b, c.a];
            if stops.is_empty() && offset != NormalizedF32::ZERO {
                stops.push(Stop {
                    offset: NormalizedF32::ZERO,
                    color,
                });
            }
            if let Some(last) = stops.last_mut() {
                if offset == NormalizedF32::ZERO && last.offset == offset {
                    last.color = color;
                    continue;
                }
                if last.offset == NormalizedF32::ONE {
                    break;
                }
            }
            stops.push(Stop { offset, color });
        }
        let last = stops.last()?;
        if last.offset != NormalizedF32::ONE {
            stops.push(Stop {
                offset: NormalizedF32::ONE,
                color: last.color,
            });
        }
        if spread != GradientSpread::Pad
            && let Gradient::Radial([x, y, r, x1, y1, r1]) = shape
            && r1 == r
            && (r == 0. || (x, y) == (x1, y1))
        {
            return None;
        }
        let gradient = Resolved {
            shape,
            spread,
            transform,
            stops,
            domain: Domain::Full,
        };
        gradient.supported().then_some(gradient)
    }
}

impl Layer {
    pub(in crate::paint) fn for_path(
        gradient: Resolved,
        area: Area,
        stroke: Option<crate::paint::surface::Line>,
    ) -> Self {
        Self {
            gradient,
            area,
            placement: stroke.map_or(Placement::Fill, Placement::Stroke),
        }
    }

    pub(super) fn paint(self, surface: &mut Surface<'_>) {
        // Degenerate gradients can reduce to a constant. Avoid registering
        // a shading when the area can be painted directly.
        if matches!(self.placement, Placement::Fill)
            && let [a, b] = self.gradient.stops.as_slice()
            && a.color == b.color
            && let [r, g, b, 255] = a.color
        {
            let color = CssColor { r, g, b, a: 255 };
            match self.area {
                Area::Box(shape) => surface.solid_box(shape, None, color),
                Area::Outline(path, rule) => surface.fill_path(path, rule, color),
            }
        } else {
            surface.capture_gradient(Box::new(self));
        }
    }

    pub(crate) fn emit<W: Write>(
        self,
        page: &mut yuba::Page<'_, W>,
        ctm: yuba::geom::Transform,
    ) -> Result<()> {
        if let Gradient::Sweep(geometry) = self.gradient.shape
            && matches!(self.gradient.domain, Domain::Full)
            && matches!(self.placement, Placement::Fill)
            && self.gradient.transform == Transform::identity()
            && let Area::Box(bounds) = &self.area
            && let Some(path) = bounds.path()
            && fulgur_pdf::fill_opaque_sweep(
                page,
                &path,
                geometry,
                self.gradient
                    .stops
                    .iter()
                    .map(|s| (s.offset.get(), s.color)),
            )?
        {
            return Ok(());
        }
        let ids = self.gradient.register(page, || {
            let path = match &self.area {
                Area::Box(r) => {
                    return yuba::geom::Rect::from_xywh(r.x, r.y, r.width, r.height)
                        .ok_or_else(|| std::io::Error::other("invalid gradient dimensions"));
                }
                Area::Outline(path, _) => path,
            };
            Ok(match &self.placement {
                Placement::Stroke(line) => stroke_bounds(path, line.width, line.miter_limit)?,
                _ => path.bounds(),
            })
        })?;
        if let Placement::Stroke(line) = self.placement {
            let Area::Outline(path, _) = self.area else {
                return Err(std::io::Error::other("missing gradient stroke path"));
            };
            let stroke = line.style();
            return self.gradient.with_pattern(
                page,
                ids,
                ctm,
                || stroke_bounds(&path, stroke.width, stroke.miter_limit),
                |page, pattern| page.stroke_pattern(pattern, &path, &stroke),
            );
        }
        let Placement::Grid(grid) = &self.placement else {
            return self.draw_cell(page, ids);
        };
        grid.emit(page, ctm, |tile| self.draw_cell(tile, ids))
    }

    fn draw_cell<W: Write>(
        &self,
        page: &mut yuba::Page<'_, W>,
        (id, alpha): (GradientId, Option<GradientId>),
    ) -> Result<()> {
        use std::borrow::Cow;
        let (path, rule) = match &self.area {
            Area::Box(shape) => {
                let Some(path) = shape.path() else {
                    return Ok(());
                };
                (Cow::Owned(path), yuba::paint::FillRule::NonZero)
            }
            Area::Outline(path, rule) => (Cow::Borrowed(path.as_ref()), *rule),
        };
        let t = self.gradient.transform;
        let matrix = [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty];
        // The gradient transform affects the shading only. Map the clip
        // back into shading space so the box stays fixed.
        let inverse = t
            .invert()
            .ok_or_else(|| std::io::Error::other("singular shading transform"))?;
        let path = if t == Transform::identity() {
            path
        } else {
            Cow::Owned(
                path.into_owned()
                    .transform(inverse)
                    .ok_or_else(|| std::io::Error::other("invalid shading clip"))?,
            )
        };
        if path.bounds().width() <= 0. || path.bounds().height() <= 0. {
            return Ok(());
        }
        page.content().save_state().transform(matrix);
        if let Some(alpha) = alpha {
            let b = path.bounds();
            let bounds = yuba::PageBox::new(b.left(), b.top(), b.right(), b.bottom());
            page.begin_group(bounds)?;
            // Only the color pass clips the antialiased edge of the shape.
            let mask_area = yuba::geom::PathBuilder::from_rect(b);
            page.fill_gradient(alpha, &mask_area, rule)?;
            let mask = page.end_group(yuba::GroupOptions::default())?;
            // Poppler can cover the same pixel with adjacent mesh patches.
            // Apply the mask once to the assembled sweep. Repeating sweeps
            // use a function shading and need no extra group.
            let mesh = if matches!(self.gradient.shape, Gradient::Sweep(_))
                && matches!(self.gradient.domain, Domain::Full)
            {
                page.begin_group(bounds)?;
                page.fill_gradient(id, &path, rule)?;
                Some(page.end_group(yuba::GroupOptions {
                    isolated: false,
                    knockout: false,
                })?)
            } else {
                None
            };
            page.with_transparency(
                yuba::Transparency {
                    mask: Some((mask, yuba::MaskType::Luminosity)),
                    ..Default::default()
                },
                |p| match &mesh {
                    Some(mesh) => p.draw_group(mesh),
                    None => p.fill_gradient(id, &path, rule),
                },
            )?;
        } else if page.allows_transparency() && matches!(self.gradient.shape, Gradient::Sweep(_)) {
            // PDF/A-1 relies on the path clip alone for opaque sweeps.
            // Limit coverage at the mesh rim. Some viewers extend the mesh
            // by a full device pixel if only the path clip is present.
            let b = path.bounds();
            page.begin_group(yuba::PageBox::new(b.left(), b.top(), b.right(), b.bottom()))?;
            yuba::paint::fill_path(
                page.content(),
                &path,
                yuba::paint::Fill {
                    color: yuba::paint::Color::Gray(255),
                    rule,
                },
            )?;
            let mask = page.end_group(yuba::GroupOptions::default())?;
            page.with_transparency(
                yuba::Transparency {
                    mask: Some((mask, yuba::MaskType::Alpha)),
                    ..Default::default()
                },
                |p| p.fill_gradient(id, &path, rule),
            )?;
        } else {
            page.fill_gradient(id, &path, rule)?;
        }
        page.content().restore_state();
        Ok(())
    }
}

fn stroke_bounds(
    path: &yuba::geom::Path,
    width: f32,
    miter_limit: f32,
) -> Result<yuba::geom::Rect> {
    let b = path.bounds();
    let pad = width * miter_limit.max(2.) * 0.5;
    yuba::geom::Rect::from_ltrb(
        b.left() - pad,
        b.top() - pad,
        b.right() + pad,
        b.bottom() + pad,
    )
    .ok_or_else(|| std::io::Error::other("invalid gradient stroke bounds"))
}

impl Resolved {
    pub(in crate::paint) fn register<W: Write>(
        &self,
        page: &mut yuba::Page<'_, W>,
        bounds: impl FnOnce() -> Result<yuba::geom::Rect>,
    ) -> Result<GradientIds> {
        if let Domain::Period(interval) = &self.domain {
            return page.register_rgba_gradient(
                self.shape.interval(interval.clone()),
                &self.stops,
                GradientSpread::Repeat,
                None,
            );
        }
        let bounds = if self.spread == GradientSpread::Pad {
            None
        } else {
            let b = bounds()?;
            Some(
                self.transform
                    .invert()
                    .and_then(|inv| b.transform(inv))
                    .ok_or_else(|| std::io::Error::other("invalid repeating gradient bounds"))?,
            )
        };
        page.register_rgba_gradient(self.shape, &self.stops, self.spread, bounds)
    }

    pub(in crate::paint) fn with_pattern<W: Write>(
        &self,
        page: &mut yuba::Page<'_, W>,
        ids: GradientIds,
        ctm: yuba::geom::Transform,
        bounds: impl FnOnce() -> Result<yuba::geom::Rect>,
        draw: impl FnOnce(&mut yuba::Page<'_, W>, &yuba::Pattern) -> Result<()>,
    ) -> Result<()> {
        let local = self.transform;
        let pattern = page.gradient_pattern(ids.0, ctm.pre_concat(local))?;

        let Some(alpha) = ids.1 else {
            return draw(page, &pattern);
        };
        // A horizontal or vertical line can have a zero-area path box.
        // Cover joins and square caps, and let only the color pass
        // antialias the actual stroke boundary.
        let rect = bounds()?;
        page.begin_group(yuba::PageBox::new(
            rect.left(),
            rect.top(),
            rect.right(),
            rect.bottom(),
        ))?;
        let opacity = page.gradient_pattern(alpha, local)?;
        page.fill_pattern(
            &opacity,
            &yuba::geom::PathBuilder::from_rect(rect),
            yuba::paint::FillRule::NonZero,
        )?;
        let mask = page.end_group(yuba::GroupOptions::default())?;
        page.with_transparency(
            yuba::Transparency {
                mask: Some((mask, yuba::MaskType::Luminosity)),
                ..Default::default()
            },
            |page| draw(page, &pattern),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradient_coverage_uses_the_document_mask_space() -> Result<()> {
        let mut doc = yuba::Document::new(Vec::new())?;
        let gray = doc.register_icc_profile(yuba::SGRAY)?;
        doc.set_default_profile(gray)?;
        let shape = Gradient::Linear([0., 0., 100., 0.]);
        let gradient = Resolved::for_svg(
            shape,
            Transform::identity(),
            GradientSpread::Pad,
            [
                (
                    NormalizedF32::ZERO,
                    CssColor {
                        r: 42,
                        g: 23,
                        b: 7,
                        a: 64,
                    },
                ),
                (NormalizedF32::ONE, CssColor::BLACK),
            ]
            .into_iter(),
        )
        .unwrap();
        let mut page = doc.start_page(100., 100.)?;
        let (color, mask) = gradient.register(&mut page, || panic!("Pad needs no bounds"))?;
        use yuba::paint::Color::Rgb;
        assert_eq!(
            color,
            page.register_gradient(shape, &[(0., Rgb(42, 23, 7)), (1., Rgb(0, 0, 0))])?
        );
        assert_eq!(
            mask,
            Some(
                page.register_gradient(shape, &[(0., Rgb(64, 64, 64)), (1., Rgb(255, 255, 255))])?
            )
        );
        page.finish()?;
        doc.finish()?;
        Ok(())
    }
}
