#![allow(dead_code)]

use flpdf::ObjectRef;
use flpdf::content_stream::{ParseControl, parse_content_operations};
use std::collections::HashMap;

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
    /// Direct image invocations per page in page tree order.
    pub page_images: Vec<usize>,
    /// The cm immediately preceding the first Do on the first page.
    pub first_placement: Option<[f64; 6]>,
    /// Form invocations directly on a page, excluding nested artwork.
    pub page_forms: HashMap<flpdf::ObjectRef, usize>,
    /// DeviceRGB colors used to fill paths in the vector fixtures.
    pub rgb_fills: Vec<[u8; 3]>,
    /// Vertical translation of each explicit text matrix before applying the CTM.
    pub matrix_ys: Vec<f64>,
    /// Direct Tm ranges in matrix_ys for each page, including empty pages.
    pub page_matrices: Vec<std::ops::Range<usize>>,
    forms: HashMap<ObjectRef, Form>,
    page_fills: Vec<std::ops::Range<usize>>,
}

#[derive(Debug, Default)]
struct Form {
    fills: std::ops::Range<usize>,
    calls: Vec<(ObjectRef, usize)>,
    parents: usize,
}

pub fn page_ops(bytes: Vec<u8>) -> PageOps {
    inspect_pdf(&mut super::open_pdf(bytes))
}

pub fn inspect_pdf(pdf: &mut flpdf::Pdf<std::io::Cursor<Vec<u8>>>) -> PageOps {
    let mut ops = PageOps::default();
    let mut content = Vec::new();
    for page in flpdf::PageDocumentHelper::new(pdf)
        .get_all_pages()
        .expect("walk page tree")
    {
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
        ops.page_images.push(0);
        let mut pending = vec![(page, None::<(ObjectRef, std::rc::Rc<Vec<u8>>)>)];
        while let Some((owner, form)) = pending.pop() {
            let direct = form.is_none();
            let data: &[u8] = form.as_ref().map_or(&content, |(_, data)| data);
            let first_fill = ops.rgb_fills.len();
            let first_matrix = ops.matrix_ys.len();
            let draws = ops.inspect(data, direct);
            let fills = first_fill..ops.rgb_fills.len();
            if let Some((id, _)) = &form {
                ops.forms.get_mut(id).unwrap().fills = fills;
            } else {
                ops.page_fills.push(fills);
                ops.page_matrices.push(first_matrix..ops.matrix_ys.len());
            }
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
                if object.is_image_with_options(false).unwrap() {
                    *ops.images.entry(id).or_default() += count;
                    if direct {
                        *ops.page_images.last_mut().unwrap() += count;
                    }
                } else {
                    assert!(
                        object.is_form_xobject().unwrap(),
                        "unexpected XObject {name:?}"
                    );
                    if let Some((parent, _)) = &form {
                        ops.forms.get_mut(parent).unwrap().calls.push((id, count));
                    } else {
                        *ops.page_forms.entry(id).or_default() += count;
                    }
                    if let std::collections::hash_map::Entry::Vacant(entry) = ops.forms.entry(id) {
                        entry.insert(Form::default());
                        let body = object
                            .get_stream_data(flpdf::DecodeLevel::Generalized)
                            .expect("decode form");
                        pending.push((object.try_get_stream_dict().unwrap(), Some((id, body))));
                    }
                    if !direct {
                        ops.forms.get_mut(&id).unwrap().parents += 1;
                    }
                }
            }
        }
    }
    assert!(!pdf.any_warnings(), "unexpected PDF reader warnings");
    ops
}

impl PageOps {
    /// Count executed path fills with an explicit local DeviceRGB color.
    /// Propagate call counts in parent-first order so shared forms need no replay.
    pub fn count_fills(mut self, color: [u8; 3]) -> usize {
        let count = |range: std::ops::Range<usize>| {
            self.rgb_fills[range]
                .iter()
                .filter(|&&c| c == color)
                .count()
        };
        let mut total: usize = self.page_fills.into_iter().map(count).sum();
        let mut ready: Vec<_> = self
            .forms
            .iter()
            .filter_map(|(&id, form)| (form.parents == 0).then_some(id))
            .collect();
        let mut calls = self.page_forms;
        while let Some(id) = ready.pop() {
            let form = self.forms.remove(&id).unwrap();
            let times = calls[&id];
            total = total
                .checked_add(times.checked_mul(count(form.fills)).unwrap())
                .unwrap();
            for (child, repeats) in form.calls {
                let n = calls.entry(child).or_default();
                *n = n.checked_add(times.checked_mul(repeats).unwrap()).unwrap();
                let child_form = self.forms.get_mut(&child).unwrap();
                child_form.parents -= 1;
                if child_form.parents == 0 {
                    ready.push(child);
                }
            }
        }
        assert!(self.forms.is_empty(), "cyclic form calls");
        total
    }

    fn inspect(&mut self, data: &[u8], direct: bool) -> HashMap<Vec<u8>, usize> {
        let mut draws = HashMap::<Vec<u8>, usize>::new();
        let mut rgb = None;
        let mut saved = Vec::new();
        let mut placement = None;
        parse_content_operations(data, |args, op| {
            let previous = placement.take();
            match op {
                b"cm" if direct && self.page_images.len() == 1 && draws.is_empty() => {
                    let mut matrix = [0.; 6];
                    assert_eq!(args.len(), matrix.len());
                    for (value, operand) in matrix.iter_mut().zip(args) {
                        *value = operand.try_get_value_as_number()?.expect("numeric matrix");
                    }
                    placement = Some(matrix);
                }
                b"Do" => {
                    if direct && self.page_images.len() == 1 && draws.is_empty() {
                        self.first_placement = previous;
                    }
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
