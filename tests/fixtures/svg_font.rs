use std::path::Path;
pub fn svg_font_assets() -> fulgur_core::AssetBundle {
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
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph{a}"><rect width="250" height="600" y="-600" fill="red"/><rect x="250" y="-600" width="250" height="600" fill="currentColor"/></g></svg>"#
    );
    let mut table: Vec<_> = [0, 0, 10, 0, 0, 1, a, a, 0, 14]
        .into_iter()
        .flat_map(u16::to_be_bytes)
        .collect();
    table.extend((svg.len() as u32).to_be_bytes());
    table.extend(svg.as_bytes());
    let offset = data.len().next_multiple_of(4);
    let n = usize::from(u16::from_be_bytes([data[4], data[5]]));
    let records = &mut data[12..12 + n * 16].as_chunks_mut::<16>().0;
    let record = records.last_mut().unwrap();
    assert_eq!(&record[..4], b"post");
    record[..4].copy_from_slice(b"SVG ");
    record[8..12].copy_from_slice(&(offset as u32).to_be_bytes());
    record[12..].copy_from_slice(&(table.len() as u32).to_be_bytes());
    records.sort_unstable();
    data.resize(offset, 0);
    data.extend(table);
    let mut assets = fulgur_core::AssetBundle::new();
    assets.add_font_bytes(data).unwrap();
    assets
}
