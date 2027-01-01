//! ICC fixtures installed by Ghostscript on Ubuntu and Arch Linux.
pub fn profile(name: &str) -> String {
    let dir = std::env::var("FULGUR_GS_ICC_DIR").unwrap_or_else(|_| {
        [
            "/usr/share/color/icc/ghostscript",
            "/usr/share/ghostscript/iccprofiles",
        ]
        .into_iter()
        .find(|dir| {
            std::path::Path::new(dir)
                .join(format!("{name}.icc"))
                .is_file()
        })
        .expect("set FULGUR_GS_ICC_DIR to the Ghostscript ICC profile directory")
        .to_owned()
    });
    format!("{dir}/{name}.icc")
}
