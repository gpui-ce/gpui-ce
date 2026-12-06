use crate::elements::div::ScrollHandle;
use crate::elements::text::{InlineIntrinsicWidth, TruncationCandidate, measure_inline_text};
use crate::{
    App, AvailableSpace, Bounds, Display, InlineAnchorRequest, InlineBidiScope, InlineBoxRequest,
    InlineBoxStyle, InlineLayout, InlineLayoutRequest, InlineTextStyle, LayoutId, Pixels, Point,
    Position, SharedString, Size, Style, TextLayout, TextLayoutOptions, TextLayoutTruncation,
    TextRun, TextStyle, UnicodeBidi, WhiteSpace, Window, WindowTextSystem, place_inline_layout,
    size,
};

use collections::FxHashMap;
use gpui_util::ResultExt;
use smallvec::SmallVec;
use std::{
    cell::{Ref, RefCell},
    ops::Range,
    rc::Rc,
    sync::Arc,
};

/// Resolved content published by the element's ordinary layout request. Wrappers that return
/// the same layout ID automatically retain this content and the element's normal lifecycle.
pub(crate) enum InlineContent {
    Text {
        text: SharedString,
        runs: Arc<[TextRun]>,
        font_size: Pixels,
        line_height: Pixels,
        white_space: WhiteSpace,
    },

    Container {
        children: SmallVec<[LayoutId; 2]>,
        box_style: InlineBoxStyle,
    },

    /// Content with its own interaction and text layout, such as InteractiveText.
    Atomic,
}

/// Identifies children that can join a shared paragraph in a flex row.
pub(super) fn is_in_flow_inline_container(window: &Window, layout_id: LayoutId) -> bool {
    window.layout_display_and_position(layout_id) == Some((Display::Inline, Position::Relative))
        && matches!(
            window.inline_content(layout_id).as_deref(),
            Some(InlineContent::Container { .. })
        )
}

pub(super) fn resolve_box_style(text_style: &TextStyle, window: &Window) -> InlineBoxStyle {
    let rem_size = window.rem_size();

    let line_height = text_style
        .line_height
        .to_pixels(text_style.font_size, rem_size);

    InlineBoxStyle {
        font: text_style.font(),
        font_size: text_style.font_size.to_pixels(rem_size),
        line_height: window.pixel_snap(line_height),
        white_space: Some(text_style.white_space),
    }
}

struct InlineSpan {
    layout_id: LayoutId,
    text_range: Range<usize>,
    box_range: Range<usize>,
    direction: crate::taffy::LayoutDirectionHandle,
    unicode_bidi: UnicodeBidi,
}

#[derive(Default)]
struct InlineDocument {
    text: String,
    runs: Vec<TextRun>,
    text_styles: Vec<InlineTextStyle>,
    boxes: Vec<InlineBoxRequest>,
    box_layout_ids: Vec<LayoutId>,
    anchors: Vec<InlineAnchorRequest>,
    anchor_layout_ids: Vec<LayoutId>,
    spans: Vec<InlineSpan>,
}

impl InlineDocument {
    fn bidi_scopes(&self) -> Vec<InlineBidiScope> {
        self.spans
            .iter()
            .filter(|span| span.unicode_bidi != UnicodeBidi::Normal)
            .map(|span| InlineBidiScope {
                range: span.text_range.clone(),
                direction: span.direction.get(),
                unicode_bidi: span.unicode_bidi,
            })
            .collect()
    }

    fn measure(
        self: &Rc<Self>,
        request: InlineLayoutRequest<'_>,
        truncation: &TextLayoutTruncation,
        intrinsic_width: Option<InlineIntrinsicWidth>,
        text_system: &WindowTextSystem,
    ) -> (Rc<Self>, Arc<InlineLayout>, Size<Pixels>) {
        let (document, layout, size) = measure_inline_text(
            request,
            intrinsic_width,
            truncation,
            text_system,
            |candidate, probe| {
                let document = self.truncated(candidate);
                let bidi_scopes = document.bidi_scopes();

                let layout = text_system.layout_inline(InlineLayoutRequest {
                    text_styles: &document.text_styles,
                    bidi_scopes: &bidi_scopes,
                    anchors: &document.anchors,
                    ..probe
                });

                (Rc::new(document), layout)
            },
        );

        (document.unwrap_or_else(|| self.clone()), layout, size)
    }

    fn truncated(&self, candidate: &TruncationCandidate) -> Self {
        let text_styles = self
            .text_styles
            .iter()
            .flat_map(|style| {
                candidate
                    .display_ranges(&style.range)
                    .into_iter()
                    .map(|range| InlineTextStyle {
                        range,
                        ..style.clone()
                    })
            })
            .collect();
        let spans = self
            .spans
            .iter()
            .flat_map(|span| {
                candidate
                    .display_ranges(&span.text_range)
                    .into_iter()
                    .map(|text_range| InlineSpan {
                        layout_id: span.layout_id,
                        text_range,
                        box_range: 0..0,
                        direction: span.direction.clone(),
                        unicode_bidi: span.unicode_bidi,
                    })
            })
            .collect();

        let anchors = self
            .anchors
            .iter()
            .filter_map(|anchor| {
                Some(InlineAnchorRequest {
                    index: candidate.display_boundary(anchor.index)?,
                    boxes_before: 0,
                    ..*anchor
                })
            })
            .collect();

        Self {
            text: candidate.text.to_string(),
            runs: candidate.runs.clone(),
            text_styles,
            spans,
            anchors,
            ..Self::default()
        }
    }
}

struct InlineParagraphMeasurement {
    truncate_width: Option<Pixels>,
    options: TextLayoutOptions,
    white_space: WhiteSpace,
    intrinsic_width: Option<InlineIntrinsicWidth>,
    bidi_scopes: Vec<InlineBidiScope>,
    document: Rc<InlineDocument>,
    layout: Arc<InlineLayout>,
    size: Size<Pixels>,
}

struct InlineParagraph {
    layout_id: LayoutId,
    document: Rc<InlineDocument>,
    measurement: Rc<RefCell<Option<InlineParagraphMeasurement>>>,
    paint_origin: Point<Pixels>,
}

impl InlineParagraph {
    fn measurement(&self) -> Option<Ref<'_, InlineParagraphMeasurement>> {
        Ref::filter_map(self.measurement.borrow(), Option::as_ref).ok()
    }

    fn layout_origin(&self, layout: &InlineLayout, window: &mut Window) -> Point<Pixels> {
        let origin = window.layout_bounds(self.layout_id).origin;

        place_inline_layout(origin, layout.alignment_offset, window).origin
    }

    fn place_anchors(&self, window: &mut Window) {
        let Some(measurement) = self.measurement() else {
            return;
        };

        if measurement.layout.anchors.is_empty() {
            return;
        }

        let origin = self.layout_origin(&measurement.layout, window);

        for anchor in &measurement.layout.anchors {
            let child_id = self.document.anchor_layout_ids[anchor.id];
            let (auto_x, auto_y, margin) = window.inline_absolute_metrics(child_id);

            if !auto_x && !auto_y {
                continue;
            }

            let mut bounds = window.layout_bounds(child_id);
            let anchor_origin = origin + anchor.origin;

            if auto_x {
                bounds.origin.x = if anchor.direction.is_rtl() {
                    anchor_origin.x - margin.right - bounds.size.width
                } else {
                    anchor_origin.x + margin.left
                };
            }

            if auto_y {
                bounds.origin.y = anchor_origin.y + margin.top;
            }

            bounds.origin = window.pixel_snap_point(bounds.origin);
            window.place_inline(child_id, bounds, None);
        }
    }
}

#[derive(Default)]
pub(super) struct InlineDivFrameState {
    paragraphs: Vec<InlineParagraph>,
    absolute_containing_blocks: Vec<(LayoutId, LayoutId)>,
    /// Text and inline containers whose bounds come from paragraph fragments.
    span_layout_ids: Vec<LayoutId>,
    /// Anonymous paragraphs, anonymous flex items, and separate children.
    flow_child_layout_ids: Vec<LayoutId>,
}

/// Collects text, nested inline spans, and atomic boxes into paragraphs.
/// Block children finish the current paragraph and remain separate flow children.
struct InlineParagraphCollector<'a> {
    frame_state: InlineDivFrameState,
    current_document: InlineDocument,
    current_span_indices: FxHashMap<LayoutId, usize>,
    open_span_layout_ids: Vec<LayoutId>,
    text_style: TextStyle,
    unicode_bidi: UnicodeBidi,
    window: &'a mut Window,
    cx: &'a mut App,
}

impl InlineParagraphCollector<'_> {
    fn collect_flex_children(&mut self, mut children: &[LayoutId]) {
        while let Some(run) = children
            .chunk_by(|&left, &right| {
                is_in_flow_inline_container(self.window, left)
                    && is_in_flow_inline_container(self.window, right)
            })
            .next()
        {
            children = &children[run.len()..];

            if let [child] = run {
                self.frame_state.flow_child_layout_ids.push(*child);

                continue;
            }

            let start = self.frame_state.flow_child_layout_ids.len();
            self.collect_paragraphs(run);

            let item = self.window.request_layout(
                Style {
                    display: Display::Block,
                    flex_grow: 1.,
                    ..Style::default()
                },
                self.frame_state.flow_child_layout_ids.drain(start..),
                self.cx,
            );

            self.frame_state.flow_child_layout_ids.push(item);
        }
    }

    fn collect_paragraphs(&mut self, children: &[LayoutId]) {
        for &child in children {
            self.collect_element(child, None);
        }

        self.finish_paragraph();
    }

    fn collect_element(&mut self, layout_id: LayoutId, parent_style: Option<&InlineBoxStyle>) {
        let Some((display, position)) = self.window.layout_display_and_position(layout_id) else {
            return;
        };

        if display == Display::None {
            return;
        }

        if position == Position::Absolute {
            if let Some(containing) = self.open_span_layout_ids.last() {
                self.frame_state
                    .absolute_containing_blocks
                    .push((layout_id, *containing));
            } else {
                self.frame_state.flow_child_layout_ids.push(layout_id);
            }

            if matches!(display, Display::Inline | Display::InlineFlex) {
                let document = &mut self.current_document;

                document.anchors.push(InlineAnchorRequest {
                    id: document.anchor_layout_ids.len(),
                    index: document.text.len(),
                    boxes_before: document.boxes.len(),
                });

                document.anchor_layout_ids.push(layout_id);
            }

            return;
        }

        let content = self.window.inline_content(layout_id);

        match content.as_deref() {
            Some(InlineContent::Text {
                text,
                runs,
                font_size,
                line_height,
                white_space,
            }) => {
                self.frame_state.span_layout_ids.push(layout_id);

                let text_start = self.current_document.text.len();
                let box_start = self.current_document.boxes.len();

                self.current_document.text.push_str(text);
                self.current_document.runs.extend(runs.iter().cloned());
                self.current_document.text_styles.push(InlineTextStyle {
                    range: text_start..self.current_document.text.len(),
                    font_size: *font_size,
                    line_height: *line_height,
                    white_space: Some(*white_space),
                });

                self.record_span_ranges(layout_id, text_start, box_start);
                self.record_open_span_ranges(text_start, box_start);
            }

            Some(InlineContent::Container {
                children,
                box_style,
            }) if display == Display::Inline => {
                self.frame_state.span_layout_ids.push(layout_id);
                self.open_span_layout_ids.push(layout_id);

                for child in children {
                    self.collect_element(*child, Some(box_style));
                }

                self.open_span_layout_ids.pop();
            }

            _ if !matches!(display, Display::Inline | Display::InlineFlex) => {
                self.finish_paragraph();
                self.frame_state.flow_child_layout_ids.push(layout_id);
            }

            _ => {
                // Measure atomic contents before Taffy enters a measurement callback. The
                // layout engine is temporarily absent from Window during those callbacks.
                self.window.compute_layout(
                    layout_id,
                    size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                    self.cx,
                );

                let bounds = self.window.layout_bounds(layout_id);
                let box_start = self.current_document.boxes.len();
                let text_start = self.current_document.text.len();

                self.current_document.boxes.push(InlineBoxRequest {
                    id: box_start as u64,
                    index: text_start,
                    size: bounds.size,
                    parent_style: parent_style.cloned(),
                    vertical_align: self
                        .window
                        .layout_vertical_align(layout_id)
                        .unwrap_or_default(),
                });

                self.current_document.box_layout_ids.push(layout_id);
                self.record_open_span_ranges(text_start, box_start);
            }
        }
    }

    fn record_open_span_ranges(&mut self, text_start: usize, box_start: usize) {
        for idx in 0..self.open_span_layout_ids.len() {
            self.record_span_ranges(self.open_span_layout_ids[idx], text_start, box_start);
        }
    }

    fn record_span_ranges(&mut self, layout_id: LayoutId, text_start: usize, box_start: usize) {
        let text_end = self.current_document.text.len();
        let box_end = self.current_document.boxes.len();

        if let Some(span_idx) = self.current_span_indices.get(&layout_id).copied() {
            let span = &mut self.current_document.spans[span_idx];
            span.text_range.end = text_end;
            span.box_range.end = box_end;
        } else {
            self.current_span_indices
                .insert(layout_id, self.current_document.spans.len());
            self.current_document.spans.push(InlineSpan {
                layout_id,
                text_range: text_start..text_end,
                box_range: box_start..box_end,
                direction: self.window.layout_direction_handle(layout_id),
                unicode_bidi: self.window.layout_directionality(layout_id).1,
            });
        }
    }

    fn finish_paragraph(&mut self) {
        if self.current_document.text.is_empty() && self.current_document.boxes.is_empty() {
            self.current_document.anchors.clear();
            self.current_document.anchor_layout_ids.clear();

            return;
        }

        let document = Rc::new(std::mem::take(&mut self.current_document));
        self.current_span_indices.clear();
        let measurement = Rc::new(RefCell::new(None));

        let text_style = self.text_style.clone();
        let base_style = resolve_box_style(&text_style, self.window);

        let measured_document = document.clone();
        let measurement_cache = measurement.clone();
        let unicode_bidi = self.unicode_bidi;

        let layout_id = self.window.request_measured_layout(
            Style {
                display: Display::Block,
                ..Style::default()
            },
            move |known_dimensions, available_space, window, _cx| {
                let (options, truncation, intrinsic_width) = TextLayout::layout_options(
                    &text_style,
                    known_dimensions,
                    available_space,
                    window.resolved_direction(),
                    unicode_bidi,
                );

                let bidi_scopes = measured_document.bidi_scopes();

                // Taffy can measure the same paragraph under different constraints.
                // Reuse the cached layout only when those inputs produce the same layout
                // options, intrinsic sizing mode, and bidi scopes.
                if let Some(measurement) =
                    measurement_cache.borrow().as_ref() as Option<&InlineParagraphMeasurement>
                    && measurement.truncate_width == truncation.width
                    && measurement.options == options
                    && measurement.white_space == text_style.white_space
                    && measurement.intrinsic_width == intrinsic_width
                    && measurement.bidi_scopes == bidi_scopes
                {
                    return measurement.size;
                }

                let request = InlineLayoutRequest {
                    text: &measured_document.text,
                    runs: &measured_document.runs,
                    text_styles: &measured_document.text_styles,
                    boxes: &measured_document.boxes,
                    anchors: &measured_document.anchors,
                    font_size: base_style.font_size,
                    line_height: base_style.line_height,
                    base_font: &base_style.font,
                    white_space: text_style.white_space,
                    options,
                    bidi_scopes: &bidi_scopes,
                };

                let (document, layout, size) = measured_document.measure(
                    request,
                    &truncation,
                    intrinsic_width,
                    window.text_system(),
                );

                measurement_cache
                    .borrow_mut()
                    .replace(InlineParagraphMeasurement {
                        truncate_width: truncation.width,
                        options,
                        white_space: text_style.white_space,
                        intrinsic_width,
                        bidi_scopes,
                        document,
                        layout,
                        size,
                    });

                size
            },
        );

        self.frame_state.flow_child_layout_ids.push(layout_id);
        self.frame_state.paragraphs.push(InlineParagraph {
            layout_id,
            document,
            measurement,
            paint_origin: Point::default(),
        });
    }
}

impl InlineDivFrameState {
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn measured_paragraphs(&self) -> Vec<(SharedString, Arc<InlineLayout>)> {
        self.paragraphs
            .iter()
            .filter_map(|paragraph| {
                paragraph.measurement().map(|measurement| {
                    (
                        measurement.document.text.clone().into(),
                        measurement.layout.clone(),
                    )
                })
            })
            .collect()
    }

    pub(super) fn request_layout(
        style: &Style,
        children: &[LayoutId],
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self) {
        let mut paragraph_collector = InlineParagraphCollector {
            frame_state: Self::default(),
            current_document: InlineDocument::default(),
            current_span_indices: FxHashMap::default(),
            open_span_layout_ids: Vec::new(),
            text_style: window.text_style(),
            unicode_bidi: style.effective_unicode_bidi(),
            window,
            cx,
        };

        if style.display.is_flex() {
            paragraph_collector.collect_flex_children(children);
        } else {
            paragraph_collector.collect_paragraphs(children);
        }

        let node_id = paragraph_collector.window.request_layout(
            style.clone(),
            paragraph_collector
                .frame_state
                .flow_child_layout_ids
                .iter()
                .copied(),
            paragraph_collector.cx,
        );

        (node_id, paragraph_collector.frame_state)
    }

    pub(super) fn prepare_layout(
        &self,
        bounds: Bounds<Pixels>,
        scroll_handle: Option<&ScrollHandle>,
        children: &[LayoutId],
        window: &mut Window,
        cx: &mut App,
    ) -> Size<Pixels> {
        let mut fragments: FxHashMap<LayoutId, Vec<Bounds<Pixels>>> = self
            .span_layout_ids
            .iter()
            .map(|node_id| (*node_id, Vec::new()))
            .collect();

        for paragraph in &self.paragraphs {
            let Some(measurement) = paragraph.measurement() else {
                continue;
            };

            let layout = &measurement.layout;
            let document = &measurement.document;
            let origin = paragraph.layout_origin(layout, window);

            for inline_box in &layout.boxes {
                window.place_inline(
                    paragraph.document.box_layout_ids[inline_box.id as usize],
                    Bounds::new(
                        window.pixel_snap_point(origin + inline_box.bounds.origin),
                        inline_box.bounds.size,
                    ),
                    None,
                );
            }

            let text_ranges = document
                .spans
                .iter()
                .map(|span| span.text_range.clone())
                .collect::<Vec<_>>();
            let text_geometry = layout
                .layout
                .platform_layout
                .inline_geometry_for_ranges(&text_ranges);
            let mut boxes_by_id = vec![None; paragraph.document.box_layout_ids.len()];

            for inline_box in &layout.boxes {
                if let Some(slot) = boxes_by_id.get_mut(inline_box.id as usize) {
                    *slot = Some(inline_box);
                }
            }

            for (span, text_regions) in document.spans.iter().zip(text_geometry) {
                let regions = fragments.get_mut(&span.layout_id).unwrap();

                for geometry in text_regions {
                    regions.push(Bounds::new(
                        origin + geometry.bounds.origin,
                        geometry.bounds.size,
                    ));
                }

                for box_index in span.box_range.clone() {
                    if let Some(inline_box) = boxes_by_id.get(box_index).and_then(|slot| *slot) {
                        regions.push(Bounds::new(
                            origin + inline_box.bounds.origin,
                            inline_box.bounds.size,
                        ));
                    }
                }
            }
        }

        for (node_id, mut regions) in fragments {
            for region in &mut regions {
                *region = Bounds::from_corners(
                    window.pixel_snap_point(region.origin),
                    window.pixel_snap_point(region.bottom_right()),
                );
            }

            merge_fragments(&mut regions);

            let union = regions
                .iter()
                .copied()
                .reduce(|left, right| left.union(&right))
                .unwrap_or_else(|| Bounds::new(bounds.origin, Size::default()));

            window.place_inline(node_id, union, Some(regions));
        }

        for (child, containing) in &self.absolute_containing_blocks {
            window.layout_inline_absolute_child(*child, *containing, cx);
        }

        for paragraph in &self.paragraphs {
            paragraph.place_anchors(window);
        }

        if let Some(scroll_handle) = scroll_handle {
            scroll_handle.0.borrow_mut().child_bounds = children
                .iter()
                .map(|node_id| window.layout_bounds(*node_id))
                .collect();
        }

        self.flow_child_layout_ids
            .iter()
            .map(|node_id| window.layout_bounds(*node_id))
            .reduce(|left, right| left.union(&right))
            .map_or(Size::default(), |right| right.size)
    }

    pub(super) fn record_paragraph_origins(&mut self, window: &mut Window) {
        for paragraph in &mut self.paragraphs {
            paragraph.paint_origin = window.layout_bounds(paragraph.layout_id).origin;
        }
    }

    pub(super) fn paint_paragraphs(&self, window: &mut Window, cx: &mut App) {
        for paragraph in &self.paragraphs {
            let Some(measurement) = paragraph.measurement() else {
                continue;
            };
            let layout = &measurement.layout;

            layout
                .paint_background(paragraph.paint_origin, window, cx)
                .log_err();

            layout.paint(paragraph.paint_origin, window, cx).log_err();
        }
    }
}

fn merge_fragments(regions: &mut Vec<Bounds<Pixels>>) {
    regions.sort_by(|left, right| {
        left.origin
            .y
            .partial_cmp(&right.origin.y)
            .unwrap()
            .then_with(|| left.origin.x.partial_cmp(&right.origin.x).unwrap())
    });

    let mut merged: Vec<Bounds<Pixels>> = Vec::with_capacity(regions.len());

    for region in regions.drain(..) {
        if let Some(last) = merged.last_mut()
            && last.origin.y == region.origin.y
            && last.size.height == region.size.height
            && region.origin.x <= last.right()
        {
            *last = last.union(&region);
        } else {
            merged.push(region);
        }
    }

    *regions = merged;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ParentElement, Styled, TestAppContext, div, px};

    #[gpui::test]
    fn inline_flex_row_reverse_reorders_runs_around_an_atomic_item(cx: &mut TestAppContext) {
        let window = cx.add_empty_window();
        let atomic_size = size(px(24.), px(16.));
        let prepainted = Rc::new(RefCell::new(Vec::new()));
        let captured = prepainted.clone();

        let (state, _) = window.draw(Point::default(), size(px(480.), px(80.)), move |_, _| {
            let span = |text| div().inline().child(text);

            div()
                .inline_flex()
                .flex_row_reverse()
                .items_start()
                .w(px(480.))
                .children([
                    span("first").child(div().size(px(12.))).child("after "),
                    span("block"),
                    div()
                        .inline_flex()
                        .w(atomic_size.width)
                        .h(atomic_size.height)
                        .flex_shrink_0(),
                    span("second "),
                    span("run"),
                    span("absolute").absolute().left(px(7.)),
                    span("singleton"),
                ])
                .on_children_prepainted(move |bounds, _, _| {
                    *captured.borrow_mut() = bounds;
                })
        });

        let texts: Vec<_> = state
            .measured_inline_paragraphs()
            .into_iter()
            .map(|(text, _layout)| text)
            .collect();

        assert_eq!(texts, ["first", "after block", "second run"]);

        let [first, after, atomic, second, last, absolute, single] = prepainted
            .take()
            .try_into()
            .expect("all seven children prepainted");

        assert!(first.left() >= atomic.right());
        assert!(last.right() <= atomic.left());
        assert!(single.right() <= second.left());
        assert_eq!(atomic.size, atomic_size);
        assert_eq!(absolute.left(), px(7.));

        assert!(after.left() > first.left());
        assert_eq!(after.bottom(), first.bottom());
        assert!(after.top() > first.top());
        assert!(last.left() >= second.right());
        assert_eq!(last.top(), second.top());
    }
}
