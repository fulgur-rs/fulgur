//! Only a privately owned buffer can be rolled back to page zero.
use super::*;

impl PdfSink<'_, '_> {
    pub(in crate::stream) fn has_pages(&self) -> bool {
        !self.pages.is_empty()
    }

    pub(in crate::stream) fn table_page<'p>(
        &mut self,
        page: &raikiri_html::Page<'p>,
        runs: &[raikiri_html::PositionedGlyphRun<'p>],
        plain: bool,
    ) -> std::io::Result<()> {
        if self.pages.is_empty() {
            self.lang = document_lang(self.config, Some(page));
            self.title = html_title(page);
        }
        let mut painter = self.painter(None);
        let links = if plain {
            painter
                .plain_table_page(page, runs)
                .map_err(std::io::Error::other)?;
            Vec::new()
        } else {
            let targets = LinkTargets {
                base_url: Some(self.document_url),
                document_url: self.document_url,
            };
            painter
                .page_with_runs(page, &[], &targets, runs)
                .map_err(std::io::Error::other)?
        };
        let rotation = crate::orientation::degrees(page.page_style().page_orientation());
        self.emit_page(page, painter, links, rotation, None)
            .map_err(std::io::Error::other)
    }
}

impl PageSink for PdfSink<'_, '_> {
    type Output = Result<Vec<u8>>;
    fn page(
        &mut self,
        page: StreamPage<'_>,
        events: Vec<ConsumerPropertyEvent>,
    ) -> std::io::Result<()> {
        self.deliver(page, events)
    }
    fn accepts_fixed_table_pages(&self) -> bool {
        true
    }

    fn validates_wrapped_cells(&self) -> bool {
        true
    }

    fn validates_fixed_table_sample_ranges(&self) -> bool {
        true
    }

    fn stage_table_page(&mut self, page: StreamPage<'_>) -> std::io::Result<bool> {
        self.page(page, Vec::new())?;
        Ok(true)
    }

    fn wants_table_sample(&self) -> bool {
        true
    }

    fn wants_direct_table(&self) -> bool {
        true
    }

    fn stage_direct_table(
        &mut self,
        sample: &raikiri_html::DocumentLayout,
        rows: &mut raikiri_html::TableTextRows<'_>,
        page_limit: u32,
    ) -> std::io::Result<Option<u32>> {
        let count = fixed_table::variable::stage(self, sample, rows, page_limit, true)?;
        #[cfg(test)]
        if count.is_some() {
            DIRECT_TABLES.set(DIRECT_TABLES.get() + 1);
        }
        Ok(count)
    }

    fn stage_variable_table(
        &mut self,
        sample: &raikiri_html::DocumentLayout,
        rows: &mut raikiri_html::TableTextRows<'_>,
        page_limit: u32,
    ) -> std::io::Result<Option<u32>> {
        fixed_table::variable::stage(self, sample, rows, page_limit, false)
    }

    fn stage_table_sample(
        &mut self,
        sample: &raikiri_html::DocumentLayout,
        ending: &raikiri_html::DocumentLayout,
        rows: &mut raikiri_html::TableTextRows<'_>,
    ) -> std::io::Result<Option<u32>> {
        if sample.page(0).is_some_and(|page| {
            page.fragments().any(|fragment| {
                let node = fragment.node();
                page.dom().local_name(node) == Some("table")
                    && page.computed(node).is_some_and(|style| {
                        style.table_layout == raikiri_style::property::TableLayoutValue::Fixed
                    })
            })
        }) {
            return fixed_table::stage(self, sample, ending, rows);
        }
        use raikiri_dom::{Document, StandaloneAlign};
        use raikiri_html::RunSource;
        use rayon::prelude::*;
        let initial = raikiri_html::computed::ComputedValues::initial();
        let fonts = self.resources.inline_engine_fonts();
        let mut queue = std::collections::VecDeque::new();
        let mut consumed = 0usize;
        let mut index = 0u32;
        let last = ending.page(1).unwrap();
        let pages = [sample.page(0).unwrap(), sample.page(1).unwrap(), last];
        // Both table paths must validate the same cell styles before replacing runs.
        let frames = pages
            .each_ref()
            .map(|page| fixed_table::frame(page, &initial));
        let [Some(first), Some(middle), Some(final_page)] = &frames else {
            return Ok(None);
        };
        while consumed < rows.row_count() {
            let (page, frame) = if index == 0 {
                (pages[0], first)
            } else if rows.row_count() - consumed == final_page.count {
                (pages[2], final_page)
            } else {
                (pages[1], middle)
            };
            let count = frame.count;
            let originals = &frame.originals;
            let slots = &frame.slots;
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
                let text = cell.text.as_bytes();
                text.is_empty()
                    || text.first() == Some(&b' ')
                    || text.last() == Some(&b' ')
                    || !text.iter().all(|byte| (0x20..=0x7e).contains(byte))
                    || text.windows(2).any(|pair| pair == b"  ")
            }) {
                return Ok(None);
            }
            if slots.len() != cells.len() {
                return Ok(None);
            }
            let shaped: Option<Vec<_>> = cells
                .par_iter()
                .zip(slots)
                .with_min_len(24)
                .map_init(
                    || {
                        let mut doc = Document::new();
                        doc.set_font_collection(fonts.clone());
                        doc
                    },
                    |doc, (cell, slot)| {
                        let shape = doc.shape_standalone_text(
                            &cell.text,
                            &slot.style,
                            Some(slot.width),
                            StandaloneAlign::Start,
                        )?;
                        (shape.lines().len() == 1 && shape.width() <= slot.width).then_some(shape)
                    },
                )
                .collect();
            let Some(shaped) = shaped else {
                return Ok(None);
            };
            let mut runs = originals.clone();
            for (slot, shape) in slots.iter().zip(&shaped) {
                let old = &originals[slot.index];
                let RunSource::Text(node) = old.source else {
                    return Ok(None);
                };
                let mut replacement = Vec::new();
                if !shape.append_cell_runs(
                    (0.0, 0.0),
                    old.color,
                    old.line.root,
                    node,
                    &mut replacement,
                ) || replacement.len() != 1
                {
                    return Ok(None);
                }
                let mut run = replacement.pop().unwrap();
                if run.font.id != old.font.id
                    || run.synthesis != old.synthesis
                    || run.ascent != old.ascent
                    || run.descent != old.descent
                    || run.normalized_coords != old.normalized_coords
                {
                    return Ok(None);
                }
                run.origin = old.origin;
                run.line = old.line;
                runs[slot.index] = run;
            }
            self.table_page(&page, &runs, false)?;
            consumed += count;
            index += 1;
        }
        #[cfg(test)]
        COMPLETED_TABLE_SAMPLES.set(COMPLETED_TABLE_SAMPLES.get() + 1);
        Ok(Some(index))
    }

    fn discard_staged_table_pages(&mut self) {
        self.doc = self
            .settings
            .start(Vec::new())
            .expect("validated version and infallible Vec writer");
        fulgur_pdf::apply_cmyk(&mut self.doc, self.resources.cmyk_profile)
            .expect("same validated profile and fresh Vec document");
        self.doc.set_svg_glyph_renderer(self.glyph_renderer);
        self.fonts = Default::default();
        self.title = None;
        self.margin_base = None;
        self.lang = None;
        self.pages = PageIndex::default();
        self.targets = Default::default();
        self.image_ids = Default::default();
        self.outline = self
            .config
            .effective_bookmarks()
            .then(OutlineBuilder::default);
    }

    fn page_count_margins(
        &mut self,
        page: &raikiri_html::Page<'_>,
        boxes: &[MarginBox],
    ) -> std::io::Result<bool> {
        self.deliver_margins(page, boxes)
    }
    fn finish(self, summary: StreamSummary) -> std::io::Result<Self::Output> {
        Ok(self.complete(summary))
    }
}
