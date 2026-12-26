//! Reuse fixed-table page geometry only when every replacement preserves the sampled line geometry.

pub(super) mod variable;
mod wrapped;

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
    let frames = pages
        .each_ref()
        .map(|page| collect_frame(page, &initial, true));
    let [Some(first), Some(middle), Some(final_page)] = &frames else {
        return Ok(None);
    };
    let mut cycle = Vec::new();
    if middle.has_varying_rows() || first.has_varying_rows() {
        if continuation || !rows.ends_table() {
            return Ok(None);
        }
        let Some(pattern) = repeating_pages(sample, &initial, first, middle) else {
            return Ok(None);
        };
        cycle = pattern;
        // The final page must begin with the row that was pushed off the
        // preceding template. Its remaining rows use the actual ending layout.
        let Some(prior) = rows.row_count().checked_sub(first.count + final_page.count) else {
            return Ok(None);
        };
        let next = &cycle[(prior / middle.count) % cycle.len()].1;
        if !next.same_first_row(final_page) {
            return Ok(None);
        }
    }
    // Keep at most a small window of shaped pages alive. A renderer already
    // running on a pool worker must never block waiting for that same pool.
    let parallel = rayon::current_thread_index().is_none() && rayon::current_num_threads() > 1;
    let limit = if parallel {
        rayon::current_num_threads().min(4) * 3
    } else {
        1
    };
    while consumed < rows.row_count() {
        let mut batch = Vec::with_capacity(limit);
        while consumed < rows.row_count() && batch.len() < limit {
            let (page, frame) = if consumed == 0 && !continuation {
                (pages[0], first)
            } else if rows.ends_table() && rows.row_count() - consumed == final_page.count {
                (pages[2], final_page)
            } else if !cycle.is_empty() {
                let item = &cycle[(index as usize + batch.len() - 1) % cycle.len()];
                (item.0, &item.1)
            } else {
                (pages[1], middle)
            };
            let count = frame.count;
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
            let cells: Vec<raikiri_html::TableTextCell> = queue.drain(..count).flatten().collect();

            batch.push((page, frame, columns, cells));
            consumed += count;
        }
        let fonts = &fonts;
        // Keep PDF state on the calling thread. Independent one-shot channels
        // let a later page finish without blocking an earlier one.
        let accepted = rayon::in_place_scope_fifo(|scope| -> std::io::Result<bool> {
            let mut pending = Vec::with_capacity(batch.len());
            for (page, frame, columns, cells) in &batch {
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                pending.push((page, rx));
                let work = move || {
                    let _ = tx.send(prepare(fonts, frame, *columns, cells));
                };
                if parallel {
                    scope.spawn_fifo(move |_| work());
                } else {
                    work();
                }
            }
            for (page, rx) in pending {
                let Ok(Some(runs)) = rx.recv() else {
                    return Ok(false);
                };
                if sink.painter.is_none() {
                    sink.start(Some(page), sink.document_url.clone())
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
                    .page_with_runs(page, &[], &targets, &runs)
                    .map_err(std::io::Error::other)?;
                sink.pages.push(PendingPage {
                    page_box: page.geometry().page_box,
                    margin_boxes: false,
                    internal_links: links,
                    space: RootSpace::of_page(page),
                });
                index += 1;
            }
            Ok(true)
        })?;
        if !accepted {
            return Ok(None);
        }
    }
    #[cfg(test)]
    super::COMPLETED_TABLE_SAMPLES.set(super::COMPLETED_TABLE_SAMPLES.get() + 1);
    Ok(Some(index))
}

fn prepare<'a>(
    fonts: &raikiri_html::FontCollection,
    frame: &Frame<'a>,
    columns: usize,
    cells: &'a [raikiri_html::TableTextCell],
) -> Option<Vec<PositionedGlyphRun<'a>>> {
    let Frame {
        count,
        originals,
        slots,
    } = frame;
    let count = *count;
    let mut doc = Document::new();
    doc.set_font_collection(fonts.clone());
    if cells.iter().any(|cell| {
        cell.text.is_empty() || cell.text.contains(['\n', '\r']) || cell.text.contains("  ")
    }) {
        return None;
    }
    if slots.len() != cells.len() {
        return None;
    }
    let mut runs = originals.clone();
    let mut splits = None;
    for column in 0..columns {
        let width = slots[column].width;
        let positions = (column..cells.len()).step_by(columns);
        let wrapped = positions.clone().any(|pos| slots[pos].lines > 1);
        if positions
            .clone()
            .any(|pos| slots[pos].style != slots[column].style || slots[pos].width != width)
        {
            return None;
        }
        if wrapped {
            wrapped::replace_column(fonts, slots, cells, positions, &mut runs, &mut splits)?;
            continue;
        }
        let mut joined = String::new();
        for pos in positions.clone() {
            if !joined.is_empty() {
                joined.push('\n');
            }
            joined.push_str(&cells[pos].text);
        }
        let shaped = doc.shape_standalone_cell_runs(&joined, &slots[column].style, width)?;
        if shaped.len() != count {
            return None;
        }
        for (cell, pos) in shaped.into_iter().zip(positions) {
            let run = &mut runs[slots[pos].index];
            if run.font.id != cell.font
                || run.font_size != cell.font_size
                || !run.normalized_coords.is_empty()
                || !run.variations.is_empty()
                || run.synthesis != Default::default()
            {
                return None;
            }
            if !cell.run_starts.is_empty() {
                let starts = splits.get_or_insert_with(|| vec![Vec::new(); originals.len()]);
                starts[slots[pos].index] = cell.run_starts;
            }
            run.advance = cell.advance;
            run.glyphs = cell.glyphs;
            run.text = &cells[pos].text;
        }
    }
    if let Some(splits) = splits {
        runs = split_script_runs(runs, splits);
    }

    Some(runs)
}

pub(super) struct Slot {
    pub(super) index: usize,
    lines: usize,
    pub(super) width: f32,
    pub(super) style: StandaloneStyle,
}

pub(super) struct Frame<'a> {
    pub(super) count: usize,
    pub(super) originals: Vec<PositionedGlyphRun<'a>>,
    pub(super) slots: Vec<Slot>,
}

impl Frame<'_> {
    fn columns(&self) -> Option<usize> {
        let n = self.slots.len().checked_div(self.count)?;
        (n > 0 && self.slots.len() == n * self.count).then_some(n)
    }
    fn has_varying_rows(&self) -> bool {
        let Some(n) = self.columns() else { return true };
        self.slots
            .iter()
            .zip(self.slots.iter().skip(n))
            .any(|(a, b)| a.lines != b.lines)
    }
    fn same_first_row(&self, other: &Self) -> bool {
        let Some(n) = self.columns() else {
            return false;
        };
        other.columns() == Some(n)
            && self.slots[..n].iter().zip(&other.slots).all(|(a, b)| {
                a.lines == b.lines
                    && a.width == b.width
                    && a.style == b.style
                    && self.originals[a.index].font.id == other.originals[b.index].font.id
            })
    }
}

// Reuse only complete interior pages. Check the first row after a cycle
// as lookahead so wrapping around cannot silently move a page boundary.
fn repeating_pages<'a>(
    sample: &'a raikiri_html::DocumentLayout,
    initial: &ComputedValues,
    first: &Frame<'_>,
    middle: &Frame<'_>,
) -> Option<Vec<(Page<'a>, Frame<'a>)>> {
    let mut cycle = Vec::new();
    for index in 1..sample.pages().len().checked_sub(1)? {
        let page = sample.page(index as u32)?;
        let frame = collect_frame(&page, initial, true)?;
        if frame.count != middle.count || frame.columns()? != middle.columns()? {
            return None;
        }
        let repeats = frame.count == first.count
            && frame.columns()? == first.columns()?
            && frame
                .slots
                .iter()
                .zip(&first.slots)
                .all(|(a, b)| a.lines == b.lines);
        cycle.push((page, frame));
        if repeats {
            let next = collect_frame(&sample.page(index as u32 + 1)?, initial, true)?;
            if next.same_first_row(middle) {
                return Some(cycle);
            }
        }
    }
    None
}

pub(super) fn frame<'a>(page: &Page<'a>, initial: &ComputedValues) -> Option<Frame<'a>> {
    collect_frame(page, initial, false)
}

fn collect_frame<'a>(page: &Page<'a>, initial: &ComputedValues, fixed: bool) -> Option<Frame<'a>> {
    let dom = page.dom();
    let runs = page.text_runs();
    let mut originals = Vec::with_capacity(runs.len());
    let mut end = 0;
    let mut cell_runs: std::collections::HashMap<_, (usize, usize)> =
        std::collections::HashMap::new();
    for run in runs {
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
                if let Some((index, lines)) = cell_runs.get_mut(&cell) {
                    // A change of script can split a single text node into several runs.
                    // Fixed cells replace the whole line and retain only its first origin.
                    let first: &PositionedGlyphRun<'_> = originals.last()?;
                    let next_line =
                        run.line.index == first.line.index + 1 && run.line.root == first.line.root;
                    if !fixed
                        || *index + *lines != originals.len()
                        || run.source != first.source
                        || (!next_line
                            && (run.line != first.line
                                || run.origin.1 != first.origin.1
                                || run.text_offset != end))
                        || (next_line
                            && (run.origin.1 <= first.origin.1
                                || run.origin.0 != originals[*index].origin.0))
                        || run.font.id != first.font.id
                        || run.font_size != first.font_size
                        || run.color != first.color
                        || !run.normalized_coords.is_empty()
                        || !run.variations.is_empty()
                        || run.synthesis != Default::default()
                        || !run.decorations.is_empty()
                        || !run.shadows.is_empty()
                        || run.transform.is_some()
                    {
                        return None;
                    }
                    if next_line {
                        *lines += 1;
                        end = run.text_offset + run.text.len();
                        originals.push(run);
                        continue;
                    }
                    end += run.text.len();
                    continue;
                }
                cell_runs.insert(cell, (originals.len(), 1));
                end = run.text.len();
            }
            _ => return None,
        }
        originals.push(run);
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
            // Standalone shaping cannot reproduce language-specific glyph selection.
            // An empty lang resets inheritance, just as in ordinary layout.
            if std::iter::successors(Some(cell), |&node| dom.parent(node))
                .find_map(|node| dom.attr(node, "lang"))
                .is_some_and(|lang| !lang.trim().is_empty())
            {
                return None;
            }
            let (index, lines) = cell_runs.remove(&cell)?;
            let width = *widths.get(&cell)?;
            let cv = page.computed(cell)?;
            // Later rows may wrap even when every sampled value fits one line.
            if fixed
                && (cv.white_space != initial.white_space
                    || cv.white_space_collapse != initial.white_space_collapse
                    || cv.text_wrap != initial.text_wrap
                    || cv.text_wrap_style != initial.text_wrap_style
                    || cv.word_break != initial.word_break
                    || cv.line_break != initial.line_break
                    || cv.overflow_wrap != initial.overflow_wrap)
            {
                return None;
            }
            let style = cell_style(cv, &originals[index], initial)?;
            slots.push(Slot {
                lines,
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

// Keep the same PDF text boundaries as ordinary layout, even within one face.
fn split_script_runs<'a>(
    runs: Vec<PositionedGlyphRun<'a>>,
    splits: Vec<Vec<usize>>,
) -> Vec<PositionedGlyphRun<'a>> {
    let mut out = Vec::with_capacity(runs.len() + splits.iter().map(Vec::len).sum::<usize>());
    for (mut run, starts) in runs.into_iter().zip(splits) {
        if starts.is_empty() {
            out.push(run);
            continue;
        }
        let glyphs = std::mem::take(&mut run.glyphs);
        let mut start = 0;
        let mut pen = 0.;
        for end in starts.into_iter().chain(std::iter::once(glyphs.len())) {
            let mut part = run.clone();
            let offset = glyphs[start].text_range.start;
            part.text_offset += offset;
            part.text = &run.text[offset..glyphs[end - 1].text_range.end];
            part.origin.0 += pen;
            part.glyphs = glyphs[start..end].to_vec();
            part.advance = 0.;
            for glyph in &mut part.glyphs {
                glyph.text_range.start -= offset;
                glyph.text_range.end -= offset;
                part.advance += glyph.advance;
            }
            pen += part.advance;
            out.push(part);
            start = end;
        }
    }
    out
}

#[cfg(test)]
mod tests;
