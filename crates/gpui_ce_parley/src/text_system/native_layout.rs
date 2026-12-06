use anyhow::Result;
use gpui::{
    Bounds, CaretAffinity, CaretMovement, CaretPosition, InlineRangeGeometry, InlineVisualLine,
    Pixels, Point, Size, TextBoundary as Boundary, TextDirection as Direction, TextMovement,
    TextSelectionKind, VisualDirection, point, px, size,
};
use parley::{
    Affinity, BoundingBox, Cluster, Cursor, Layout, Line, PositionedLayoutItem, Selection,
};

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    sync::{Arc, OnceLock},
};

use unicode_segmentation::UnicodeSegmentation as _;

pub(super) fn fixed_line_index(y: Pixels, line_height: Pixels) -> usize {
    if line_height > Pixels::ZERO && y >= Pixels::ZERO {
        (y / line_height) as usize
    } else {
        0
    }
}

#[derive(Clone, Debug)]
pub(super) struct ParleyLayout {
    pub(super) native_geometry: bool,
    pub(super) layout: Layout<usize>,
    inline_lines: Vec<InlineVisualLine>,
    // Cluster and caret caches use backend text indices, including synthetic bidi controls.
    pub(super) text: Arc<str>,
    min_content_width: OnceLock<Pixels>,
    caret_stops: OnceLock<ParleyCaretStops>,
    graphemes: OnceLock<Vec<std::ops::Range<usize>>>,
}

#[derive(Clone, Copy, Debug)]
struct ParleyCaretStop {
    caret: CaretPosition,
    block: f64,
    inline: f64,
}

trait IntoAffinity<T> {
    fn into_affinity(self) -> T;
}

impl IntoAffinity<Affinity> for CaretAffinity {
    fn into_affinity(self) -> Affinity {
        match self {
            Self::Downstream => Affinity::Downstream,
            Self::Upstream => Affinity::Upstream,
        }
    }
}

impl IntoAffinity<CaretAffinity> for Affinity {
    fn into_affinity(self) -> CaretAffinity {
        match self {
            Self::Downstream => CaretAffinity::Downstream,
            Self::Upstream => CaretAffinity::Upstream,
        }
    }
}

#[derive(Clone, Debug)]
struct ParleyCaretStops {
    stops: Vec<ParleyCaretStop>,
    indices: HashMap<CaretPosition, usize>,
}

#[derive(Clone, Debug)]
struct ParleyClusterGeometry {
    text_range: Range<usize>,
    bounds: Bounds<Pixels>,
    line_index: usize,
}

impl ParleyLayout {
    pub(super) fn new(
        layout: Layout<usize>,
        text: Arc<str>,
        inline_lines: Vec<InlineVisualLine>,
        native_geometry: bool,
    ) -> Self {
        Self {
            native_geometry,
            layout,
            inline_lines,
            text,
            min_content_width: OnceLock::new(),
            caret_stops: OnceLock::new(),
            graphemes: OnceLock::new(),
        }
    }

    fn graphemes(&self) -> &[Range<usize>] {
        self.graphemes.get_or_init(|| {
            self.text
                .grapheme_indices(true)
                .map(|(start, grapheme)| start..start + grapheme.len())
                .collect()
        })
    }

    fn caret_position(cursor: Cursor) -> CaretPosition {
        let gpui_affinity = cursor.affinity().into_affinity();

        CaretPosition {
            index: cursor.index(),
            affinity: gpui_affinity,
        }
    }

    fn cursor(&self, caret: CaretPosition) -> Cursor {
        let parley_affinity = caret.affinity.into_affinity();

        Cursor::from_byte_index(&self.layout, caret.index, parley_affinity)
    }

    fn cursor_position(layout: &Layout<usize>, cursor: Cursor) -> (f64, f64) {
        let geometry = cursor.geometry(layout, 0.0);

        (geometry.y0, geometry.x0)
    }

    fn visit_line_clusters(
        line: Line<'_, usize>,
        mut visit: impl FnMut(Cluster<'_, usize>, Range<f32>, Range<f32>),
    ) {
        let mut previous_run = None;

        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };

            let run = glyph_run.run();

            if previous_run == Some(run.index()) {
                continue;
            }

            previous_run = Some(run.index());
            let metrics = run.font_metrics();
            let mut inline = glyph_run.offset();
            let mut clusters = run.visual_clusters();
            let mut atom_has_glyphs = false;
            let mut at_atom_start = true;

            // GPUI requests baseline alignment for all text, so paint fragments share a baseline.
            let vertical =
                glyph_run.baseline() - metrics.ascent..glyph_run.baseline() + metrics.descent;

            while let Some(cluster) = clusters.next() {
                if (run.is_rtl() && at_atom_start)
                    || (!run.is_rtl() && !cluster.is_ligature_continuation())
                {
                    let first = if cluster.is_ligature_continuation() {
                        clusters
                            .clone()
                            .find(|cluster| !cluster.is_ligature_continuation())
                            .expect("Native runs contain complete ligatures")
                    } else {
                        cluster
                    };

                    atom_has_glyphs = first.glyphs().next().is_some();
                }

                at_atom_start = !cluster.is_ligature_continuation();

                if atom_has_glyphs {
                    let advance = inline..inline + cluster.advance();
                    inline = advance.end;
                    visit(cluster, advance, vertical.clone());
                }
            }
        }
    }

    fn collect_caret_stops(
        layout: &Layout<usize>,
        text_len: usize,
        graphemes: &[std::ops::Range<usize>],
    ) -> ParleyCaretStops {
        let mut stops = Vec::with_capacity((graphemes.len() + 2) * 2);
        let mut indices = HashMap::with_capacity((graphemes.len() + 2) * 2);

        let grapheme_boundaries = std::iter::once(0)
            .chain(graphemes.iter().map(|range| range.end))
            .collect::<HashSet<_>>();

        for line in layout.lines() {
            let block = f64::from(line.metrics().block_min_coord);

            Self::visit_line_clusters(line, |cluster, advance, _vertical| {
                let range = cluster.text_range();
                let start = CaretPosition::attached_to_next_cluster(range.start);
                let end = CaretPosition::attached_to_previous_cluster(range.end);

                let (left, right) = if cluster.is_rtl() {
                    (end, start)
                } else {
                    (start, end)
                };

                for (caret, inline) in [(left, advance.start), (right, advance.end)] {
                    if grapheme_boundaries.contains(&caret.index) {
                        Self::push_caret_stop(
                            &mut stops,
                            &mut indices,
                            caret,
                            block,
                            f64::from(inline),
                        );
                    }
                }
            });
        }

        if stops.is_empty() {
            let cursor = Cursor::from_byte_index(layout, text_len, Affinity::Upstream);
            let (block, inline) = Self::cursor_position(layout, cursor);

            Self::push_caret_stop(
                &mut stops,
                &mut indices,
                Self::caret_position(cursor),
                block,
                inline,
            );
        }

        ParleyCaretStops { stops, indices }
    }

    fn push_caret_stop(
        stops: &mut Vec<ParleyCaretStop>,
        indices: &mut HashMap<CaretPosition, usize>,
        caret: CaretPosition,
        block: f64,
        inline: f64,
    ) {
        if stops.last().is_some_and(|stop| {
            Self::same_coordinate(stop.block, block) && Self::same_coordinate(stop.inline, inline)
        }) {
            indices.insert(caret, stops.len() - 1);

            return;
        }

        indices.insert(caret, stops.len());

        stops.push(ParleyCaretStop {
            caret,
            block,
            inline,
        });
    }

    fn same_coordinate(left: f64, right: f64) -> bool {
        let scale = 1.0 + left.abs().max(right.abs());

        (left - right).abs() <= f64::from(f32::EPSILON) * scale * 4.0
    }

    fn caret_stop_index(&self, caret: CaretPosition) -> Option<usize> {
        let stops = self.caret_stops.get_or_init(|| {
            Self::collect_caret_stops(&self.layout, self.text.len(), self.graphemes())
        });

        if let Some(idx) = stops.indices.get(&caret).copied() {
            return Some(idx);
        }

        let cursor = self.cursor(caret);

        if let Some(idx) = stops.indices.get(&Self::caret_position(cursor)).copied() {
            return Some(idx);
        }

        let (block, inline) = Self::cursor_position(&self.layout, cursor);

        let search = stops.stops.binary_search_by(|stop| {
            stop.block
                .total_cmp(&block)
                .then_with(|| stop.inline.total_cmp(&inline))
        });

        search.ok().or_else(|| {
            let insertion_idx = search.unwrap_err();

            [insertion_idx.checked_sub(1), Some(insertion_idx)]
                .into_iter()
                .flatten()
                .find(|idx| {
                    stops.stops.get(*idx).is_some_and(|stop| {
                        Self::same_coordinate(stop.block, block)
                            && Self::same_coordinate(stop.inline, inline)
                    })
                })
        })
    }

    fn adjacent_caret_stop(
        &self,
        caret: CaretPosition,
        direction: VisualDirection,
    ) -> Option<ParleyCaretStop> {
        let index = self.caret_stop_index(caret)?;
        let caret_stops = self.caret_stops.get()?;

        match direction {
            VisualDirection::Left => index
                .checked_sub(1)
                .and_then(|index| caret_stops.stops.get(index)),
            VisualDirection::Right => caret_stops.stops.get(index + 1),
        }
        .copied()
    }

    fn native_y_for_line(&self, line_index: usize) -> f32 {
        self.layout
            .get(line_index)
            .map(|line| {
                let metrics = line.metrics();
                (metrics.block_min_coord + metrics.block_max_coord) * 0.5
            })
            .unwrap_or_else(|| self.layout.height())
    }

    fn native_point(&self, position: Point<Pixels>, line_height: Pixels) -> (f32, f32) {
        let y = if self.native_geometry {
            position.y.into()
        } else {
            self.native_y_for_line(fixed_line_index(position.y, line_height))
        };

        (position.x.into(), y)
    }

    pub(super) fn line_index_at_block(&self, block: f32) -> usize {
        if block < 0. {
            return 0;
        }

        let line_idx = self
            .inline_lines
            .partition_point(|line| f32::from(line.origin.y) <= block)
            .saturating_sub(1);

        self.layout
            .get(line_idx)
            .filter(|line| {
                let metrics = line.metrics();

                block >= metrics.block_min_coord && block < metrics.block_max_coord
            })
            .map(|_line| line_idx)
            .unwrap_or_else(|| self.layout.len().saturating_sub(1))
    }

    fn line_index_for_geometry(&self, geometry: BoundingBox) -> usize {
        // The cursor's top edge can sit on the previous line's block range, so use its midpoint.
        self.line_index_at_block(((geometry.y0 + geometry.y1) / 2.) as f32)
    }

    fn geometry_bounds(
        &self,
        geometry: BoundingBox,
        line_idx: Option<usize>,
        line_height: Pixels,
    ) -> Bounds<Pixels> {
        let (top, bottom) = if self.native_geometry {
            (px(geometry.y0 as f32), px(geometry.y1 as f32))
        } else {
            let line_idx = line_idx.unwrap_or_else(|| self.line_index_for_geometry(geometry));

            (line_height * line_idx, line_height * (line_idx + 1))
        };

        Bounds::from_corners(
            point(px(geometry.x0 as f32), top),
            point(px(geometry.x1 as f32), bottom),
        )
    }

    fn inline_cluster_geometry(&self) -> Vec<ParleyClusterGeometry> {
        let mut geometries = Vec::new();

        for (line_index, line) in self.layout.lines().enumerate() {
            Self::visit_line_clusters(line, |cluster, advance, vertical| {
                let left = px(advance.start);
                let right = px(advance.end);

                if right > left {
                    geometries.push(ParleyClusterGeometry {
                        text_range: cluster.text_range(),
                        bounds: Bounds::new(
                            point(left, px(vertical.start)),
                            size(right - left, px(vertical.end - vertical.start)),
                        ),
                        line_index,
                    });
                }
            });
        }

        geometries
    }

    fn append_inline_geometry(
        output: &mut Vec<InlineRangeGeometry>,
        geometry: &ParleyClusterGeometry,
    ) {
        if let Some(previous) = output.last_mut()
            && previous.visual_line_index == geometry.line_index
            && previous.bounds.origin.y == geometry.bounds.origin.y
            && previous.bounds.size.height == geometry.bounds.size.height
            && geometry.bounds.origin.x <= previous.bounds.right()
        {
            previous.bounds = previous.bounds.union(&geometry.bounds);

            return;
        }

        output.push(InlineRangeGeometry {
            bounds: geometry.bounds,
            visual_line_index: geometry.line_index,
        });
    }

    pub(super) fn logical_cluster(
        &self,
        caret: CaretPosition,
        before: bool,
    ) -> Option<Range<usize>> {
        if self.native_geometry {
            let cursor = self.cursor(caret);

            let cluster = if before {
                cursor.upstream_cluster(&self.layout)
            } else {
                cursor.downstream_cluster(&self.layout)
            };

            return Some(cluster?.text_range());
        }

        let mut graphemes = self.graphemes().iter();

        let range = if before {
            graphemes.rfind(|range| range.start < caret.index)
        } else {
            graphemes.find(|range| range.end > caret.index)
        };

        range.cloned()
    }

    fn point_hits_line(&self, pixel_point: Point<Pixels>, line_height: Pixels) -> bool {
        let within_height = if self.native_geometry {
            pixel_point.y < px(self.layout.height())
        } else {
            line_height > Pixels::ZERO
        };

        if !(pixel_point.y >= Pixels::ZERO && within_height) || self.text.is_empty() {
            return false;
        }

        let line_idx = if self.native_geometry {
            self.line_index_at_block(pixel_point.y.into())
        } else {
            fixed_line_index(pixel_point.y, line_height)
        };

        let Some(line) = self.layout.get(line_idx) else {
            return false;
        };

        let metrics = line.metrics();
        let left = metrics.inline_min_coord + metrics.offset;

        (left..left + metrics.advance).contains(&f32::from(pixel_point.x))
    }

    pub(super) fn visual_line_index(&self, caret: CaretPosition) -> usize {
        self.line_index_for_geometry(self.cursor(caret).geometry(&self.layout, 0.))
    }

    pub(super) fn native_lines(&self) -> Option<&[InlineVisualLine]> {
        self.native_geometry.then_some(self.inline_lines.as_slice())
    }

    pub(super) fn len(&self) -> usize {
        self.text.len()
    }

    pub(super) fn line_count(&self) -> usize {
        self.layout.len()
    }

    pub(super) fn size(&self) -> Size<Pixels> {
        let width = if self.text.is_empty() && self.layout.inline_boxes().len() == 0 {
            Pixels::ZERO
        } else {
            px(self.layout.width())
        };

        size(width, px(self.layout.height()))
    }

    pub(super) fn min_content_width(&self) -> Pixels {
        *self
            .min_content_width
            .get_or_init(|| px(self.layout.calculate_content_widths().min))
    }

    pub(super) fn byte_index_from_pixel_point(
        &self,
        pixel_point: Point<Pixels>,
        line_height: Pixels,
    ) -> Result<usize, usize> {
        let (x, y) = self.native_point(pixel_point, line_height);

        if self.point_hits_line(pixel_point, line_height)
            && let Some((cluster, _side)) = Cluster::from_point(&self.layout, x, y)
        {
            return Ok(cluster.text_range().start);
        }

        Err(Cursor::from_point(&self.layout, x, y).index())
    }

    pub(super) fn caret_from_pixel_point(
        &self,
        pixel_point: Point<Pixels>,
        line_height: Pixels,
    ) -> Result<CaretPosition, CaretPosition> {
        let (x, y) = self.native_point(pixel_point, line_height);
        let caret = Self::caret_position(Cursor::from_point(&self.layout, x, y));

        if self.point_hits_line(pixel_point, line_height) {
            Ok(caret)
        } else {
            Err(caret)
        }
    }

    pub(super) fn caret_bounds(
        &self,
        caret: CaretPosition,
        line_height: Pixels,
    ) -> Option<Bounds<Pixels>> {
        if caret.index > self.text.len() {
            return None;
        }

        let empty = self.text.is_empty() && self.layout.inline_boxes().len() == 0;

        if empty && !self.native_geometry {
            return Some(Bounds::new(
                point(self.inline_lines[0].origin.x, Pixels::ZERO),
                size(Pixels::ZERO, line_height),
            ));
        }

        let mut geometry = self.cursor(caret).geometry(&self.layout, 0.);

        if empty {
            geometry.x0 = f32::from(self.inline_lines[0].origin.x).into();
            geometry.x1 = geometry.x0;
        }

        Some(self.geometry_bounds(geometry, None, line_height))
    }

    pub(super) fn normalized_caret(&self, caret: CaretPosition) -> CaretPosition {
        Self::caret_position(self.cursor(caret))
    }

    pub(super) fn adjacent_visual_caret(
        &self,
        caret: CaretPosition,
        direction: VisualDirection,
    ) -> Option<CaretPosition> {
        if self.text.is_empty() && self.layout.inline_boxes().len() == 0 {
            return None;
        }

        if !self.native_geometry {
            return self
                .adjacent_caret_stop(caret, direction)
                .map(|stop| stop.caret);
        }

        let cursor = self.cursor(caret);

        let moved = match direction {
            VisualDirection::Left => cursor.previous_visual(&self.layout),
            VisualDirection::Right => cursor.next_visual(&self.layout),
        };

        (moved != cursor).then(|| Self::caret_position(moved))
    }

    pub(super) fn selection_bounds(
        &self,
        byte_range: Range<usize>,
        line_height: Pixels,
    ) -> Vec<Bounds<Pixels>> {
        let anchor = Cursor::from_byte_index(&self.layout, byte_range.start, Affinity::Downstream);
        let focus = Cursor::from_byte_index(&self.layout, byte_range.end, Affinity::Upstream);
        let mut bounds = Vec::new();

        Selection::new(anchor, focus).geometry_with(&self.layout, |geometry, line_idx| {
            bounds.push(self.geometry_bounds(geometry, Some(line_idx), line_height));
        });

        bounds
    }

    pub(super) fn inline_geometry(
        &self,
        range: std::ops::Range<usize>,
    ) -> Option<Vec<InlineRangeGeometry>> {
        if range.is_empty() {
            return None;
        }

        Some(
            self.inline_geometry_for_ranges(std::slice::from_ref(&range))
                .pop()
                .unwrap(),
        )
    }

    pub(super) fn inline_geometry_for_ranges(
        &self,
        ranges: &[Range<usize>],
    ) -> Vec<Vec<InlineRangeGeometry>> {
        let geometries = self.inline_cluster_geometry();
        let mut owners = vec![Vec::new(); geometries.len()];
        let mut geometry_order = (0..geometries.len()).collect::<Vec<_>>();
        geometry_order.sort_unstable_by_key(|idx| geometries[*idx].text_range.start);

        let mut range_order = (0..ranges.len())
            .filter(|idx| !ranges[*idx].is_empty())
            .collect::<Vec<_>>();
        range_order.sort_unstable_by_key(|idx| ranges[*idx].start);

        let mut active_ranges: Vec<usize> = Vec::new();
        let mut next_range = 0;

        for geometry_idx in geometry_order {
            let text_range = &geometries[geometry_idx].text_range;
            active_ranges.retain(|range_idx| ranges[*range_idx].end > text_range.start);

            while let Some(range_idx) = range_order.get(next_range).copied()
                && ranges[range_idx].start < text_range.end
            {
                if ranges[range_idx].end > text_range.start {
                    active_ranges.push(range_idx);
                }

                next_range += 1;
            }

            owners[geometry_idx].extend(active_ranges.iter().copied());
        }

        let mut output = vec![Vec::new(); ranges.len()];

        for (geometry, owners) in geometries.iter().zip(owners) {
            for range_idx in owners {
                Self::append_inline_geometry(&mut output[range_idx], geometry);
            }
        }

        output
    }

    pub(super) fn caret_movement(
        &self,
        caret: CaretPosition,
        movement: TextMovement,
        vertical_navigation_x: Option<Pixels>,
    ) -> CaretMovement {
        let cursor = self.cursor(caret);

        let moved = match (movement.direction, movement.boundary) {
            (Direction::Left, Boundary::Word) => cursor.previous_visual_word(&self.layout),
            (Direction::Right, Boundary::Word) => cursor.next_visual_word(&self.layout),
            (Direction::Start, Boundary::VisualLine) => Selection::from(cursor)
                .line_start(&self.layout, false)
                .focus(),
            (Direction::End, Boundary::VisualLine) => Selection::from(cursor)
                .line_end(&self.layout, false)
                .focus(),
            (Direction::Start, Boundary::HardLine) => Selection::from(cursor)
                .hard_line_start(&self.layout, false)
                .focus(),
            (Direction::End, Boundary::HardLine) => Selection::from(cursor)
                .hard_line_end(&self.layout, false)
                .focus(),
            (Direction::Start | Direction::End, Boundary::Document) => {
                let delta = if movement.direction == Direction::Start {
                    isize::MIN
                } else {
                    isize::MAX
                };

                Selection::from(cursor)
                    .move_lines(&self.layout, delta, false)
                    .focus()
            }
            (Direction::Up | Direction::Down, Boundary::VisualLine) => {
                let delta = if movement.direction == Direction::Up {
                    -1
                } else {
                    1
                };

                let geometry = cursor.geometry(&self.layout, 0.0);
                let line_idx = self.line_index_for_geometry(geometry);
                let target_idx = line_idx
                    .checked_add_signed(delta)
                    .filter(|&idx| self.layout.get(idx).is_some());

                let Some(target_idx) = target_idx else {
                    let moved = Selection::from(cursor).move_lines(&self.layout, delta, false);

                    return CaretMovement {
                        result: Self::caret_position(moved.focus()),
                        vertical_navigation_x,
                    };
                };

                let x = vertical_navigation_x.map_or(geometry.x0 as f32, f32::from);
                let moved = Cursor::from_point(&self.layout, x, self.native_y_for_line(target_idx));

                return CaretMovement {
                    result: Self::caret_position(moved),
                    vertical_navigation_x: Some(px(x)),
                };
            }
            _ => cursor,
        };

        CaretMovement {
            result: Self::caret_position(moved),
            vertical_navigation_x: None,
        }
    }

    pub(super) fn selection_from_pixel_point(
        &self,
        pixel_point: Point<Pixels>,
        line_height: Pixels,
        kind: TextSelectionKind,
    ) -> Range<usize> {
        let (x, y) = self.native_point(pixel_point, line_height);

        match kind {
            TextSelectionKind::Word => Selection::word_from_point(&self.layout, x, y),
            TextSelectionKind::VisualLine => Selection::line_from_point(&self.layout, x, y),
            TextSelectionKind::HardLine => Selection::hard_line_from_point(&self.layout, x, y),
        }
        .text_range()
    }
}

#[cfg(test)]
mod tests {
    use super::IntoAffinity;
    use gpui::CaretAffinity;
    use parley::Affinity;

    #[test]
    fn caret_affinity_round_trips_through_parley() {
        for affinity in [CaretAffinity::Downstream, CaretAffinity::Upstream] {
            let parley_affinity: Affinity = affinity.into_affinity();
            let gpui_affinity: CaretAffinity = parley_affinity.into_affinity();
            assert_eq!(gpui_affinity, affinity);
        }
    }
}
