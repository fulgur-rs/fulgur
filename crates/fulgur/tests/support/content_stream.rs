#![allow(dead_code)]

use flpdf::content_stream::{ParseControl, parse_content_operations};

/// Operators in reachable page content, in page tree order. These tests
/// inspect direct page drawing, without following Form XObjects.
#[derive(Debug, Default)]
pub struct PageOps {
    /// Decoded /Contents bytes, excluding the separators inserted by this reader.
    pub decoded_bytes: usize,
    pub m: usize,
    pub l: usize,
    pub re: usize,
    pub bt: usize,
    /// Vertical translation of each explicit text matrix before applying the CTM.
    pub matrix_ys: Vec<f64>,
}

pub fn page_ops(bytes: Vec<u8>) -> PageOps {
    let mut pdf = super::open_pdf(bytes);
    let mut ops = PageOps::default();
    let mut content = Vec::new();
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
        parse_content_operations(&content, |args, op| {
            match op {
                b"m" => ops.m += 1,
                b"l" => ops.l += 1,
                b"re" => ops.re += 1,
                b"BT" => ops.bt += 1,
                b"Tm" => {
                    assert_eq!(args.len(), 6, "invalid text matrix");
                    ops.matrix_ys.push(
                        args[5]
                            .try_get_value_as_number()?
                            .expect("numeric Tm translation"),
                    );
                }
                _ => {}
            }
            Ok(ParseControl::Continue)
        })
        .expect("parse page operators");
    }
    assert!(!pdf.any_warnings(), "unexpected PDF reader warnings");
    ops
}
