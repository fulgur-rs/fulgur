use super::{LinkTargets, RootSpace};
use fulgur_core::units::PX_TO_PT;
use percent_encoding::percent_decode_str;
use raikiri_html::{
    NodeId, NodeKind, Page, PaintRect, PositionedGlyphRun, computed::ComputedDisplay,
};
use yuba::geom::{Point, Rect};

/// Where a link on a page points.
pub(crate) enum Href {
    /// An anchor of the document itself, by its percent-decoded name.
    Internal(String),
    /// Any other URL.
    External(String),
}

/// One clickable area of a link on the PDF page, in pt.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Area {
    /// An area whose sides follow the page axes.
    Rect(Rect),
    /// An area that a rotation or skew turned off the page axes.
    Quad([Point; 4]),
}

impl Area {
    pub(crate) fn corners(self) -> [Point; 4] {
        match self {
            Self::Rect(r) => [
                Point::from_xy(r.left(), r.bottom()),
                Point::from_xy(r.right(), r.bottom()),
                Point::from_xy(r.right(), r.top()),
                Point::from_xy(r.left(), r.top()),
            ],
            Self::Quad(q) => q,
        }
    }
}

/// One link of a page: its `<a>` element, its target, and its areas on the
/// PDF page.
pub(crate) struct PageLink {
    pub(crate) owner: NodeId,
    pub(crate) tag: Option<std::num::NonZeroUsize>,
    pub(crate) href: Href,
    pub(crate) areas: Vec<Area>,
}

fn href(base_url: Option<&url::Url>, document_url: &url::Url, href: &str) -> Option<Href> {
    let uri = base_url
        .map_or_else(|| url::Url::parse(href), |base| base.join(href))
        .ok()?;
    if let Some(fragment) = uri.fragment() {
        let mut original_url = document_url.clone();
        original_url.set_fragment(None);
        let mut target_url = uri.clone();
        target_url.set_fragment(None);
        if original_url == target_url {
            let name = percent_decode_str(fragment).decode_utf8().ok()?;
            return Some(Href::Internal(name.into_owned()));
        }
    }
    Some(Href::External(uri.into()))
}

/// Where a page's links land on the PDF page: `page` itself, or a running
/// element layout drawn at `origin` and clipped to a margin box.
#[derive(Clone, Copy)]
pub(crate) struct Placement {
    pub(crate) origin: (f32, f32),
    pub(crate) clip: Option<PaintRect>,
}

impl Placement {
    pub(crate) const PAGE: Self = Self {
        origin: (0.0, 0.0),
        clip: None,
    };

    /// A paint-space quad (corners top-left, top-right, bottom-right,
    /// bottom-left of its layout rectangle, in CSS px) moved to the PDF page
    /// and converted to pt. A quad whose sides follow the page axes is cut
    /// to the clip; one turned off the axes is kept whole when the clip
    /// leaves it whole, and otherwise becomes the bounding box of its
    /// visible part. `None` when nothing of it is visible.
    fn place(self, corners: [(f32, f32); 4]) -> Option<Area> {
        if !corners
            .iter()
            .all(|corner| corner.0.is_finite() && corner.1.is_finite())
        {
            return None;
        }
        let corners = corners.map(|(x, y)| (x + self.origin.0, y + self.origin.1));
        let [c0, c1, c2, c3] = corners;
        let xs = corners.map(|corner| corner.0);
        let ys = corners.map(|corner| corner.1);
        let (x0, x1) = (
            xs.into_iter().fold(f32::INFINITY, f32::min),
            xs.into_iter().fold(f32::NEG_INFINITY, f32::max),
        );
        let (y0, y1) = (
            ys.into_iter().fold(f32::INFINITY, f32::min),
            ys.into_iter().fold(f32::NEG_INFINITY, f32::max),
        );
        let bounds = PaintRect::new(x0, y0, x1 - x0, y1 - y0);
        // Translations, scales and quarter turns keep the sides on the axes.
        let axis_aligned = (c0.1 == c1.1 && c2.1 == c3.1 && c0.0 == c3.0 && c1.0 == c2.0)
            || (c0.0 == c1.0 && c2.0 == c3.0 && c0.1 == c3.1 && c1.1 == c2.1);
        if axis_aligned {
            let rect = self.cut(bounds)?;
            return Rect::from_xywh(
                rect.x * PX_TO_PT,
                rect.y * PX_TO_PT,
                rect.width * PX_TO_PT,
                rect.height * PX_TO_PT,
            )
            .map(Area::Rect);
        }
        self.cut(bounds)?;
        if let Some(clip) = self.clip {
            let inside = x0 >= clip.x
                && y0 >= clip.y
                && x1 <= clip.x + clip.width
                && y1 <= clip.y + clip.height;
            if !inside {
                // QuadPoints cannot follow a clip that cuts into the turned
                // area, so the area becomes the bounding box of the part of
                // the quad inside the clip.
                let visible = clip_polygon(&corners, clip);
                return bounding_rect(&visible)
                    .and_then(|rect| self.cut(rect))
                    .and_then(|rect| {
                        Rect::from_xywh(
                            rect.x * PX_TO_PT,
                            rect.y * PX_TO_PT,
                            rect.width * PX_TO_PT,
                            rect.height * PX_TO_PT,
                        )
                    })
                    .map(Area::Rect);
            }
        }
        // QuadPoints start at the bottom-left of the area and go counter-
        // clockwise. The layout rectangle's
        // bottom edge runs from its bottom-left to its bottom-right corner.
        // A reflection reverses the winding, so its visual bottom-left is
        // the layout rectangle's bottom-right corner.
        let order = if signed_area(&[c3, c2, c1, c0]) > 0.0 {
            [c2, c3, c0, c1]
        } else {
            [c3, c2, c1, c0]
        };
        Some(Area::Quad(
            order.map(|(x, y)| Point::from_xy(x * PX_TO_PT, y * PX_TO_PT)),
        ))
    }

    /// `quad` cut to the clip, `None` when nothing of it is visible.
    fn cut(self, quad: PaintRect) -> Option<PaintRect> {
        let mut x0 = quad.x;
        let mut y0 = quad.y;
        let mut x1 = x0 + quad.width;
        let mut y1 = y0 + quad.height;
        if let Some(clip) = self.clip {
            x0 = x0.max(clip.x);
            y0 = y0.max(clip.y);
            x1 = x1.min(clip.x + clip.width);
            y1 = y1.min(clip.y + clip.height);
        }
        (x1 > x0 && y1 > y0).then(|| PaintRect::new(x0, y0, x1 - x0, y1 - y0))
    }
}

/// Twice the signed area of `polygon` (shoelace formula); negative when
/// its corners run counter-clockwise on the page (Y-down).
fn signed_area(polygon: &[(f32, f32)]) -> f32 {
    let mut area = 0.0;
    for (i, &(x0, y0)) in polygon.iter().enumerate() {
        let (x1, y1) = polygon[(i + 1) % polygon.len()];
        area += x0 * y1 - x1 * y0;
    }
    area
}

/// The part of the convex `polygon` inside `clip` (Sutherland-Hodgman).
fn clip_polygon(polygon: &[(f32, f32)], clip: PaintRect) -> Vec<(f32, f32)> {
    // Each clip edge as (vertical, limit, keeps the side above the limit).
    let edges = [
        (true, clip.x, true),
        (true, clip.x + clip.width, false),
        (false, clip.y, true),
        (false, clip.y + clip.height, false),
    ];
    let mut points = polygon.to_vec();
    for (vertical, limit, lower) in edges {
        let axis = |p: (f32, f32)| if vertical { p.0 } else { p.1 };
        let inside = |p: (f32, f32)| {
            if lower {
                axis(p) >= limit
            } else {
                axis(p) <= limit
            }
        };
        let mut kept = Vec::with_capacity(points.len() + 1);
        for (i, &current) in points.iter().enumerate() {
            let previous = points[(i + points.len() - 1) % points.len()];
            if inside(current) != inside(previous) {
                let t = (limit - axis(previous)) / (axis(current) - axis(previous));
                kept.push((
                    previous.0 + t * (current.0 - previous.0),
                    previous.1 + t * (current.1 - previous.1),
                ));
            }
            if inside(current) {
                kept.push(current);
            }
        }
        points = kept;
        if points.is_empty() {
            break;
        }
    }
    points
}

/// The bounding box of `points`, `None` when it has no area.
fn bounding_rect(points: &[(f32, f32)]) -> Option<PaintRect> {
    let x0 = points.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
    let y0 = points.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
    let x1 = points.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max);
    let y1 = points.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);
    (x1 > x0 && y1 > y0).then(|| PaintRect::new(x0, y0, x1 - x0, y1 - y0))
}

/// `corners` moved by the root element's transform `space`, `None` when the
/// root is not rendered.
fn through(space: RootSpace, corners: [(f32, f32); 4]) -> Option<[(f32, f32); 4]> {
    let [c0, c1, c2, c3] = corners;
    Some([
        space.apply(c0)?,
        space.apply(c1)?,
        space.apply(c2)?,
        space.apply(c3)?,
    ])
}

// An inline wrapper does not establish the percentage padding basis.
fn link_block(page: &Page<'_>, mut id: NodeId) -> Option<NodeId> {
    let dom = page.dom();
    loop {
        id = dom.parent(id)?;
        match page.computed(id)?.display {
            ComputedDisplay::Block => return Some(id),
            ComputedDisplay::Inline => continue,
            _ => return None,
        }
    }
}

// Scan at most once per page, and only for decorated text links. Keep
// their fragments and containing blocks, not every painted box.
type LinkBoxes<'a> = std::collections::HashMap<NodeId, Option<raikiri_html::Fragment<'a>>>;

fn link_boxes<'a>(
    page: &Page<'a>,
    lines: &std::collections::HashMap<NodeId, LineExtents>,
) -> LinkBoxes<'a> {
    let parents: std::collections::HashSet<_> = lines
        .keys()
        .filter_map(|&id| link_block(page, id))
        .collect();
    let mut boxes = LinkBoxes::new();
    for f in page.fragments() {
        if lines.contains_key(&f.node()) || parents.contains(&f.node()) {
            // Multiple placements cannot be matched by node alone.
            boxes
                .entry(f.node())
                .and_modify(|entry| *entry = None)
                .or_insert(Some(f));
        }
    }
    boxes
}

// Text fragments can span the whole line box, including unrelated
// siblings. For simple inline links match each line to the positioned
// text and narrow only the inline axis. Keep layout geometry for boxes,
// images, transformed text and ambiguous matches.
#[derive(Default)]
struct LineExtents {
    lines: Vec<(f32, f32, f32)>,
    vertical: bool,
    unsupported: bool,
}

impl LineExtents {
    fn add(&mut self, run: &PositionedGlyphRun<'_>, icon: Option<PaintRect>) {
        if run.transform.is_some() || (!self.lines.is_empty() && self.vertical != run.vertical) {
            self.unsupported = true;
            return;
        }
        self.vertical = run.vertical;
        let (x, y) = run.origin;
        let (inline, block) = if run.vertical {
            (run.inline_min(), x)
        } else {
            (x, y)
        };
        if run.advance <= 0. {
            return;
        }
        let mut start = inline;
        let mut end = inline + run.advance;
        if let Some(rect) = icon {
            let (pos, size) = if run.vertical {
                (rect.y, rect.height)
            } else {
                (rect.x, rect.width)
            };
            start = start.min(pos);
            end = end.max(pos + size);
        }
        if let Some((baseline, left, right)) = self.lines.last_mut()
            && *baseline == block
        {
            *left = left.min(start);
            *right = right.max(end);
        } else {
            self.lines.push((block, start, end));
        }
    }

    fn narrow<'a>(
        &self,
        quads: &mut [[(f32, f32); 4]],
        style: &super::ComputedValues,
        geometry: impl FnOnce() -> Option<(raikiri_html::Fragment<'a>, Option<f32>)>,
    ) {
        use super::ComputedLengthPercentageOrCalc::Px;
        use raikiri_style::ComputedPadding::Linear;
        if self.unsupported || self.lines.len() != quads.len() {
            return;
        }
        let border = super::border::widths(style);
        let (padding, before, after) = if self.vertical {
            (
                (&style.padding.top, &style.padding.bottom),
                border.top,
                border.bottom,
            )
        } else {
            (
                (&style.padding.left, &style.padding.right),
                border.left,
                border.right,
            )
        };
        let plain =
            matches!(padding, (Linear(Px(0.)), Linear(Px(0.)))) && before == 0. && after == 0.;
        let (start, end, sliced) = if plain {
            (0., 0., None)
        } else {
            let Some((f, basis)) = geometry() else { return };
            let (a, b) = match padding {
                (Linear(Px(a)), Linear(Px(b))) => (*a, *b),
                _ if !self.vertical && f.content_rect().is_some() => {
                    let pad = super::padding(style, f.paint_rect(), f.content_rect());
                    (pad.left, pad.right)
                }
                // Split inlines have no single content rectangle. Vertical
                // insets in the projected rectangle can use the column width
                // even when layout used the containing block's inline size.
                (a, b) => {
                    let Some(basis) = basis else { return };
                    (a.resolve(basis), b.resolve(basis))
                }
            };
            let sliced = (style.box_decoration_break
                != raikiri_style::property::BoxDecorationBreak::Clone)
                .then_some((
                    f.is_first_fragment().unwrap_or(true),
                    f.is_last_fragment().unwrap_or(true),
                ));
            (a.max(0.) + before, b.max(0.) + after, sliced)
        };
        let count = quads.len();
        for (i, (quad, &(baseline, first, last))) in quads.iter_mut().zip(&self.lines).enumerate() {
            let (start, end) = if let Some((first, last)) = sliced {
                let cut = super::Slice::line_piece(style, first && i == 0, last && i + 1 == count);
                (
                    if cut.left { 0. } else { start },
                    if cut.right { 0. } else { end },
                )
            } else {
                (start, end)
            };
            let [a, b, c, d] = *quad;
            if a.1 != b.1 || c.1 != d.1 || a.0 != d.0 || b.0 != c.0 {
                continue;
            }
            let (min, max, near, far) = if self.vertical {
                (a.1, c.1, a.0, c.0)
            } else {
                (a.0, c.0, a.1, c.1)
            };
            if near <= baseline && baseline <= far && min <= first && last <= max {
                let first = (first - start).max(min);
                let last = (last + end).min(max);
                if self.vertical {
                    quad[0].1 = first;
                    quad[1].1 = first;
                    quad[2].1 = last;
                    quad[3].1 = last;
                } else {
                    quad[0].0 = first;
                    quad[3].0 = first;
                    quad[1].0 = last;
                    quad[2].0 = last;
                }
            }
        }
    }
}

/// The links of `page` that have a target and a visible area once placed.
/// `space` is the root element's transform, which moves the areas of a page
/// that the painter draws through it.
pub(crate) fn links(
    page: &Page<'_>,
    placement: Placement,
    space: RootSpace,
    targets: &LinkTargets<'_>,
    runs: &[PositionedGlyphRun<'_>],
    events: &[raikiri_html::PaintEvent<'_>],
) -> impl Iterator<Item = PageLink> {
    let mut links = page.links().peekable();
    let dom = page.dom();
    let mut extents = std::collections::HashMap::<NodeId, LineExtents>::new();
    if links.peek().is_some() {
        // Pseudo-elements (including generated images) are absent from the DOM.
        // Include their boxes only on the line on which they were painted.
        let mut icons = std::collections::HashMap::new();
        for event in events {
            if let raikiri_html::PaintEvent::GeneratedBox(b) = event
                && dom.local_name(b.owner) == Some("a")
            {
                icons
                    .entry((b.owner, b.line))
                    .and_modify(|rect: &mut PaintRect| {
                        let right = (rect.x + rect.width).max(b.rect.x + b.rect.width);
                        let bottom = (rect.y + rect.height).max(b.rect.y + b.rect.height);
                        rect.x = rect.x.min(b.rect.x);
                        rect.y = rect.y.min(b.rect.y);
                        rect.width = right - rect.x;
                        rect.height = bottom - rect.y;
                    })
                    .or_insert(b.rect);
            }
        }
        for run in runs {
            if let Some(owner) = super::text_clip::run_element(dom, run)
                && dom.local_name(owner) == Some("a")
            {
                extents
                    .entry(owner)
                    .or_default()
                    .add(run, icons.get(&(owner, run.line)).copied());
            }
        }
    }
    let mut boxes = None;
    links.filter_map(move |mut link| {
        if let Some(extent) = extents.get(&link.owner)
            && let Some(style) = page.computed(link.owner)
            && style.display == ComputedDisplay::Inline
            && dom
                .children(link.owner)
                .all(|n| dom.kind(n) == Some(NodeKind::Text) || dom.local_name(n) == Some("br"))
        {
            extent.narrow(&mut link.paint_quads, style, || {
                let boxes = boxes.get_or_insert_with(|| link_boxes(page, &extents));
                let f = boxes.get(&link.owner).copied().flatten()?;
                let basis = link_block(page, link.owner).and_then(|parent| {
                    let rect = boxes.get(&parent).copied().flatten()?.content_rect()?;
                    Some(if extent.vertical {
                        rect.height
                    } else {
                        rect.width
                    })
                });
                Some((f, basis))
            });
        }
        if link.target.is_empty() {
            return None;
        }
        let href = href(targets.base_url, targets.document_url, link.target)?;
        // The areas where the painter draws the link's content, moved by
        // relative offsets and transforms.
        let areas: Vec<Area> = link
            .paint_quads
            .iter()
            .filter_map(|corners| placement.place(through(space, *corners)?))
            .collect();
        (!areas.is_empty()).then_some(PageLink {
            owner: link.owner,
            tag: None,
            href,
            areas,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::{Area, Placement};
    use fulgur_core::units::PX_TO_PT;
    use raikiri_html::PaintRect;
    use yuba::geom::{Point, Rect};

    fn rect(x: f32, y: f32, width: f32, height: f32) -> PaintRect {
        PaintRect::new(x, y, width, height)
    }

    fn corners(x: f32, y: f32, width: f32, height: f32) -> [(f32, f32); 4] {
        [
            (x, y),
            (x + width, y),
            (x + width, y + height),
            (x, y + height),
        ]
    }

    fn pt_rect(x: f32, y: f32, width: f32, height: f32) -> Area {
        Area::Rect(
            Rect::from_xywh(
                x * PX_TO_PT,
                y * PX_TO_PT,
                width * PX_TO_PT,
                height * PX_TO_PT,
            )
            .unwrap(),
        )
    }

    #[test]
    fn placed_quads_move_by_the_origin_and_are_cut_to_the_clip() {
        let placement = Placement {
            origin: (10.0, 20.0),
            clip: Some(rect(0.0, 0.0, 40.0, 30.0)),
        };
        assert!(
            placement.place(corners(5.0, 5.0, 50.0, 50.0)) == Some(pt_rect(15.0, 25.0, 25.0, 5.0))
        );
        assert!(placement.place(corners(40.0, 0.0, 10.0, 10.0)).is_none());
        assert!(
            Placement::PAGE.place(corners(1.0, 2.0, 3.0, 4.0)) == Some(pt_rect(1.0, 2.0, 3.0, 4.0))
        );
        assert!(
            Placement::PAGE
                .place([(f32::NAN, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)])
                .is_none()
        );
        assert!(Placement::PAGE.place(corners(1.0, 2.0, 0.0, 4.0)).is_none());
    }

    // A quarter turn keeps the sides on the page axes, so the area stays a
    // rectangle: its bounding box.
    #[test]
    fn a_quarter_turn_gives_a_rectangle() {
        let turned = [(20.0, 0.0), (20.0, 20.0), (10.0, 20.0), (10.0, 0.0)];
        assert!(Placement::PAGE.place(turned) == Some(pt_rect(10.0, 0.0, 10.0, 20.0)));
    }

    // A rotation off the axes keeps its four corners, from the layout
    // rectangle's bottom-left corner counter-clockwise.
    #[test]
    fn a_rotation_off_the_axes_gives_a_quadrilateral() {
        let rotated = [(10.0, 0.0), (20.0, 10.0), (10.0, 20.0), (0.0, 10.0)];
        let point = |x: f32, y: f32| Point::from_xy(x * PX_TO_PT, y * PX_TO_PT);
        assert!(
            Placement::PAGE.place(rotated)
                == Some(Area::Quad([
                    point(0.0, 10.0),
                    point(10.0, 20.0),
                    point(20.0, 10.0),
                    point(10.0, 0.0),
                ]))
        );
        let clipped = Placement {
            origin: (0.0, 0.0),
            clip: Some(rect(30.0, 30.0, 10.0, 10.0)),
        };
        assert!(clipped.place(rotated).is_none());
        // A clip that cuts into the turned area gives the bounding box of
        // the visible part, so the click area stays inside the clip.
        let cut = Placement {
            origin: (0.0, 0.0),
            clip: Some(rect(0.0, 0.0, 15.0, 30.0)),
        };
        assert!(cut.place(rotated) == Some(pt_rect(0.0, 0.0, 15.0, 20.0)));
        // A clip that only meets an empty corner of the bounding box shows
        // nothing of the area.
        let corner = Placement {
            origin: (0.0, 0.0),
            clip: Some(rect(0.0, 0.0, 4.0, 4.0)),
        };
        assert!(corner.place(rotated).is_none());
        let around = Placement {
            origin: (0.0, 0.0),
            clip: Some(rect(0.0, 0.0, 20.0, 20.0)),
        };
        assert!(matches!(around.place(rotated), Some(Area::Quad(_))));
    }

    // A reflection reverses the winding of the corners, so the quad starts
    // at the layout rectangle's bottom-right corner to stay counter-clockwise.
    #[test]
    fn a_reflected_rotation_keeps_the_quad_winding() {
        let reflected = [(10.0, 0.0), (0.0, 10.0), (10.0, 20.0), (20.0, 10.0)];
        let point = |x: f32, y: f32| Point::from_xy(x * PX_TO_PT, y * PX_TO_PT);
        assert!(
            Placement::PAGE.place(reflected)
                == Some(Area::Quad([
                    point(10.0, 20.0),
                    point(20.0, 10.0),
                    point(10.0, 0.0),
                    point(0.0, 10.0),
                ]))
        );
    }
}
