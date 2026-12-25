//! Solid CSS strokes used by borders, column rules and text decorations.
use crate::draw_primitives::Canvas;
use std::io::{self, Write};
use yuba::{geom::Path, paint};

#[derive(Clone, Copy, Debug)]
pub struct Stroke {
    pub rgb: [u8; 3],
    pub width: f32,
    pub opacity: yuba::geom::NormalizedF32,
    pub dash: Option<[f32; 2]>,
    pub round: bool,
}

impl Stroke {
    pub fn new([r, g, b, a]: [u8; 4], width: f32) -> Self {
        Self {
            rgb: [r, g, b],
            width,
            opacity: yuba::geom::NormalizedF32::new(f32::from(a) / 255.).unwrap(),
            dash: None,
            round: false,
        }
    }

    pub fn dashed(self, on: f32, off: f32) -> Self {
        Self {
            dash: Some([on, off]),
            ..self
        }
    }

    pub fn dotted(self) -> Self {
        Self {
            round: true,
            ..self.dashed(0., 2. * self.width)
        }
    }
}

pub(crate) trait StrokeTarget {
    fn stroke(&mut self, path: &Path, line: Stroke);
}

pub(crate) struct PageStrokes<'a, 'doc, W: Write> {
    page: &'a mut yuba::Page<'doc, W>,
    result: io::Result<()>,
}

impl<'a, 'doc, W: Write> PageStrokes<'a, 'doc, W> {
    pub fn draw(page: &'a mut yuba::Page<'doc, W>, draw: impl FnOnce(&mut Self)) -> io::Result<()> {
        let mut target = Self {
            page,
            result: Ok(()),
        };
        draw(&mut target);
        target.result
    }
}

impl<W: Write> StrokeTarget for PageStrokes<'_, '_, W> {
    fn stroke(&mut self, path: &Path, line: Stroke) {
        if self.result.is_err() {
            return;
        }
        let [r, g, b] = line.rgb;
        let style = paint::Stroke {
            color: paint::Color::Rgb(r, g, b),
            width: line.width,
            cap: if line.round {
                paint::LineCap::Round
            } else {
                paint::LineCap::Butt
            },
            dash: line.dash.map(Vec::from).unwrap_or_default(),
            ..Default::default()
        };
        let draw = |p: &mut yuba::Page<'_, W>| paint::stroke_path(p.content(), path, &style);
        self.result = if line.opacity.get() == 1. {
            draw(self.page)
        } else {
            self.page.with_transparency(
                yuba::Transparency {
                    stroke: Some(line.opacity.get()),
                    ..Default::default()
                },
                draw,
            )
        };
    }
}

impl StrokeTarget for Canvas<'_, '_> {
    fn stroke(&mut self, path: &Path, line: Stroke) {
        self.surface.line(path, line);
    }
}
