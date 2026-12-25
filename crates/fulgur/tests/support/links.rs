//! Inspect only annotations attached to reachable pages.
use flpdf::{NameTree, ObjectHandle, ObjectRef, Rectangle};

#[derive(Debug, PartialEq)]
pub enum Target {
    Uri(String),
    Page(usize),
}

#[derive(Debug)]
pub struct Link {
    pub page: usize,
    pub id: ObjectRef,
    pub target: Target,
    pub rect: Rectangle,
    pub quads: usize,
    pub parent: Option<i64>,
    pub tag: Option<ObjectRef>,
    pub figures: Vec<String>,
    pub contents: Option<String>,
}

pub fn read(bytes: Vec<u8>) -> Vec<Link> {
    let mut pdf = super::open_pdf(bytes);
    let links = collect(&mut pdf).expect("resolve page annotations");
    assert!(!pdf.any_warnings(), "unexpected PDF reader warnings");
    links
}

pub(crate) fn collect(
    pdf: &mut flpdf::Pdf<std::io::Cursor<Vec<u8>>>,
) -> Result<Vec<Link>, Box<dyn std::error::Error>> {
    let pages = flpdf::PageDocumentHelper::new(pdf).get_all_pages()?;
    let mut links = Vec::new();
    for (index, page) in pages.iter().enumerate() {
        let annots = page.try_get_key(b"/Annots")?;
        if annots.is_null() {
            continue;
        }
        for annot in annots.try_get_array_as_vector()? {
            if annot.try_get_key(b"/Subtype")?.try_get_name()? != b"/Link" {
                continue;
            }
            let rect = annot.try_get_key(b"/Rect")?.try_get_array_as_rectangle()?;
            assert!(rect.llx < rect.urx && rect.lly < rect.ury);
            let points = annot.try_get_key(b"/QuadPoints")?;
            let quads = if points.is_null() {
                0
            } else {
                let coords = points.try_get_array_as_vector()?;
                assert!(!coords.is_empty() && coords.len().is_multiple_of(8));
                for pair in coords.as_chunks::<2>().0 {
                    let x = pair[0].try_get_numeric_value()?;
                    let y = pair[1].try_get_numeric_value()?;
                    assert!(
                        (rect.llx..=rect.urx).contains(&x) && (rect.lly..=rect.ury).contains(&y)
                    );
                }
                coords.len() / 8
            };
            let action = annot.try_get_key(b"/A")?;
            let dest = annot.try_get_key(b"/Dest")?;
            let target = if action.is_null() {
                let dest = if dest.try_is_array()? {
                    dest
                } else {
                    let names = pdf
                        .root_handle()?
                        .try_get_key(b"/Names")?
                        .try_get_key(b"/Dests")?;
                    NameTree::new_with_options(names, false)
                        .find_object(pdf, dest.try_get_utf8_value()?)?
                        .expect("named destination")
                };
                resolve(&pages, dest)?
            } else {
                assert!(dest.is_null());
                match action.try_get_key(b"/S")?.try_get_name()?.as_slice() {
                    b"/URI" => Target::Uri(String::from_utf8(
                        action.try_get_key(b"/URI")?.try_get_utf8_value()?,
                    )?),
                    b"/GoTo" => resolve(&pages, action.try_get_key(b"/D")?)?,
                    kind => panic!("unexpected link action {kind:?}"),
                }
            };
            let parent = annot.try_get_key(b"/StructParent")?;
            let mut figures = Vec::new();
            let mut tag = None;
            let parent = if parent.is_null() {
                None
            } else {
                let key = parent.try_get_int_value()?;
                let tree = pdf
                    .root_handle()?
                    .try_get_key(b"/StructTreeRoot")?
                    .try_get_key(b"/ParentTree")?;
                let owner = flpdf::NumberTree::new_with_options(tree, false)
                    .find_object(pdf, key)?
                    .expect("annotation parent");
                assert_eq!(owner.try_get_key(b"/S")?.try_get_name()?, b"/Link");
                tag = Some(owner.object_ref().unwrap());
                let kids = owner.try_get_key(b"/K")?;
                let mut references = 0;
                let kids = if kids.try_is_array()? {
                    kids.try_get_array_as_vector()?
                } else {
                    vec![kids]
                };
                for kid in kids {
                    if !kid.try_is_dictionary()? {
                        continue;
                    }
                    let kind = kid.try_get_key(b"/Type")?;
                    if kind.try_is_name()?
                        && kind.try_get_name()? == b"/OBJR"
                        && kid.try_get_key(b"/Obj")?.is_same_object_as(&annot)
                    {
                        references += 1;
                    }
                    let role = kid.try_get_key(b"/S")?;
                    if role.try_is_name()? && role.try_get_name()? == b"/Figure" {
                        assert!(kid.try_get_key(b"/P")?.is_same_object_as(&owner));
                        assert!(!kid.try_get_key(b"/K")?.is_null());
                        figures.push(String::from_utf8(
                            kid.try_get_key(b"/Alt")?.try_get_utf8_value()?,
                        )?);
                    }
                }
                assert_eq!(references, 1, "link must point back to its annotation");
                Some(key)
            };
            let contents = annot.try_get_key(b"/Contents")?;
            links.push(Link {
                page: index + 1,
                id: annot.object_ref().expect("indirect annotation"),
                target,
                rect,
                quads,
                parent,
                tag,
                figures,
                contents: if contents.is_null() {
                    None
                } else {
                    Some(String::from_utf8(contents.try_get_utf8_value()?)?)
                },
            });
        }
    }
    Ok(links)
}

fn resolve(
    pages: &[ObjectHandle],
    dest: ObjectHandle,
) -> Result<Target, Box<dyn std::error::Error>> {
    let dest = if dest.try_is_dictionary()? {
        dest.try_get_key(b"/D")?
    } else {
        dest
    };
    let id = dest
        .try_get_array_item(0)?
        .object_ref()
        .expect("target page reference");
    assert_eq!(dest.try_get_array_item(1)?.try_get_name()?, b"/XYZ");
    let page = pages
        .iter()
        .position(|p| p.object_ref() == Some(id))
        .expect("reachable destination");
    Ok(Target::Page(page + 1))
}
