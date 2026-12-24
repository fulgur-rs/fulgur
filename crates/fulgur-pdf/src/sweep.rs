//! Opaque CSS sweeps for renderers with unreliable mesh rasterization.
use std::io::Write;
use yuba::{Page, geom::Path, paint::FillRule};

struct Band {
    start: f32,
    rgb: [u8; 3],
}

/// Paint an opaque, non-repeating sweep in the current user space.
/// Angles start on the positive X axis and increase towards positive Y.
/// Returns `Ok(false)` without painting when a native shading is needed.
/// A rejected clip returns an error before the fan is painted.
pub fn fill_opaque_sweep<W: Write>(
    page: &mut Page<'_, W>,
    path: &Path,
    [cx, cy, angle]: [f32; 3],
    stops: impl IntoIterator<Item = (f32, [u8; 4])>,
) -> std::io::Result<bool> {
    let mut stops = stops.into_iter();
    let Some((mut start, mut color)) = stops.next() else {
        return Ok(false);
    };
    if start != 0. || color[3] != 255 || !angle.is_finite() {
        return Ok(false);
    }
    let mut bands = Vec::new();
    for (end, next) in stops {
        if !(start..=1.).contains(&end) || next[3] != 255 {
            return Ok(false);
        }
        if start < end {
            let delta = (0..3).map(|k| color[k].abs_diff(next[k])).max().unwrap();
            // At most one level of quantization error in each RGB channel.
            let steps = usize::from(delta).div_ceil(2).max(1);
            // Avoid amplifying a long stop list. Large ramps stay on the
            // compact mesh path, with no truncation of authored stops.
            if bands.len() + steps > 1024 {
                return Ok(false);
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
        return Ok(false);
    }
    let b = path.bounds();
    let dx = (b.left() - cx).abs().max((b.right() - cx).abs());
    let dy = (b.top() - cy).abs().max((b.bottom() - cy).abs());
    // Chords span at most 1/8 turn and must stay outside the clip.
    let radius = dx.hypot(dy) * 1.1;
    let extent = radius + cx.abs().max(cy.abs());
    if !extent.is_finite() {
        return Ok(false);
    }
    page.with_clip_path(path, FillRule::NonZero, |page| {
        // pdf-writer 0.14 cannot encode either sign of 2^31 reliably.
        // Use native shading when the generated fan could hit that value.
        // Check inside the scope so an invalid clip still returns its error.
        if extent.max(b.width()).max(b.height()) >= 2_147_483_648. {
            return Ok(false);
        }
        let c = page.content();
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
        Ok(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_sweeps_fall_back_without_leaking_graphics_state() -> std::io::Result<()> {
        let mut doc = yuba::Document::new(Vec::new())?;
        let mut page = doc.start_page(50., 50.)?;
        let path = yuba::geom::PathBuilder::from_rect(
            yuba::geom::Rect::from_xywh(0., 0., 50., 50.).unwrap(),
        );
        let white = [255; 4];
        let black = [0, 0, 0, 255];
        let ramp = [(0., white), (1., black)];
        for stops in [
            &[][..],
            &[(0.5, white), (1., black)],
            &[(0., white), (1., [0; 4])],
            &[(0., white), (0.5, black)],
        ] {
            assert!(!fill_opaque_sweep(
                &mut page,
                &path,
                [0.; 3],
                stops.iter().copied()
            )?);
        }
        let long = (0..=10).map(|i| (i as f32 / 10., if i % 2 == 0 { white } else { black }));
        assert!(!fill_opaque_sweep(&mut page, &path, [0.; 3], long)?);
        for x in [f32::MAX, -2_147_483_648., -1_073_741_824.] {
            assert!(!fill_opaque_sweep(&mut page, &path, [x, 0., 0.], ramp)?);
        }
        // The clip vertices fit, but the derived base rectangle width does not.
        let wide = yuba::geom::PathBuilder::from_rect(
            yuba::geom::Rect::from_ltrb(-1_073_741_824., 0., 1_073_741_824., 1.).unwrap(),
        );
        assert!(!fill_opaque_sweep(&mut page, &wide, [0.; 3], ramp)?);
        assert_eq!(page.content().state_nesting_depth(), 0);
        assert!(fill_opaque_sweep(&mut page, &path, [25., 25., 0.], ramp)?);
        page.finish()?;
        doc.finish()?;
        Ok(())
    }

    #[test]
    fn invalid_clip_is_not_a_shading_fallback() -> std::io::Result<()> {
        let mut doc = yuba::Document::new(Vec::new())?;
        let mut page = doc.start_page(50., 50.)?;
        let mut builder = yuba::geom::PathBuilder::new();
        builder.move_to(0., 0.);
        builder.line_to(-2_147_483_648., 1.);
        builder.line_to(1., 2.);
        builder.close();
        let path = builder.finish().unwrap();
        let stops = [(0., [255; 4]), (1., [0, 0, 0, 255])];
        let err = fill_opaque_sweep(&mut page, &path, [0.; 3], stops).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(page.content().state_nesting_depth(), 0);
        page.finish()?;
        doc.finish()?;
        Ok(())
    }
}
