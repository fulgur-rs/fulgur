#![cfg(target_os = "linux")]

use std::process::Command;

#[test]
fn transition_hints_move_the_halfway_color() {
    let dir = tempfile::tempdir().unwrap();
    let html = dir.path().join("input.html");
    let pdf = dir.path().join("output.pdf");
    let gradients = [
        "linear-gradient(to right,black,white)",
        "linear-gradient(to right,black,25%,white)",
        "linear-gradient(to right,black,50%,white)",
        "linear-gradient(to right,black,75%,white)",
        "radial-gradient(circle 400px at 0 50%,black,100px,white)",
        "repeating-linear-gradient(to right,black 0%,12.5%,white 50%)",
        "conic-gradient(from 0deg at 50% 50%,black,90deg,white)",
    ];
    let mut source = String::from(
        "<style>@page{size:400px 280px;margin:0}body{margin:0}div{width:400px;height:40px}</style>",
    );
    for gradient in gradients {
        source.push_str(&format!("<div style='background:{gradient}'></div>"));
    }
    std::fs::write(&html, source).unwrap();
    assert!(
        Command::new(env!("CARGO_BIN_EXE_fulgur-dev"))
            .args(["render", "--engine", "raikiri"])
            .arg(html)
            .arg("-o")
            .arg(&pdf)
            .status()
            .unwrap()
            .success()
    );
    let raster = Command::new("pdftocairo")
        .args(["-png", "-singlefile", "-r", "96"])
        .arg(pdf)
        .arg("-")
        .output()
        .unwrap();
    assert!(raster.status.success());
    let image = image::load_from_memory(&raster.stdout).unwrap().to_rgb8();
    // At 96 dpi, allow four levels for pixel centers, shading and rounding.
    let check = |x, y, expected: u8| {
        let pixel = image.get_pixel(x, y);
        assert!(
            pixel.0.iter().all(|v| v.abs_diff(expected) <= 4),
            "({x},{y}): {pixel:?}, expected {expected}"
        );
    };
    for (row, values) in [
        [64, 128, 191],
        [128, 180, 221],
        [64, 128, 191],
        [9, 48, 128],
    ]
    .into_iter()
    .enumerate()
    {
        for (x, value) in [100, 200, 300].into_iter().zip(values) {
            check(x, row as u32 * 40 + 20, value);
        }
    }
    check(100, 180, 128);
    check(50, 220, 128);
    check(250, 220, 128);
    check(300, 260, 128);
}

#[test]
fn opaque_sweep_has_no_gaps_in_either_backend() {
    let dir = tempfile::tempdir().unwrap();
    let html = dir.path().join("sweep.html");
    std::fs::write(&html, "<style>@page{size:200px 200px;margin:0}body{margin:0}div{width:200px;height:200px;background:conic-gradient(from 90deg,red,blue 50%,red 50%,blue)}</style><div></div>").unwrap();
    for engine in ["raikiri", "blitz"] {
        let pdf = dir.path().join(format!("{engine}.pdf"));
        assert!(
            Command::new(env!("CARGO_BIN_EXE_fulgur-dev"))
                .args(["render", "--engine", engine])
                .arg(&html)
                .arg("-o")
                .arg(&pdf)
                .status()
                .unwrap()
                .success()
        );
        let output = Command::new("pdftocairo")
            .args(["-png", "-singlefile", "-r", "96"])
            .arg(pdf)
            .arg("-")
            .output()
            .unwrap();
        assert!(output.status.success());
        let image = image::load_from_memory(&output.stdout).unwrap().to_rgb8();
        assert_eq!(image.dimensions(), (200, 200));
        for (x, y, pixel) in image.enumerate_pixels() {
            assert!(pixel[1] <= 2, "{engine} gap at ({x},{y}): {pixel:?}");
            let dx = x as f32 + 0.5 - 100.;
            let dy = y as f32 + 0.5 - 100.;
            if dx.hypot(dy) > 40. && dy.abs() > 2. {
                let t = (dy.atan2(dx) / std::f32::consts::PI).rem_euclid(1.);
                let blue = (255. * t).round() as u8;
                assert!(
                    pixel[2].abs_diff(blue) <= 5 && pixel[0].abs_diff(255 - blue) <= 5,
                    "{engine} at ({x},{y}): {pixel:?}, expected blue {blue}"
                );
            }
        }
    }
}
