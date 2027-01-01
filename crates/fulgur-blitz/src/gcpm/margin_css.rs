//! Narrows the document stylesheet to the rules a `@page` margin-box
//! document can match.
//!
//! Every margin-box measure / render parses a small HTML document that
//! embeds the whole document stylesheet. The elements in those documents
//! are few and known in advance: the fixed wrapper (`html`, `head`, `style`,
//! `body`, `div`), the `<span>`s that content resolution emits, and the
//! serialized `position: running()` elements. A style rule whose selectors
//! all require a tag, class or id that none of those elements carries can
//! never apply there, so dropping it changes nothing but the parse cost.
//!
//! The filter is conservative throughout: whenever a construct is not
//! understood, the rule is kept. Kept rules are copied from the source text
//! verbatim and in order, so the cascade among them is unchanged.

use cssparser::{ParseError, Parser, ParserInput, Token};
use std::collections::BTreeSet;

/// Tags that can appear in a margin-box document besides those inside
/// running elements: the wrapper document, the `<span>`s emitted by
/// `gcpm::counter::resolve_content_to_html*`, and elements the HTML parser
/// may insert implicitly while re-parsing serialized running content.
const FIXED_TAGS: &[&str] = &[
    "html", "head", "body", "style", "div", "span", "b", "tbody", "tr", "colgroup",
];

/// At-rules whose block holds a rule list that is filtered recursively.
/// `@layer` blocks stay in place even when emptied, because a layer's
/// position in the cascade is fixed by its first appearance.
const RECURSIVE_AT_RULES: &[&str] = &["media", "supports", "container", "layer"];

/// Grouping rules nested deeper than this are kept verbatim instead of
/// being filtered, so the recursion depth stays bounded whatever the input.
/// Skipping a block in cssparser is iterative.
const MAX_FILTER_DEPTH: usize = 16;

/// Every name a margin-box element might carry, ASCII-lowercased.
///
/// This is a superset: it holds every identifier-like run of the running
/// elements' serialized HTML (tag names, class tokens, ids, but also
/// attribute names and words of text). Extra names only keep extra rules.
/// Names are lowercased because the margin documents have no doctype, so
/// they are rendered in quirks mode, where class and id selectors match
/// ASCII case-insensitively.
#[derive(Debug, Default)]
pub(crate) struct MarginVocabulary {
    names: BTreeSet<String>,
}

impl MarginVocabulary {
    pub(crate) fn new<'a>(running_htmls: impl IntoIterator<Item = &'a str>) -> Self {
        let mut names: BTreeSet<String> = FIXED_TAGS.iter().map(|t| t.to_string()).collect();
        for html in running_htmls {
            for run in html.split(|c: char| !is_name_char(c)) {
                if !run.is_empty() {
                    names.insert(run.to_ascii_lowercase());
                }
            }
        }
        Self { names }
    }

    fn contains(&self, name: &str) -> bool {
        self.names.contains(&name.to_ascii_lowercase())
    }
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_' || !c.is_ascii()
}

/// Returns `css` without the style rules no margin-box element can match.
pub(crate) fn filter_margin_css(css: &str, vocab: &MarginVocabulary) -> String {
    let mut input = ParserInput::new(css);
    let mut parser = Parser::new(&mut input);
    let mut out = String::with_capacity(css.len());
    filter_rule_list(&mut parser, vocab, &mut out, 0);
    out
}

type NoError = ParseError<'static, ()>;

/// Consumes the rest of the current block, reporting whether it contains a
/// nested `{}` block (a nested rule).
fn consume_block_rest(p: &mut Parser<'_, '_>) -> bool {
    let mut nested = false;
    while let Ok(tok) = p.next_including_whitespace_and_comments() {
        if matches!(tok, Token::CurlyBracketBlock) {
            nested = true;
        }
    }
    nested
}

fn filter_rule_list(
    p: &mut Parser<'_, '_>,
    vocab: &MarginVocabulary,
    out: &mut String,
    depth: usize,
) {
    loop {
        let start = p.position();
        let Ok(tok) = p.next_including_whitespace_and_comments() else {
            return;
        };
        let tok = tok.clone();
        match tok {
            Token::AtKeyword(name) => {
                let name = name.to_ascii_lowercase();
                loop {
                    let Ok(tok) = p.next_including_whitespace_and_comments() else {
                        out.push_str(p.slice_from(start));
                        return;
                    };
                    match tok {
                        Token::Semicolon => {
                            out.push_str(p.slice_from(start));
                            break;
                        }
                        Token::CurlyBracketBlock => {
                            if depth < MAX_FILTER_DEPTH
                                && RECURSIVE_AT_RULES.contains(&name.as_str())
                            {
                                out.push_str(p.slice_from(start));
                                let _ = p.parse_nested_block(|p| {
                                    filter_rule_list(p, vocab, out, depth + 1);
                                    Ok::<(), NoError>(())
                                });
                                out.push('}');
                            } else {
                                let _ = p.parse_nested_block(|p| {
                                    consume_block_rest(p);
                                    Ok::<(), NoError>(())
                                });
                                out.push_str(p.slice_from(start));
                            }
                            break;
                        }
                        _ => {}
                    }
                }
            }
            Token::WhiteSpace(_) | Token::Comment(_) | Token::CDO | Token::CDC => {
                out.push_str(p.slice_from(start));
            }
            _ => {
                // Qualified (style) rule: the prelude runs up to its block.
                let mut prelude_end = start;
                let mut has_block = matches!(tok, Token::CurlyBracketBlock);
                if !has_block {
                    loop {
                        let before = p.position();
                        match p.next_including_whitespace_and_comments() {
                            Ok(Token::CurlyBracketBlock) => {
                                prelude_end = before;
                                has_block = true;
                                break;
                            }
                            Ok(_) => {}
                            Err(_) => break,
                        }
                    }
                }
                if !has_block {
                    // Unterminated rule at end of input: keep it as written.
                    out.push_str(p.slice_from(start));
                    return;
                }
                let prelude = p.slice(start..prelude_end);
                let nested = p
                    .parse_nested_block(|p| Ok::<bool, NoError>(consume_block_rest(p)))
                    .unwrap_or(true);
                if nested || selector_list_may_match(prelude, vocab) {
                    out.push_str(p.slice_from(start));
                }
            }
        }
    }
}

/// One selector of a list, read compound by compound. Only the last
/// compound (the subject) decides: a selector can match an element only if
/// the element matches its subject compound.
#[derive(Default)]
struct SelectorScan {
    /// Names the current compound requires: `(kind, name)` where kind is
    /// irrelevant for the check — every one must be in the vocabulary.
    required: Vec<String>,
    uncertain: bool,
    after_dot: bool,
    after_colon: bool,
    pending_descendant: bool,
}

impl SelectorScan {
    fn start_compound_part(&mut self) {
        if self.pending_descendant {
            self.reset_compound();
        }
    }

    fn reset_compound(&mut self) {
        self.required.clear();
        self.uncertain = false;
        self.after_dot = false;
        self.after_colon = false;
        self.pending_descendant = false;
    }

    fn may_match(&self, vocab: &MarginVocabulary) -> bool {
        self.uncertain || self.required.iter().all(|n| vocab.contains(n))
    }
}

/// Whether any selector of a style rule's prelude might match an element
/// of a margin-box document. Unknown constructs count as a possible match.
fn selector_list_may_match(prelude: &str, vocab: &MarginVocabulary) -> bool {
    // cssparser unescapes identifiers, while the vocabulary is built from
    // raw serialized HTML: an escaped selector cannot be compared safely.
    if prelude.contains('\\') {
        return true;
    }
    // A comment is neither whitespace nor part of a name (`:/**/root` is
    // `:root`); rather than model that, keep any rule whose selector has one.
    if prelude.contains("/*") {
        return true;
    }
    let mut input = ParserInput::new(prelude);
    let mut p = Parser::new(&mut input);
    let mut scan = SelectorScan::default();
    while let Ok(tok) = p.next_including_whitespace_and_comments() {
        match tok.clone() {
            Token::Comma => {
                if scan.may_match(vocab) {
                    return true;
                }
                scan = SelectorScan::default();
            }
            Token::WhiteSpace(_) => {
                // A descendant combinator only if another compound follows;
                // trailing whitespace before `{` or `,` must not clear the
                // subject's requirements.
                if !scan.required.is_empty() || scan.uncertain {
                    scan.pending_descendant = true;
                }
                scan.after_dot = false;
                scan.after_colon = false;
            }
            Token::Delim('>' | '+' | '~') => scan.reset_compound(),
            Token::Delim('.') => {
                scan.start_compound_part();
                scan.after_dot = true;
            }
            Token::Delim('*') => {
                scan.start_compound_part();
            }
            Token::Colon => {
                scan.start_compound_part();
                scan.after_colon = true;
            }
            Token::Ident(name) => {
                scan.start_compound_part();
                if scan.after_dot || !scan.after_colon {
                    scan.required.push(name.to_string());
                }
                scan.after_dot = false;
                scan.after_colon = false;
            }
            Token::IDHash(name) => {
                scan.start_compound_part();
                scan.required.push(name.to_string());
            }
            // Pseudo-class arguments and attribute selectors only narrow a
            // compound further; skipping them (cssparser skips the block on
            // the next call) keeps the check conservative.
            Token::Function(_) | Token::SquareBracketBlock => {
                scan.start_compound_part();
                scan.after_dot = false;
                scan.after_colon = false;
            }
            _ => {
                scan.start_compound_part();
                scan.uncertain = true;
            }
        }
    }
    scan.may_match(vocab)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vocab(htmls: &[&str]) -> MarginVocabulary {
        MarginVocabulary::new(htmls.iter().copied())
    }

    fn filter(css: &str, htmls: &[&str]) -> String {
        filter_margin_css(css, &vocab(htmls))
    }

    #[test]
    fn drops_rules_for_absent_classes_ids_and_tags() {
        let out = filter(
            ".absent { color: red } #nope { color: red } table { color: red }",
            &[],
        );
        assert!(!out.contains("absent") && !out.contains("nope") && !out.contains("table"));
    }

    #[test]
    fn keeps_rules_for_running_element_names() {
        let html = r#"<header class="Running hdr" id="top"><em>Title</em></header>"#;
        let css = ".hdr { color: red } #top { color: blue } em { font-weight: bold } \
                   .page .hdr em { color: green } header > em { color: gray }";
        assert_eq!(filter(css, &[html]), css);
    }

    #[test]
    fn class_and_id_match_ignores_ascii_case() {
        // The margin documents render in quirks mode.
        let css = ".RUNNING { color: red } #TOP { color: blue }";
        assert_eq!(filter(css, &[r#"<p class="running" id="top">x</p>"#]), css);
    }

    #[test]
    fn keeps_wrapper_and_universal_rules() {
        let css = "html { font-size: 10pt } body { font-family: serif } div { margin: 0 } \
                   span { color: red } * { box-sizing: border-box } :root { --x: 1 } \
                   [data-x] { color: red }";
        assert_eq!(filter(css, &[]), css);
    }

    #[test]
    fn a_list_is_kept_when_any_selector_may_match() {
        let css = ".absent, body { color: red }";
        assert_eq!(filter(css, &[]), css);
    }

    #[test]
    fn only_the_subject_compound_decides() {
        // `.absent` is an ancestor, so `body` may still match.
        let css = ".absent body { color: red }";
        assert_eq!(filter(css, &[]), css);
        // The subject `.absent` cannot match whatever its ancestors are.
        assert_eq!(filter("body .absent { color: red }", &[]), "");
    }

    #[test]
    fn trailing_whitespace_does_not_clear_the_subject() {
        assert_eq!(filter(".absent  { color: red }", &[]), "");
        assert_eq!(filter(".absent , .gone { color: red }", &[]), "");
    }

    #[test]
    fn pseudo_classes_and_functions_do_not_add_requirements() {
        let css = "body:not(.absent) { color: red } :is(.absent) { color: red } \
                   div::before { content: 'x' } div:nth-child(2n of .absent) { color: red }";
        assert_eq!(filter(css, &[]), css);
        // But they do not rescue an absent class in the same compound.
        assert_eq!(filter(".absent:hover { color: red }", &[]), "");
    }

    #[test]
    fn uncertain_selectors_are_kept() {
        let css = r".a\:b { color: red } svg|rect { color: red } & { color: red }";
        assert_eq!(filter(css, &[]), css);
        // An uncertain ancestor does not rescue an absent subject.
        assert_eq!(filter("& .absent { color: red }", &[]), "");
    }

    #[test]
    fn rules_with_nested_blocks_are_kept() {
        let css = ".absent { .x { color: red } }";
        assert_eq!(filter(css, &[]), css);
    }

    #[test]
    fn at_rules_are_kept_or_filtered_recursively() {
        let css = "@font-face { font-family: X; src: url(x.ttf) } \
                   @import url(x.css); \
                   @media print { .absent { color: red } body { color: blue } } \
                   @layer base { .absent { color: red } } \
                   @keyframes k { from { opacity: 0 } }";
        let out = filter(css, &[]);
        assert!(out.contains("@font-face { font-family: X; src: url(x.ttf) }"));
        assert!(out.contains("@import url(x.css);"));
        assert!(out.contains("@media print {") && out.contains("body { color: blue }"));
        assert!(
            out.contains("@layer base {"),
            "an emptied @layer keeps its place"
        );
        assert!(out.contains("@keyframes k { from { opacity: 0 } }"));
        assert!(!out.contains("absent"));
    }

    #[test]
    fn kept_text_is_copied_verbatim_and_in_order() {
        let css = "/* c */ body{color:red}\n.absent{x:y}\n  div  >  span { margin : 0 }";
        assert_eq!(
            filter(css, &[]),
            "/* c */ body{color:red}\n\n  div  >  span { margin : 0 }"
        );
    }

    #[test]
    fn malformed_input_is_kept() {
        assert_eq!(filter(".absent { color: red", &[]), "");
        assert_eq!(filter("body { color: red", &[]), "body { color: red");
        assert_eq!(filter(".x", &[]), ".x");
        assert_eq!(filter("#123 { color: red }", &[]), "#123 { color: red }");
    }

    #[test]
    fn vocabulary_comes_from_running_html_tokens() {
        let v = vocab(&[r#"<p class="a-b c_d Ünï">text</p>"#]);
        for name in ["p", "CLASS", "a-b", "c_d", "Ünï", "text", "html", "span"] {
            assert!(v.contains(name), "{name}");
        }
        assert!(!v.contains("missing"));
        // Quirks-mode matching folds ASCII case only.
        assert!(!v.contains("ünï"));
    }

    #[test]
    fn comments_in_a_selector_keep_the_rule() {
        for css in [
            ":/**/root { color: red }",
            "div:/**/first-child { color: red }",
            ".absent/**/ { color: red }",
        ] {
            assert_eq!(filter(css, &[]), css);
        }
    }

    #[test]
    fn deep_grouping_rules_are_kept_without_deep_recursion() {
        let depth = 100_000;
        let css = format!(
            "{}.absent {{ color: red }}{}",
            "@layer x { ".repeat(depth),
            "}".repeat(depth)
        );
        let out = filter(&css, &[]);
        // Past the depth limit the block is copied as written.
        assert!(out.contains(".absent { color: red }"));
        // Within the limit, filtering still applies.
        assert_eq!(
            filter(
                "@media print { @layer a { .absent { x: y } body { x: y } } }",
                &[]
            ),
            "@media print { @layer a {  body { x: y } } }"
        );
    }
}
