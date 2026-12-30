//! Tagged PDF semantic layer shared by Fulgur's layout backends.
//!
//! Both layout backends classify HTML elements with the same [`PdfTag`]
//! values and translate them into PDF structure elements during painting.

/// Key of a semantic record: a backend node id, or a synthetic id the
/// backend allocates for structure that has no node of its own (the `Lbl`
/// and `LBody` children of a list item).
pub type NodeId = usize;

/// Longest accessible name in UTF-8 bytes. A name is alternative text for one
/// link, heading or image. Longer ones are cut, which also keeps the UTF-16
/// form of the string below the 32,767-byte limit of PDF/A.
pub const MAX_NAME_BYTES: usize = 16_000;

/// Total text one document can copy into names through `aria-labelledby`.
/// A short reference can repeat a long target any number of times, so unlike
/// other names these are not bounded by the size of the input.
const MAX_REFERENCED_BYTES: usize = 8 * 1024 * 1024;

/// Append as much of `value` as fits in a name, cutting between characters.
fn push_bounded(out: &mut String, value: &str) {
    let mut end = value.len().min(MAX_NAME_BYTES.saturating_sub(out.len()));
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    out.push_str(&value[..end]);
}

/// Names taken from `aria-labelledby` targets. Reads each target once and
/// limits the text copied out of them over the whole document.
pub struct ReferencedNames<Id> {
    texts: std::cell::RefCell<std::collections::HashMap<Id, Box<str>>>,
    left: std::cell::Cell<usize>,
}

impl<Id> Default for ReferencedNames<Id> {
    fn default() -> Self {
        Self {
            texts: Default::default(),
            left: std::cell::Cell::new(MAX_REFERENCED_BYTES),
        }
    }
}

impl<Id: Eq + std::hash::Hash + Copy> ReferencedNames<Id> {
    /// Forget the targets because their node ids are no longer valid.
    /// Text already copied still counts towards the limit.
    pub fn clear_targets(&mut self) {
        self.texts.get_mut().clear();
    }

    fn with_text<T>(
        &self,
        node: Id,
        text_content: impl FnOnce(Id) -> String,
        read: impl FnOnce(&str) -> T,
    ) -> T {
        let mut texts = self.texts.borrow_mut();
        read(texts.entry(node).or_insert_with(|| {
            let mut text = String::new();
            push_bounded(&mut text, text_content(node).trim());
            text.into()
        }))
    }

    /// Each node is read once per label.
    fn join(
        &self,
        nodes: impl IntoIterator<Item = Id>,
        mut text_content: impl FnMut(Id) -> String,
    ) -> String {
        let mut seen = std::collections::HashSet::new();
        let mut label = String::new();
        if self.left.get() == 0 {
            return label;
        }
        for node in nodes {
            if label.len() >= MAX_NAME_BYTES {
                break;
            }
            if !seen.insert(node) {
                continue;
            }
            self.with_text(node, &mut text_content, |text| {
                if !text.is_empty() {
                    if !label.is_empty() {
                        label.push(' ');
                    }
                    push_bounded(&mut label, text);
                }
            });
        }
        label
    }

    /// Join the text of the resolved targets in reference order. Pass plain
    /// descendant text to avoid following cycles through other ARIA
    /// attributes. Returns `None` for an empty label or once the document has
    /// used up its limit, so that callers fall back to the element's other
    /// names.
    pub fn label(
        &self,
        nodes: impl IntoIterator<Item = Id>,
        text_content: impl FnMut(Id) -> String,
    ) -> Option<String> {
        let label = self.join(nodes, text_content);
        let left = self.left.get().checked_sub(label.len());
        self.left.set(left.unwrap_or(0));
        left.filter(|_| !label.is_empty()).map(|_| label)
    }

    /// Whether [`Self::label`] would return a name now. Does not use the limit.
    pub fn has_label(
        &self,
        nodes: impl IntoIterator<Item = Id>,
        text_content: impl FnMut(Id) -> String,
    ) -> bool {
        let label = self.join(nodes, text_content);
        !label.is_empty() && label.len() <= self.left.get()
    }
}

/// Explicit ARIA names override a presentational role, but never aria-hidden.
pub fn decorative_svg<'a>(attr: impl Fn(&str) -> Option<&'a str>) -> bool {
    attr("aria-hidden").is_some_and(|s| s.trim().eq_ignore_ascii_case("true"))
        || (attr("role")
            .and_then(|s| s.split_ascii_whitespace().next())
            .is_some_and(|r| {
                r.eq_ignore_ascii_case("presentation") || r.eq_ignore_ascii_case("none")
            })
            && !["aria-label", "aria-labelledby"]
                .iter()
                .any(|key| attr(key).is_some_and(|value| !value.trim().is_empty())))
}

/// Use an SVG's own title, falling back to its description. Titles on
/// shapes and nested graphics only describe those parts of the image.
pub fn svg_alternative<'a, Id>(
    children: impl Iterator<Item = (&'a str, Id)>,
    text: impl Fn(Id) -> String,
) -> Option<String> {
    let mut description = None;
    for (name, child) in children {
        match name {
            "title" => {
                let title = text(child);
                if !title.trim().is_empty() {
                    return Some(title.trim().to_owned());
                }
            }
            "desc" if description.is_none() => description = Some(child),
            _ => {}
        }
    }
    let description = text(description?);
    let trimmed = description.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Build an accessible name in reading order without splitting inline text.
/// Text beyond [`MAX_NAME_BYTES`] is dropped.
#[derive(Default)]
pub struct ContentLabel {
    text: String,
    boundary: bool,
}

impl ContentLabel {
    /// Defer the separator until the next visible fragment.
    pub fn separate(&mut self) {
        self.boundary = true;
    }

    /// Whether further text would be dropped, so callers can stop reading.
    pub fn is_full(&self) -> bool {
        self.text.len() >= MAX_NAME_BYTES
    }

    /// Append plain text, preserving whitespace supplied by the author.
    pub fn push(&mut self, value: &str) {
        // Leading whitespace is trimmed in the end. Do not let it use up the
        // length limit.
        let value = if self.text.is_empty() {
            value.trim_start()
        } else {
            value
        };
        if value.is_empty() || self.is_full() {
            return;
        }
        if self.boundary
            && !self.text.is_empty()
            && !self.text.ends_with(char::is_whitespace)
            && !value.starts_with(char::is_whitespace)
        {
            self.text.push(' ');
        }
        push_bounded(&mut self.text, value);
        self.boundary = false;
    }

    /// An SVG label replaces the whole subtree and forms a separate word.
    pub fn push_svg(&mut self, label: &str) {
        let label = label.trim();
        if !label.is_empty() {
            self.separate();
            self.push(label);
            self.separate();
        }
    }

    /// Trim outside whitespace once, after all fragments have been appended.
    pub fn finish(mut self) -> Option<String> {
        self.text.truncate(self.text.trim_end().len());
        self.text
            .drain(..self.text.len() - self.text.trim_start().len());
        (!self.text.is_empty()).then_some(self.text)
    }
}

/// Read a link or heading in DOM order. An inline SVG contributes its
/// accessible name once. Its internal metadata and drawing labels are
/// private to the figure. Keep ARIA reference resolution separate.
pub fn content_label<'a, Id: Copy, Children: Iterator<Item = Id>>(
    root: Id,
    children: impl Fn(Id) -> Children,
    name: impl Fn(Id) -> Option<&'a str>,
    text: impl Fn(Id) -> Option<&'a str>,
    image: impl Fn(Id) -> Option<String>,
) -> Option<String> {
    let mut out = ContentLabel::default();
    let mut stack = vec![children(root)];
    while !out.is_full()
        && let Some(siblings) = stack.last_mut()
    {
        let Some(node) = siblings.next() else {
            stack.pop();
            continue;
        };
        if let Some(value) = text(node) {
            out.push(value);
            continue;
        }
        match name(node) {
            Some(tag @ ("svg" | "img")) => {
                if let Some(label) = image(node) {
                    if tag == "svg" {
                        out.push_svg(&label);
                    } else {
                        out.push(&label);
                    }
                }
                continue;
            }
            Some(
                "br" | "div" | "p" | "li" | "ul" | "ol" | "table" | "tr" | "td" | "th" | "h1"
                | "h2" | "h3" | "h4" | "h5" | "h6" | "section" | "article" | "header" | "footer"
                | "blockquote" | "pre" | "hr" | "nav" | "aside" | "figure",
            ) => out.separate(),
            _ => {}
        }
        stack.push(children(node));
    }
    out.finish()
}

/// PDF roles for HTML elements. Backends read alternate text and
/// heading titles from the DOM when they build the structure tree.
/// `ListNumbering` is carried here because `ul`/`ol` distinction is
/// known at classify time from the element local name.
/// `TableHeaderScope` is carried here because it is determined by the
/// `scope` HTML attribute (defaulting to `Both` when absent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PdfTag {
    P,
    H { level: u8 },
    Div,
    Span,
    Figure,
    L { numbering: ListNumbering },
    Lbl,
    LBody,
    Li,
    Table,
    THead,
    TBody,
    TFoot,
    Tr,
    Th { scope: TableHeaderScope },
    Td,
    Link,
}

/// List numbering of an `L` structure element (PDF 1.7 Table 347).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListNumbering {
    None,
    Disc,
    Circle,
    Square,
    Decimal,
    LowerRoman,
    UpperRoman,
    LowerAlpha,
    UpperAlpha,
}

/// Scope of a `TH` structure element (PDF 1.7 Table 349).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableHeaderScope {
    Row,
    Column,
    Both,
}

impl TableHeaderScope {
    /// Map HTML header axes to PDF table attributes.
    pub fn from_html(value: Option<&str>) -> Self {
        match value.unwrap_or_default() {
            s if s.eq_ignore_ascii_case("row") || s.eq_ignore_ascii_case("rowgroup") => Self::Row,
            s if s.eq_ignore_ascii_case("col")
                || s.eq_ignore_ascii_case("column")
                || s.eq_ignore_ascii_case("colgroup") =>
            {
                Self::Column
            }
            _ => Self::Both,
        }
    }
}

/// Per-NodeId semantic record stored in `Drawables.semantics`.
///
/// `parent` points to the nearest ancestor NodeId whose own
/// `SemanticEntry` is recorded, letting a render-time pass rebuild the
/// StructTree without re-walking the DOM. `None` marks an entry whose
/// ancestors carry no recognised tag.
#[derive(Debug, Clone)]
pub struct SemanticEntry {
    pub tag: PdfTag,
    pub parent: Option<NodeId>,
    /// Alt text for `Figure` nodes (`<img alt="...">`).
    /// `Some("")` = decorative image; `None` = alt attribute absent.
    pub alt_text: Option<String>,
}

/// Resolve the numbered heading role for text containers and native headings.
/// PDF 1.x provides H1 through H6. A generic heading without a usable level
/// follows the browser fallback of 2. Preserve a native heading's own level.
pub fn heading_tag<'a>(name: &str, attr: impl Fn(&str) -> Option<&'a str>) -> Option<PdfTag> {
    let fallback = match name {
        "div" | "p" | "span"
            if attr("role")?
                .split_ascii_whitespace()
                .next()?
                .eq_ignore_ascii_case("heading") =>
        {
            2
        }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => name.as_bytes()[1] - b'0',
        _ => return None,
    };
    let level = attr("aria-level")
        .and_then(|s| {
            let s = s.trim();
            // Saturate while parsing but still reject a non-digit suffix.
            s.strip_prefix('+')
                .unwrap_or(s)
                .bytes()
                .try_fold(0_u8, |n, digit| {
                    digit
                        .is_ascii_digit()
                        .then(|| (n * 10 + (digit - b'0')).min(6))
                })
        })
        .filter(|&n| n > 0)
        .unwrap_or(fallback);
    Some(PdfTag::H { level })
}

/// Map an HTML element local name to a `PdfTag` when the element has a
/// known semantic mapping. Returns `None` for elements that should not
/// participate in the StructTree (text-only wrappers, custom elements,
/// `<script>`, `<style>`, etc.).
///
/// Heading levels are encoded as `PdfTag::H { level }` with `level` in
/// `1..=6`. `<th>` defaults to `TableHeaderScope::Both`; callers that
/// read the `scope` HTML attribute should override this field after the
/// initial classification (fulgur-izp.8).
pub fn classify_element(local_name: &str) -> Option<PdfTag> {
    match local_name {
        "p" => Some(PdfTag::P),
        "h1" => Some(PdfTag::H { level: 1 }),
        "h2" => Some(PdfTag::H { level: 2 }),
        "h3" => Some(PdfTag::H { level: 3 }),
        "h4" => Some(PdfTag::H { level: 4 }),
        "h5" => Some(PdfTag::H { level: 5 }),
        "h6" => Some(PdfTag::H { level: 6 }),
        // HTML figures may contain text, multiple images or a table. Group
        // their children and leave each image in charge of its own alt text.
        "div" | "blockquote" | "section" | "article" | "main" | "aside" | "nav" | "header"
        | "footer" | "caption" | "figure" | "figcaption" => Some(PdfTag::Div),
        "span" => Some(PdfTag::Span),
        "img" | "svg" => Some(PdfTag::Figure),
        "ul" => Some(PdfTag::L {
            numbering: ListNumbering::Disc,
        }),
        "ol" => Some(PdfTag::L {
            numbering: ListNumbering::Decimal,
        }),
        "li" => Some(PdfTag::Li),
        "table" => Some(PdfTag::Table),
        "thead" => Some(PdfTag::THead),
        "tbody" => Some(PdfTag::TBody),
        "tfoot" => Some(PdfTag::TFoot),
        "tr" => Some(PdfTag::Tr),
        "th" => Some(PdfTag::Th {
            scope: TableHeaderScope::Both,
        }),
        "td" => Some(PdfTag::Td),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_are_cut_between_characters() {
        let mut label = ContentLabel::default();
        label.push("a");
        assert!(!label.is_full());
        // Three bytes each, so the limit falls inside a character.
        for _ in 0..3 {
            label.push(&"\u{6c34}".repeat(MAX_NAME_BYTES));
        }
        let name = label.finish().unwrap();
        assert!((MAX_NAME_BYTES - 2..=MAX_NAME_BYTES).contains(&name.len()));
    }

    #[test]
    fn leading_whitespace_does_not_use_up_a_name() {
        let mut label = ContentLabel::default();
        label.push(&" ".repeat(MAX_NAME_BYTES));
        label.push(&"\n".repeat(MAX_NAME_BYTES));
        label.push("  Continue ");
        label.push("reading");
        assert_eq!(label.finish().as_deref(), Some("Continue reading"));
    }

    #[test]
    fn referenced_names_read_each_target_once_and_share_a_limit() {
        let mut names = ReferencedNames::default();
        let reads = std::cell::Cell::new(0);
        let text = |_: usize| {
            reads.set(reads.get() + 1);
            "a".repeat(MAX_NAME_BYTES * 2)
        };
        let mut total = 0;
        let mut labels = 0;
        loop {
            let expected = names.has_label([7], text);
            let label = names.label([7, 7], text);
            assert_eq!(label.is_some(), expected, "after {labels} labels");
            let Some(label) = label else { break };
            assert_eq!(label.len(), MAX_NAME_BYTES);
            total += label.len();
            labels += 1;
            assert!(labels < 10_000, "the limit was never reached");
        }
        assert_eq!(reads.get(), 1);
        assert!(total <= MAX_REFERENCED_BYTES);
        assert!(total > MAX_REFERENCED_BYTES - MAX_NAME_BYTES);
        // Discarding node ids must not renew the limit.
        names.clear_targets();
        assert!(!names.has_label([7], text));
        assert_eq!(names.label([7], text), None);
    }

    #[test]
    fn referenced_names_join_distinct_targets_in_order() {
        let names = ReferencedNames::default();
        let text = |id: usize| ["", " first ", "second"][id].to_owned();
        assert_eq!(
            names.label([2, 0, 1, 2], text).as_deref(),
            Some("second first")
        );
        assert_eq!(names.label([0], text), None);
        assert!(!names.has_label([0], text));
    }

    #[test]
    fn heading_levels_do_not_reclassify_links_or_list_items() {
        let heading = |name: &str, role: &str, level: &str| {
            let attrs = [("role", role), ("aria-level", level)];
            heading_tag(name, |key| {
                attrs
                    .iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, value)| *value)
            })
        };
        assert_eq!(
            heading("div", "heading", " 7 "),
            Some(PdfTag::H { level: 6 })
        );
        assert_eq!(
            heading("span", "heading", "0"),
            Some(PdfTag::H { level: 2 })
        );
        for level in ["4294967296", "+99999999999999999999999999999999999"] {
            assert_eq!(
                heading("div", "heading", level),
                Some(PdfTag::H { level: 6 })
            );
            assert_eq!(heading("h4", "", level), Some(PdfTag::H { level: 6 }));
        }
        for level in ["0000", "+", "-1", "99999999999999999x"] {
            assert_eq!(heading("h4", "", level), Some(PdfTag::H { level: 4 }));
        }
        assert_eq!(heading("h4", "", " +0003 "), Some(PdfTag::H { level: 3 }));
        assert_eq!(heading("h4", "", "invalid"), Some(PdfTag::H { level: 4 }));
        assert_eq!(heading("p", "doc-footnote heading", "1"), None);
        assert_eq!(heading("p", " \t\n", "1"), None);
        assert_eq!(heading_tag("div", |_| None), None);
        assert_eq!(
            heading_tag("span", |key| (key == "role").then_some("  HEADING note")),
            Some(PdfTag::H { level: 2 })
        );
        assert_eq!(heading_tag("h3", |_| None), Some(PdfTag::H { level: 3 }));
        for name in ["a", "li", "table", "th"] {
            assert_eq!(heading(name, "heading", "1"), None);
        }
    }

    #[test]
    fn classify_element_recognises_block_text() {
        assert_eq!(classify_element("p"), Some(PdfTag::P));
        assert_eq!(classify_element("h1"), Some(PdfTag::H { level: 1 }));
        assert_eq!(classify_element("h6"), Some(PdfTag::H { level: 6 }));
    }

    #[test]
    fn classify_element_h2_through_h5_have_correct_levels() {
        assert_eq!(classify_element("h2"), Some(PdfTag::H { level: 2 }));
        assert_eq!(classify_element("h3"), Some(PdfTag::H { level: 3 }));
        assert_eq!(classify_element("h4"), Some(PdfTag::H { level: 4 }));
        assert_eq!(classify_element("h5"), Some(PdfTag::H { level: 5 }));
    }

    #[test]
    fn classify_element_empty_string_returns_none() {
        assert_eq!(classify_element(""), None);
    }

    #[test]
    fn classify_element_recognises_generic_containers_as_div() {
        for tag in [
            "div",
            "blockquote",
            "section",
            "article",
            "main",
            "aside",
            "nav",
            "header",
            "footer",
            "caption",
        ] {
            assert_eq!(classify_element(tag), Some(PdfTag::Div), "tag = {tag}");
        }
    }

    #[test]
    fn classify_element_recognises_span_and_img() {
        assert_eq!(classify_element("span"), Some(PdfTag::Span));
        assert_eq!(classify_element("img"), Some(PdfTag::Figure));
        assert_eq!(classify_element("svg"), Some(PdfTag::Figure));
    }

    #[test]
    fn classify_element_recognises_lists_and_tables() {
        assert_eq!(
            classify_element("ul"),
            Some(PdfTag::L {
                numbering: ListNumbering::Disc
            })
        );
        assert_eq!(
            classify_element("ol"),
            Some(PdfTag::L {
                numbering: ListNumbering::Decimal
            })
        );
        assert_eq!(classify_element("li"), Some(PdfTag::Li));
        assert_eq!(classify_element("table"), Some(PdfTag::Table));
        assert_eq!(classify_element("thead"), Some(PdfTag::THead));
        assert_eq!(classify_element("tbody"), Some(PdfTag::TBody));
        assert_eq!(classify_element("tfoot"), Some(PdfTag::TFoot));
        assert_eq!(classify_element("tr"), Some(PdfTag::Tr));
        assert_eq!(
            classify_element("th"),
            Some(PdfTag::Th {
                scope: TableHeaderScope::Both
            })
        );
        assert_eq!(classify_element("td"), Some(PdfTag::Td));
    }

    #[test]
    fn classify_element_returns_none_for_unrecognised() {
        assert_eq!(classify_element("script"), None);
        assert_eq!(classify_element("style"), None);
        assert_eq!(classify_element("custom-tag"), None);
        assert_eq!(classify_element("a"), None);
        assert_eq!(classify_element("body"), None);
        assert_eq!(classify_element("html"), None);
    }

    // --- SemanticEntry construction and derived-trait coverage ---

    #[test]
    fn semantic_entry_fields_accessible_with_none_parent_and_alt() {
        let entry = SemanticEntry {
            tag: PdfTag::P,
            parent: None,
            alt_text: None,
        };
        assert!(matches!(entry.tag, PdfTag::P));
        assert!(entry.parent.is_none());
        assert!(entry.alt_text.is_none());
    }

    #[test]
    fn semantic_entry_fields_accessible_with_some_parent_and_alt() {
        let entry = SemanticEntry {
            tag: PdfTag::H { level: 2 },
            parent: Some(42),
            alt_text: Some("chapter heading".to_owned()),
        };
        assert_eq!(entry.parent, Some(42));
        assert_eq!(entry.alt_text.as_deref(), Some("chapter heading"));
    }

    #[test]
    fn semantic_entry_clone_preserves_all_fields() {
        let entry = SemanticEntry {
            tag: PdfTag::Figure,
            parent: Some(7),
            alt_text: Some("company logo".to_owned()),
        };
        let cloned = entry.clone();
        assert_eq!(cloned.tag, entry.tag);
        assert_eq!(cloned.parent, entry.parent);
        assert_eq!(cloned.alt_text, entry.alt_text);
    }

    #[test]
    fn semantic_entry_clone_with_none_fields() {
        let entry = SemanticEntry {
            tag: PdfTag::Div,
            parent: None,
            alt_text: None,
        };
        let cloned = entry.clone();
        assert_eq!(cloned.tag, entry.tag);
        assert!(cloned.parent.is_none());
        assert!(cloned.alt_text.is_none());
    }

    #[test]
    fn semantic_entry_debug_contains_struct_name_and_tag() {
        let entry = SemanticEntry {
            tag: PdfTag::Table,
            parent: Some(3),
            alt_text: None,
        };
        let s = format!("{entry:?}");
        assert!(s.contains("SemanticEntry"));
        assert!(s.contains("Table"));
        // Verify payload values appear in the debug output.
        assert!(
            s.contains("Some(3)"),
            "parent should appear as Some(3), got: {s}"
        );
        assert!(s.contains("None"), "alt_text: None should appear, got: {s}");
        // PdfTag::L and PdfTag::Th field values must also be visible in their debug output.
        assert!(
            format!(
                "{:?}",
                PdfTag::L {
                    numbering: ListNumbering::Disc
                }
            )
            .contains("Disc"),
            "PdfTag::L debug must include numbering variant name"
        );
        assert!(
            format!(
                "{:?}",
                PdfTag::Th {
                    scope: TableHeaderScope::Column
                }
            )
            .contains("Column"),
            "PdfTag::Th debug must include scope variant name"
        );
    }

    // --- PdfTag Clone coverage for field-carrying variants ---

    #[test]
    fn pdf_tag_clone_heading_variant() {
        let original = PdfTag::H { level: 3 };
        let cloned = original.clone();
        assert_eq!(original, cloned);
    }

    #[test]
    fn pdf_tag_clone_list_variant() {
        let original = PdfTag::L {
            numbering: ListNumbering::Decimal,
        };
        let cloned = original.clone();
        assert_eq!(original, cloned);
    }

    #[test]
    fn pdf_tag_clone_th_variant() {
        let original = PdfTag::Th {
            scope: TableHeaderScope::Row,
        };
        let cloned = original.clone();
        assert_eq!(original, cloned);
    }

    #[test]
    fn pdf_tag_clone_unit_variants() {
        for tag in [
            PdfTag::P,
            PdfTag::Div,
            PdfTag::Span,
            PdfTag::Figure,
            PdfTag::Lbl,
            PdfTag::LBody,
            PdfTag::Li,
            PdfTag::Table,
            PdfTag::THead,
            PdfTag::TBody,
            PdfTag::TFoot,
            PdfTag::Tr,
            PdfTag::Td,
            PdfTag::Link,
        ] {
            assert_eq!(tag.clone(), tag);
        }
    }

    // --- PdfTag Debug formatting ---

    #[test]
    fn pdf_tag_debug_unit_variants() {
        assert!(format!("{:?}", PdfTag::P).contains("P"));
        assert!(format!("{:?}", PdfTag::Div).contains("Div"));
        assert!(format!("{:?}", PdfTag::Span).contains("Span"));
        assert!(format!("{:?}", PdfTag::Figure).contains("Figure"));
        assert!(format!("{:?}", PdfTag::Lbl).contains("Lbl"));
        assert!(format!("{:?}", PdfTag::LBody).contains("LBody"));
        assert!(format!("{:?}", PdfTag::Li).contains("Li"));
        assert!(format!("{:?}", PdfTag::Table).contains("Table"));
        assert!(format!("{:?}", PdfTag::THead).contains("THead"));
        assert!(format!("{:?}", PdfTag::TBody).contains("TBody"));
        assert!(format!("{:?}", PdfTag::TFoot).contains("TFoot"));
        assert!(format!("{:?}", PdfTag::Tr).contains("Tr"));
        assert!(format!("{:?}", PdfTag::Td).contains("Td"));
        assert!(format!("{:?}", PdfTag::Link).contains("Link"));
    }

    #[test]
    fn pdf_tag_debug_field_variants() {
        assert!(format!("{:?}", PdfTag::H { level: 4 }).contains("4"));
        assert!(
            format!(
                "{:?}",
                PdfTag::L {
                    numbering: ListNumbering::Disc
                }
            )
            .contains("L")
        );
        assert!(
            format!(
                "{:?}",
                PdfTag::Th {
                    scope: TableHeaderScope::Column
                }
            )
            .contains("Th")
        );
    }

    // --- classify_element edge cases ---

    #[test]
    fn classify_element_groups_figure_content_separately_from_images() {
        assert_eq!(classify_element("figure"), Some(PdfTag::Div));
        assert_eq!(classify_element("figcaption"), Some(PdfTag::Div));
        assert_eq!(classify_element("img"), Some(PdfTag::Figure));
    }

    #[test]
    fn classify_element_anchor_and_link_return_none() {
        // <a> and <link> have no mapping in classify_element;
        // PdfTag::Link is set by the convert pass directly.
        assert_eq!(classify_element("a"), None);
        assert_eq!(classify_element("link"), None);
    }

    // --- PdfTag::PartialEq inequality tests ---
    //
    // The existing tests only compare same-variant values (e.g. `assert_eq!(tag.clone(), tag)`).
    // Cross-variant comparisons exercise the `_ => false` catch-all arm that the
    // `#[derive(PartialEq)]` macro generates, and field-inequality cases exercise the
    // false-branch of each per-field sub-comparison.

    #[test]
    fn pdf_tag_partial_eq_different_unit_variants_are_unequal() {
        assert_ne!(PdfTag::P, PdfTag::Div);
        assert_ne!(PdfTag::P, PdfTag::Span);
        assert_ne!(PdfTag::Div, PdfTag::Span);
        assert_ne!(PdfTag::Li, PdfTag::Lbl);
        assert_ne!(PdfTag::Lbl, PdfTag::LBody);
        assert_ne!(PdfTag::Td, PdfTag::Tr);
        assert_ne!(PdfTag::THead, PdfTag::TBody);
        assert_ne!(PdfTag::TBody, PdfTag::TFoot);
        assert_ne!(PdfTag::Table, PdfTag::Tr);
        assert_ne!(PdfTag::Link, PdfTag::Span);
        assert_ne!(PdfTag::Figure, PdfTag::Div);
    }

    #[test]
    fn pdf_tag_partial_eq_heading_level_inequality() {
        // Same variant, different field value → must be unequal.
        assert_ne!(PdfTag::H { level: 1 }, PdfTag::H { level: 2 });
        assert_ne!(PdfTag::H { level: 3 }, PdfTag::H { level: 4 });
        assert_ne!(PdfTag::H { level: 1 }, PdfTag::H { level: 6 });
    }

    #[test]
    fn pdf_tag_partial_eq_heading_vs_unit_variant() {
        assert_ne!(PdfTag::H { level: 1 }, PdfTag::P);
        assert_ne!(PdfTag::H { level: 2 }, PdfTag::Div);
    }

    #[test]
    fn pdf_tag_partial_eq_list_numbering_inequality() {
        assert_ne!(
            PdfTag::L {
                numbering: ListNumbering::Disc
            },
            PdfTag::L {
                numbering: ListNumbering::Decimal
            }
        );
    }

    #[test]
    fn pdf_tag_partial_eq_th_scope_inequality() {
        assert_ne!(
            PdfTag::Th {
                scope: TableHeaderScope::Row
            },
            PdfTag::Th {
                scope: TableHeaderScope::Column
            }
        );
        assert_ne!(
            PdfTag::Th {
                scope: TableHeaderScope::Both
            },
            PdfTag::Th {
                scope: TableHeaderScope::Row
            }
        );
    }

    #[test]
    fn pdf_tag_partial_eq_field_variants_vs_unit_variants() {
        assert_ne!(
            PdfTag::L {
                numbering: ListNumbering::Disc
            },
            PdfTag::Li
        );
        assert_ne!(
            PdfTag::Th {
                scope: TableHeaderScope::Both
            },
            PdfTag::Td
        );
    }

    /// Table-driven exhaustive cross-variant inequality check for all 14 unit variants.
    ///
    /// This exercises every discriminant pair in the derived `PartialEq` match —
    /// specifically the `_ => false` catch-all arm for differing variants — for
    /// every combination of unit `PdfTag` variants.
    #[test]
    fn pdf_tag_partial_eq_all_unit_pairs_are_unequal_across_types() {
        let all_units = [
            PdfTag::P,
            PdfTag::Div,
            PdfTag::Span,
            PdfTag::Figure,
            PdfTag::Lbl,
            PdfTag::LBody,
            PdfTag::Li,
            PdfTag::Table,
            PdfTag::THead,
            PdfTag::TBody,
            PdfTag::TFoot,
            PdfTag::Tr,
            PdfTag::Td,
            PdfTag::Link,
        ];
        for (i, a) in all_units.iter().enumerate() {
            for (j, b) in all_units.iter().enumerate() {
                if i == j {
                    assert_eq!(a, b, "variant at index {i} must equal itself");
                } else {
                    assert_ne!(a, b, "variants at indices {i} and {j} must not be equal");
                }
            }
        }
    }

    // --- classify_element out-of-range heading levels ---

    #[test]
    fn classify_element_heading_levels_out_of_range_return_none() {
        // Only h1–h6 map to PdfTag::H. h0, h7, h8, … must return None
        // so unknown heading-like idents don't silently produce a H tag.
        assert_eq!(classify_element("h0"), None);
        assert_eq!(classify_element("h7"), None);
        assert_eq!(classify_element("h9"), None);
    }

    // --- classify_element does not match case-insensitively ---

    #[test]
    fn classify_element_requires_lowercase_input() {
        // HTML local names are always lowercase after parsing, but the function
        // accepts `&str` and must not match uppercase forms.
        assert_eq!(classify_element("P"), None);
        assert_eq!(classify_element("DIV"), None);
        assert_eq!(classify_element("Span"), None);
        assert_eq!(classify_element("H1"), None);
    }
}
