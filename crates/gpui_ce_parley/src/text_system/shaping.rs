use crate::text_system::{
    BoundedCache, ParleyInlineLayoutParams, ParleyLayoutParams, ParleyLayoutResult, ParleyState,
    ParleyTextSystem,
    bidi::{
        PreparedBidiText, PreparedTextKind, SourceMap, SourceMappedLayout, prepare_bidi_text,
        remap_runs,
    },
    fonts::{empty_font_context, font_attributes, resolve_face},
    native_layout::ParleyLayout,
    run_ranges,
    whitespace::{TextMapping, needs_whitespace_mapping, parley_whitespace},
};

use anyhow::{Context as _, Result};
use fontique::Blob;
use gpui::{
    Bounds, Font, FontVariation, GlyphId, InlineAnchorRequest, InlineBidiScope, InlineBoxRequest,
    InlineTextStyle, InlineVisualLine, LineLayout, PaintFragment, PaintStyle, ParagraphDirection,
    Pixels, PlatformTextLayout, PositionedInlineAnchor, PositionedInlineBox, ResolvedDirection,
    ShapedGlyph, TextAlign, TextLayoutOptions, TextLayoutRequest, TextRun, UnicodeBidi,
    VerticalAlign as GpuiVerticalAlign, VisualLine, WhiteSpace, point, px, size,
};

use parley::{
    Alignment, AlignmentOptions, BaseDirection, CHROMIUM_LINE_BREAK_OVERRIDE, FontContext,
    FontFamily, FontFamilyName, FontFeature, FontFeatures, FontVariation as ParleyFontVariation,
    FontVariations, InlineBox, Layout, LayoutContext, LineHeight, LineMetrics,
    PositionedLayoutItem, StyleProperty, TextStyle as ParleyTextStyle, TreeBuilder,
    VerticalAlign as ParleyVerticalAlign, layout::ContentWidths, setting::Tag,
};

use skrifa::instance::NormalizedCoord;

use std::{
    borrow::Cow,
    ops::Range,
    sync::{Arc, atomic::Ordering},
};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct ParleyShapingRun {
    len: usize,
    font: Font,
    letter_spacing: Option<Pixels>,
}

impl From<&TextRun> for ParleyShapingRun {
    fn from(run: &TextRun) -> Self {
        Self {
            len: run.len,
            font: run.font.clone(),
            letter_spacing: run.letter_spacing,
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct ParagraphCacheKey {
    font_generation: u64,
    text: Arc<str>,
    font_size: Pixels,
    base_font: Option<Font>,
    white_space: Option<WhiteSpace>,
    direction: ParagraphDirection,
    runs: Vec<ParleyShapingRun>,
    inline_boxes: Vec<InlineBoxRequest>,
    text_styles: Vec<InlineTextStyle>,
    line_height: Option<Pixels>,
}

pub(super) struct ShapedParagraph {
    layout: Layout<usize>,
    text: Arc<str>,
    map: Option<SourceMap>,
    wrapped_spaces: Vec<Range<usize>>,
    content_widths: ContentWidths,
}

pub(super) type ParagraphCache = BoundedCache<ParagraphCacheKey, Arc<ShapedParagraph>, 512>;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct ParagraphResultCacheKey {
    paragraph: ParagraphCacheKey,
    source_map: SourceMap,
    wrap: Option<(Pixels, Option<usize>)>,
    text_align: TextAlign,
    alignment_width: Option<Pixels>,
    anchors: Vec<InlineAnchorRequest>,
}

pub(super) type ParagraphResultCache =
    BoundedCache<ParagraphResultCacheKey, ParleyLayoutResult, 512>;

impl ParleyLayoutResult {
    fn apply_source_runs(&mut self, runs: &[TextRun], sources: &[usize]) {
        for fragment in &mut self.layout.paint_fragments {
            fragment.source_run = sources[fragment.source_run];
            fragment.style = PaintStyle::from(&runs[fragment.source_run]);
        }
    }
}

pub(super) fn inline_visual_line(
    metrics: &LineMetrics,
    empty_alignment: Option<Pixels>,
) -> InlineVisualLine {
    let (offset, advance) = match empty_alignment {
        Some(offset) => (offset, Pixels::ZERO),
        None => (
            px(metrics.inline_min_coord + metrics.offset),
            px(metrics.advance),
        ),
    };

    InlineVisualLine {
        origin: point(offset, px(metrics.block_min_coord)),
        size: size(
            advance,
            px(metrics.block_max_coord - metrics.block_min_coord),
        ),
        baseline: px(metrics.baseline - metrics.block_min_coord),
    }
}

fn push_inline_text(
    builder: &mut TreeBuilder<'_, usize>,
    mapping: &mut Option<TextMapping>,
    text: &str,
    range: Range<usize>,
    mode: WhiteSpace,
) {
    if let Some(mapping) = mapping {
        mapping.push_text(builder, text, range, mode.wraps());
    } else {
        builder.push_text(&text[range]);
    }
}

fn parley_inline_box(inline_box: &InlineBoxRequest) -> InlineBox {
    InlineBox {
        id: inline_box.id,
        index: inline_box.index,
        width: f32::from(inline_box.size.width),
        height: f32::from(inline_box.size.height),
        baseline: None,
        vertical_align: match inline_box.vertical_align {
            GpuiVerticalAlign::Baseline => ParleyVerticalAlign::BASELINE,
            GpuiVerticalAlign::Middle => ParleyVerticalAlign::MIDDLE,
            GpuiVerticalAlign::Top => ParleyVerticalAlign::TOP,
            GpuiVerticalAlign::Bottom => ParleyVerticalAlign::BOTTOM,
        },
    }
}

impl ParleyTextSystem {
    pub(super) fn font_style<'a>(
        &'a self,
        font: &'a Font,
    ) -> Result<ParleyTextStyle<'a, 'a, usize>> {
        let families = self
            .font_families(font)
            .chain(
                self.fallback_families
                    .iter()
                    .map(|family| FontFamilyName::Named(Cow::Borrowed(family.as_str()))),
            )
            .collect::<Vec<_>>();

        let features = font
            .features
            .tag_value_list()
            .iter()
            .map(|(tag, value)| {
                let tag = Tag::parse(tag)
                    .with_context(|| format!("invalid OpenType feature tag '{tag}'"))?;
                let value = (*value)
                    .try_into()
                    .context("OpenType feature value is larger than u16")?;

                Ok(FontFeature::new(tag, value))
            })
            .collect::<Result<Vec<_>>>()?;

        let attributes = font_attributes(font);

        Ok(ParleyTextStyle {
            font_family: FontFamily::List(Cow::Owned(families)),
            font_weight: attributes.weight,
            font_width: attributes.width,
            font_style: attributes.style,
            font_features: FontFeatures::List(Cow::Owned(features)),
            ..Default::default()
        })
    }

    fn optical_size(&self, font_size: Pixels) -> Option<ParleyFontVariation> {
        self.automatic_optical_sizing
            .then(|| ParleyFontVariation::new(Tag::new(b"opsz"), f32::from(font_size)))
    }

    fn apply_inline_metrics(
        &self,
        style: &mut ParleyTextStyle<'_, '_, usize>,
        font_size: Pixels,
        line_height: Pixels,
    ) {
        style.font_size = f32::from(font_size);
        style.line_height = LineHeight::Absolute(f32::from(line_height));

        if let Some(variation) = self.optical_size(font_size) {
            style.font_variations = FontVariations::List(Cow::Owned(vec![variation]));
        }
    }

    fn prepare_inline_text(
        &self,
        request: TextLayoutRequest<'_>,
        inline: &ParleyInlineLayoutParams<'_>,
    ) -> Result<PreparedBidiText> {
        let TextLayoutRequest {
            text,
            runs,
            font_size,
            options,
        } = request;
        let has_controls = (options.direction != ParagraphDirection::Auto
            && options.unicode_bidi != UnicodeBidi::Normal)
            || inline
                .bidi_scopes
                .iter()
                .any(|scope| scope.unicode_bidi != UnicodeBidi::Normal);

        if !has_controls || !needs_whitespace_mapping(inline.white_space, inline.text_styles, text)
        {
            return prepare_bidi_text(
                text,
                runs,
                inline.text_styles,
                inline.boxes,
                options,
                inline.bidi_scopes,
                PreparedTextKind::Inline,
            );
        }

        // Synthetic controls count as content to TreeBuilder. Resolve pending whitespace
        // before inserting them, so they cannot keep otherwise discarded edge spaces.
        let unformatted = prepare_bidi_text(
            text,
            runs,
            inline.text_styles,
            inline.boxes,
            TextLayoutOptions {
                unicode_bidi: UnicodeBidi::Normal,
                ..options
            },
            &[],
            PreparedTextKind::Inline,
        )?;

        let key = self.paragraph_key(&unformatted, font_size, Some(inline), options.direction);
        let cached = self.paragraph_cache.lock().get(&key);

        let formatted = if let Some(cached) = cached {
            cached
        } else {
            let mut state = self.parley.lock();
            let ParleyState {
                font_context,
                layout_context,
                ..
            } = &mut *state;
            let formatted = self.build_inline_paragraph(
                layout_context,
                font_context,
                &key,
                &run_ranges(&unformatted.runs),
                None,
            )?;

            let formatted = Arc::new(formatted);
            self.paragraph_cache.lock().insert(key, formatted.clone());

            formatted
        };

        let Some(formatting_map) = &formatted.map else {
            return prepare_bidi_text(
                text,
                runs,
                inline.text_styles,
                inline.boxes,
                options,
                inline.bidi_scopes,
                PreparedTextKind::Inline,
            );
        };

        let map = unformatted.map.then(formatting_map);
        let (formatted_runs, run_sources) = remap_runs(&formatted.text, &map, runs);

        let mut text_styles: Vec<_> = inline
            .text_styles
            .iter()
            .map(|style| InlineTextStyle {
                range: map.backend_range(style.range.clone()),
                ..style.clone()
            })
            .collect();

        // Parley lets the whole collapsed sequence contribute a wrap opportunity, even
        // when its first span disables wrapping. Keep that opportunity after remapping.
        text_styles.extend(formatted.wrapped_spaces.iter().cloned().map(|range| {
            let source_idx = map.source_index(range.start);
            let metrics = inline
                .text_styles
                .iter()
                .rfind(|style| style.range.contains(&source_idx));

            InlineTextStyle {
                range,
                font_size: metrics.map_or(font_size, |style| style.font_size),
                line_height: metrics.map_or(inline.line_height, |style| style.line_height),
                white_space: Some(WhiteSpace::Normal),
            }
        }));

        let boxes: Vec<_> = unformatted
            .inline_boxes
            .into_iter()
            .map(|inline_box| InlineBoxRequest {
                index: formatting_map.backend_index(inline_box.index),
                ..inline_box
            })
            .collect();

        let scopes: Vec<_> = inline
            .bidi_scopes
            .iter()
            .filter_map(|scope| {
                let mut range = map.backend_range(scope.range.clone());

                if scope.range.is_empty() {
                    range.end = map.backend_index_after_boxes(scope.range.start);
                }

                (!range.is_empty()).then(|| InlineBidiScope {
                    range,
                    ..scope.clone()
                })
            })
            .collect();

        let mut prepared = prepare_bidi_text(
            &formatted.text,
            &formatted_runs,
            &text_styles,
            &boxes,
            options,
            &scopes,
            PreparedTextKind::FormattedInline,
        )?;

        prepared.map = map.then(&prepared.map);

        for source in &mut prepared.run_sources {
            *source = run_sources[*source];
        }

        Ok(prepared)
    }

    fn paragraph_key(
        &self,
        prepared: &PreparedBidiText,
        font_size: Pixels,
        inline: Option<&ParleyInlineLayoutParams<'_>>,
        direction: ParagraphDirection,
    ) -> ParagraphCacheKey {
        ParagraphCacheKey {
            font_generation: self.font_generation.load(Ordering::Acquire),
            text: prepared.text.as_str().into(),
            font_size,
            base_font: inline.map(|inline| inline.base_font.clone()),
            white_space: inline.map(|inline| inline.white_space),
            direction: inline.map_or(ParagraphDirection::Auto, |_| direction),
            runs: prepared.runs.iter().map(ParleyShapingRun::from).collect(),
            inline_boxes: prepared.inline_boxes.clone(),
            text_styles: prepared.text_styles.clone(),
            line_height: inline.map(|inline| {
                prepared
                    .text_styles
                    .last()
                    .filter(|_style| prepared.map.source_to_backend.len() == 1)
                    .map_or(inline.line_height, |style| style.line_height)
            }),
        }
    }

    fn build_inline_paragraph(
        &self,
        layout_context: &mut LayoutContext<usize>,
        font_context: &mut FontContext,
        key: &ParagraphCacheKey,
        run_ranges: &[Range<usize>],
        box_font_family: Option<&str>,
    ) -> Result<ShapedParagraph> {
        let root_mode = key.white_space.unwrap();

        let inline_style = |font| {
            let mut style = self.font_style(font)?;
            (style.white_space_collapse, style.text_wrap_mode) = parley_whitespace(root_mode);

            if let Some(family) = box_font_family {
                style.font_family = FontFamilyName::Named(Cow::Borrowed(family)).into();
            }

            Ok::<_, anyhow::Error>(style)
        };

        let mut root = inline_style(key.base_font.as_ref().unwrap())?;
        let line_height = key.line_height.unwrap();
        self.apply_inline_metrics(&mut root, key.font_size, line_height);

        let text = key.text.as_ref();

        let mut mapping = needs_whitespace_mapping(root_mode, &key.text_styles, text)
            .then(|| TextMapping::new(text.len()));

        let mut builder = layout_context.tree_builder(font_context, 1., false, &root);
        builder.set_line_break_override(Some(CHROMIUM_LINE_BREAK_OVERRIDE));
        builder.set_base_direction(match key.direction {
            ParagraphDirection::Auto => BaseDirection::Auto,
            ParagraphDirection::LeftToRight => BaseDirection::Ltr,
            ParagraphDirection::RightToLeft => BaseDirection::Rtl,
        });

        let mut run_styles = Vec::with_capacity(key.runs.len());

        for (run_idx, run) in key.runs.iter().enumerate() {
            let mut style = inline_style(&run.font)?;
            style.brush = run_idx;
            style.letter_spacing = run.letter_spacing.map_or(0., f32::from);
            run_styles.push(style);
        }

        let mut boundaries = vec![0, text.len()];
        boundaries.extend(run_ranges.iter().map(|range| range.end));

        for style in &key.text_styles {
            boundaries.extend([style.range.start, style.range.end]);
        }

        for inline_box in &key.inline_boxes {
            boundaries.extend([inline_box.index, inline_box.index + '\u{fffc}'.len_utf8()]);
        }

        boundaries.sort_unstable();
        boundaries.dedup();

        let mut boxes = key.inline_boxes.iter().peekable();

        let disjoint_styles = key
            .text_styles
            .windows(2)
            .all(|pair| pair[0].range.end <= pair[1].range.start);

        for &[start, end] in boundaries.array_windows() {
            if let Some(inline_box) = boxes.next_if(|inline_box| inline_box.index == start) {
                if let Some(parent) = &inline_box.parent_style {
                    let mut style = inline_style(&parent.font)?;

                    if let Some(mode) = parent.white_space {
                        (style.white_space_collapse, style.text_wrap_mode) =
                            parley_whitespace(mode);
                    }

                    self.apply_inline_metrics(&mut style, parent.font_size, parent.line_height);
                    builder.push_style_span(style);
                }

                let before = builder.text().len();
                builder.push_inline_box(parley_inline_box(inline_box));

                if let Some(mapping) = &mut mapping {
                    mapping.push_box(start..end, before, builder.text().len());
                }

                if inline_box.parent_style.is_some() {
                    builder.pop_style_span();
                }

                continue;
            }

            let run_idx = run_ranges.partition_point(|range| range.end <= start);

            let Some(style) = run_styles.get(run_idx) else {
                push_inline_text(&mut builder, &mut mapping, text, start..end, root_mode);

                continue;
            };

            let mut style = style.clone();

            let metrics = if disjoint_styles {
                let idx = key
                    .text_styles
                    .partition_point(|style| style.range.end <= start);

                key.text_styles
                    .get(idx)
                    .filter(|style| style.range.contains(&start))
            } else {
                key.text_styles
                    .iter()
                    .rfind(|style| style.range.contains(&start))
            };

            let mode = metrics
                .and_then(|style| style.white_space)
                .unwrap_or(root_mode);
            (style.white_space_collapse, style.text_wrap_mode) = parley_whitespace(mode);

            self.apply_inline_metrics(
                &mut style,
                metrics.map_or(key.font_size, |style| style.font_size),
                metrics.map_or(line_height, |style| style.line_height),
            );

            builder.push_style_span(style);
            push_inline_text(&mut builder, &mut mapping, text, start..end, mode);
            builder.pop_style_span();
        }

        let (layout, emitted) = builder.build();
        let (map, wrapped_spaces) = mapping
            .filter(|_| text != emitted)
            .map(|mapping| {
                let (map, wrapped_spaces) = mapping.finish();

                (Some(map), wrapped_spaces)
            })
            .unwrap_or_default();

        if map.is_none() {
            debug_assert_eq!(text, emitted);
        }

        let content_widths = layout.calculate_content_widths();
        let text = if map.is_some() {
            emitted.into()
        } else {
            key.text.clone()
        };

        Ok(ShapedParagraph {
            layout,
            text,
            map,
            wrapped_spaces,
            content_widths,
        })
    }

    pub(super) fn parley_paragraph_layout(
        &self,
        params: ParleyLayoutParams<'_>,
    ) -> Result<ParleyLayoutResult> {
        let request = params.text;

        let inline = params.inline.as_ref();

        let TextLayoutRequest {
            text,
            font_size,
            runs,
            options,
        } = request;

        let TextLayoutOptions {
            wrap_width,
            line_clamp,
            text_align,
            alignment_width,
            direction,
            ..
        } = options;

        let wrap = (wrap_width.is_some() || line_clamp.is_some())
            .then_some((wrap_width.unwrap_or(Pixels::MAX), line_clamp));

        let source_text_len = text.len();
        let source_runs = runs;

        let prepared = if let Some(inline) = inline {
            self.prepare_inline_text(request, inline)?
        } else {
            prepare_bidi_text(text, runs, &[], &[], options, &[], PreparedTextKind::Raw)?
        };
        let cache_key = self.paragraph_key(&prepared, font_size, inline, direction);
        let paragraph_text = cache_key.text.clone();
        let text = paragraph_text.as_ref();
        let runs = prepared.runs.as_slice();
        let inline_boxes = prepared.inline_boxes.as_slice();
        let run_ranges = run_ranges(runs);

        let source_boxes = inline.map_or(&[][..], |inline| inline.boxes);
        let anchors = inline.map_or(&[][..], |inline| inline.anchors);

        let result_cache_key = ParagraphResultCacheKey {
            paragraph: cache_key.clone(),
            source_map: prepared.map.clone(),
            wrap,
            text_align,
            alignment_width,
            anchors: anchors.to_vec(),
        };

        if let Some(mut result) = self.paragraph_result_cache.lock().get(&result_cache_key) {
            result.apply_source_runs(source_runs, &prepared.run_sources);

            return Ok(result);
        }

        let cached_paragraph = self.paragraph_cache.lock().get(&cache_key);

        let paragraph = if let Some(paragraph) = cached_paragraph {
            paragraph
        } else {
            let mut state = self.parley.lock();
            let ParleyState {
                font_context,
                box_font_context,
                layout_context,
            } = &mut *state;
            let use_box_font = source_text_len == 0
                && !inline_boxes.is_empty()
                && !inline.is_some_and(|inline| {
                    let font = inline.base_font;
                    let families = self.font_families(font).collect::<Vec<_>>();

                    resolve_face(font_context, &families, font)
                        .is_some_and(|face| face.charmap().is_some())
                });

            let registered_family = use_box_font
                .then(|| font_context.collection.family_names().next())
                .flatten()
                .map(str::to_owned);

            let (font_context, box_font_family) = if !use_box_font {
                (font_context, None)
            } else if let Some(family) = registered_family {
                (font_context, Some(family))
            } else {
                // Parley needs a face to shape the box clusters. A private collection keeps
                // this face out of text font matching.
                let context = box_font_context.get_or_insert_with(|| {
                    let mut context = empty_font_context();
                    let data: &'static [u8] = include_bytes!("../../assets/inline-objects.ttf");
                    let families = context
                        .collection
                        .register_fonts(Blob::new(Arc::new(data)), None);
                    assert!(!families.is_empty(), "invalid embedded inline object font");

                    context
                });

                (context, Some("GPUI Inline Objects".into()))
            };

            let paragraph = if inline.is_some() {
                self.build_inline_paragraph(
                    layout_context,
                    font_context,
                    &cache_key,
                    &run_ranges,
                    box_font_family.as_deref(),
                )?
            } else {
                let mut builder = layout_context.ranged_builder(font_context, text, 1., false);
                builder.set_line_break_override(Some(CHROMIUM_LINE_BREAK_OVERRIDE));
                builder.push_default(StyleProperty::FontSize(f32::from(font_size)));

                if let Some(variation) = self.optical_size(font_size) {
                    builder.push_default(FontVariations::from(&[variation]));
                }

                for (run_idx, run) in runs.iter().enumerate() {
                    let range = run_ranges[run_idx].clone();

                    if range.is_empty() && source_text_len != 0 {
                        continue;
                    }

                    let style = self.font_style(&run.font)?;

                    for property in [
                        style.font_family.into(),
                        style.font_weight.into(),
                        style.font_width.into(),
                        style.font_style.into(),
                        style.font_features.into(),
                        StyleProperty::Brush(run_idx),
                        StyleProperty::LetterSpacing(run.letter_spacing.map_or(0., f32::from)),
                    ] {
                        if source_text_len == 0 {
                            builder.push_default(property);
                        } else {
                            builder.push(property, range.clone());
                        }
                    }
                }

                ShapedParagraph {
                    layout: builder.build(text),
                    text: paragraph_text,
                    map: None,
                    wrapped_spaces: Vec::new(),
                    content_widths: ContentWidths { min: 0., max: 0. },
                }
            };

            let paragraph = Arc::new(paragraph);

            self.paragraph_cache
                .lock()
                .insert(cache_key, paragraph.clone());

            paragraph
        };

        let mut layout = paragraph.layout.clone();
        let paragraph_text = paragraph.text.clone();
        let text = paragraph_text.as_ref();
        let content_widths = paragraph.content_widths;

        let source_map = if let Some(map) = &paragraph.map {
            prepared.map.then(map)
        } else {
            prepared.map
        };

        if !text.is_empty() {
            layout.set_alignment(
                parley_alignment(text_align),
                AlignmentOptions {
                    align_when_overflowing: true,
                    last_line_alignment: None,
                },
            );
        }

        if let Some((wrap_width, max_lines)) = wrap {
            if let Some(max_lines) = max_lines {
                let mut breaker = layout.break_lines();
                breaker.state_mut().set_layout_max_advance(f32::MAX);
                breaker
                    .state_mut()
                    .set_line_max_advance(f32::from(wrap_width));

                for _ in 0..max_lines.saturating_sub(1) {
                    if breaker.break_next().is_none() {
                        break;
                    }
                }

                breaker.break_remaining(f32::MAX);
            } else {
                layout.break_all_lines(Some(f32::from(wrap_width)));
            }
        } else if let Some(alignment_width) = alignment_width {
            let mut breaker = layout.break_lines();
            breaker.state_mut().set_layout_max_advance(f32::INFINITY);
            breaker.state_mut().set_line_max_advance(f32::INFINITY);

            while breaker.break_next().is_some() {
                breaker.set_prior_line_width(f32::from(alignment_width));
            }

            breaker.finish();
        } else {
            layout.break_all_lines(None);
        }

        // Parley uses an unbounded line width for empty layouts. Align their empty
        // row here so centered and right-aligned carets stay inside the container.
        let empty_alignment = (text.is_empty() && inline_boxes.is_empty()).then(|| {
            let width = alignment_width
                .or_else(|| wrap.map(|(width, _max_lines)| width))
                .filter(|width| *width < Pixels::MAX)
                .unwrap_or_default();

            match text_align {
                TextAlign::Start if layout.is_rtl() => width,
                TextAlign::End if !layout.is_rtl() => width,
                TextAlign::Right => width,
                TextAlign::Center => width / 2.,
                _ => Pixels::ZERO,
            }
        });

        let paragraph_direction = if layout.is_rtl() {
            ResolvedDirection::RightToLeft
        } else {
            ResolvedDirection::LeftToRight
        };
        let mut visual_lines = Vec::new();
        let mut paint_fragments = Vec::new();

        let mut positioned_inline_boxes = Vec::new();
        let mut inline_lines = Vec::new();

        let mut width = px(0.0);
        let mut ascent = px(0.0);
        let mut descent = px(0.0);

        for (line_index, line) in layout.lines().enumerate() {
            let fragment_start = paint_fragments.len();
            let metrics = *line.metrics();
            let inline_line = inline_visual_line(&metrics, empty_alignment);
            let line_x = inline_line.origin.x;
            let line_advance = inline_line.size.width;

            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                    let PositionedLayoutItem::InlineBox(inline_box) = item else {
                        unreachable!();
                    };

                    positioned_inline_boxes.push(PositionedInlineBox {
                        id: inline_box.id,
                        line_index: line_index,
                        bounds: Bounds::new(
                            point(px(inline_box.x), px(inline_box.y)),
                            size(px(inline_box.width), px(inline_box.height)),
                        ),
                    });

                    continue;
                };

                let run = glyph_run.run();
                let baseline = glyph_run.baseline();
                let run_metrics = glyph_run.run().font_metrics();

                // Bidi preparation can add direction markers to an empty source string.
                if source_text_len == 0 {
                    continue;
                }

                let normalized_coords = run
                    .normalized_coords()
                    .iter()
                    .map(|coord| NormalizedCoord::from_bits(coord.to_bits()))
                    .collect::<Vec<_>>();
                let shaping_variations = self
                    .automatic_optical_sizing
                    .then(|| [FontVariation::new(*b"opsz", run.font_size())]);

                let font_id = self.font_instances.write().intern(
                    run.font().data.clone(),
                    run.font().index,
                    &normalized_coords,
                    run.synthesis(),
                    shaping_variations.as_ref().map_or(&[], |settings| settings),
                )?;

                let glyphs = {
                    let font_instances = self.font_instances.read();
                    let color_glyphs = font_instances
                        .get(font_id)
                        .context("canonical font missing after interning")?
                        .color_glyphs()?;
                    glyph_run
                        .positioned_glyphs()
                        .map(|glyph| {
                            let id = GlyphId(glyph.id);
                            ShapedGlyph {
                                id,
                                position: point(
                                    px(glyph.x) - line_x,
                                    px(glyph.y - metrics.baseline),
                                ),
                                is_emoji: color_glyphs
                                    .available_kinds(id)
                                    .any(|kind| self.color_glyph_formats.contains(&kind)),
                            }
                        })
                        .collect()
                };

                let start = px(glyph_run.offset()) - line_x;
                let source_run = glyph_run.style().brush;

                paint_fragments.push(PaintFragment {
                    baseline_offset: px(baseline - metrics.baseline),
                    background_range: inline.is_some().then(|| {
                        px(baseline - metrics.baseline - run_metrics.ascent)
                            ..px(baseline - metrics.baseline + run_metrics.descent)
                    }),
                    source_run,
                    font_id,
                    font_size: px(run.font_size()),
                    glyphs,
                    x_range: start..start + px(glyph_run.advance()),
                    style: PaintStyle::default(),
                    // Parley reports font metrics y-up (an underline below the
                    // baseline is negative); gpui adds these to `baseline_y` in
                    // y-down space, so flip them.
                    underline_offset: Some(px(-run_metrics.underline_offset)),
                    strikethrough_offset: Some(px(-run_metrics.strikethrough_offset)),
                });
            }

            let parley_text_range = line.text_range();
            let text_range = source_map.source_range(
                parley_text_range.start.min(text.len())..parley_text_range.end.min(text.len()),
            );

            visual_lines.push(VisualLine {
                text_range,
                paint_fragment_range: fragment_start..paint_fragments.len(),
                advance_width: line_advance,
                offset: line_x,
                direction: paragraph_direction,
            });

            inline_lines.push(inline_line);

            width = width.max(line_advance);

            ascent = ascent.max(px(
                (metrics.baseline - metrics.content_block_min_coord).max(0.)
            ));

            descent = descent.max(px(
                (metrics.content_block_max_coord - metrics.baseline).max(0.)
            ));
        }

        if visual_lines.is_empty() {
            anyhow::bail!("Parley produced no line");
        }

        let mut size = size(px(layout.width()), px(layout.height()));
        if empty_alignment.is_some() {
            size.width = Pixels::ZERO;
        }

        let anchors = anchors
            .iter()
            .filter_map(|anchor| {
                let boxes_at_boundary = source_boxes
                    .iter()
                    .take(anchor.boxes_before)
                    .rev()
                    .take_while(|inline_box| inline_box.index == anchor.index)
                    .count();

                // The source map stops before the first object replacement character at this boundary.
                let idx = source_map.backend_index(anchor.index)
                    + boxes_at_boundary * '\u{fffc}'.len_utf8();

                let (line, x) = layout.primary_caret(idx)?;

                Some(PositionedInlineAnchor {
                    id: anchor.id,
                    origin: point(
                        empty_alignment.unwrap_or(px(x)),
                        px(line.metrics().block_min_coord),
                    ),
                    direction: paragraph_direction,
                })
            })
            .collect();

        let platform_layout: Arc<dyn PlatformTextLayout> = Arc::new(SourceMappedLayout::new(
            source_text_len,
            source_map,
            ParleyLayout::new(
                layout,
                paragraph_text,
                inline_lines.clone(),
                inline.is_some(),
            ),
        ));
        let line_layout = LineLayout {
            font_size,
            width,
            ascent,
            descent,
            visual_lines: visual_lines.into_iter().collect(),
            paint_fragments,
            len: source_text_len,
            platform_layout,
        };

        let mut result = ParleyLayoutResult {
            layout: line_layout,
            inline_lines,
            inline_boxes: positioned_inline_boxes,
            anchors,
            size,
            content_widths,
        };

        // Keep prepared run indices in the cache, independent of authored empty runs.
        self.paragraph_result_cache
            .lock()
            .insert(result_cache_key, result.clone());

        result.apply_source_runs(source_runs, &prepared.run_sources);

        Ok(result)
    }
}

fn parley_alignment(text_align: TextAlign) -> Alignment {
    match text_align {
        TextAlign::Start => Alignment::Start,
        TextAlign::End => Alignment::End,
        TextAlign::Left => Alignment::Left,
        TextAlign::Center => Alignment::Center,
        TextAlign::Right => Alignment::Right,
    }
}
