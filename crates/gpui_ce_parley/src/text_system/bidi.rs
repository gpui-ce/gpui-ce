use crate::text_system::native_layout::ParleyLayout;
use anyhow::{Result, bail};
use gpui::{
    Bounds, CaretAffinity, CaretMovement, CaretPosition, InlineBidiScope, InlineBoxRequest,
    InlineRangeGeometry, InlineTextStyle, InlineVisualLine, ParagraphDirection, Pixels,
    PlatformTextLayout, Point, ResolvedDirection, Size, TextBoundary as Boundary,
    TextDirection as Direction, TextLayoutOptions, TextMovement, TextRangeExt, TextRun,
    TextSelectionKind, UnicodeBidi, VisualDirection,
};
use std::{cmp::Reverse, ops::Range};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct SourceMap {
    pub(super) source_to_backend: Vec<usize>,
    pub(super) backend_to_source: Vec<usize>,
    pub(super) box_ranges: Vec<Range<usize>>,
}

impl SourceMap {
    pub(super) fn then(&self, next: &Self) -> Self {
        Self {
            source_to_backend: self
                .source_to_backend
                .iter()
                .map(|idx| next.backend_index(*idx))
                .collect(),
            backend_to_source: next
                .backend_to_source
                .iter()
                .map(|idx| self.source_index(*idx))
                .collect(),
            box_ranges: next.box_ranges.clone(),
        }
    }

    pub(super) fn source_index(&self, backend_idx: usize) -> usize {
        self.backend_to_source
            .get(backend_idx)
            .copied()
            .unwrap_or_else(|| *self.backend_to_source.last().unwrap_or(&0))
    }

    pub(super) fn backend_index(&self, source_idx: usize) -> usize {
        self.source_to_backend
            .get(source_idx)
            .copied()
            .unwrap_or_else(|| *self.source_to_backend.last().unwrap_or(&0))
    }

    fn source_caret(&self, caret: CaretPosition) -> CaretPosition {
        CaretPosition {
            index: self.source_index(caret.index),
            affinity: caret.affinity,
        }
    }

    fn backend_caret(&self, caret: CaretPosition) -> CaretPosition {
        let index = match caret.affinity {
            CaretAffinity::Upstream => self.backend_index(caret.index),
            CaretAffinity::Downstream => self.backend_index_after_boxes(caret.index),
        };

        CaretPosition {
            index,
            affinity: caret.affinity,
        }
    }

    pub(super) fn source_range(&self, range: Range<usize>) -> Range<usize> {
        self.source_index(range.start)..self.source_index(range.end)
    }

    pub(super) fn backend_range(&self, range: Range<usize>) -> Range<usize> {
        self.backend_index(range.start)..self.backend_index(range.end)
    }

    pub(super) fn backend_index_after_boxes(&self, source_idx: usize) -> usize {
        let index = self.backend_index(source_idx);
        let box_idx = self.box_ranges.partition_point(|range| range.start < index);

        self.box_ranges
            .get(box_idx)
            .filter(|range| range.start == index)
            .map_or(index, |range| range.end)
    }
}

#[derive(Debug)]
pub(super) struct SourceMappedLayout {
    source_len: usize,
    map: SourceMap,
    inner: ParleyLayout,
}

impl SourceMappedLayout {
    pub(super) fn new(source_len: usize, map: SourceMap, inner: ParleyLayout) -> Self {
        Self {
            source_len,
            map,
            inner,
        }
    }

    fn source_caret_for_point(
        &self,
        caret: CaretPosition,
        pixel_point: Point<Pixels>,
        line_height: Pixels,
    ) -> CaretPosition {
        let mapped = self.map.source_caret(caret);
        if self.inner.len() == self.source_len {
            return mapped;
        }

        let start = CaretPosition::attached_to_next_cluster(0);
        if self.source_len == 0 {
            return start;
        }

        let end = CaretPosition::attached_to_previous_cluster(self.source_len);
        let mapped = match mapped.index {
            0 => start,
            idx if idx == self.source_len => end,
            _ => return mapped,
        };

        // A synthetic bidi control can map a visual edge to the other source endpoint.
        let distance = |endpoint| {
            self.inner
                .caret_bounds(self.map.backend_caret(endpoint), line_height)
                .map(|bounds| (bounds.origin - pixel_point).magnitude())
        };

        match (distance(start), distance(end)) {
            (Some(start_distance), Some(end_distance)) if end_distance < start_distance => end,
            (Some(_), Some(_)) => start,
            _ => mapped,
        }
    }

    fn logical_cluster(&self, caret: CaretPosition, before: bool) -> Option<Range<usize>> {
        let mut backend_caret = self.map.backend_caret(caret);

        for _attempt in 0..=self.inner.len() {
            let range = self.inner.logical_cluster(backend_caret, before)?;
            let source = self.map.source_range(range.clone());

            if !source.is_empty() {
                return Some(source);
            }

            backend_caret.index = if before { range.start } else { range.end };
        }

        None
    }
}

impl PlatformTextLayout for SourceMappedLayout {
    fn native_lines(&self) -> Option<&[InlineVisualLine]> {
        self.inner.native_lines()
    }

    fn displayed_line_text(&self, line_idx: usize, _source: &str) -> Option<String> {
        if !self.inner.native_geometry {
            return None;
        }

        let range = self.inner.layout.get(line_idx)?.text_range();
        let text = self.inner.text.get(range.clone())?;
        let line = text
            .char_indices()
            .filter_map(|(offset, character)| {
                let idx = range.start + offset;
                let start = self.map.source_index(idx);
                let end = self.map.source_index(idx + character.len_utf8());
                let box_idx = self
                    .map
                    .box_ranges
                    .partition_point(|range| range.end <= idx);

                (start < end
                    && !self
                        .map
                        .box_ranges
                        .get(box_idx)
                        .is_some_and(|range| range.contains(&idx)))
                .then_some(character)
            })
            .collect();

        Some(line)
    }

    fn visual_line_index(&self, caret: CaretPosition) -> usize {
        self.inner.visual_line_index(self.map.backend_caret(caret))
    }

    fn len(&self) -> usize {
        self.source_len
    }

    fn line_count(&self) -> usize {
        self.inner.line_count()
    }

    fn size(&self) -> Size<Pixels> {
        self.inner.size()
    }

    fn min_content_width(&self) -> Pixels {
        self.inner.min_content_width()
    }

    fn byte_index_from_pixel_point(
        &self,
        pixel_point: Point<Pixels>,
        line_height: Pixels,
    ) -> Result<usize, usize> {
        self.inner
            .byte_index_from_pixel_point(pixel_point, line_height)
            .map(|idx| self.map.source_index(idx))
            .map_err(|idx| self.map.source_index(idx))
    }

    fn caret_from_pixel_point(
        &self,
        pixel_point: Point<Pixels>,
        line_height: Pixels,
    ) -> Result<CaretPosition, CaretPosition> {
        self.inner
            .caret_from_pixel_point(pixel_point, line_height)
            .map(|caret| self.source_caret_for_point(caret, pixel_point, line_height))
            .map_err(|caret| self.source_caret_for_point(caret, pixel_point, line_height))
    }

    fn caret_bounds(&self, caret: CaretPosition, line_height: Pixels) -> Option<Bounds<Pixels>> {
        self.inner
            .caret_bounds(self.map.backend_caret(caret), line_height)
    }

    fn normalized_caret(&self, caret: CaretPosition) -> CaretPosition {
        self.map
            .source_caret(self.inner.normalized_caret(self.map.backend_caret(caret)))
    }

    fn adjacent_visual_caret(
        &self,
        caret: CaretPosition,
        direction: VisualDirection,
    ) -> Option<CaretPosition> {
        let source_start = caret.index.min(self.source_len);
        let mut backend_caret = self.map.backend_caret(caret);

        for _attempt in 0..=self.inner.len() {
            backend_caret = self.inner.adjacent_visual_caret(backend_caret, direction)?;
            let source_caret = self.map.source_caret(backend_caret);

            if source_caret.index != source_start {
                return Some(source_caret);
            }
        }

        None
    }

    fn selection_bounds(
        &self,
        byte_range: Range<usize>,
        line_height: Pixels,
    ) -> Vec<Bounds<Pixels>> {
        let mut start = self.map.backend_index_after_boxes(byte_range.start);
        let end = self.map.backend_index(byte_range.end);

        if start >= end {
            return Vec::new();
        }

        let boxes = &self.map.box_ranges;
        let first_box = boxes.partition_point(|box_range| box_range.end <= start);

        let mut boxes = boxes[first_box..]
            .iter()
            .take_while(|box_range| box_range.start < end)
            .peekable();

        if boxes.peek().is_none() {
            return self.inner.selection_bounds(start..end, line_height);
        }

        let mut bounds = Vec::new();

        for box_range in boxes {
            if start < box_range.start {
                bounds.extend(
                    self.inner
                        .selection_bounds(start..box_range.start, line_height),
                );
            }

            start = box_range.end;
        }

        if start < end {
            bounds.extend(self.inner.selection_bounds(start..end, line_height));
        }

        bounds.sort_by_key(|bounds| (bounds.origin.y, bounds.origin.x));

        bounds
    }

    fn inline_geometry(&self, range: Range<usize>) -> Option<Vec<InlineRangeGeometry>> {
        if range.is_empty() {
            return None;
        }

        Some(
            self.inner
                .inline_geometry(self.map.backend_range(range))
                .unwrap_or_default(),
        )
    }

    fn inline_geometry_for_ranges(&self, ranges: &[Range<usize>]) -> Vec<Vec<InlineRangeGeometry>> {
        let ranges = ranges
            .iter()
            .cloned()
            .map(|range| {
                if range.is_empty() {
                    0..0
                } else {
                    self.map.backend_range(range)
                }
            })
            .collect::<Vec<_>>();

        self.inner.inline_geometry_for_ranges(&ranges)
    }

    fn logical_cluster_before(&self, caret: CaretPosition) -> Option<Range<usize>> {
        self.logical_cluster(caret, true)
    }

    fn logical_cluster_after(&self, caret: CaretPosition) -> Option<Range<usize>> {
        self.logical_cluster(caret, false)
    }

    fn caret_movement(
        &self,
        caret: CaretPosition,
        movement: TextMovement,
        vertical_navigation_x: Option<Pixels>,
    ) -> CaretMovement {
        let direction = match (movement.direction, movement.boundary) {
            (Direction::Left, Boundary::Cluster) => Some(VisualDirection::Left),
            (Direction::Right, Boundary::Cluster) => Some(VisualDirection::Right),
            _ => None,
        };

        if let Some(direction) = direction {
            return CaretMovement {
                result: self
                    .adjacent_visual_caret(caret, direction)
                    .unwrap_or(caret),
                vertical_navigation_x: None,
            };
        }

        let CaretMovement {
            result: caret,
            vertical_navigation_x,
        } = self.inner.caret_movement(
            self.map.backend_caret(caret),
            movement,
            vertical_navigation_x,
        );

        CaretMovement {
            result: self.map.source_caret(caret),
            vertical_navigation_x,
        }
    }

    fn selection_from_pixel_point(
        &self,
        pixel_point: Point<Pixels>,
        line_height: Pixels,
        kind: TextSelectionKind,
    ) -> Range<usize> {
        self.map.source_range(
            self.inner
                .selection_from_pixel_point(pixel_point, line_height, kind),
        )
    }
}

pub(super) struct PreparedBidiText {
    pub(super) text: String,
    pub(super) runs: Vec<TextRun>,
    pub(super) run_sources: Vec<usize>,
    pub(super) text_styles: Vec<InlineTextStyle>,
    pub(super) inline_boxes: Vec<InlineBoxRequest>,
    pub(super) map: SourceMap,
}

// Unicode controls: https://www.unicode.org/reports/tr9/#Directional_Formatting_Characters
// CSS mappings: https://www.w3.org/TR/css-writing-modes-4/#propdef-unicode-bidi
fn controls_for_scope(
    direction: ResolvedDirection,
    unicode_bidi: UnicodeBidi,
) -> Option<(&'static str, &'static str)> {
    let (ltr, rtl, close) = match unicode_bidi {
        UnicodeBidi::Normal => return None,

        UnicodeBidi::Embed => (
            "\u{202a}", // Left-to-Right Embedding.
            "\u{202b}", // Right-to-Left Embedding.
            "\u{202c}", // Pop Directional Formatting.
        ),

        UnicodeBidi::Isolate => (
            "\u{2066}", // Left-to-Right Isolate.
            "\u{2067}", // Right-to-Left Isolate.
            "\u{2069}", // Pop Directional Isolate.
        ),

        UnicodeBidi::BidiOverride => (
            "\u{202d}", // Left-to-Right Override.
            "\u{202e}", // Right-to-Left Override.
            "\u{202c}", // Pop Directional Formatting.
        ),

        UnicodeBidi::IsolateOverride => (
            "\u{2068}\u{202d}", // First Strong Isolate, then Left-to-Right Override.
            "\u{2068}\u{202e}", // First Strong Isolate, then Right-to-Left Override.
            "\u{202c}\u{2069}", // Pop Directional Formatting, then Pop Directional Isolate.
        ),

        // The first strong character determines the isolate's direction.
        UnicodeBidi::Plaintext => (
            "\u{2068}", // First Strong Isolate.
            "\u{2068}", // First Strong Isolate.
            "\u{2069}", // Pop Directional Isolate.
        ),
    };

    Some((if direction.is_rtl() { rtl } else { ltr }, close))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PreparedTextKind {
    Raw,
    Inline,
    FormattedInline,
}

pub(super) fn prepare_bidi_text(
    text: &str,
    runs: &[TextRun],
    text_styles: &[InlineTextStyle],
    inline_boxes: &[InlineBoxRequest],
    options: TextLayoutOptions,
    bidi_scopes: &[InlineBidiScope],
    kind: PreparedTextKind,
) -> Result<PreparedBidiText> {
    // Declaration order breaks ties between insertions at the same byte offset.
    #[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
    enum InsertionPhase {
        CloseBeforeOpen,
        Open,
        CloseAfterOpen,
    }

    let TextLayoutOptions {
        direction,
        unicode_bidi,
        ..
    } = options;

    let mut prepared_boxes = inline_boxes.to_vec();

    if prepared_boxes
        .iter()
        .any(|inline_box| !text.is_char_boundary(inline_box.index))
    {
        bail!("inline box index does not align with the input text");
    }

    prepared_boxes.sort_by_key(|inline_box| inline_box.index);
    let mut inline_boxes = prepared_boxes.iter_mut().peekable();
    let root_direction = match direction {
        ParagraphDirection::Auto => None,
        ParagraphDirection::LeftToRight => Some(ResolvedDirection::LeftToRight),
        ParagraphDirection::RightToLeft => Some(ResolvedDirection::RightToLeft),
    };
    let root_scope = root_direction.map(|direction| InlineBidiScope {
        range: 0..text.len(),
        direction,
        // Follow the CSS rule for a block container's root inline box and apply only the override.
        unicode_bidi: match unicode_bidi {
            UnicodeBidi::IsolateOverride => UnicodeBidi::BidiOverride,
            mode => mode,
        },
    });

    // Opens nest outermost first.
    let mut insertions = root_scope
        .iter()
        .chain(
            bidi_scopes
                .iter()
                .filter(|scope| text.contains_range(&scope.range)),
        )
        .enumerate()
        .filter_map(|(scope_idx, scope)| {
            controls_for_scope(scope.direction, scope.unicode_bidi)
                .map(|controls| (scope_idx, &scope.range, controls))
        })
        .flat_map(|(scope_idx, range, (open, close))| {
            let closing_phase = if range.end == text.len() || range.is_empty() {
                InsertionPhase::CloseAfterOpen
            } else {
                InsertionPhase::CloseBeforeOpen
            };

            let closing_order = if range.is_empty() && range.end < text.len() {
                scope_idx
            } else {
                usize::MAX - scope_idx
            };

            [
                (
                    range.start,
                    InsertionPhase::Open,
                    Reverse(range.end),
                    scope_idx,
                    open,
                ),
                (
                    range.end,
                    closing_phase,
                    Reverse(range.start),
                    closing_order,
                    close,
                ),
            ]
        })
        .collect::<Vec<_>>();

    insertions.sort_by_key(|insertion| (insertion.0, insertion.1, insertion.2, insertion.3));

    let mut insertions = insertions.into_iter().peekable();

    let mut prepared = String::new();
    let mut backend_to_source = vec![0];
    let mut source_to_backend = vec![0; text.len() + 1];
    let mut box_ranges = Vec::new();

    let append_synthetic = |character: char,
                            source_idx: usize,
                            prepared: &mut String,
                            backend_to_source: &mut Vec<usize>| {
        prepared.push(character);
        backend_to_source.extend(std::iter::repeat_n(source_idx, character.len_utf8()));
    };

    if kind == PreparedTextKind::Raw
        && let Some(root_direction) = root_direction
    {
        let marker = match root_direction {
            ResolvedDirection::LeftToRight => '\u{200e}',
            ResolvedDirection::RightToLeft => '\u{200f}',
        };
        append_synthetic(marker, 0, &mut prepared, &mut backend_to_source);
    }

    for (source_idx, character) in text
        .char_indices()
        .chain(std::iter::once((text.len(), '\0')))
    {
        while let Some((_idx, _phase, _boundary, _order, control)) =
            insertions.next_if(|insertion| {
                insertion.0 == source_idx && insertion.1 != InsertionPhase::CloseAfterOpen
            })
        {
            prepared.push_str(control);

            backend_to_source.extend(std::iter::repeat_n(source_idx, control.len()));
        }

        source_to_backend[source_idx] = prepared.len();

        if kind != PreparedTextKind::FormattedInline {
            let box_start = prepared.len();

            while let Some(inline_box) =
                inline_boxes.next_if(|inline_box| inline_box.index == source_idx)
            {
                inline_box.index = prepared.len();
                append_synthetic(
                    '\u{fffc}',
                    source_idx,
                    &mut prepared,
                    &mut backend_to_source,
                );
            }

            if box_start < prepared.len() {
                box_ranges.push(box_start..prepared.len());
            }
        }

        while let Some((_idx, _phase, _boundary, _order, control)) =
            insertions.next_if(|insertion| insertion.0 == source_idx)
        {
            prepared.push_str(control);

            backend_to_source.extend(std::iter::repeat_n(source_idx, control.len()));
        }

        if source_idx == text.len() {
            break;
        }

        if kind == PreparedTextKind::FormattedInline
            && let Some(inline_box) =
                inline_boxes.next_if(|inline_box| inline_box.index == source_idx)
        {
            debug_assert_eq!(character, '\u{fffc}');
            inline_box.index = prepared.len();
            let range = prepared.len()..prepared.len() + character.len_utf8();

            if let Some(previous) = box_ranges.last_mut()
                && previous.end == range.start
            {
                previous.end = range.end;
            } else {
                box_ranges.push(range);
            }
        }

        prepared.push(character);
        for byte_offset in 1..=character.len_utf8() {
            backend_to_source.push(source_idx + byte_offset);
            source_to_backend[source_idx + byte_offset] =
                prepared.len() - character.len_utf8() + byte_offset;
        }
    }

    let map = SourceMap {
        source_to_backend,
        backend_to_source,
        box_ranges,
    };
    let (runs, run_sources) = remap_runs(&prepared, &map, runs);
    let text_styles = text_styles
        .iter()
        .map(|style| InlineTextStyle {
            range: map.backend_range(style.range.clone()),
            ..style.clone()
        })
        .collect();
    Ok(PreparedBidiText {
        text: prepared,
        runs,
        run_sources,
        text_styles,
        inline_boxes: prepared_boxes,
        map,
    })
}

pub(super) fn remap_runs(
    text: &str,
    map: &SourceMap,
    source_runs: &[TextRun],
) -> (Vec<TextRun>, Vec<usize>) {
    let last_source_byte = map.source_to_backend.len().saturating_sub(2);
    let mut source_end = 0;
    let mut backend_end = 0;

    source_runs
        .iter()
        .enumerate()
        .filter_map(|(run_idx, run)| {
            source_end += run.len;
            let start = backend_end;

            // Clamp trailing controls to the final source byte, as for leading controls.
            backend_end = if run_idx + 1 == source_runs.len() {
                text.len()
            } else {
                text.ceil_char_boundary(
                    map.backend_to_source[..text.len()]
                        .partition_point(|idx| (*idx).min(last_source_byte) < source_end),
                )
            };

            (backend_end > start).then(|| {
                (
                    TextRun {
                        len: backend_end - start,
                        ..run.clone()
                    },
                    run_idx,
                )
            })
        })
        .unzip()
}

#[cfg(test)]
mod tests {
    use super::{PreparedTextKind, SourceMap, prepare_bidi_text, remap_runs};
    use crate::text_system::tests::text_run;
    use gpui::{ParagraphDirection, TextLayoutOptions, UnicodeBidi};
    use gpui_fonts::IBM_PLEX;

    #[test]
    fn source_maps_compose_multibyte_removal_and_inserted_controls() {
        fn from_byte_len(byte_len: usize) -> SourceMap {
            SourceMap {
                source_to_backend: (0..=byte_len).collect(),
                backend_to_source: (0..=byte_len).collect(),
                box_ranges: Vec::new(),
            }
        }

        let source = "é  中";
        let intermediate = "é 中";

        let first = SourceMap {
            source_to_backend: vec![0, 1, 2, 3, 3, 4, 5, 6],
            backend_to_source: vec![0, 1, 2, 4, 5, 6, 7],
            box_ranges: Vec::new(),
        };

        let next = prepare_bidi_text(
            intermediate,
            &[text_run(intermediate, IBM_PLEX.family)],
            &[],
            &[],
            TextLayoutOptions {
                direction: ParagraphDirection::LeftToRight,
                unicode_bidi: UnicodeBidi::Isolate,
                ..Default::default()
            },
            &[],
            PreparedTextKind::Raw,
        )
        .unwrap();

        let composed = first.then(&next.map);

        assert_eq!(composed.source_to_backend, [6, 7, 8, 9, 9, 10, 11, 12]);

        assert_eq!(
            composed.backend_to_source,
            [0, 0, 0, 0, 0, 0, 0, 1, 2, 4, 5, 6, 7, 7, 7, 7]
        );

        for map in [from_byte_len(0), composed.clone()] {
            let source_identity = from_byte_len(map.source_to_backend.len() - 1);
            let backend_identity = from_byte_len(map.backend_to_source.len() - 1);

            assert_eq!(source_identity.then(&map), map);
            assert_eq!(map.then(&backend_identity), map);
        }

        assert_eq!(composed.backend_index(usize::MAX), 12);
        assert_eq!(composed.source_index(usize::MAX), source.len());

        let runs = ["é", " ", " ", "中"].map(|text| text_run(text, IBM_PLEX.family));

        let (remapped_runs, run_sources) = remap_runs(&next.text, &composed, &runs);

        assert_eq!(run_sources, [0, 1, 3]);

        assert_eq!(
            remapped_runs.iter().map(|run| run.len).collect::<Vec<_>>(),
            [8, 1, 6]
        );

        assert_eq!(composed.backend_range(4..source.len()), 9..12);
    }
}
