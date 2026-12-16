//! Paginate plain rows from verified line counts, retaining one input batch and one page.
use super::{
    Frame, PdfSink, PendingPage, RootSpace, Slot, collect_frame, split_script_runs, wrapped,
};
use raikiri_html::{
    DocumentLayout, Page, PaintRect, PositionedGlyphRun, TableTextCell, TableTextRows,
    computed::ComputedValues,
};
use raikiri_style::property::{BreakInside, TableLayoutValue};
use std::{collections::HashMap, io};

struct Template<'a> {
    frame: Frame<'a>,
    rects: Vec<PaintRect>,
    columns: usize,
    bottom: f32,
    patterns: HashMap<Vec<usize>, usize>,
}

impl<'a> Template<'a> {
    fn new(page: Page<'a>, initial: &ComputedValues) -> Option<Self> {
        let dom = page.dom();
        let mut rects = Vec::new();
        let mut table = false;
        for f in page.fragments() {
            let node = f.node();
            let Some(tag) = dom.local_name(node) else {
                continue;
            };
            let cv = page.computed(node)?;
            if !crate::paint::plain_table_style(cv) {
                return None;
            }
            if tag == "table" {
                if table
                    || cv.table_layout != TableLayoutValue::Fixed
                    || cv.border_spacing.vertical.px() != 0.
                    || cv.border_collapse != initial.border_collapse
                {
                    return None;
                }
                table = true;
            }
            if tag == "tr" && dom.parent(node).and_then(|p| dom.local_name(p)) == Some("tbody") {
                if cv.break_inside != BreakInside::Avoid {
                    return None;
                }
                rects.push(f.rect());
            }
        }
        let frame = collect_frame(&page, initial, true)?;
        let columns = frame.columns()?;
        let area = page.geometry().content_box;
        let bottom = area.y + area.height;
        if !table
            || rects.len() != frame.count
            || rects.first()?.y < area.y
            || rects
                .iter()
                .any(|r| r.height <= 0. || r.y + r.height > bottom)
            || rects.windows(2).any(|w| w[0].y + w[0].height != w[1].y)
            || frame.originals.iter().any(|r| {
                !r.decorations.is_empty() || !r.shadows.is_empty() || r.transform.is_some()
            })
        {
            return None;
        }
        let mut index = frame.slots.first()?.index;
        for (i, slot) in frame.slots.iter().enumerate() {
            let seed = &frame.slots[i % columns];
            if slot.index != index
                || slot.width != seed.width
                || slot.style != seed.style
                || frame.originals[slot.index].origin.0 != frame.originals[seed.index].origin.0
            {
                return None;
            }
            index += slot.lines;
        }
        if index != frame.originals.len() {
            return None;
        }
        let mut patterns = HashMap::new();
        for (i, row) in frame.slots.chunks_exact(columns).enumerate() {
            let key = row.iter().map(|slot| slot.lines).collect::<Vec<_>>();
            patterns.entry(key).or_insert(i);
        }
        let result = Self {
            frame,
            rects,
            columns,
            bottom,
            patterns,
        };
        result.matches_rows(&result).then_some(result)
    }

    // A line count alone cannot certify a row with a different baseline or font.
    fn matches_rows(&self, other: &Self) -> bool {
        if self.columns != other.columns {
            return false;
        }
        for (i, row) in other.frame.slots.chunks_exact(self.columns).enumerate() {
            let key = row.iter().map(|s| s.lines).collect::<Vec<_>>();
            let Some(&index) = self.patterns.get(&key) else {
                return false;
            };
            let a = self.rects[index];
            let b = other.rects[i];
            if a.height != b.height {
                return false;
            }
            for (seed, slot) in self.frame.slots[index * self.columns..].iter().zip(row) {
                let x = &self.frame.originals[seed.index];
                let y = &other.frame.originals[slot.index];
                if seed.width != slot.width
                    || seed.style != slot.style
                    || x.font.id != y.font.id
                    || x.color != y.color
                    || x.origin.0 != y.origin.0
                    || ((x.origin.1 - a.y) - (y.origin.1 - b.y)).abs() > 0.001
                {
                    return false;
                }
            }
        }
        true
    }

    fn runs<'b>(&'b self, rows: &'b mut [Row]) -> Option<Vec<PositionedGlyphRun<'b>>> {
        let mut runs = Vec::new();
        let mut slots = Vec::new();
        let mut splits: Option<Vec<Vec<usize>>> = None;
        let mut y = self.rects[0].y;
        for row in rows {
            let offset = row.template * self.columns;
            let rect = self.rects[row.template];
            slots.clear();
            for s in &self.frame.slots[offset..offset + self.columns] {
                slots.push(Slot {
                    index: runs.len(),
                    lines: s.lines,
                    width: s.width,
                    style: s.style.clone(),
                });
                for src in &self.frame.originals[s.index..s.index + s.lines] {
                    let mut run = src.clone();
                    run.origin.1 += y - rect.y;
                    runs.push(run);
                }
            }
            if let Some(parts) = &mut splits {
                parts.resize_with(runs.len(), Vec::new);
            }
            wrapped::apply(
                row.shaped.drain(..).flatten(),
                &slots,
                &row.cells,
                0..self.columns,
                &mut runs,
                &mut splits,
            )?;
            y += rect.height;
        }
        if let Some(parts) = splits {
            runs = split_script_runs(runs, parts);
        }
        // Repeated header text paints after body rows in the ordinary page order.
        runs.extend_from_slice(&self.frame.originals[..self.frame.slots[0].index]);
        Some(runs)
    }
}

struct Row {
    cells: Vec<TableTextCell>,
    shaped: Vec<Vec<wrapped::WrappedLine>>,
    template: usize,
}

fn paint(
    sink: &mut PdfSink<'_, '_>,
    page: Page<'_>,
    template: &Template<'_>,
    rows: &mut Vec<Row>,
) -> io::Result<bool> {
    let Some(runs) = template.runs(rows) else {
        return Ok(false);
    };
    if sink.painter.is_none() {
        sink.start(Some(&page), sink.document_url.clone())
            .map_err(io::Error::other)?;
    }
    sink.painter
        .as_mut()
        .unwrap()
        .plain_table_page(&page, &runs)
        .map_err(io::Error::other)?;
    sink.pages.push(PendingPage {
        page_box: page.geometry().page_box,
        margin_boxes: false,
        internal_links: Vec::new(),
        space: RootSpace::of_page(&page),
    });
    rows.clear();
    Ok(true)
}

pub(in crate::stream) fn stage(
    sink: &mut PdfSink<'_, '_>,
    sample: &DocumentLayout,
    rows: &mut TableTextRows<'_>,
    page_limit: u32,
) -> io::Result<Option<u32>> {
    if !sink.pages.is_empty() || !rows.starts_table() || !rows.ends_table() || page_limit == 0 {
        return Ok(None);
    }
    let initial = ComputedValues::initial();
    let (Some(first), Some(middle)) = (sample.page(0), sample.page(1)) else {
        return Ok(None);
    };
    let (Some(start), Some(rest)) = (
        Template::new(first, &initial),
        Template::new(middle, &initial),
    ) else {
        return Ok(None);
    };
    let n = start.columns;
    if first.geometry() != middle.geometry()
        || !start.matches_rows(&rest)
        || !rest.matches_rows(&start)
    {
        return Ok(None);
    }
    // Cross-check every observed break. The last sample page may grow.
    let mut prefix = vec![start.rects.len(), rest.rects.len()];
    for page in sample.pages().skip(2) {
        let Some(actual) = Template::new(page, &initial) else {
            return Ok(None);
        };
        if page.geometry() != middle.geometry()
            || actual.rects[0].y != rest.rects[0].y
            || !rest.matches_rows(&actual)
        {
            return Ok(None);
        }
        prefix.push(actual.rects.len());
    }
    let mut key = Vec::with_capacity(n);
    let fonts = sink.resources.inline_engine_fonts();
    let mut count = 0u32;
    let mut pending = Vec::new();
    let mut template = &start;
    let mut page = first;
    let mut y = template.rects[0].y;
    loop {
        let batch = rows.read_batch()?;
        if batch.is_empty() {
            break;
        }
        if batch.iter().any(|r| r.len() != n) {
            return Ok(None);
        }
        let Some(columns) = (0..n)
            .map(|col| wrapped::shape(&fonts, &start.frame, col, &batch).map(Vec::into_iter))
            .collect::<Option<Vec<_>>>()
        else {
            return Ok(None);
        };
        let mut columns = columns;
        for cells in batch {
            let Some(shaped) = columns
                .iter_mut()
                .map(Iterator::next)
                .collect::<Option<Vec<_>>>()
            else {
                return Ok(None);
            };
            key.clear();
            key.extend(shaped.iter().map(Vec::len));
            let Some(mut index) = template.patterns.get(&key).copied() else {
                return Ok(None);
            };
            if y + template.rects[index].height > template.bottom {
                if pending.is_empty()
                    || ((count as usize) < prefix.len() - 1
                        && pending.len() != prefix[count as usize])
                    || count + 1 >= page_limit
                    || !paint(sink, page, template, &mut pending)?
                {
                    return Ok(None);
                }
                count += 1;
                template = &rest;
                page = middle;
                y = template.rects[0].y;
                let Some(&next) = template.patterns.get(&key) else {
                    return Ok(None);
                };
                index = next;
            }
            pending.push(Row {
                cells,
                shaped,
                template: index,
            });
            y += template.rects[index].height;
        }
    }
    if pending.is_empty() || !paint(sink, page, template, &mut pending)? {
        return Ok(None);
    }
    #[cfg(test)]
    super::super::COMPLETED_TABLE_SAMPLES.set(super::super::COMPLETED_TABLE_SAMPLES.get() + 1);
    Ok(Some(count + 1))
}
