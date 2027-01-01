use fulgur_core::tagging::{ListNumbering, PdfTag, TableHeaderScope};
use yuba::{Role, Tag};

/// Recognize explicit footnotes and endnotes. The generic ARIA `note` role
/// also covers advisory content and does not imply a numbered reference.
pub fn is_document_note(kind: &PdfTag, role: Option<&str>) -> bool {
    matches!(kind, PdfTag::P | PdfTag::Div | PdfTag::Span | PdfTag::Li)
        && role
            .and_then(|value| value.split_ascii_whitespace().next())
            .is_some_and(|token| {
                token.eq_ignore_ascii_case("doc-footnote")
                    || token.eq_ignore_ascii_case("doc-endnote")
            })
}

/// Preserve the specific HTML grouping role behind a generic division.
/// Explicit document notes take precedence over this mapping.
pub fn grouping_role(name: &str) -> Option<Role> {
    match name {
        "article" => Some(Role::Art),
        "section" => Some(Role::Sect),
        "blockquote" => Some(Role::BlockQuote),
        "caption" | "figcaption" => Some(Role::Caption),
        _ => None,
    }
}

/// Map HTML semantics to a standard PDF role and its structural attributes.
pub fn structure_tag(kind: &PdfTag) -> Tag {
    let role = match kind {
        PdfTag::P => Role::P,
        PdfTag::H { level } => match level {
            0 | 1 => Role::H1,
            2 => Role::H2,
            3 => Role::H3,
            4 => Role::H4,
            5 => Role::H5,
            _ => Role::H6,
        },
        PdfTag::Div => Role::Div,
        PdfTag::Span => Role::Span,
        PdfTag::Figure => Role::Figure,
        PdfTag::L { numbering } => {
            let mut element = Tag::new(Role::L);
            element.numbering = Some(match numbering {
                ListNumbering::None => yuba::ListNumbering::None,
                ListNumbering::Disc => yuba::ListNumbering::Disc,
                ListNumbering::Circle => yuba::ListNumbering::Circle,
                ListNumbering::Square => yuba::ListNumbering::Square,
                ListNumbering::Decimal => yuba::ListNumbering::Decimal,
                ListNumbering::LowerRoman => yuba::ListNumbering::LowerRoman,
                ListNumbering::UpperRoman => yuba::ListNumbering::UpperRoman,
                ListNumbering::LowerAlpha => yuba::ListNumbering::LowerAlpha,
                ListNumbering::UpperAlpha => yuba::ListNumbering::UpperAlpha,
            });
            return element;
        }
        PdfTag::Lbl => Role::Lbl,
        PdfTag::LBody => Role::LBody,
        PdfTag::Li => Role::LI,
        PdfTag::Table => Role::Table,
        PdfTag::THead => Role::THead,
        PdfTag::TBody => Role::TBody,
        PdfTag::TFoot => Role::TFoot,
        PdfTag::Tr => Role::TR,
        PdfTag::Th { scope } => {
            let mut element = Tag::new(Role::TH);
            element.scope = Some(match scope {
                TableHeaderScope::Row => yuba::TableHeaderScope::Row,
                TableHeaderScope::Column => yuba::TableHeaderScope::Column,
                TableHeaderScope::Both => yuba::TableHeaderScope::Both,
            });
            return element;
        }
        PdfTag::Td => Role::TD,
        PdfTag::Link => Role::Link,
    };
    Tag::new(role)
}
