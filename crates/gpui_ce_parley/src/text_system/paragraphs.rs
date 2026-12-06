use crate::text_system::ParleyInlineLayoutParams;
use crate::text_system::ParleyLayoutParams;
use crate::text_system::ParleyLayoutResult;
use crate::text_system::ParleyTextSystem;
use crate::text_system::native_layout::fixed_line_index;
use crate::text_system::run_ranges;
use crate::text_system::whitespace::whitespace_at;
use anyhow::Result;
use gpui::InlineAnchorRequest;
use gpui::InlineBidiScope;
use gpui::InlineBoxRequest;
use gpui::InlineTextStyle;
use gpui::LineLayout;
use gpui::TextLayoutOptions;
use gpui::TextLayoutRequest;
use gpui::TextRun;
use gpui::WhiteSpace;
use gpui::{
    Bounds, CaretMovement, CaretPosition, InlineRangeGeometry, InlineVisualLine, Pixels,
    PlatformTextLayout, Point, Size, TextBoundary as Boundary, TextDirection as Direction,
    TextMovement, TextSelectionKind, VisualDirection, is_paragraph_separator, point, px,
};
use parley::layout::ContentWidths;
use std::{ops::Range, sync::Arc};
use unicode_segmentation::UnicodeSegmentation as _;

#[derive(Debug)]
pub(super) struct ParagraphRange {
    pub content: Range<usize>,
    pub separator: Range<usize>,
}

#[cfg(test)]
pub(super) fn paragraph_ranges(text: &str) -> Vec<ParagraphRange> {
    paragraph_ranges_with(text, |_, _| true)
}

pub(super) fn paragraph_ranges_with(
    text: &str,
    mut preserves: impl FnMut(usize, char) -> bool,
) -> Vec<ParagraphRange> {
    let mut paragraphs = Vec::new();
    let mut start = 0;
    let mut characters = text.char_indices().peekable();

    while let Some((idx, character)) = characters.next() {
        if !is_paragraph_separator(character) {
            continue;
        }

        let mut end = idx + character.len_utf8();

        if character == '\r' && characters.peek().is_some_and(|(_idx, next)| *next == '\n') {
            characters.next();
            end += 1;
        }

        if !preserves(idx, character)
            && !(end == idx + 2 && character == '\r' && preserves(idx + 1, '\n'))
        {
            continue;
        }

        paragraphs.push(ParagraphRange {
            content: start..idx,
            separator: idx..end,
        });
        start = end;
    }

    paragraphs.push(ParagraphRange {
        content: start..text.len(),
        separator: text.len()..text.len(),
    });

    paragraphs
}

pub(super) fn local_range(source: &Range<usize>, content: &Range<usize>) -> Option<Range<usize>> {
    let start = source.start.max(content.start);
    let end = source.end.min(content.end);

    if start >= end {
        return None;
    }

    Some(start - content.start..end - content.start)
}

fn row_center(lines: Option<&[InlineVisualLine]>, line_idx: usize, fixed_y: f32) -> Pixels {
    lines.map_or(px(fixed_y), |lines| {
        let line = lines[line_idx];

        line.origin.y + line.size.height / 2.
    })
}

#[derive(Debug)]
pub(super) struct ParagraphLayout {
    pub source: ParagraphRange,
    pub first_line: usize,
    pub block_offset: Pixels,
    pub native: Arc<dyn PlatformTextLayout>,
    pub newline: Range<Pixels>,
}

impl ParagraphLayout {
    fn local_caret(&self, caret: CaretPosition) -> CaretPosition {
        CaretPosition {
            index: caret
                .index
                .saturating_sub(self.source.content.start)
                .min(self.native.len()),
            affinity: caret.affinity,
        }
    }

    fn global_caret(&self, caret: CaretPosition) -> CaretPosition {
        CaretPosition {
            index: self.source.content.start + caret.index,
            affinity: caret.affinity,
        }
    }

    fn edge(&self, direction: VisualDirection) -> CaretPosition {
        let (x, line_idx, fixed_y) = match direction {
            VisualDirection::Left => {
                let count = self.native.line_count();

                (f32::MAX, count - 1, count as f32 - 0.5)
            }
            VisualDirection::Right => (-f32::MAX, 0, 0.5),
        };

        let y = row_center(self.native.native_lines(), line_idx, fixed_y);

        let caret = self
            .native
            .caret_from_pixel_point(point(px(x), y), px(1.0))
            .unwrap_or_else(|caret| caret);

        self.global_caret(caret)
    }
}

#[derive(Debug)]
pub(super) struct ParleyDocumentLayout {
    paragraphs: Vec<ParagraphLayout>,
    size: Size<Pixels>,
    native_lines: Option<Vec<InlineVisualLine>>,
    graphemes: Vec<Range<usize>>,
}

impl ParleyDocumentLayout {
    pub fn new(
        paragraphs: Vec<ParagraphLayout>,
        text: &str,
        size: Size<Pixels>,
        native_lines: Option<Vec<InlineVisualLine>>,
    ) -> Self {
        let graphemes = text
            .grapheme_indices(true)
            .map(|(start, grapheme)| start..start + grapheme.len())
            .collect();

        Self {
            paragraphs,
            size,
            native_lines,
            graphemes,
        }
    }

    fn paragraph_for_index(&self, idx: usize) -> usize {
        self.paragraphs
            .partition_point(|paragraph| paragraph.source.content.start <= idx)
            .saturating_sub(1)
    }

    fn paragraph_for_point(
        &self,
        mut position: Point<Pixels>,
        line_height: Pixels,
    ) -> (&ParagraphLayout, Point<Pixels>) {
        let paragraph_idx = if self.native_lines.is_some() {
            self.paragraphs
                .partition_point(|paragraph| paragraph.block_offset <= position.y)
        } else {
            let line_idx = fixed_line_index(position.y, line_height);

            self.paragraphs
                .partition_point(|paragraph| paragraph.first_line <= line_idx)
        }
        .saturating_sub(1);

        let paragraph = &self.paragraphs[paragraph_idx];
        position.y -= self.block_origin(paragraph, line_height);

        (paragraph, position)
    }

    fn block_origin(&self, paragraph: &ParagraphLayout, line_height: Pixels) -> Pixels {
        if self.native_lines.is_some() {
            paragraph.block_offset
        } else {
            line_height * paragraph.first_line
        }
    }

    fn adjacent_edge(
        &self,
        paragraph_idx: usize,
        direction: VisualDirection,
    ) -> Option<CaretPosition> {
        let next_idx = match direction {
            VisualDirection::Left => paragraph_idx.checked_sub(1)?,
            VisualDirection::Right => paragraph_idx + 1,
        };

        Some(self.paragraphs.get(next_idx)?.edge(direction))
    }
}

impl PlatformTextLayout for ParleyDocumentLayout {
    fn displayed_line_text(&self, line_idx: usize, source: &str) -> Option<String> {
        let paragraph_idx = self
            .paragraphs
            .partition_point(|paragraph| paragraph.first_line <= line_idx)
            .checked_sub(1)?;
        let paragraph = &self.paragraphs[paragraph_idx];
        let local_idx = line_idx - paragraph.first_line;
        let mut text = paragraph
            .native
            .displayed_line_text(local_idx, &source[paragraph.source.content.clone()])?;

        if local_idx + 1 == paragraph.native.line_count() {
            text.push_str(&source[paragraph.source.separator.clone()]);
        }

        Some(text)
    }

    fn visual_line_index(&self, caret: CaretPosition) -> usize {
        let paragraph = &self.paragraphs[self.paragraph_for_index(caret.index)];

        paragraph.first_line
            + paragraph
                .native
                .visual_line_index(paragraph.local_caret(caret))
    }

    fn native_lines(&self) -> Option<&[InlineVisualLine]> {
        self.native_lines.as_deref()
    }

    fn len(&self) -> usize {
        self.paragraphs.last().unwrap().source.separator.end
    }

    fn line_count(&self) -> usize {
        let paragraph = self.paragraphs.last().unwrap();

        paragraph.first_line + paragraph.native.line_count()
    }

    fn size(&self) -> Size<Pixels> {
        self.size
    }

    fn min_content_width(&self) -> Pixels {
        self.paragraphs
            .iter()
            .map(|paragraph| paragraph.native.min_content_width())
            .fold(Pixels::ZERO, Pixels::max)
    }

    fn byte_index_from_pixel_point(
        &self,
        pixel_point: Point<Pixels>,
        line_height: Pixels,
    ) -> Result<usize, usize> {
        let (paragraph, position) = self.paragraph_for_point(pixel_point, line_height);

        paragraph
            .native
            .byte_index_from_pixel_point(position, line_height)
            .map(|idx| idx + paragraph.source.content.start)
            .map_err(|idx| idx + paragraph.source.content.start)
    }

    fn caret_from_pixel_point(
        &self,
        pixel_point: Point<Pixels>,
        line_height: Pixels,
    ) -> Result<CaretPosition, CaretPosition> {
        let (paragraph, position) = self.paragraph_for_point(pixel_point, line_height);

        paragraph
            .native
            .caret_from_pixel_point(position, line_height)
            .map(|caret| paragraph.global_caret(caret))
            .map_err(|caret| paragraph.global_caret(caret))
    }

    fn caret_bounds(&self, caret: CaretPosition, line_height: Pixels) -> Option<Bounds<Pixels>> {
        if caret.index > self.len() {
            return None;
        }

        let paragraph = &self.paragraphs[self.paragraph_for_index(caret.index)];
        let mut bounds = paragraph
            .native
            .caret_bounds(paragraph.local_caret(caret), line_height)?;
        bounds.origin.y += self.block_origin(paragraph, line_height);

        Some(bounds)
    }

    fn normalized_caret(&self, caret: CaretPosition) -> CaretPosition {
        let paragraph = &self.paragraphs[self.paragraph_for_index(caret.index)];

        paragraph.global_caret(
            paragraph
                .native
                .normalized_caret(paragraph.local_caret(caret)),
        )
    }

    fn adjacent_visual_caret(
        &self,
        caret: CaretPosition,
        direction: VisualDirection,
    ) -> Option<CaretPosition> {
        let paragraph_idx = self.paragraph_for_index(caret.index);
        let paragraph = &self.paragraphs[paragraph_idx];

        paragraph
            .native
            .adjacent_visual_caret(paragraph.local_caret(caret), direction)
            .map(|caret| paragraph.global_caret(caret))
            .or_else(|| self.adjacent_edge(paragraph_idx, direction))
    }

    fn selection_bounds(
        &self,
        byte_range: Range<usize>,
        line_height: Pixels,
    ) -> Vec<Bounds<Pixels>> {
        let mut regions = Vec::new();

        for paragraph in &self.paragraphs {
            if let Some(local) = local_range(&byte_range, &paragraph.source.content) {
                for mut bounds in paragraph.native.selection_bounds(local, line_height) {
                    bounds.origin.y += self.block_origin(paragraph, line_height);
                    regions.push(bounds);
                }
            }

            if local_range(&byte_range, &paragraph.source.separator).is_none() {
                continue;
            }

            let line_idx = paragraph.first_line + paragraph.native.line_count() - 1;

            let (top, bottom) = if let Some(lines) = self.native_lines() {
                let line = lines[line_idx];

                (line.origin.y, line.origin.y + line.size.height)
            } else {
                (line_height * line_idx, line_height * (line_idx + 1))
            };

            regions.push(Bounds::from_corners(
                point(paragraph.newline.start, top),
                point(paragraph.newline.end, bottom),
            ));
        }

        regions
    }

    fn inline_geometry(&self, range: Range<usize>) -> Option<Vec<InlineRangeGeometry>> {
        if range.is_empty() {
            return None;
        }

        Some(
            self.inline_geometry_for_ranges(std::slice::from_ref(&range))
                .pop()
                .unwrap(),
        )
    }

    fn inline_geometry_for_ranges(&self, ranges: &[Range<usize>]) -> Vec<Vec<InlineRangeGeometry>> {
        let mut paragraph_requests = vec![Vec::new(); self.paragraphs.len()];

        for (range_idx, range) in ranges.iter().enumerate() {
            if range.is_empty() {
                continue;
            }

            let first_paragraph = self.paragraph_for_index(range.start);

            for (paragraph_idx, paragraph) in
                self.paragraphs.iter().enumerate().skip(first_paragraph)
            {
                if paragraph.source.content.start >= range.end {
                    break;
                }

                if let Some(local) = local_range(range, &paragraph.source.content) {
                    paragraph_requests[paragraph_idx].push((range_idx, local));
                }
            }
        }

        let mut output = vec![Vec::new(); ranges.len()];

        for (paragraph, requests) in self.paragraphs.iter().zip(paragraph_requests) {
            if requests.is_empty() {
                continue;
            }

            let local_ranges = requests
                .iter()
                .map(|(_range_idx, range)| range.clone())
                .collect::<Vec<_>>();
            let local_geometry = paragraph.native.inline_geometry_for_ranges(&local_ranges);

            for ((range_idx, _range), regions) in requests.into_iter().zip(local_geometry) {
                output[range_idx].extend(regions.into_iter().map(|mut geometry| {
                    geometry.bounds.origin.y += paragraph.block_offset;
                    geometry.visual_line_index += paragraph.first_line;

                    geometry
                }));
            }
        }

        output
    }

    fn logical_cluster_before(&self, caret: CaretPosition) -> Option<Range<usize>> {
        self.graphemes
            .iter()
            .rev()
            .find(|range| range.start < caret.index)
            .cloned()
    }

    fn logical_cluster_after(&self, caret: CaretPosition) -> Option<Range<usize>> {
        self.graphemes
            .iter()
            .find(|range| range.end > caret.index)
            .cloned()
    }

    fn caret_movement(
        &self,
        caret: CaretPosition,
        movement: TextMovement,
        vertical_navigation_x: Option<Pixels>,
    ) -> CaretMovement {
        let caret = self.normalized_caret(caret);
        let direction = match movement.direction {
            Direction::Left => Some(VisualDirection::Left),
            Direction::Right => Some(VisualDirection::Right),
            _ => None,
        };

        if movement.boundary == Boundary::Cluster {
            if let Some(direction) = direction {
                return CaretMovement {
                    result: self
                        .adjacent_visual_caret(caret, direction)
                        .unwrap_or(caret),
                    vertical_navigation_x: None,
                };
            }
        }

        if movement.boundary == Boundary::Document {
            let caret = match movement.direction {
                Direction::Start => CaretPosition::attached_to_next_cluster(0),
                Direction::End => CaretPosition::attached_to_previous_cluster(self.len()),
                _ => caret,
            };

            return CaretMovement {
                result: self.normalized_caret(caret),
                vertical_navigation_x: None,
            };
        }

        if movement.boundary == Boundary::VisualLine
            && matches!(movement.direction, Direction::Up | Direction::Down)
        {
            let geometry = self.caret_bounds(caret, px(1.0)).unwrap();
            let delta = if movement.direction == Direction::Up {
                -1
            } else {
                1
            };

            let line_idx = self.visual_line_index(caret);

            let target_idx = line_idx
                .checked_add_signed(delta)
                .filter(|&idx| idx < self.line_count());

            let Some(target_idx) = target_idx else {
                let index = if delta < 0 { 0 } else { self.len() };

                return CaretMovement {
                    result: self.normalized_caret(CaretPosition {
                        index,
                        affinity: caret.affinity,
                    }),
                    vertical_navigation_x,
                };
            };

            let x = vertical_navigation_x.unwrap_or(geometry.origin.x);
            let y = row_center(self.native_lines(), target_idx, target_idx as f32 + 0.5);

            let moved = self
                .caret_from_pixel_point(point(x, y), px(1.0))
                .unwrap_or_else(|caret| caret);

            return CaretMovement {
                result: moved,
                vertical_navigation_x: Some(x),
            };
        }

        let paragraph_index = self.paragraph_for_index(caret.index);
        let paragraph = &self.paragraphs[paragraph_index];
        let local = paragraph.local_caret(caret);
        let CaretMovement {
            result: moved,
            vertical_navigation_x,
        } = paragraph
            .native
            .caret_movement(local, movement, vertical_navigation_x);

        if let Some(direction) = direction
            && paragraph.native.caret_bounds(moved, px(1.0))
                == paragraph.native.caret_bounds(local, px(1.0))
            && let Some(edge) = self.adjacent_edge(paragraph_index, direction)
        {
            return CaretMovement {
                result: edge,
                vertical_navigation_x,
            };
        }

        CaretMovement {
            result: paragraph.global_caret(moved),
            vertical_navigation_x,
        }
    }

    fn selection_from_pixel_point(
        &self,
        pixel_point: Point<Pixels>,
        line_height: Pixels,
        kind: TextSelectionKind,
    ) -> Range<usize> {
        let (paragraph, position) = self.paragraph_for_point(pixel_point, line_height);

        let local = paragraph
            .native
            .selection_from_pixel_point(position, line_height, kind);

        let start = local.start + paragraph.source.content.start;
        let mut end = local.end + paragraph.source.content.start;

        if matches!(
            kind,
            TextSelectionKind::VisualLine | TextSelectionKind::HardLine
        ) && end == paragraph.source.content.end
        {
            end = paragraph.source.separator.end;
        }

        start..end
    }
}

impl ParleyTextSystem {
    pub(super) fn parley_layout(
        &self,
        params: ParleyLayoutParams<'_>,
    ) -> Result<ParleyLayoutResult> {
        let request = params.text;

        // Parley 0.11 resolves one base direction per layout, including across newlines.
        if !request.text.chars().any(is_paragraph_separator) {
            return self.parley_paragraph_layout(params);
        }

        let TextLayoutRequest {
            text,
            font_size,
            runs,
            options,
        } = request;
        let run_ranges = run_ranges(runs);

        let inline = params.inline.as_ref();
        let inline_boxes = inline.map_or(&[][..], |inline| inline.boxes);
        let text_styles = inline.map_or(&[][..], |inline| inline.text_styles);
        let bidi_scopes = inline.map_or(&[][..], |inline| inline.bidi_scopes);
        let anchors = inline.map_or(&[][..], |inline| inline.anchors);

        let mut paragraphs = Vec::new();
        let mut visual_lines = Vec::new();
        let mut paint_fragments = Vec::new();
        let mut inline_lines = Vec::new();
        let mut positioned_inline_boxes = Vec::new();
        let mut positioned_anchors = Vec::new();

        let mut document_size = Size::<Pixels>::default();

        let mut content_widths = ContentWidths { min: 0., max: 0. };
        let mut width = Pixels::ZERO;
        let mut ascent = Pixels::ZERO;
        let mut descent = Pixels::ZERO;

        let paragraph_ranges = paragraph_ranges_with(text, |idx, character| {
            let Some(inline) = inline else {
                return true;
            };

            !matches!(character, '\r' | '\n')
                || !matches!(
                    whitespace_at(inline.white_space, text_styles, idx),
                    WhiteSpace::Normal | WhiteSpace::Nowrap
                )
        });

        if paragraph_ranges.len() == 1 {
            return self.parley_paragraph_layout(params);
        }

        for source in paragraph_ranges {
            let first_run = run_ranges.partition_point(|range| range.end <= source.content.start);
            let (mut paragraph_run_sources, mut paragraph_runs): (Vec<_>, Vec<_>) = run_ranges
                .iter()
                .enumerate()
                .skip(first_run)
                .take_while(|(_idx, range)| range.start < source.content.end)
                .filter_map(|(idx, range)| {
                    let local = local_range(range, &source.content)?;

                    Some((
                        idx,
                        TextRun {
                            len: local.len(),
                            ..runs[idx].clone()
                        },
                    ))
                })
                .unzip();
            let first_style =
                text_styles.partition_point(|style| style.range.end <= source.content.start);
            let mut paragraph_styles = text_styles[first_style..]
                .iter()
                .take_while(|style| style.range.start < source.content.end)
                .filter_map(|style| {
                    let range = local_range(&style.range, &source.content)?;

                    Some(InlineTextStyle {
                        range,
                        ..style.clone()
                    })
                })
                .collect::<Vec<_>>();

            if source.content.is_empty() {
                if let Some(run) = runs.get(first_run.min(runs.len().saturating_sub(1))) {
                    paragraph_run_sources.push(first_run.min(runs.len().saturating_sub(1)));
                    paragraph_runs.push(TextRun {
                        len: 0,
                        ..run.clone()
                    });
                }

                let style_idx = source.content.start.min(text.len().saturating_sub(1));
                paragraph_styles.extend(
                    text_styles
                        .iter()
                        .filter(|style| style.range.contains(&style_idx))
                        .map(|style| InlineTextStyle {
                            range: 0..0,
                            ..style.clone()
                        }),
                );
            }

            let content_start = source.content.start;
            let local_inline_index = |idx: usize| idx.min(source.content.end) - content_start;

            let in_paragraph = |idx| {
                idx < source.separator.end || source.separator.is_empty() && idx == text.len()
            };

            let first_box_idx =
                inline_boxes.partition_point(|inline_box| inline_box.index < content_start);

            let first_anchor_idx = anchors.partition_point(|anchor| anchor.index < content_start);

            let paragraph_boxes = inline_boxes[first_box_idx..]
                .iter()
                .take_while(|inline_box| in_paragraph(inline_box.index))
                .map(|inline_box| InlineBoxRequest {
                    index: local_inline_index(inline_box.index),
                    ..inline_box.clone()
                })
                .collect::<Vec<_>>();

            let paragraph_anchors = anchors[first_anchor_idx..]
                .iter()
                .take_while(|anchor| in_paragraph(anchor.index))
                .map(|anchor| InlineAnchorRequest {
                    index: local_inline_index(anchor.index),
                    boxes_before: anchor.boxes_before.saturating_sub(first_box_idx),
                    ..*anchor
                })
                .collect::<Vec<_>>();

            let paragraph_bidi_scopes = bidi_scopes
                .iter()
                .filter_map(|scope| {
                    local_range(&scope.range, &source.content).map(|range| InlineBidiScope {
                        range,
                        direction: scope.direction,
                        unicode_bidi: scope.unicode_bidi,
                    })
                })
                .collect::<Vec<_>>();
            let mut result = self.parley_paragraph_layout(ParleyLayoutParams {
                text: TextLayoutRequest {
                    text: &text[source.content.clone()],
                    runs: &paragraph_runs,
                    options: TextLayoutOptions {
                        // Clamping stops soft wrapping after the budget, but preserves hard breaks.
                        line_clamp: options
                            .line_clamp
                            .map(|count| count.saturating_sub(visual_lines.len())),
                        ..options
                    },
                    ..request
                },
                inline: inline.map(|inline| ParleyInlineLayoutParams {
                    boxes: &paragraph_boxes,
                    anchors: &paragraph_anchors,
                    text_styles: &paragraph_styles,
                    bidi_scopes: &paragraph_bidi_scopes,
                    ..*inline
                }),
            })?;

            for fragment in &mut result.layout.paint_fragments {
                fragment.source_run = paragraph_run_sources[fragment.source_run];
            }

            let first_line = visual_lines.len();
            let first_fragment = paint_fragments.len();
            let block_offset = document_size.height;

            for line in &mut result.layout.visual_lines {
                line.text_range.start += source.content.start;
                line.text_range.end += source.content.start;
                line.paint_fragment_range.start += first_fragment;
                line.paint_fragment_range.end += first_fragment;
            }

            if let Some(line) = result.layout.visual_lines.last_mut() {
                // Keep separators in document indices without adding native trailing rows.
                line.text_range.end = source.separator.end;
            }

            for line in &mut result.inline_lines {
                line.origin.y += block_offset;
            }

            for inline_box in &mut result.inline_boxes {
                inline_box.line_index += first_line;
                inline_box.bounds.origin.y += block_offset;
            }

            width = width.max(result.layout.width);
            ascent = ascent.max(result.layout.ascent);
            descent = descent.max(result.layout.descent);
            document_size.width = document_size.width.max(result.size.width);
            document_size.height += result.size.height;

            content_widths.min = content_widths.min.max(result.content_widths.min);
            content_widths.max = content_widths.max.max(result.content_widths.max);

            let last_line = result.inline_lines.last().unwrap();
            let newline_width = (result.layout.ascent + result.layout.descent) * 0.25;
            let newline = if result.layout.visual_lines[0].direction.is_rtl() {
                last_line.origin.x - newline_width..last_line.origin.x
            } else {
                let newline_x = last_line.origin.x + last_line.size.width;

                newline_x..newline_x + newline_width
            };

            paragraphs.push(ParagraphLayout {
                source,
                first_line,
                block_offset,
                native: result.layout.platform_layout,
                newline,
            });
            visual_lines.extend(result.layout.visual_lines);
            paint_fragments.extend(result.layout.paint_fragments);
            inline_lines.extend(result.inline_lines);
            positioned_inline_boxes.extend(result.inline_boxes);

            positioned_anchors.extend(result.anchors.into_iter().map(|mut anchor| {
                anchor.origin.y += block_offset;

                anchor
            }));
        }

        let platform_layout = ParleyDocumentLayout::new(
            paragraphs,
            text,
            document_size,
            inline.is_some().then(|| inline_lines.clone()),
        );

        Ok(ParleyLayoutResult {
            layout: LineLayout {
                font_size,
                width,
                ascent,
                descent,
                visual_lines: visual_lines.into_iter().collect(),
                paint_fragments,
                len: text.len(),
                platform_layout: std::sync::Arc::new(platform_layout),
            },
            inline_lines,
            inline_boxes: positioned_inline_boxes,
            anchors: positioned_anchors,
            size: document_size,
            content_widths,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraph_ranges_preserve_separators_empty_paragraphs_and_line_separators() {
        for (text, expected) in [
            ("", vec![(0..0, 0..0)]),
            (
                "אב\r\n\nabc\n",
                vec![
                    (0..4, 4..6),
                    (6..6, 6..7),
                    (7..10, 10..11),
                    (11..11, 11..11),
                ],
            ),
            ("a\u{2028}b\u{2029}c", vec![(0..5, 5..8), (8..9, 9..9)]),
            (
                "\r\u{0085}\u{001c}\u{001d}\u{001e}",
                vec![
                    (0..0, 0..1),
                    (1..1, 1..3),
                    (3..3, 3..4),
                    (4..4, 4..5),
                    (5..5, 5..6),
                    (6..6, 6..6),
                ],
            ),
        ] {
            let actual = paragraph_ranges(text)
                .into_iter()
                .map(|paragraph| (paragraph.content, paragraph.separator))
                .collect::<Vec<_>>();

            assert_eq!(actual, expected, "{text:?}");
        }
    }
}
