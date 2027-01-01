use std::path::Path;
pub fn svg_font_assets() -> fulgur_core::AssetBundle {
    build_svg_font(false)
}

pub fn palette_font_assets() -> fulgur_core::AssetBundle {
    build_svg_font(true)
}

fn build_svg_font(palette: bool) -> fulgur_core::AssetBundle {
    use skrifa::MetadataProvider;
    let mut data = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/.fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let a = skrifa::FontRef::new(&data)
        .unwrap()
        .charmap()
        .map('A')
        .unwrap()
        .to_u32() as u16;
    let (left, right) = if palette {
        ("var(--color0, yellow)", "var(--color1, currentColor)")
    } else {
        ("red", "currentColor")
    };
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph{a}"><rect width="250" height="600" y="-600" fill="{left}"/><rect x="250" y="-600" width="250" height="600" fill="{right}"/></g></svg>"#
    );
    let mut table: Vec<_> = [0, 0, 10, 0, 0, 1, a, a, 0, 14]
        .into_iter()
        .flat_map(u16::to_be_bytes)
        .collect();
    table.extend((svg.len() as u32).to_be_bytes());
    table.extend(svg.as_bytes());
    replace_table(&mut data, b"post", b"SVG ", &table);
    if palette {
        // CPAL v0 with one red entry (BGRA). Entry 1 must use the SVG fallback.
        let mut cpal: Vec<_> = [0, 1, 1, 1, 0, 14, 0]
            .into_iter()
            .flat_map(u16::to_be_bytes)
            .collect();
        cpal.extend([0, 0, 255, 255]);
        replace_table(&mut data, b"GDEF", b"CPAL", &cpal);
    }
    let mut assets = fulgur_core::AssetBundle::new();
    assets.add_font_bytes(data).unwrap();
    assets
}

fn replace_table(data: &mut Vec<u8>, old: &[u8; 4], new: &[u8; 4], table: &[u8]) {
    let offset = data.len().next_multiple_of(4);
    let n = usize::from(u16::from_be_bytes([data[4], data[5]]));
    let records = &mut data[12..12 + n * 16].as_chunks_mut::<16>().0;
    let record = records.iter_mut().find(|r| &r[..4] == old).unwrap();
    record[..4].copy_from_slice(new);
    record[8..12].copy_from_slice(&(offset as u32).to_be_bytes());
    record[12..].copy_from_slice(&(table.len() as u32).to_be_bytes());
    records.sort_unstable();
    data.resize(offset, 0);
    data.extend_from_slice(table);
}
