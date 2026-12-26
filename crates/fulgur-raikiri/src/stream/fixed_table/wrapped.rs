//! Validate a wrapped column in parallel, retaining the sampled page origins.
use super::Slot;
use raikiri_dom::Document;
use raikiri_html::{FontCollection, PositionedGlyphRun, RunSource, TableTextCell};
use rayon::prelude::*;

pub(super) fn replace_column<'a>(
    fonts: &FontCollection,
    slots: &[Slot],
    cells: &'a [TableTextCell],
    positions: std::iter::StepBy<std::ops::Range<usize>>,
    runs: &mut [PositionedGlyphRun<'a>],
    splits: &mut Option<Vec<Vec<usize>>>,
) -> Option<()> {
    let column = positions.clone().next()?;
    let lengths: Vec<_> = positions.clone().map(|pos| slots[pos].lines).collect();
    let width = slots[column].width;
    let count = positions.len();

    let inputs: Vec<_> = positions
        .clone()
        .map(|pos| cells[pos].text.as_str())
        .collect();
    if inputs
        .iter()
        .any(|text| text.trim() != *text || !text.chars().all(simple_character))
    {
        return None;
    }
    // Bound independent shaping contexts even on large thread pools.
    let size = count.div_ceil(rayon::current_num_threads().min(4));
    let style = &slots[column].style;
    let seed = &runs[slots[column].index];
    let RunSource::Text(node) = seed.source else {
        return None;
    };
    let (root, color) = (seed.line.root, seed.color);
    let batches = inputs
        .par_chunks(size)
        .zip(lengths.par_chunks(size))
        .map(|(chunk, line_counts)| {
            let mut worker = Document::new();
            worker.set_font_collection(fonts.clone());
            let source = chunk.join("\n");
            let shaped = worker.shape_standalone_text(
                &source,
                style,
                Some(width),
                raikiri_dom::StandaloneAlign::Start,
            )?;
            if shaped.lines().len() != line_counts.iter().sum::<usize>() || shaped.width() > width {
                return None;
            }
            if let Some(cells) = project_cells(&shaped, &source, chunk, false) {
                if cells
                    .iter()
                    .zip(line_counts)
                    .any(|(c, n)| c.lines.len() != *n)
                {
                    return None;
                }
                return Some(cells.into_iter().flat_map(|c| c.lines).collect());
            }
            let mut glyphs = Vec::new();
            if !shaped.append_cell_runs((0., 0.), color, root, node, &mut glyphs) {
                return None;
            }
            wrapped_lines(glyphs, chunk, line_counts)
        })
        .collect::<Option<Vec<_>>>()?;
    apply(
        batches.into_iter().flatten(),
        slots,
        cells,
        positions,
        runs,
        splits,
    )
}

pub(super) struct Cell {
    pub lines: Vec<WrappedLine>,
    pub height: f32,
    pub baseline: f32,
}

pub(super) fn shape(
    fonts: &FontCollection,
    frame: &super::Frame<'_>,
    column: usize,
    rows: &[Vec<TableTextCell>],
    direct: bool,
) -> Option<Vec<Cell>> {
    let slots = &frame.slots;
    let runs = &frame.originals;

    let style = &slots[column].style;
    let width = slots[column].width;
    let inputs = rows
        .iter()
        .map(|r| r.get(column).map(|v| v.text.as_str()))
        .collect::<Option<Vec<_>>>()?;
    if inputs.iter().any(|text| {
        text.is_empty()
            || text.trim() != *text
            || text.contains("  ")
            || !text.chars().all(simple_character)
    }) {
        return None;
    }
    let size = inputs.len().div_ceil(rayon::current_num_threads().min(4));
    // A long joined paragraph increases line breaking work and temporary storage.
    // Keep short labels together but split long descriptions into smaller groups.
    let average = inputs
        .iter()
        .map(|s| s.len())
        .sum::<usize>()
        .div_ceil(inputs.len());
    let size = size.min((1024 / average.max(1)).max(1));
    let seed = &runs[slots[column].index];
    let RunSource::Text(node) = seed.source else {
        return None;
    };
    let (root, color) = (seed.line.root, seed.color);
    let batches = inputs
        .par_chunks(size)
        .map(|chunk| {
            let mut worker = Document::new();
            worker.set_font_collection(fonts.clone());
            let source = chunk.join("\n");
            let shaped = worker.shape_standalone_text(
                &source,
                style,
                Some(width),
                raikiri_dom::StandaloneAlign::Start,
            )?;
            if shaped.width() > width {
                return None;
            }
            if let Some(cells) = project_cells(&shaped, &source, chunk, direct) {
                return Some(cells);
            }
            let mut glyphs = Vec::new();
            if !shaped.append_cell_runs((0., 0.), color, root, node, &mut glyphs) {
                return None;
            }
            let mut counts = vec![];
            let mut metrics = Vec::new();
            let mut cursor = 0;
            let mut end = 0;
            let mut lines = 0;
            for text in chunk {
                end += text.len();
                let mut n = 0;
                // Recover cell-local coordinates before splitting the joined paragraph.
                let first = lines;
                let baseline =
                    glyphs.get(cursor)?.origin.1 - shaped.lines().get(first)?.block_offset();
                while let Some(g) = glyphs.get(cursor) {
                    if g.text_offset >= end {
                        break;
                    }
                    if g.line.index == lines {
                        n += 1;
                        lines += 1;
                    } else if direct && text.is_ascii() {
                        // A joined paragraph can split ASCII text at a digit.
                        // Preserve extraction by deferring to range validation
                        // before scheduling another batch.
                        return None;
                    }
                    cursor += 1;
                }
                if n == 0 {
                    return None;
                }
                let height = shaped
                    .lines()
                    .get(first..lines)?
                    .iter()
                    .map(|line| line.block_size())
                    .sum::<f32>();
                metrics.push((height, baseline));
                counts.push(n);
                end += 1;
            }
            let mut iter = wrapped_lines(glyphs, chunk, &counts)?.into_iter();
            Some(
                counts
                    .into_iter()
                    .zip(metrics)
                    .map(|(n, (height, baseline))| Cell {
                        lines: iter.by_ref().take(n).collect(),
                        height,
                        baseline,
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .collect::<Option<Vec<_>>>()?;
    Some(batches.into_iter().flatten().collect())
}
pub(super) fn apply<'a>(
    mut iter: impl Iterator<Item = WrappedLine>,
    slots: &[Slot],
    cells: &'a [TableTextCell],
    positions: impl Iterator<Item = usize>,
    runs: &mut [PositionedGlyphRun<'a>],
    splits: &mut Option<Vec<Vec<usize>>>,
) -> Option<()> {
    let run_count = runs.len();
    for pos in positions {
        let y0 = runs[slots[pos].index].origin.1;
        for line in 0..slots[pos].lines {
            let idx = slots[pos].index + line;
            let run = &mut runs[idx];
            let WrappedLine {
                font,
                size: sz,
                y,
                range,
                advance,
                data,
                breaks,
            } = iter.next()?;
            if run.font.id != font
                || run.font_size != sz
                || run.synthesis != Default::default()
                || !run.variations.is_empty()
                || !run.normalized_coords.is_empty()
                || (y - (run.origin.1 - y0)).abs() > 0.001
            {
                return None;
            }
            if !breaks.is_empty() {
                splits.get_or_insert_with(|| vec![Vec::new(); run_count])[idx] = breaks;
            }
            run.text_offset = range.start;
            run.text = &cells[pos].text[range];
            run.advance = advance;
            run.glyphs = data;
        }
    }

    iter.next().is_none().then_some(())
}

fn simple_character(c: char) -> bool {
    c == ' '
        || c.is_ascii_graphic()
        || matches!(c, '、' | '。' | 'ぁ'..='ゖ' | 'ァ'..='ヺ' | 'ー' | '一'..='龯')
}

pub(super) struct WrappedLine {
    font: raikiri_dom::FontId,
    size: f32,
    pub(super) y: f32,
    range: std::ops::Range<usize>,
    advance: f32,
    data: Vec<raikiri_dom::Glyph>,
    breaks: Vec<usize>,
}

// A paragraph break separates adjacent cells. Check each cell against its
// own byte range so different line counts cannot cancel out across rows.
fn wrapped_lines(
    glyphs: Vec<PositionedGlyphRun<'_>>,
    chunk: &[&str],
    line_counts: &[usize],
) -> Option<Vec<WrappedLine>> {
    let mut iter = glyphs.into_iter().peekable();
    let mut batch = Vec::with_capacity(line_counts.iter().sum());
    let mut base = 0;
    let mut start_line = 0;
    for (&n, &text) in line_counts.iter().zip(chunk) {
        let mut last = 0;
        let mut baseline = 0.;
        for line in 0..n {
            let mut pen = 0.;
            let mut start = None;
            let mut stop = 0;
            let mut y = 0.;
            let mut data = Vec::new();
            let mut breaks = Vec::new();
            let mut face = None;
            while let Some(r) = iter.next_if(|r| r.line.index == start_line + line) {
                let current = (r.font.id, r.font_size, r.origin.1);
                if r.glyphs.is_empty()
                    || r.synthesis != Default::default()
                    || !r.variations.is_empty()
                    || !r.normalized_coords.is_empty()
                    || face.replace(current).is_some_and(|prev| prev != current)
                {
                    return None;
                }
                if line == 0 && start.is_none() {
                    baseline = r.origin.1;
                }
                y = r.origin.1 - baseline;
                let offset = r.text_offset.checked_sub(base)?;
                let first = *start.get_or_insert(offset);
                let end = offset.checked_add(r.text.len())?;
                if offset < first || text.get(offset..end) != Some(r.text) {
                    return None;
                }
                if !data.is_empty() {
                    if offset != stop {
                        return None;
                    }
                    breaks.push(data.len());
                }
                stop = end;
                let shift = r.origin.0 - pen;
                for mut glyph in r.glyphs {
                    glyph.text_range.start += offset - first;
                    glyph.text_range.end += offset - first;
                    glyph.x_offset += shift;
                    pen += glyph.advance;
                    data.push(glyph);
                }
            }
            let first = start?;
            if (line == 0 && first != 0) || !matches!(text.get(last..first), Some("" | " ")) {
                return None;
            }
            last = stop;
            let (font, size, _) = face?;
            batch.push(WrappedLine {
                font,
                size,
                y,
                range: first..stop,
                advance: pen,
                data,
                breaks,
            });
        }
        if last != text.len() {
            return None;
        }
        start_line += n;
        base += text.len() + 1;
    }
    iter.next().is_none().then_some(batch)
}

// Map absolute byte ranges back to the joined cells. A failed check discards
// the whole chunk before the caller tries the general projection.
fn project_cells(
    shaped: &raikiri_dom::StandaloneText,
    source: &str,
    chunk: &[&str],
    direct: bool,
) -> Option<Vec<Cell>> {
    let mut cells = Vec::with_capacity(chunk.len());
    let mut base = 0;
    let mut index = 0;
    for &text in chunk {
        let mut lines = Vec::with_capacity(2);
        let mut last = 0;
        let mut height = 0.0;
        let mut baseline = None;
        let first = index;
        while last < text.len() {
            let line = shaped.project_cell_line(index, source)?;
            let r = line.text_range;
            if direct && text.is_ascii() && !line.run_starts.is_empty() {
                return None;
            }
            let range = r.start.checked_sub(base)?..r.end.checked_sub(base)?;
            if range.end > text.len()
                || range.end <= last
                || (last == 0 && range.start != 0)
                || !matches!(text.get(last..range.start), Some("" | " "))
            {
                return None;
            }
            last = range.end;
            let y = line.baseline - *baseline.get_or_insert(line.baseline);
            lines.push(WrappedLine {
                font: line.font,
                size: line.font_size,
                y,
                range,
                advance: line.advance,
                data: line.glyphs,
                breaks: line.run_starts,
            });
            height += shaped.lines()[index].block_size();
            index += 1;
        }
        cells.push(Cell {
            lines,
            height,
            baseline: baseline? - shaped.lines()[first].block_offset(),
        });
        base += text.len() + 1;
    }
    (index == shaped.lines().len()).then_some(cells)
}

#[cfg(test)]
mod tests;
