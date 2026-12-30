//! Resolve logical structure in reading order, independently of PDF object order.
use flpdf::ObjectHandle;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn document(root: &ObjectHandle) -> Result<ObjectHandle> {
    let node = root.try_get_key(b"/K")?;
    assert_eq!(node.try_get_key(b"/S")?.try_get_name()?, b"/Document");
    assert!(node.try_get_key(b"/P")?.is_same_object_as(root));
    Ok(node)
}

pub fn child(parent: &ObjectHandle, index: i64, role: &[u8]) -> Result<ObjectHandle> {
    let node = parent.try_get_key(b"/K")?.try_get_array_item(index)?;
    assert_eq!(node.try_get_key(b"/S")?.try_get_name()?, role);
    assert!(node.try_get_key(b"/P")?.is_same_object_as(parent));
    Ok(node)
}

// Layout and Table dictionaries can share /A. Only the Table owner
// describes HTML cell relationships.
pub fn table_attribute(cell: &ObjectHandle, key: &[u8]) -> Result<Option<ObjectHandle>> {
    let attrs = cell.try_get_key(b"/A")?;
    let attrs = if attrs.try_is_array()? {
        attrs.try_get_array_as_vector()?
    } else {
        vec![attrs]
    };
    for attr in attrs {
        if attr.try_is_dictionary()? && attr.try_get_key(b"/O")?.try_get_name()? == b"/Table" {
            let value = attr.try_get_key(key)?;
            if !value.is_null() {
                return Ok(Some(value));
            }
        }
    }
    Ok(None)
}

pub fn check_document(bytes: Vec<u8>, check: impl FnOnce(&ObjectHandle) -> Result<()>) {
    let mut pdf = super::open_pdf(bytes);
    let root = pdf
        .root_handle()
        .unwrap()
        .try_get_key(b"/StructTreeRoot")
        .unwrap();
    check(&document(&root).unwrap()).unwrap();
    assert!(!pdf.any_warnings(), "warnings reading logical structure");
}

pub fn figure_assets() -> fulgur::AssetBundle {
    let mut assets = fulgur::AssetBundle::new();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(2, 2)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    assets.add_image("figure.png", png.into_inner());
    assets
}
