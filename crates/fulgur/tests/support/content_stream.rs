#![allow(dead_code)]

use flpdf::content_stream::{ParseControl, parse_content_operations};
use std::collections::{HashMap, HashSet};

/// Paths and text count direct page operators in page-tree order.
/// Resource and color checks also inspect each invoked form once.
#[derive(Debug, Default)]
pub struct PageOps {
    /// Decoded /Contents bytes, excluding the separators inserted by this reader.
    pub decoded_bytes: usize,
    pub m: usize,
    pub l: usize,
    pub re: usize,
    pub bt: usize,
    /// Number of Do operators, grouped by the resolved object.
    pub images: HashMap<flpdf::ObjectRef, usize>,
    /// Form invocations directly on a page, excluding nested artwork.
    pub page_forms: HashMap<flpdf::ObjectRef, usize>,
    /// DeviceRGB colors used to fill paths in the vector fixtures.
    pub rgb_fills: Vec<[u8; 3]>,
    /// Vertical translation of each explicit text matrix before applying the CTM.
    pub matrix_ys: Vec<f64>,
}

pub fn page_ops(bytes: Vec<u8>) -> PageOps {
    let mut pdf = super::open_pdf(bytes);
    let mut ops = PageOps::default();
    let mut content = Vec::new();
    let mut visited = HashSet::new();
    for id in flpdf::pages::page_refs(&mut pdf).expect("walk page tree") {
        let page = pdf.get_object_handle(id);
        content.clear();
        // Operands may precede their operator in an earlier stream.
        for stream in page.get_page_contents().expect("read page contents") {
            let data = stream
                .get_stream_data(flpdf::DecodeLevel::Generalized)
                .expect("decode page stream");
            ops.decoded_bytes += data.len();
            content.extend_from_slice(&data);
            content.push(b'\n');
        }
        let mut pending = vec![(page, None::<std::rc::Rc<Vec<u8>>>)];
        while let Some((owner, form)) = pending.pop() {
            let direct = form.is_none();
            let data: &[u8] = form.as_deref().unwrap_or(&content);
            let draws = ops.inspect(data, direct);
            if draws.is_empty() {
                continue;
            }
            let objects = owner
                .try_get_key(b"/Resources")
                .unwrap()
                .try_get_key(b"/XObject")
                .unwrap();
            for (name, count) in draws {
                let object = objects.try_get_key(&name).unwrap();
                let id = object
                    .object_ref()
                    .expect("Do must name an indirect XObject");
                if object.is_image(false).unwrap() {
                    *ops.images.entry(id).or_default() += count;
                } else {
                    assert!(
                        object.is_form_xobject().unwrap(),
                        "unexpected XObject {name:?}"
                    );
                    if direct {
                        *ops.page_forms.entry(id).or_default() += count;
                    }
                    if visited.insert(id) {
                        let body = object
                            .get_stream_data(flpdf::DecodeLevel::Generalized)
                            .expect("decode form");
                        pending.push((object.try_get_stream_dict().unwrap(), Some(body)));
                    }
                }
            }
        }
    }
    assert!(!pdf.any_warnings(), "unexpected PDF reader warnings");
    ops
}

impl PageOps {
    fn inspect(&mut self, data: &[u8], direct: bool) -> HashMap<Vec<u8>, usize> {
        let mut draws = HashMap::<Vec<u8>, usize>::new();
        let mut rgb = None;
        let mut saved = Vec::new();
        parse_content_operations(data, |args, op| {
            match op {
                b"Do" => {
                    assert_eq!(args.len(), 1, "invalid XObject invocation");
                    *draws.entry(args[0].try_get_name()?).or_default() += 1;
                }
                b"q" => saved.push(rgb),
                b"Q" => rgb = saved.pop().expect("balanced graphics state"),
                b"rg" => {
                    assert_eq!(args.len(), 3, "invalid RGB fill color");
                    let mut components = [0; 3];
                    for (byte, value) in components.iter_mut().zip(args) {
                        let v = value
                            .try_get_value_as_number()?
                            .expect("numeric RGB component");
                        *byte = (v * 255.).round() as u8;
                    }
                    rgb = Some(components);
                }
                b"g" | b"k" | b"cs" | b"scn" | b"sc" => rgb = None,
                b"f" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => {
                    if let Some(color) = rgb {
                        self.rgb_fills.push(color);
                    }
                }
                _ if !direct => {}
                b"m" => self.m += 1,
                b"l" => self.l += 1,
                b"re" => self.re += 1,
                b"BT" => self.bt += 1,
                b"Tm" => {
                    assert_eq!(args.len(), 6, "invalid text matrix");
                    self.matrix_ys.push(
                        args[5]
                            .try_get_value_as_number()?
                            .expect("numeric Tm translation"),
                    );
                }
                _ => {}
            }
            Ok(ParseControl::Continue)
        })
        .expect("parse drawing operators");
        assert!(saved.is_empty(), "unclosed graphics state");
        draws
    }
}
