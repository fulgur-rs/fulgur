use raikiri_html::{NodeId, PaintEvent, PositionedGlyphRun, RunSource};
use std::collections::{HashMap, HashSet};

/// Text event indices in paint order and their runs in source order.
pub(super) type TextPlan<'r, 'a> = Vec<(usize, Vec<&'r PositionedGlyphRun<'a>>)>;

/// Assign every run to exactly one event before touching the surface.
/// Group resolution can walk the DOM, so reuse the assignment for drawing.
pub(super) fn plan<'r, 'a>(
    events: &[PaintEvent<'_>],
    runs: &'r [PositionedGlyphRun<'a>],
    group: impl Fn(&PositionedGlyphRun<'_>) -> Option<NodeId>,
) -> Option<TextPlan<'r, 'a>> {
    let mut text_nodes = HashMap::new();
    let mut text_lines = HashMap::new();
    let mut plan = Vec::new();
    for (index, event) in events.iter().enumerate() {
        match event {
            PaintEvent::Text(fragment) => {
                if text_nodes.insert(fragment.node(), plan.len()).is_some() {
                    return None;
                }
                plan.push((index, Vec::new()));
            }
            PaintEvent::TextLine(line) => {
                if text_lines.insert((*line, None), plan.len()).is_some() {
                    return None;
                }
                plan.push((index, Vec::new()));
            }
            PaintEvent::GroupTextLine(line, owner) => {
                if text_lines
                    .insert((*line, Some(*owner)), plan.len())
                    .is_some()
                {
                    return None;
                }
                plan.push((index, Vec::new()));
            }
            PaintEvent::PushOpacity(alpha) => {
                if !alpha.is_finite() || !(0.0..=1.0).contains(alpha) {
                    return None;
                }
            }
            PaintEvent::PushTransform(transform) => {
                let values = [
                    transform.a,
                    transform.b,
                    transform.c,
                    transform.d,
                    transform.e,
                    transform.f,
                ];
                if !values.iter().all(|value| value.is_finite()) {
                    return None;
                }
            }
            PaintEvent::ColumnRule(_)
            | PaintEvent::Box(_)
            | PaintEvent::Replaced(_)
            | PaintEvent::MarkerImage(_)
            | PaintEvent::GeneratedImage(_)
            | PaintEvent::GeneratedBox(_)
            | PaintEvent::LineBox(_)
            | PaintEvent::PushClip(_, _)
            | PaintEvent::PopClip
            | PaintEvent::PopOpacity
            | PaintEvent::PopTransform => {}
            _ => return None,
        }
    }
    // Combining the two text streams could draw the same glyph twice.
    if !text_nodes.is_empty() && !text_lines.is_empty() {
        return None;
    }
    let mut previous_line = None;
    for run in runs {
        let index = match run.source {
            RunSource::Text(node) if text_lines.is_empty() => *text_nodes.get(&node)?,
            RunSource::Text(_) | RunSource::Generated(_, _) | RunSource::Ellipsis(_) => {
                // Adjacent script runs usually belong to the same draw step.
                let key = (run.line, group(run));
                if let Some((last, index)) = previous_line
                    && key == last
                {
                    index
                } else {
                    let index = *text_lines.get(&key)?;
                    previous_line = Some((key, index));
                    index
                }
            }
            _ => return None,
        };
        plan[index].1.push(run);
    }
    // An empty opacity group is valid only if the line itself exists.
    if text_lines.values().any(|&index| plan[index].1.is_empty()) {
        let lines: HashSet<_> = runs.iter().map(|run| run.line).collect();
        if text_lines.keys().any(|(line, _)| !lines.contains(line)) {
            return None;
        }
    }
    Some(plan)
}

#[cfg(test)]
pub(super) fn supported(
    events: &[PaintEvent<'_>],
    runs: &[PositionedGlyphRun<'_>],
    group: impl Fn(&PositionedGlyphRun<'_>) -> Option<NodeId>,
) -> bool {
    plan(events, runs, group).is_some()
}

#[cfg(test)]
mod tests;
