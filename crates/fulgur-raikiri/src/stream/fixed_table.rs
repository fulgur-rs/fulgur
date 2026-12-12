//! Reuse fixed-table page geometry only when every replacement fits its original line.

use super::{LinkTargets, PdfSink, PendingPage, RootSpace};
use raikiri_dom::{Document, StandaloneStyle};
use raikiri_html::{Page, PositionedGlyphRun, RunSource, computed::ComputedValues};

pub(super) fn stage(
    sink: &mut PdfSink<'_, '_>,
    sample: &raikiri_html::DocumentLayout,
    ending: &raikiri_html::DocumentLayout,
    rows: &mut raikiri_html::TableTextRows<'_>,
) -> std::io::Result<Option<u32>> {
    let initial = raikiri_html::computed::ComputedValues::initial();
    let fonts = sink.resources.inline_engine_fonts();
    let mut doc = Document::new();
    doc.set_font_collection(fonts);
    let mut queue = std::collections::VecDeque::new();
    let mut consumed = 0usize;
    let mut index = 0u32;
    let (Some(first_page), Some(middle_page), Some(last)) =
        (sample.page(0), sample.page(1), ending.page(1))
    else {
        return Ok(None);
    };
    let continuation = !rows.starts_table();
    let pages = [first_page, middle_page, last];
    let frames = pages.each_ref().map(|page| frame(page, &initial));
    let [Some(first), Some(middle), Some(final_page)] = &frames else {
        return Ok(None);
    };
    while consumed < rows.row_count() {
        let (page, frame) = if index == 0 && !continuation {
            (pages[0], first)
        } else if rows.ends_table() && rows.row_count() - consumed == final_page.count {
            (pages[2], final_page)
        } else {
            (pages[1], middle)
        };
        let Frame {
            count,
            originals,
            slots,
        } = frame;
        let count = *count;
        if count == 0 || count > rows.row_count() - consumed {
            return Ok(None);
        }
        while queue.len() < count {
            let batch = rows.read_batch()?;
            if batch.is_empty() {
                return Ok(None);
            }
            queue.extend(batch);
        }
        let columns = queue.front().map(Vec::len).unwrap_or(0);
        if columns == 0 || queue.iter().take(count).any(|row| row.len() != columns) {
            return Ok(None);
        }
        let cells: Vec<_> = queue.drain(..count).flatten().collect();
        if cells.iter().any(|cell| {
            cell.text.is_empty() || cell.text.contains(['\n', '\r']) || cell.text.contains("  ")
        }) {
            return Ok(None);
        }
        if slots.len() != cells.len() {
            return Ok(None);
        }
        let mut runs = originals.clone();
        for column in 0..columns {
            let width = slots[column].width;
            let positions = (column..cells.len()).step_by(columns);
            let mut joined = String::new();
            for pos in positions.clone() {
                if slots[pos].style != slots[column].style || slots[pos].width != width {
                    return Ok(None);
                }
                if !joined.is_empty() {
                    joined.push('\n');
                }
                joined.push_str(&cells[pos].text);
            }
            let Some(shaped) = doc.shape_standalone_cells(&joined, &slots[column].style, width)
            else {
                return Ok(None);
            };
            for (cell, pos) in shaped.into_iter().zip(positions) {
                let run = &mut runs[slots[pos].index];
                if run.font.id != cell.font
                    || run.font_size != cell.font_size
                    || !run.normalized_coords.is_empty()
                    || !run.variations.is_empty()
                    || run.synthesis != Default::default()
                {
                    return Ok(None);
                }
                run.advance = cell.advance;
                run.glyphs = cell.glyphs;
                run.text = &cells[pos].text;
            }
        }
        if sink.painter.is_none() {
            sink.start(Some(&page), sink.document_url.clone())
                .map_err(std::io::Error::other)?;
        }
        let targets = LinkTargets {
            base_url: Some(sink.document_url),
            document_url: sink.document_url,
            anchors: None,
        };
        let links = sink
            .painter
            .as_mut()
            .unwrap()
            .page_with_runs(&page, &[], &targets, &runs)
            .map_err(std::io::Error::other)?;
        sink.pages.push(PendingPage {
            page_box: page.geometry().page_box,
            margin_boxes: false,
            internal_links: links,
            space: RootSpace::of_page(&page),
        });
        consumed += count;
        index += 1;
    }
    #[cfg(test)]
    super::COMPLETED_TABLE_SAMPLES.set(super::COMPLETED_TABLE_SAMPLES.get() + 1);
    Ok(Some(index))
}

pub(super) struct Slot {
    pub(super) index: usize,
    pub(super) width: f32,
    pub(super) style: StandaloneStyle,
}

pub(super) struct Frame<'a> {
    pub(super) count: usize,
    pub(super) originals: Vec<PositionedGlyphRun<'a>>,
    pub(super) slots: Vec<Slot>,
}

pub(super) fn frame<'a>(page: &Page<'a>, initial: &ComputedValues) -> Option<Frame<'a>> {
    let dom = page.dom();
    let originals = page.text_runs();
    let mut cell_runs = std::collections::HashMap::new();
    for (i, run) in originals.iter().enumerate() {
        let RunSource::Text(node) = run.source else {
            return None;
        };
        let cell = dom.parent(node)?;
        let row = dom.parent(cell)?;
        let section = dom.parent(row)?;
        match (
            dom.local_name(section),
            dom.local_name(row),
            dom.local_name(cell),
        ) {
            (Some("thead"), Some("tr"), Some("th" | "td")) => {}
            (Some("tbody"), Some("tr"), Some("td")) => {
                if cell_runs.insert(cell, i).is_some() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let widths: std::collections::HashMap<_, _> = page
        .fragments()
        .filter(|f| cell_runs.contains_key(&f.node()))
        .filter_map(|f| Some((f.node(), f.content_rect()?.width)))
        .collect();
    let mut slots = Vec::with_capacity(cell_runs.len());
    let mut count = 0;
    for row in page.fragments().map(|f| f.node()).filter(|&node| {
        dom.local_name(node) == Some("tr")
            && dom.parent(node).and_then(|p| dom.local_name(p)) == Some("tbody")
    }) {
        count += 1;
        for cell in dom
            .children(row)
            .filter(|&node| dom.local_name(node).is_some())
        {
            let index = cell_runs.remove(&cell)?;
            let width = *widths.get(&cell)?;
            let style = cell_style(page.computed(cell)?, &originals[index], initial)?;
            slots.push(Slot {
                index,
                width,
                style,
            });
        }
    }
    if !cell_runs.is_empty() {
        return None;
    }
    Some(Frame {
        count,
        originals,
        slots,
    })
}

fn cell_style(
    cv: &ComputedValues,
    run: &PositionedGlyphRun<'_>,
    initial: &ComputedValues,
) -> Option<StandaloneStyle> {
    if cv.text_align != initial.text_align
        || cv.direction != initial.direction
        || cv.writing_mode != initial.writing_mode
        || cv.font_weight != initial.font_weight
        || cv.letter_spacing != initial.letter_spacing
        || cv.word_spacing != initial.word_spacing
        || cv.font_style != initial.font_style
        || cv.font_feature_settings != initial.font_feature_settings
        || cv.font_variation_settings != initial.font_variation_settings
        || cv.font_variant_ligatures != initial.font_variant_ligatures
        || cv.font_kerning != initial.font_kerning
        || cv.text_transform != initial.text_transform
        || cv.text_align_last != initial.text_align_last
        || cv.text_indent != initial.text_indent
        || cv.hanging_punctuation != initial.hanging_punctuation
        || cv.font_variant_caps != initial.font_variant_caps
        || cv.font_variant_numeric != initial.font_variant_numeric
        || cv.font_variant_position != initial.font_variant_position
        || cv.font_variant_east_asian != initial.font_variant_east_asian
        || cv.font_language_override != initial.font_language_override
        || cv.font_synthesis != initial.font_synthesis
        || cv.text_emphasis_style != initial.text_emphasis_style
        || cv.text_combine_upright != initial.text_combine_upright
        || cv.hyphens != initial.hyphens
        || run.text_offset != 0
        || cv.line_height != initial.line_height
        || !run.decorations.is_empty()
        || !run.shadows.is_empty()
        || run.transform.is_some()
    {
        return None;
    }
    Some(StandaloneStyle {
        families: cv.font_family.to_vec(),
        font_size: run.font_size,
        ..Default::default()
    })
}
