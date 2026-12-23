//! Opaque CSS sweeps for renderers with unreliable mesh rasterization.
use std::io::Write;
use yuba::{
    Page,
    geom::Path,
    paint::{self, FillRule},
};

struct Band {
    start: f32,
    rgb: [u8; 3],
}

/// Paint an opaque, non-repeating sweep in the current user space.
/// Angles start on the positive X axis and increase towards positive Y.
/// Returns false without painting when a native shading is needed.
pub fn fill_opaque_sweep<W: Write>(
    page: &mut Page<'_, W>,
    path: &Path,
    [cx, cy, angle]: [f32; 3],
    stops: impl IntoIterator<Item = (f32, [u8; 4])>,
) -> bool {
    let mut stops = stops.into_iter();
    let Some((mut start, mut color)) = stops.next() else {
        return false;
    };
    if start != 0. || color[3] != 255 || !angle.is_finite() {
        return false;
    }
    let mut bands = Vec::new();
    for (end, next) in stops {
        if !(start..=1.).contains(&end) || next[3] != 255 {
            return false;
        }
        if start < end {
            let delta = (0..3).map(|k| color[k].abs_diff(next[k])).max().unwrap();
            // At most one level of quantization error in each RGB channel.
            let steps = usize::from(delta).div_ceil(2).max(1);
            // Avoid amplifying a long stop list. Large ramps stay on the
            // compact mesh path, with no truncation of authored stops.
            if bands.len() + steps > 1024 {
                return false;
            }
            for i in 0..steps {
                let t = (i as f32 + 0.5) / steps as f32;
                let rgb = std::array::from_fn(|k| {
                    let a = f32::from(color[k]);
                    (a + (f32::from(next[k]) - a) * t).round() as u8
                });
                bands.push(Band {
                    start: start + (end - start) * (i as f32 / steps as f32),
                    rgb,
                });
            }
        }
        start = end;
        color = next;
    }
    if start != 1. || bands.is_empty() {
        return false;
    }
    let b = path.bounds();
    let dx = (b.left() - cx).abs().max((b.right() - cx).abs());
    let dy = (b.top() - cy).abs().max((b.bottom() - cy).abs());
    // Chords span at most 1/8 turn and must stay outside the clip.
    let radius = dx.hypot(dy) * 1.1;
    if !(radius + cx.abs().max(cy.abs())).is_finite() {
        return false;
    }
    let c = page.content();
    c.save_state();
    paint::clip_path(c, path, FillRule::NonZero);
    let base = angle.rem_euclid(360.).to_radians();
    // Lay a solid base under the fan. Extend each band beneath its
    // successors so antialiasing blends neighboring colors, never paper.
    let [r, g, b0] = bands[0].rgb.map(|v| f32::from(v) / 255.);
    c.set_fill_rgb(r, g, b0)
        .rect(b.left(), b.top(), b.width(), b.height())
        .fill_nonzero();
    for (i, band) in bands.iter().enumerate().skip(1) {
        let from = band.start;
        let end = (bands.get(i + 1).map_or(1.0, |b| b.start) + 1. / 64.).min(1.);
        let [r, g, b] = band.rgb.map(|v| f32::from(v) / 255.);
        c.set_fill_rgb(r, g, b).move_to(cx, cy);
        let steps = ((end - from) * 8.).ceil().max(1.) as usize;
        for i in 0..=steps {
            let turn = if i == steps {
                end
            } else {
                from + (end - from) * (i as f32 / steps as f32)
            };
            let (sin, cos) = (base + turn.rem_euclid(1.) * std::f32::consts::TAU).sin_cos();
            c.line_to(cx + radius * cos, cy + radius * sin);
        }
        c.close_path().fill_nonzero();
    }
    c.restore_state();
    true
}
