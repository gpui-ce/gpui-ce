use crate::text_system::{
    BoundedCache, ParleyBrush, ParleyLayoutParams, ParleyLayoutResult, ParleyState,
    ParleyTextSystem,
    bidi::{SourceMap, SourceMappedLayout, prepare_bidi_text},
    fonts::{empty_font_context, resolve_face},
    native_layout::ParleyLayout,
    run_ranges,
};

use anyhow::{Context as _, Result};
use fontique::Blob;
use gpui::{
    Bounds, Font, FontVariation, GlyphId, InlineBoxRequest, InlineTextMetrics, InlineTextStyle,
    InlineVisualLine, LineLayout, PaintFragment, PaintStyle, Pixels, PlatformTextLayout,
    PositionedInlineBox, ResolvedDirection, ShapedGlyph, TextAlign, TextLayoutOptions,
    TextLayoutRequest, TextRun, VisualLine, align_inline_boxes, point, px, size,
};

use parley::{
    Alignment, AlignmentOptions, CHROMIUM_LINE_BREAK_OVERRIDE, FontFamily, FontFamilyName,
    FontFeature, FontFeatures, FontStyle, FontVariation as ParleyFontVariation, FontWeight,
    InlineBox, Layout, LineHeight, PositionedLayoutItem, StyleProperty, setting::Tag,
};

use skrifa::instance::NormalizedCoord;

use std::{
    borrow::Cow,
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
    runs: Vec<ParleyShapingRun>,
    inline_boxes: Vec<InlineBoxRequest>,
    text_styles: Vec<InlineTextStyle>,
    line_height: Option<Pixels>,
}

pub(super) type ParagraphCache = BoundedCache<ParagraphCacheKey, Layout<ParleyBrush>, 512>;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct ParagraphResultCacheKey {
    paragraph: ParagraphCacheKey,
    source_map: SourceMap,
    wrap: Option<(Pixels, Option<usize>)>,
    inline_text_metrics: Option<InlineTextMetrics>,
    text_align: TextAlign,
    alignment_width: Option<Pixels>,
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

impl ParleyTextSystem {
    pub(super) fn parley_paragraph_layout(
        &self,
        params: ParleyLayoutParams<'_>,
    ) -> Result<ParleyLayoutResult> {
        let request = params.text;
        let (inline_boxes, text_styles, line_height, inline_text_metrics, bidi_scopes) =
            match params.inline.as_ref() {
                Some(inline) => (
                    inline.boxes,
                    inline.text_styles,
                    Some(inline.line_height),
                    Some(inline.text_metrics),
                    inline.bidi_scopes,
                ),
                None => (&[][..], &[][..], None, None, &[][..]),
            };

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
            unicode_bidi,
        } = options;
        let wrap = (wrap_width.is_some() || line_clamp.is_some())
            .then_some((wrap_width.unwrap_or(Pixels::MAX), line_clamp));
        let source_text_len = text.len();
        let source_runs = runs;
        let prepared = prepare_bidi_text(
            text,
            runs,
            text_styles,
            inline_boxes,
            direction,
            unicode_bidi,
            bidi_scopes,
        )?;
        let text = prepared.text.as_str();
        let runs = prepared.runs.as_slice();
        let text_styles = prepared.text_styles.as_slice();
        let inline_boxes = prepared.inline_boxes.as_slice();
        let run_ranges = run_ranges(runs);
        let line_height = if source_text_len == 0 {
            text_styles
                .last()
                .map(|style| style.line_height)
                .or(line_height)
        } else {
            line_height
        };
        let paragraph_text: Arc<str> = text.into();
        let cache_key = ParagraphCacheKey {
            font_generation: self.font_generation.load(Ordering::Acquire),
            text: paragraph_text.clone(),
            font_size,
            runs: runs.iter().map(ParleyShapingRun::from).collect(),
            inline_boxes: inline_boxes.to_vec(),
            text_styles: text_styles.to_vec(),
            line_height,
        };
        let result_cache_key = ParagraphResultCacheKey {
            paragraph: cache_key.clone(),
            source_map: prepared.map.clone(),
            wrap,
            inline_text_metrics,
            text_align,
            alignment_width,
        };

        if let Some(mut result) = self.paragraph_result_cache.lock().get(&result_cache_key) {
            result.apply_source_runs(source_runs, &prepared.run_sources);

            return Ok(result);
        }

        let mut layout = if let Some(layout) = self.paragraph_cache.lock().get(&cache_key) {
            layout
        } else {
            let family_lists =
                runs.iter()
                    .map(|run| {
                        self.font_families(&run.font)
                            .chain(self.fallback_families.iter().map(|family| {
                                FontFamilyName::Named(Cow::Borrowed(family.as_str()))
                            }))
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>();
            let feature_lists = runs
                .iter()
                .map(|run| {
                    let descriptor = &run.font;
                    descriptor
                        .features
                        .tag_value_list()
                        .iter()
                        .map(|(tag, value)| {
                            let tag = Tag::parse(tag)
                                .with_context(|| format!("invalid OpenType feature tag '{tag}'"))?;
                            let value = (*value).try_into().with_context(|| {
                                format!("OpenType feature '{tag}' value is larger than u16")
                            })?;

                            Ok(FontFeature::new(tag, value))
                        })
                        .collect::<Result<Vec<_>>>()
                })
                .collect::<Result<Vec<_>>>()?;
            let inline_optical_settings = self.automatic_optical_sizing.then(|| {
                text_styles
                    .iter()
                    .map(|style| {
                        [ParleyFontVariation::new(
                            Tag::new(b"opsz"),
                            f32::from(style.font_size),
                        )]
                    })
                    .collect::<Vec<_>>()
            });

            let mut state = self.parley.lock();
            let ParleyState {
                font_context,
                box_font_context,
                layout_context,
            } = &mut *state;
            let use_box_font = source_text_len == 0
                && !inline_boxes.is_empty()
                && !runs.first().is_some_and(|run| {
                    resolve_face(font_context, &family_lists[0], &run.font)
                        .is_some_and(|face| face.charmap().is_some())
                });

            let registered_family = use_box_font
                .then(|| {
                    font_context
                        .collection
                        .family_names()
                        .next()
                        .map(str::to_owned)
                })
                .flatten();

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

            let mut builder = layout_context.ranged_builder(font_context, text, 1.0, false);
            builder.set_line_break_override(Some(CHROMIUM_LINE_BREAK_OVERRIDE));
            builder.push_default(StyleProperty::FontSize(f32::from(font_size)));

            let default_optical_settings = self.automatic_optical_sizing.then(|| {
                [ParleyFontVariation::new(
                    Tag::new(b"opsz"),
                    f32::from(font_size),
                )]
            });
            if let Some(settings) = &default_optical_settings {
                builder.push_default(StyleProperty::FontVariations(settings.as_slice().into()));
            }

            if let Some(line_height) = line_height {
                builder.push_default(StyleProperty::LineHeight(LineHeight::Absolute(f32::from(
                    line_height,
                ))));
            }

            let mut push_style = |property, range| {
                if source_text_len == 0 {
                    builder.push_default(property);
                } else {
                    builder.push(property, range);
                }
            };

            for (run_index, run) in runs.iter().enumerate() {
                let descriptor = &run.font;
                let range = run_ranges[run_index].clone();
                if range.is_empty() && source_text_len != 0 {
                    continue;
                }

                for property in [
                    StyleProperty::FontFamily(FontFamily::from(family_lists[run_index].as_slice())),
                    StyleProperty::FontWeight(FontWeight::new(descriptor.weight.0)),
                    StyleProperty::FontWidth(parley::FontWidth::from_percentage(
                        descriptor.width.0,
                    )),
                    StyleProperty::FontStyle(match descriptor.style {
                        gpui::FontStyle::Normal => FontStyle::Normal,
                        gpui::FontStyle::Italic => FontStyle::Italic,
                        gpui::FontStyle::Oblique => FontStyle::Oblique(None),
                    }),
                    StyleProperty::Brush(ParleyBrush {
                        source_run: run_index,
                    }),
                ] {
                    push_style(property, range.clone());
                }

                if !feature_lists[run_index].is_empty() {
                    push_style(
                        StyleProperty::FontFeatures(FontFeatures::from(
                            feature_lists[run_index].as_slice(),
                        )),
                        range.clone(),
                    );
                }

                if let Some(letter_spacing) = run.letter_spacing {
                    push_style(
                        StyleProperty::LetterSpacing(f32::from(letter_spacing)),
                        range,
                    );
                }
            }

            for (style_idx, style) in text_styles.iter().enumerate() {
                push_style(
                    StyleProperty::FontSize(f32::from(style.font_size)),
                    style.range.clone(),
                );

                if let Some(settings) = &inline_optical_settings {
                    push_style(
                        StyleProperty::FontVariations(settings[style_idx].as_slice().into()),
                        style.range.clone(),
                    );
                }

                push_style(
                    StyleProperty::LineHeight(LineHeight::Absolute(f32::from(style.line_height))),
                    style.range.clone(),
                );
            }

            if let Some(family) = &box_font_family {
                let family = FontFamilyName::Named(Cow::Borrowed(family));
                builder.push_default(StyleProperty::FontFamily(family.into()));
            }

            for inline_box in inline_boxes {
                builder.push_inline_box(InlineBox {
                    id: inline_box.id,
                    index: inline_box.index,
                    width: f32::from(inline_box.size.width),
                    height: f32::from(inline_box.size.height),
                    baseline: None,
                    vertical_align: Default::default(),
                });
            }

            let layout = builder.build(text);
            self.paragraph_cache
                .lock()
                .insert(cache_key, layout.clone());

            layout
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
        let mut inline_line_metrics = Vec::new();
        let mut inline_text_bounds = Vec::new();

        let mut width = px(0.0);
        let mut ascent = px(0.0);
        let mut descent = px(0.0);

        for (line_index, line) in layout.lines().enumerate() {
            let fragment_start = paint_fragments.len();
            let metrics = *line.metrics();
            let line_x =
                empty_alignment.unwrap_or_else(|| px(metrics.inline_min_coord + metrics.offset));
            let line_advance = if empty_alignment.is_some() {
                Pixels::ZERO
            } else {
                px(metrics.advance)
            };

            let mut text_metrics = inline_text_metrics.unwrap_or_default();
            let leading =
                ((line_height.unwrap_or_default() - text_metrics.ascent - text_metrics.descent)
                    / 2.)
                    .max(Pixels::ZERO);

            let mut text_top = -text_metrics.ascent - leading;
            let mut text_bottom = text_metrics.descent + leading;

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

                // Resolve leading from the input ranges. Parley 0.11 can report the
                // following style's line height in a shaped run's cached metrics.
                let range = run.text_range();
                let first_style =
                    text_styles.partition_point(|style| style.range.end <= range.start);
                let run_line_height = text_styles[first_style..]
                    .iter()
                    .take_while(|style| style.range.start < range.end)
                    .map(|style| f32::from(style.line_height))
                    .reduce(f32::max)
                    .unwrap_or_else(|| {
                        line_height.map(f32::from).unwrap_or(
                            run_metrics.ascent + run_metrics.descent + run_metrics.leading,
                        )
                    });

                let half_leading =
                    ((run_line_height - run_metrics.ascent - run_metrics.descent) / 2.).max(0.);

                text_metrics.ascent = text_metrics.ascent.max(px(run_metrics.ascent));
                text_metrics.descent = text_metrics.descent.max(px(run_metrics.descent));
                text_top = text_top.min(px(-run_metrics.ascent - half_leading));
                text_bottom = text_bottom.max(px(run_metrics.descent + half_leading));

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
                                position: point(px(glyph.x) - line_x, px(glyph.y - baseline)),
                                is_emoji: color_glyphs
                                    .available_kinds(id)
                                    .any(|kind| self.color_glyph_formats.contains(&kind)),
                            }
                        })
                        .collect()
                };

                let start = px(glyph_run.offset()) - line_x;
                let source_run = glyph_run.style().brush.source_run;

                paint_fragments.push(PaintFragment {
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
            let text_range = prepared.map.source_range(
                parley_text_range.start.min(text.len())..parley_text_range.end.min(text.len()),
            );

            visual_lines.push(VisualLine {
                text_range,
                paint_fragment_range: fragment_start..paint_fragments.len(),
                advance_width: line_advance,
                offset: line_x,
                direction: paragraph_direction,
            });

            inline_lines.push(InlineVisualLine {
                origin: point(line_x, px(metrics.block_min_coord)),
                size: size(
                    line_advance,
                    px(metrics.block_max_coord - metrics.block_min_coord),
                ),
                baseline: px(metrics.baseline - metrics.block_min_coord),
            });

            inline_line_metrics.push(text_metrics);
            inline_text_bounds.push((text_top, text_bottom));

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

        if let (Some(text_metrics), Some(line_height)) = (inline_text_metrics, line_height) {
            align_inline_boxes(
                &mut inline_lines,
                &mut positioned_inline_boxes,
                &mut size,
                inline_boxes,
                &inline_line_metrics,
                &inline_text_bounds,
                text_metrics,
                line_height,
            );
        }

        let platform_layout: Arc<dyn PlatformTextLayout> = Arc::new(SourceMappedLayout::new(
            source_text_len,
            prepared.map,
            Arc::new(ParleyLayout::new(
                layout,
                paragraph_text,
                inline_lines.clone(),
            )),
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
            size,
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
