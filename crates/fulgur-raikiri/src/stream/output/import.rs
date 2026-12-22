//! Compatibility bridge for painter operations not supported by the native
//! text path. Only the current page is parsed, never the output document.
//! Follow its resource graph from the page rather than copying the source
//! catalog, page tree or metadata. Preserve encoded streams byte for byte.
use super::{Attributes, Doc};
use fulgur_core::{Error, Result};
use lopdf::{Dictionary, Document, Object, ObjectId};
use pdf_writer::{Dict, Name, Null, Obj, Rect, Ref, Str};
use std::collections::BTreeMap;
use std::io::Write;

fn err(e: impl std::fmt::Display) -> Error {
    Error::PdfGeneration(format!("page resources: {e}"))
}

#[derive(Default)]
struct References {
    ids: BTreeMap<ObjectId, Ref>,
    queue: Vec<ObjectId>,
}
impl References {
    fn collect(&mut self, doc: &mut Doc<'_>, obj: &Object) -> Result<()> {
        match obj {
            Object::Reference(old) => {
                if let std::collections::btree_map::Entry::Vacant(e) = self.ids.entry(*old) {
                    e.insert(doc.reserve()?);
                    self.queue.push(*old);
                }
            }
            Object::Array(list) => {
                for item in list {
                    self.collect(doc, item)?;
                }
            }
            Object::Dictionary(d) | Object::Stream(lopdf::Stream { dict: d, .. }) => {
                for (_, v) in d.iter() {
                    self.collect(doc, v)?;
                }
            }
            Object::Integer(n) => {
                i32::try_from(*n).map_err(err)?;
            }
            _ => {}
        }
        Ok(())
    }
    fn pairs(&self, to: &mut Dict<'_>, from: &Dictionary) {
        for (k, v) in from.iter() {
            self.value(to.insert(Name(k)), v);
        }
    }
    fn value(&self, out: Obj<'_>, obj: &Object) {
        match obj {
            Object::Null => out.primitive(Null),
            Object::Boolean(b) => out.primitive(*b),
            Object::Integer(n) => out.primitive(*n as i32),
            Object::Real(f) => out.primitive(*f),
            Object::Name(n) => out.primitive(Name(n)),
            Object::String(s, _) => out.primitive(Str(s)),
            Object::Reference(id) => out.primitive(self.ids[id]),
            Object::Array(a) => {
                let mut array = out.array();
                for item in a {
                    self.value(array.push(), item);
                }
            }
            Object::Dictionary(d) => self.pairs(&mut out.dict(), d),
            Object::Stream(_) => unreachable!("streams are always indirect"),
        }
    }
    fn emit(&mut self, doc: &mut Doc<'_>, source: &mut Document) -> Result<()> {
        while let Some(old) = self.queue.pop() {
            let object = source
                .objects
                .remove(&old)
                .ok_or_else(|| err("dangling resource"))?;
            self.collect(doc, &object)?;
            let id = self.ids[&old];
            if let Object::Stream(mut stream) = object {
                i32::try_from(stream.content.len()).map_err(err)?;
                stream.dict.remove(b"Length");
                doc.object(id, |c| {
                    self.pairs(&mut c.stream(id, &stream.content), &stream.dict);
                })?;
            } else {
                doc.object(id, |c| {
                    self.value(c.indirect(id), &object);
                })?;
            }
        }
        Ok(())
    }
}

pub(super) fn page(
    doc: &mut Doc<'_>,
    bytes: Vec<u8>,
    bounds: Rect,
    attrs: Attributes,
    as_form: Option<Ref>,
    compress: bool,
) -> Result<Ref> {
    let mut source = Document::load_mem(&bytes).map_err(err)?;
    drop(bytes);
    let page = *source
        .get_pages()
        .get(&1)
        .ok_or_else(|| err("no painted page"))?;
    let page = source.get_dictionary(page).map_err(err)?;
    let resources = source
        .dereference(page.get(b"Resources").map_err(err)?)
        .map_err(err)?
        .1
        .clone();
    let content = page
        .get(b"Contents")
        .map_err(err)?
        .as_reference()
        .map_err(err)?;
    let mut refs = References::default();
    refs.collect(doc, &resources)?;
    if let Some(id) = as_form {
        refs.emit(doc, &mut source)?;
        let mut stream = source
            .objects
            .remove(&content)
            .ok_or_else(|| err("missing margin"))?;
        let stream = stream.as_stream_mut().map_err(err)?;
        stream.dict.remove(b"Length");
        i32::try_from(stream.content.len()).map_err(err)?;
        doc.object(id, |c| {
            let mut form = c.form_xobject(id, &stream.content);
            form.bbox(bounds);
            refs.pairs(&mut form, &stream.dict);
            refs.value(form.insert(Name(b"Resources")), &resources);
        })?;
        return Ok(id);
    }
    refs.collect(doc, &Object::Reference(content))?;
    refs.emit(doc, &mut source)?;
    let mut streams = vec![];
    if attrs.margin.is_some() {
        let id = doc.reserve()?;
        let op = b"q /FulgurMarginBoxes Do Q\n";
        let mut data = op.to_vec();
        if compress {
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(op)?;
            data = encoder.finish()?;
        }
        doc.object(id, |c| {
            let mut stream = c.stream(id, &data);
            if compress {
                stream.filter(pdf_writer::Filter::FlateDecode);
            }
        })?;
        streams.push(id);
    }
    streams.push(refs.ids[&content]);
    let mut resources = resources.as_dict().map_err(err)?.clone();
    let objects = resources.remove(b"XObject");
    let xobjects = objects
        .as_ref()
        .map(Object::as_dict)
        .transpose()
        .map_err(err)?;
    Ok(doc.write_page(|p| {
        p.media_box(bounds).contents_array(streams);
        attrs.apply(p);
        let mut res = p.resources();
        refs.pairs(&mut res, &resources);
        if xobjects.is_some() || attrs.margin.is_some() {
            let mut dst = res.x_objects();
            if let Some(x) = xobjects {
                refs.pairs(&mut dst, x);
            }
            if let Some(id) = attrs.margin {
                dst.pair(Name(b"FulgurMarginBoxes"), id);
            }
        }
    })?)
}

/// Use the same metadata encoder as the legacy API, isolated from page data.
pub(super) fn metadata(
    doc: &mut Doc<'_>,
    settings: krilla::SerializeSettings,
    meta: krilla::metadata::Metadata,
    count: usize,
) -> Result<(Option<Ref>, Option<Ref>)> {
    let mut template = krilla::Document::new_with(settings);
    template.set_metadata(meta);
    let bytes = template.finish().map_err(|e| err(format!("{e:?}")))?;
    let source = Document::load_mem(&bytes).map_err(err)?;
    let info = if let Ok(info) = source.trailer.get(b"Info") {
        let dict = source
            .dereference(info)
            .map_err(err)?
            .1
            .as_dict()
            .map_err(err)?;
        let id = doc.reserve()?;
        doc.object(id, |c| {
            References::default().pairs(&mut c.indirect(id).dict(), dict);
        })?;
        Some(id)
    } else {
        None
    };
    let metadata = if let Ok(meta) = source.catalog().map_err(err)?.get(b"Metadata") {
        let stream = source
            .dereference(meta)
            .map_err(err)?
            .1
            .as_stream()
            .map_err(err)?;
        let xml = String::from_utf8(stream.get_plain_content().map_err(err)?).map_err(err)?;
        // The metadata-only document has no page content. Never reuse its
        // instance ID, including references in XMP history and the default
        // document ID. A document ID derived from title and authors survives.
        let old = xml
            .split_once("<xmpMM:InstanceID>")
            .and_then(|(_, value)| value.split_once("</xmpMM:InstanceID>"))
            .map(|(value, _)| value)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| err("missing metadata instance ID"))?;
        let new = uuid::Uuid::new_v4().urn().to_string();
        let xml = xml
            .replace(&format!(">{old}<"), &format!(">{new}<"))
            .replace(&format!(">{old}_source<"), &format!(">{new}_source<"));
        let xml = xml.replace(
            "<xmpTPg:NPages>1</xmpTPg:NPages>",
            &format!("<xmpTPg:NPages>{count}</xmpTPg:NPages>"),
        );
        let id = doc.reserve()?;
        doc.object(id, |c| {
            c.metadata(id, xml.as_bytes());
        })?;
        Some(id)
    } else {
        None
    };
    Ok((info, metadata))
}
