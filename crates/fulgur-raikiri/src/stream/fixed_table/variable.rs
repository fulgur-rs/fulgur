//! Paginate plain rows from shaped line boxes and verify against the layout prefix.
use super::{
    Frame, PdfSink, PendingPage, RootSpace, Slot, collect_frame, split_script_runs, wrapped,
};
use raikiri_html::{
    DocumentLayout, Page, PaintRect, PositionedGlyphRun, TableTextCell, TableTextRows,
    computed::ComputedValues,
};
use raikiri_style::{
    ComputedLengthPercentageOrAuto, ComputedLengthPercentageOrCalc, ComputedPadding,
    property::{BoxSizing, BreakInside, TableLayoutValue, VerticalAlign},
};
use std::io;

#[derive(PartialEq)]
struct Metrics {
    top: f32,
    bottom: f32,
    minimum: f32,
}
impl Metrics {
    fn new(cv: &ComputedValues) -> Option<Self> {
        if cv.vertical_align != VerticalAlign::Middle {
            return None;
        }
        let px = |p: &ComputedPadding| match p {
            ComputedPadding::Linear(ComputedLengthPercentageOrCalc::Px(v)) => Some(v.max(0.)),
            _ => None,
        };
        let top = px(&cv.padding.top)?;
        let bottom = px(&cv.padding.bottom)?;
        let minimum = match cv.height {
            ComputedLengthPercentageOrAuto::Auto => 0.,
            ComputedLengthPercentageOrAuto::Px(v) => {
                v + if cv.box_sizing == BoxSizing::ContentBox {
                    top + bottom
                } else {
                    0.
                }
            }
            _ => return None,
        };
        Some(Self {
            top,
            bottom,
            minimum,
        })
    }
    fn natural(&self, c: &wrapped::Cell) -> f32 {
        self.top + c.height + self.bottom
    }
    // Middle alignment distributes the extra space above and below the content.
    fn baseline(&self, c: &wrapped::Cell, height: f32) -> f32 {
        self.top + c.baseline + (height - self.natural(c)).max(0.) * 0.5
    }
}

struct Template<'a> {
    frame: Frame<'a>,
    rects: Vec<PaintRect>,
    columns: usize,
    bottom: f32,
    metrics: Vec<Metrics>,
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
        let mut metrics = Vec::new();
        for (i, s) in frame.slots.iter().enumerate() {
            let raikiri_html::RunSource::Text(node) = frame.originals[s.index].source else {
                return None;
            };
            let cell = Metrics::new(page.computed(dom.parent(node)?)?)?;
            if i < columns {
                metrics.push(cell);
            } else if metrics[i % columns] != cell {
                return None;
            }
        }
        Some(Self {
            frame,
            rects,
            columns,
            bottom,
            metrics,
        })
    }

    fn compatible(&self, other: &Self) -> bool {
        self.metrics == other.metrics
            && other.frame.slots.iter().enumerate().all(|(i, slot)| {
                let seed = &self.frame.slots[i % self.columns];
                let a = &self.frame.originals[seed.index];
                let b = &other.frame.originals[slot.index];
                seed.width == slot.width
                    && seed.style == slot.style
                    && a.font.id == b.font.id
                    && a.color == b.color
                    && a.origin.0 == b.origin.0
            })
    }

    fn verify(&self, index: usize, shaped: &[wrapped::Cell], height: f32, y: f32) -> bool {
        let Some(rect) = self.rects.get(index) else {
            return false;
        };
        if (height - rect.height).abs() > 0.001 || (rect.y - y).abs() > 0.001 {
            return false;
        }
        shaped.iter().enumerate().all(|(i, c)| {
            let s = &self.frame.slots[index * self.columns + i];
            let base = y + self.metrics[i].baseline(c, height);
            c.lines.len() == s.lines
                && c.lines.iter().enumerate().all(|(j, line)| {
                    (base + line.y - self.frame.originals[s.index + j].origin.1).abs() <= 0.001
                })
        })
    }

    fn runs<'b>(&'b self, rows: &'b mut [Row]) -> Option<Vec<PositionedGlyphRun<'b>>> {
        let mut runs = Vec::new();
        let mut slots = Vec::new();
        let mut splits: Option<Vec<Vec<usize>>> = None;
        let mut y = self.rects[0].y;
        for row in rows {
            slots.clear();
            for (i, c) in row.shaped.iter().enumerate() {
                let seed = &self.frame.slots[i];
                slots.push(Slot {
                    index: runs.len(),
                    lines: c.lines.len(),
                    width: seed.width,
                    style: seed.style.clone(),
                });
                let baseline = y + self.metrics[i].baseline(c, row.height);
                for line in &c.lines {
                    let mut run = self.frame.originals[seed.index].clone();
                    run.origin.1 = baseline + line.y;
                    runs.push(run);
                }
            }
            if let Some(parts) = &mut splits {
                parts.resize_with(runs.len(), Vec::new);
            }
            wrapped::apply(
                row.shaped.drain(..).flat_map(|cell| cell.lines),
                &slots,
                &row.cells,
                0..self.columns,
                &mut runs,
                &mut splits,
            )?;
            y += row.height;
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
    shaped: Vec<wrapped::Cell>,
    height: f32,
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
    direct: bool,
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
    if first.geometry() != middle.geometry() || !start.compatible(&rest) || !rest.compatible(&start)
    {
        return Ok(None);
    }
    // Cross-check every observed break. The last sample page may grow.
    let mut prefix = vec![start, rest];
    for page in sample.pages().skip(2) {
        let Some(actual) = Template::new(page, &initial) else {
            return Ok(None);
        };
        if page.geometry() != middle.geometry()
            || actual.rects[0].y != prefix[1].rects[0].y
            || !prefix[1].compatible(&actual)
        {
            return Ok(None);
        }
        prefix.push(actual);
    }
    let start = &prefix[0];
    let rest = &prefix[1];
    let fonts = sink.resources.inline_engine_fonts();
    let mut count = 0u32;
    let mut pending = Vec::new();
    let mut template = start;
    let mut page = first;
    let mut y = template.rects[0].y;
    let shape = |batch: Vec<Vec<TableTextCell>>| {
        if batch.is_empty() || batch.iter().any(|r| r.len() != n) {
            return None;
        }
        let columns = (0..n)
            .map(|col| {
                wrapped::shape(&fonts, &start.frame, col, &batch, direct).map(Vec::into_iter)
            })
            .collect::<Option<Vec<_>>>()?;
        Some((batch, columns))
    };
    let mut ready = shape(rows.read_batch()?);
    loop {
        let Some((batch, mut columns)) = ready.take() else {
            return Ok(None);
        };
        let next = rows.read_batch()?;
        let last = next.is_empty();
        // Only shaping crosses threads. Complete the scoped job even on rollback.
        let accepted = rayon::in_place_scope(|scope| -> io::Result<bool> {
            if !last {
                scope.spawn(|_| ready = shape(next));
            }
            for cells in batch {
                let Some(shaped) = columns
                    .iter_mut()
                    .map(Iterator::next)
                    .collect::<Option<Vec<_>>>()
                else {
                    return Ok(false);
                };
                let height = shaped
                    .iter()
                    .zip(&template.metrics)
                    .map(|(c, m)| m.natural(c).max(m.minimum))
                    .fold(0f32, f32::max);
                if !height.is_finite() || height <= 0. {
                    return Ok(false);
                }
                if y + height > template.bottom {
                    if pending.is_empty()
                        || prefix
                            .get(count as usize)
                            .is_some_and(|p| pending.len() < p.rects.len())
                        || count + 1 >= page_limit
                        || !paint(sink, page, template, &mut pending)?
                    {
                        return Ok(false);
                    }
                    count += 1;
                    template = rest;
                    page = middle;
                    y = template.rects[0].y;
                }
                if y + height > template.bottom {
                    return Ok(false);
                }
                if let Some(actual) = prefix.get(count as usize)
                    && (pending.len() < actual.rects.len() || (count as usize) < prefix.len() - 1)
                    && !actual.verify(pending.len(), &shaped, height, y)
                {
                    return Ok(false);
                }
                pending.push(Row {
                    cells,
                    shaped,
                    height,
                });
                y += height;
            }
            Ok(true)
        })?;
        if !accepted {
            return Ok(None);
        }
        if last {
            break;
        }
    }
    if pending.is_empty() || !paint(sink, page, template, &mut pending)? {
        return Ok(None);
    }
    #[cfg(test)]
    super::super::COMPLETED_TABLE_SAMPLES.set(super::super::COMPLETED_TABLE_SAMPLES.get() + 1);
    Ok(Some(count + 1))
}
