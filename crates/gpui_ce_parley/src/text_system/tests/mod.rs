use super::ParleyTextSystem;
use gpui::{
    Bounds, InlineLayout, LineLayout, Pixels, PlatformTextSystem, PositionedInlineBox,
    TestTextSystem, TextAlign, TextLayoutOptions, TextLayoutRequest, TextRun, font, px,
};
use gpui_fonts::{
    FontFixture, IBM_PLEX, IBM_PLEX_SEMIBOLD, LILEX, NOTO_ARABIC, NOTO_COLOR_EMOJI, NOTO_HEBREW,
    NOTO_SANS, SOURCE_SERIF,
};
use parley::GenericFamily;
use std::{borrow::Cow, sync::Arc};

mod bidi;
mod caches;
mod direction_layout;
mod document;
mod inline_reflow;

fn test_system() -> Arc<ParleyTextSystem> {
    let system = test_system_with_fonts(&[
        IBM_PLEX,
        IBM_PLEX_SEMIBOLD,
        LILEX,
        SOURCE_SERIF,
        NOTO_SANS,
        NOTO_COLOR_EMOJI,
        NOTO_ARABIC,
        NOTO_HEBREW,
    ])
    .with_fallback_families([
        IBM_PLEX.family,
        LILEX.family,
        SOURCE_SERIF.family,
        NOTO_COLOR_EMOJI.family,
        NOTO_ARABIC.family,
        NOTO_HEBREW.family,
    ]);

    Arc::new(system)
}

pub(super) fn test_system_with_fonts(fonts: &[FontFixture]) -> ParleyTextSystem {
    let system = ParleyTextSystem::new(TestTextSystem)
        .with_fallback_families(fonts.first().map(|fixture| fixture.family));

    system
        .add_fonts(
            fonts
                .iter()
                .map(|fixture| Cow::Borrowed(fixture.data))
                .collect(),
        )
        .unwrap();

    system
}

pub(super) fn set_generic_family(system: &ParleyTextSystem, generic: GenericFamily, family: &str) {
    let mut state = system.parley.lock();
    let collection = &mut state.font_context.collection;
    let family = collection.family_id(family).unwrap();
    collection.set_generic_families(generic, std::iter::once(family));
}

fn text_run(text: &str, family: &str) -> TextRun {
    TextRun {
        len: text.len(),
        font: font(family),
        ..Default::default()
    }
}

fn layout_with_options(
    system: &ParleyTextSystem,
    text: &str,
    font_size: Pixels,
    runs: &[TextRun],
    options: TextLayoutOptions,
) -> LineLayout {
    system.layout_text(TextLayoutRequest {
        text,
        font_size,
        runs,
        options,
    })
}

pub(super) fn layout_line(
    system: &ParleyTextSystem,
    text: &str,
    font_size: Pixels,
    runs: &[TextRun],
) -> LineLayout {
    layout_with_options(
        system,
        text,
        font_size,
        runs,
        TextLayoutOptions {
            text_align: TextAlign::Left,
            ..Default::default()
        },
    )
}

fn layout_wrapped(
    system: &ParleyTextSystem,
    text: &str,
    font_size: Pixels,
    runs: &[TextRun],
    wrap_width: Pixels,
    line_clamp: Option<usize>,
) -> LineLayout {
    layout_with_options(
        system,
        text,
        font_size,
        runs,
        TextLayoutOptions {
            wrap_width: Some(wrap_width),
            line_clamp,
            text_align: TextAlign::Left,
            ..Default::default()
        },
    )
}

fn shaped_text_layout(layout: LineLayout, width: Pixels) -> gpui::ShapedTextLayout {
    gpui::ShapedTextLayout {
        layout: Arc::new(layout),
        wrap_width: Some(width),
    }
}

fn positioned_box_bounds(
    layout: &InlineLayout,
    inline_box: &PositionedInlineBox,
) -> Bounds<Pixels> {
    assert!(
        inline_box.line_index < layout.lines.len(),
        "inline box {} refers to missing line {}",
        inline_box.id,
        inline_box.line_index
    );
    inline_box.bounds
}

fn assert_inline_geometry_is_contained(layout: &InlineLayout, width: Pixels) {
    let epsilon = px(0.01);
    for (line_index, line) in layout.lines.iter().enumerate() {
        assert!(
            line.origin.x + line.size.width <= width + epsilon,
            "line {line_index} extends past {width:?}: {line:?}"
        );
        assert!(
            line.origin.y + line.size.height <= layout.size.height + epsilon,
            "line {line_index} extends past the layout height"
        );
    }

    for inline_box in &layout.boxes {
        let bounds = positioned_box_bounds(layout, inline_box);
        let line = layout.lines[inline_box.line_index];
        assert!(
            bounds.right() <= width + epsilon,
            "inline box {} extends past the available width",
            inline_box.id
        );
        assert!(
            bounds.origin.y + epsilon >= line.origin.y
                && bounds.bottom() <= line.origin.y + line.size.height + epsilon,
            "inline box {} is outside its assigned line",
            inline_box.id
        );
    }
}

mod font_system {
    #[cfg(feature = "system-fonts")]
    use super::layout_line;
    use super::{test_system_with_fonts, text_run};
    use gpui::{
        FontStyle as GpuiFontStyle, FontWeight as GpuiFontWeight, PlatformTextSystem, TextSystem,
        WindowTextSystem, font, px,
    };
    use gpui_fonts::{IBM_PLEX, IBM_PLEX_SEMIBOLD, NOTO_SANS, SOURCE_SERIF};
    use std::{borrow::Cow, sync::Arc};

    #[cfg(feature = "system-fonts")]
    #[test]
    fn loading_system_fonts_preserves_registered_faces_and_invalidates_layouts() {
        let mut system = test_system_with_fonts(&[IBM_PLEX]);
        let font_id = system.font_id(&font(IBM_PLEX.family)).unwrap();
        let text = "registered before system fonts";
        let runs = [text_run(text, IBM_PLEX.family)];

        for _attempt in 0..2 {
            let before = layout_line(&system, text, px(18.), &runs);
            let generation = system.font_generation();
            assert!(!system.paragraph_cache.lock().entries.is_empty());
            assert!(!system.paragraph_result_cache.lock().entries.is_empty());

            system = system.with_system_fonts();

            assert_eq!(system.font_generation(), generation + 1);
            assert!(system.paragraph_cache.lock().entries.is_empty());
            assert!(system.paragraph_result_cache.lock().entries.is_empty());
            assert_eq!(system.font_id(&font(IBM_PLEX.family)).unwrap(), font_id);
            assert!(
                system
                    .all_font_names()
                    .iter()
                    .any(|name| name == IBM_PLEX.family)
            );

            let after = layout_line(&system, text, px(18.), &runs);
            assert_eq!(after.paint_fragments[0].font_id, font_id);
            assert_eq!(before.width, after.width);
            assert_eq!(before.ascent, after.ascent);
            assert_eq!(before.descent, after.descent);

            let fonts = system.font_instances.read();
            assert_eq!(fonts.get(font_id).unwrap().data.as_ref(), IBM_PLEX.data);
        }
    }

    #[test]
    fn font_registration_invalidates_layouts_and_distinguishes_requested_instances() {
        let backend = Arc::new(test_system_with_fonts(&[IBM_PLEX]));
        let text_system = Arc::new(TextSystem::new(backend.clone()));
        let window_text_system = WindowTextSystem::new(text_system);
        let text = "registered later";
        let run = text_run(text, SOURCE_SERIF.family);
        let before = window_text_system
            .shape_text(text, px(18.0), std::slice::from_ref(&run), None, None)
            .unwrap();
        let fallback_id = before.paint_fragments[0].font_id;

        backend
            .add_fonts(vec![
                Cow::Borrowed(SOURCE_SERIF.data),
                Cow::Borrowed(NOTO_SANS.data),
            ])
            .unwrap();
        let after = window_text_system
            .shape_text(text, px(18.0), &[run], None, None)
            .unwrap();
        assert_ne!(fallback_id, after.paint_fragments[0].font_id);
        let source_serif_regular = backend.font_id(&font("Source Serif 4")).unwrap();
        assert_eq!(after.paint_fragments[0].font_id, source_serif_regular);

        backend
            .add_fonts(vec![Cow::Borrowed(IBM_PLEX_SEMIBOLD.data)])
            .unwrap();
        let regular = backend.font_id(&font(IBM_PLEX.family)).unwrap();
        let bold = backend.font_id(&font(IBM_PLEX.family).bold()).unwrap();
        assert_ne!(regular, bold);

        let mut variable = font(SOURCE_SERIF.family);
        variable.weight = GpuiFontWeight(725.0);
        variable.style = GpuiFontStyle::Oblique;
        let variable_id = backend.font_id(&variable).unwrap();
        let source_serif_regular = backend.font_id(&font(SOURCE_SERIF.family)).unwrap();
        assert_ne!(source_serif_regular, variable_id);

        let mut run = text_run("H", NOTO_SANS.family);
        run.font.weight = GpuiFontWeight(725.0);
        let normal_id = backend.font_id(&run.font).unwrap();
        let normal = window_text_system.layout_line("H", px(32.0), &[run.clone()]);
        run.font.width = gpui::FontWidth(82.5);
        let condensed_id = backend.font_id(&run.font).unwrap();
        let condensed = window_text_system.layout_line("H", px(32.0), &[run.clone()]);

        assert_eq!(condensed.paint_fragments[0].font_id, condensed_id);
        assert_ne!(normal_id, condensed_id);
        assert!(condensed.width < normal.width);

        let glyph_id = condensed.paint_fragments[0].glyphs[0].id;
        let advance = backend.advance(condensed_id, glyph_id).unwrap().width;
        let units_per_em = backend.font_metrics(condensed_id).units_per_em as f32;
        assert!((condensed.width - px(advance / units_per_em * 32.0)).abs() < px(0.01));

        run.font.width = gpui::FontWidth::EXPANDED;
        assert_eq!(backend.font_id(&run.font).unwrap(), normal_id);

        let mut static_font = font(IBM_PLEX.family);
        static_font.width = gpui::FontWidth::CONDENSED;
        assert_eq!(backend.font_id(&static_font).unwrap(), regular);
    }
}

mod inline_layout {
    use super::{
        assert_inline_geometry_is_contained, layout_line, positioned_box_bounds, test_system, text_run,
    };
    use gpui::{
        InlineBoxRequest, InlineLayoutRequest, InlineTextMetrics, InlineTextStyle, Pixels,
        PlatformTextSystem, TextAlign, TextLayoutOptions, TextRun, VerticalAlign, font, hsla, px, size,
    };
    use gpui_fonts::{IBM_PLEX, LILEX, SOURCE_SERIF};

    #[test]
    fn decoration_offsets_are_y_down_from_the_baseline() {
        let system = test_system();
        for family in [IBM_PLEX.family, SOURCE_SERIF.family, LILEX.family] {
            let text = "Learn how";
            let layout = layout_line(&system, text, px(16.0), &[text_run(text, family)]);
            let fragment = &layout.paint_fragments[0];
            let underline = fragment.underline_offset.unwrap();
            let strikethrough = fragment.strikethrough_offset.unwrap();

            // gpui paints at `baseline_y + offset` with y growing downward: the
            // underline sits below the baseline, within the descent, and the
            // strikethrough sits above it, within the ascent.
            assert!(underline > px(0.0), "{family}: underline={underline:?}");
            assert!(
                underline <= layout.descent,
                "{family}: underline={underline:?}, descent={:?}",
                layout.descent
            );
            assert!(
                strikethrough < px(0.0),
                "{family}: strikethrough={strikethrough:?}"
            );
            assert!(
                -strikethrough < layout.ascent,
                "{family}: strikethrough={strikethrough:?}, ascent={:?}",
                layout.ascent
            );
        }
    }

    #[test]
    fn inline_ranges_forward_font_metrics_and_keep_native_geometry() {
        let system = test_system();

        let text = "small\nBIG words\nend";
        let runs = [TextRun {
            len: text.len(),
            font: font("IBM Plex Sans"),
            ..Default::default()
        }];

        let text_styles = [InlineTextStyle {
            range: 6..15,
            font_size: px(30.),
            line_height: px(46.),
        }];

        let layout = system.layout_inline(InlineLayoutRequest {
            text,
            runs: &runs,
            text_styles: &text_styles,
            boxes: &[],
            font_size: px(14.),
            line_height: px(20.),
            text_metrics: InlineTextMetrics {
                ascent: px(11.),
                descent: px(3.),
                x_height: px(7.),
            },

            options: TextLayoutOptions {
                wrap_width: Some(px(300.)),
                text_align: TextAlign::Left,
                ..Default::default()
            },
            bidi_scopes: &[],
        });

        assert_eq!(layout.lines.len(), 3);
        assert!(
            layout.lines[1].size.height >= px(45.99),
            "{:?}",
            layout.lines
        );
        assert!(
            layout
                .layout
                .paint_fragments
                .iter()
                .any(|fragment| fragment.font_size == px(30.))
        );
        assert!(
            layout
                .layout
                .paint_fragments
                .iter()
                .any(|fragment| fragment.font_size == px(14.))
        );

        let native = layout
            .layout
            .platform_layout
            .inline_geometry(16..19)
            .unwrap();
        assert_eq!(native.len(), 1);
        assert_eq!(native[0].visual_line_index, 2);
        assert!(native[0].bounds.origin.y >= px(65.99), "{native:?}");

        let selection = layout
            .layout
            .platform_layout
            .selection_bounds(16..19, px(20.));
        assert_eq!(
            selection[0].origin.y,
            px(40.),
            "ordinary selection retains its existing row policy"
        );

        assert!(
            layout
                .layout
                .platform_layout
                .inline_geometry(5..6)
                .unwrap()
                .is_empty(),
            "newlines add no span hit region"
        );
        assert!(
            layout
                .layout
                .platform_layout
                .inline_geometry(6..6)
                .is_none()
        );

        let batched = layout
            .layout
            .platform_layout
            .inline_geometry_for_ranges(&[6..6, 5..6, 16..19]);
        assert_eq!(batched.len(), 3);
        assert!(batched[0].is_empty());
        assert!(batched[1].is_empty());
        assert_eq!(batched[2], native);
    }

    #[test]
    fn inline_layout_flows_boxes_with_styled_wrapped_text() {
        let system = test_system();
        let text = "alpha beta gamma delta";
        let split = "alpha beta ".len();

        let first_color = hsla(0.0, 0.8, 0.4, 1.0);
        let second_color = hsla(0.6, 0.8, 0.4, 1.0);

        let runs = [
            TextRun {
                len: split,
                color: first_color,
                font: font("IBM Plex Sans"),
                ..Default::default()
            },
            TextRun {
                len: text.len() - split,
                color: second_color,
                font: font("Source Serif 4"),
                ..Default::default()
            },
        ];

        let boxes = [
            InlineBoxRequest {
                id: 7,
                index: "alpha ".len(),
                size: size(px(28.0), px(32.0)),
                vertical_align: VerticalAlign::Baseline,
            },
            InlineBoxRequest {
                id: 9,
                index: split,
                size: size(px(18.0), px(14.0)),
                vertical_align: VerticalAlign::Middle,
            },
            InlineBoxRequest {
                id: 11,
                index: "alpha beta gamma ".len(),
                size: size(px(20.0), px(18.0)),
                vertical_align: VerticalAlign::Top,
            },
            InlineBoxRequest {
                id: 13,
                index: "alpha beta gamma ".len(),
                size: size(px(16.0), px(28.0)),
                vertical_align: VerticalAlign::Bottom,
            },
        ];

        let text_metrics = InlineTextMetrics {
            ascent: px(14.0),
            descent: px(4.0),
            x_height: px(8.0),
        };

        let request = InlineLayoutRequest {
            text_styles: &[],
            text,
            runs: &runs,
            boxes: &boxes,
            font_size: px(18.0),
            line_height: px(24.0),
            text_metrics,
            options: TextLayoutOptions {
                wrap_width: Some(px(160.0)),
                text_align: TextAlign::Center,
                ..Default::default()
            },
            bidi_scopes: &[],
        };

        let layout = system.layout_inline(request);

        assert!(layout.lines.len() >= 2);
        assert_eq!(layout.lines.len(), layout.layout.visual_lines.len());
        assert_eq!(
            layout
                .boxes
                .iter()
                .map(|inline_box| inline_box.id)
                .collect::<Vec<_>>(),
            vec![7, 9, 11, 13]
        );
        assert!(layout.size.width <= px(160.0));
        assert!(layout.lines.iter().any(|line| line.origin.x > Pixels::ZERO));
        assert!(
            layout
                .layout
                .paint_fragments
                .iter()
                .any(|fragment| fragment.style.color == first_color)
        );
        assert!(
            layout
                .layout
                .paint_fragments
                .iter()
                .any(|fragment| fragment.style.color == second_color)
        );

        let box_and_line = |box_id| {
            let inline_box = layout
                .boxes
                .iter()
                .find(|inline_box| inline_box.id == box_id)
                .unwrap();
            let line = &layout.lines[inline_box.line_index];
            let bounds = positioned_box_bounds(&layout, inline_box);
            (bounds, line)
        };

        let (baseline_box, baseline_line) = box_and_line(7);
        assert!(
            (baseline_box.bottom() - (baseline_line.origin.y + baseline_line.baseline)).abs()
                < px(0.01)
        );
        let (middle_box, middle_line) = box_and_line(9);
        assert!(
            (middle_box.center().y
                - (middle_line.origin.y + middle_line.baseline - text_metrics.x_height / 2.))
                .abs()
                < px(0.01)
        );
        let (top_box, top_line) = box_and_line(11);
        assert!((top_box.origin.y - top_line.origin.y).abs() < px(0.01));
        let (bottom_box, bottom_line) = box_and_line(13);
        assert!(
            (bottom_box.bottom() - (bottom_line.origin.y + bottom_line.size.height)).abs() < px(0.01)
        );

        for lines in layout.lines.windows(2) {
            assert!(lines[0].origin.y + lines[0].size.height <= lines[1].origin.y);
        }

        assert_inline_geometry_is_contained(&layout, px(160.0));
    }

    #[test]
    fn inline_layout_supports_documents_containing_only_boxes() {
        let system = test_system();
        let boxes = [
            InlineBoxRequest {
                id: 1,
                index: 0,
                size: size(px(30.0), px(12.0)),
                vertical_align: VerticalAlign::Baseline,
            },
            InlineBoxRequest {
                id: 2,
                index: 0,
                size: size(px(20.0), px(36.0)),
                vertical_align: VerticalAlign::Middle,
            },
        ];

        let layout = system.layout_inline(InlineLayoutRequest {
            text_styles: &[],
            text: "",
            runs: &[],
            boxes: &boxes,
            font_size: px(18.0),
            line_height: px(24.0),
            text_metrics: InlineTextMetrics {
                ascent: px(14.0),
                descent: px(4.0),
                x_height: px(8.0),
            },
            options: TextLayoutOptions {
                wrap_width: Some(px(24.0)),
                text_align: TextAlign::Left,
                ..Default::default()
            },
            bidi_scopes: &[],
        });

        assert_eq!(layout.boxes.len(), 2);
        assert_eq!(layout.lines.len(), 2);
        assert_eq!(layout.layout.paint_fragments.len(), 0);
        assert_eq!(
            layout
                .boxes
                .iter()
                .map(|inline_box| inline_box.line_index)
                .collect::<Vec<_>>(),
            vec![0, 1]
        );
        assert_eq!(layout.size.width, px(30.0));
        assert!(layout.size.height >= px(48.0));
        assert_inline_geometry_is_contained(&layout, layout.size.width);
    }
}

mod raster {
    use super::{layout_line, test_system, test_system_with_fonts, text_run};
    use crate::text_system::ParleyTextSystem;
    use anyhow::Result;
    use gpui::{
        FontId, FontSynthesis, FontVariation, GlyphId, GlyphRasterizer, GlyphRenderMode,
        InlineLayoutRequest, InlineTextMetrics, InlineTextStyle, PlatformTextSystem,
        PreparedRasterStyle, RasterFace, RasterStyleRequest, RasterizedGlyph, RasterizedGlyphFormat,
        RenderGlyphParams, Size, TextAlign, TextLayoutOptions, TextRenderingMode, TextRun, font, point,
        px,
    };
    use gpui_fonts::{NOTO_COLOR_EMOJI, SOURCE_SERIF};
    use parking_lot::Mutex;
    use skrifa::instance::NormalizedCoord;
    use std::{
        borrow::Cow,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };

    #[test]
    fn raster_policy_queries_are_cached_away_from_mutable_rasterization() {
        struct PolicyRasterizer {
            prepare_calls: Arc<AtomicUsize>,
            recommended_calls: Arc<AtomicUsize>,
        }

        impl GlyphRasterizer for PolicyRasterizer {
            fn prepare_style(&self, request: RasterStyleRequest) -> PreparedRasterStyle {
                self.prepare_calls.fetch_add(1, Ordering::SeqCst);
                PreparedRasterStyle::independent(request.requested_mode)
            }

            fn rasterize(
                &mut self,
                _face: RasterFace<'_>,
                _params: &RenderGlyphParams,
            ) -> Result<RasterizedGlyph> {
                Ok(RasterizedGlyph::empty(RasterizedGlyphFormat::AlphaMask))
            }

            fn recommended_mode(&self) -> TextRenderingMode {
                self.recommended_calls.fetch_add(1, Ordering::SeqCst);
                TextRenderingMode::Grayscale
            }
        }

        let prepare_calls = Arc::new(AtomicUsize::new(0));
        let recommended_calls = Arc::new(AtomicUsize::new(0));

        let system = ParleyTextSystem::new(PolicyRasterizer {
            prepare_calls: prepare_calls.clone(),
            recommended_calls: recommended_calls.clone(),
        })
        .with_fallback_families(["IBM Plex Sans"]);

        let request = RasterStyleRequest {
            font_id: FontId(1),
            glyph_id: GlyphId(1),
            scene_color: gpui::rgba(0x334455ff),
            requested_mode: GlyphRenderMode::Grayscale,
            foreground_dependency: gpui::ForegroundDependency::Full,
        };

        assert_eq!(
            system.prepare_raster_style(request),
            system.prepare_raster_style(RasterStyleRequest {
                font_id: FontId(2),
                glyph_id: GlyphId(2),
                ..request
            })
        );
        assert_eq!(prepare_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            system.recommended_rendering_mode(FontId(1), px(16.0)),
            TextRenderingMode::Grayscale
        );
        assert_eq!(
            system.recommended_rendering_mode(FontId(2), px(24.0)),
            TextRenderingMode::Grayscale
        );
        assert_eq!(recommended_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn bundled_color_artwork_is_classified_per_glyph() {
        let system = test_system();

        for (text, expected_flags) in [("👩🏽‍💻", &[true][..]), ("1 1", &[true, false, true][..])]
        {
            let layout = layout_line(
                &system,
                text,
                px(24.0),
                &[text_run(text, NOTO_COLOR_EMOJI.family)],
            );

            let color_flags = layout
                .paint_fragments
                .iter()
                .flat_map(|fragment| fragment.glyphs.iter().map(|glyph| glyph.is_emoji))
                .collect::<Vec<_>>();

            assert_eq!(color_flags, expected_flags, "{text:?}");
        }
    }

    #[test]
    fn automatic_optical_sizing_tracks_logical_default_and_inline_sizes() {
        let system = test_system_with_fonts(&[SOURCE_SERIF]).with_automatic_optical_sizing();

        let optical_value = |font_id| {
            system
                .font_instances
                .read()
                .get(font_id)
                .unwrap()
                .variations
                .iter()
                .find(|variation| variation.tag == skrifa::Tag::new(b"opsz"))
                .unwrap()
                .value
        };

        for font_size in [px(12.0), px(48.0)] {
            let layout = layout_line(&system, "A", font_size, &[text_run("A", "Source Serif 4")]);
            let fragment = &layout.paint_fragments[0];
            assert_eq!(optical_value(fragment.font_id), f32::from(font_size));

            for scale_factor in [1.0, 2.0] {
                let params = RenderGlyphParams {
                    font_id: fragment.font_id,
                    glyph_id: fragment.glyphs[0].id,
                    font_size,
                    subpixel_variant: point(0, 0),
                    scale_factor,
                    raster_style: PreparedRasterStyle::independent(GlyphRenderMode::Grayscale),
                };
                system.rasterize_glyph(&params).unwrap();
                assert_eq!(optical_value(fragment.font_id), f32::from(font_size));
            }
        }

        let text = "small large";
        let runs = [text_run(text, "Source Serif 4")];
        let text_styles = [InlineTextStyle {
            range: 6..text.len(),
            font_size: px(48.0),
            line_height: px(52.0),
        }];
        let inline = system.layout_inline(InlineLayoutRequest {
            text,
            runs: &runs,
            text_styles: &text_styles,
            boxes: &[],
            font_size: px(12.0),
            line_height: px(16.0),
            text_metrics: InlineTextMetrics::default(),
            options: TextLayoutOptions {
                text_align: TextAlign::Left,
                ..Default::default()
            },
            bidi_scopes: &[],
        });
        let small = inline
            .layout
            .paint_fragments
            .iter()
            .find(|fragment| fragment.font_size == px(12.0))
            .unwrap();
        let large = inline
            .layout
            .paint_fragments
            .iter()
            .find(|fragment| fragment.font_size == px(48.0))
            .unwrap();
        assert_ne!(small.font_id, large.font_id);
        assert_eq!(optical_value(small.font_id), 12.0);
        assert_eq!(optical_value(large.font_id), 48.0);
    }

    #[test]
    fn native_backend_receives_the_face_instance_selected_during_shaping() {
        let seen = Arc::new(Mutex::new(None));
        let system = ParleyTextSystem::new(RecordingRasterizer { seen: seen.clone() })
            .with_fallback_families([SOURCE_SERIF.family])
            .with_automatic_optical_sizing();

        system
            .add_fonts(vec![Cow::Borrowed(SOURCE_SERIF.data)])
            .unwrap();

        let text = "A";
        let layout = layout_line(
            &system,
            text,
            px(22.0),
            &[TextRun {
                len: text.len(),
                font: font(SOURCE_SERIF.family).bold().italic(),
                ..Default::default()
            }],
        );
        let fragment = &layout.paint_fragments[0];
        let font_id = fragment.font_id;
        let params = RenderGlyphParams {
            font_id,
            glyph_id: fragment.glyphs[0].id,
            font_size: px(22.0),
            subpixel_variant: point(2, 0),
            scale_factor: 1.5,
            raster_style: PreparedRasterStyle::independent(GlyphRenderMode::Grayscale),
        };

        let raster = system.rasterize_glyph(&params).unwrap();
        assert_eq!(raster.format, RasterizedGlyphFormat::AlphaMask);
        assert_eq!(raster.size, Size::default());
        assert!(raster.pixels.is_empty());

        let seen = seen.lock().clone().expect("rasterizer saw a face");

        let instances = system.font_instances.read();
        let selected = instances.get(font_id).unwrap();

        assert_eq!(seen.source_id, selected.data.id());
        assert_eq!(seen.normalized_coords, selected.normalized_coords);
        assert_eq!(seen.font_id, font_id);
        assert_eq!(seen.face_index, 0);
        assert!(seen.data_matches);
        assert!(!seen.has_color_glyphs);
        assert_eq!(seen.synthesis.embolden, false);
        assert_eq!(seen.synthesis.skew_degrees, Some(14.0));
        let weight = seen
            .variations
            .iter()
            .find(|variation| variation.tag == skrifa::Tag::new(b"wght"))
            .expect("weight design coordinate");
        assert!((weight.value - 700.0).abs() < 0.05, "{weight:?}");
        let optical_size = seen
            .variations
            .iter()
            .find(|variation| variation.tag == skrifa::Tag::new(b"opsz"))
            .expect("optical-size design coordinate");
        assert_eq!(optical_size.value, 22.0);
    }

    #[derive(Clone, Debug)]
    struct SeenRasterFace {
        font_id: FontId,
        source_id: u64,
        normalized_coords: Vec<NormalizedCoord>,
        face_index: u32,
        data_matches: bool,
        variations: Vec<FontVariation>,
        synthesis: FontSynthesis,
        has_color_glyphs: bool,
    }

    struct RecordingRasterizer {
        seen: Arc<Mutex<Option<SeenRasterFace>>>,
    }

    impl GlyphRasterizer for RecordingRasterizer {
        fn prepare_style(&self, request: RasterStyleRequest) -> PreparedRasterStyle {
            PreparedRasterStyle::independent(request.requested_mode)
        }

        fn rasterize(
            &mut self,
            face: RasterFace<'_>,
            _params: &RenderGlyphParams,
        ) -> Result<RasterizedGlyph> {
            *self.seen.lock() = Some(SeenRasterFace {
                font_id: face.font_id,
                source_id: face.source_id,
                normalized_coords: face.normalized_coords.to_vec(),
                face_index: face.face_index,
                data_matches: face.data() == SOURCE_SERIF.data,
                variations: face.variations.to_vec(),
                synthesis: face.synthesis,
                has_color_glyphs: face.has_color_glyphs,
            });

            Ok(RasterizedGlyph::empty(RasterizedGlyphFormat::AlphaMask))
        }
    }
}

mod fonts {
    use crate::text_system::{
        ParleyTextSystem,
        tests::{layout_line, set_generic_family, test_system_with_fonts},
    };
    use crate::text_system::{empty_font_context, family_names, register_font_blobs, resolve_face};
    use anyhow::Result;
    use fontique::Blob;
    use gpui::{
        Font, FontFallbacks, FontWeight as GpuiFontWeight, FontWidth as GpuiFontWidth,
        PlatformTextSystem, TestTextSystem, TextRun, font, px,
    };
    use gpui_fonts::{IBM_PLEX, IBM_PLEX_SEMIBOLD_ITALIC, LILEX, WIDTH_CONDENSED, WIDTH_REGULAR};
    use parley::{FontContext, FontFamilyName, GenericFamily};
    use std::borrow::Cow;

    fn register_bytes(context: &mut FontContext, fonts: &[&[u8]]) -> Result<()> {
        let blobs = fonts
            .iter()
            .map(|bytes| Blob::from(bytes.to_vec()))
            .collect::<Vec<_>>();

        register_font_blobs(context, &blobs)
    }

    #[test]
    fn registered_fonts_are_enumerated_and_resolved() {
        let mut context = empty_font_context();

        register_bytes(
            &mut context,
            &[
                IBM_PLEX.data,
                IBM_PLEX_SEMIBOLD_ITALIC.data,
                LILEX.data,
                WIDTH_REGULAR.data,
                WIDTH_CONDENSED.data,
            ],
        )
        .unwrap();

        assert_eq!(
            family_names(&mut context),
            [WIDTH_REGULAR.family, IBM_PLEX.family, LILEX.family]
        );

        for (fixture, descriptor) in [
            (IBM_PLEX, font(IBM_PLEX.family)),
            (
                IBM_PLEX_SEMIBOLD_ITALIC,
                Font {
                    weight: GpuiFontWeight::SEMIBOLD,
                    ..font(IBM_PLEX.family).italic()
                },
            ),
            (WIDTH_REGULAR, font(WIDTH_REGULAR.family)),
            (
                WIDTH_CONDENSED,
                Font {
                    width: GpuiFontWidth::CONDENSED,
                    ..font(WIDTH_REGULAR.family)
                },
            ),
        ] {
            let families = [FontFamilyName::Named(fixture.family.into())];
            let resolved = resolve_face(&mut context, &families, &descriptor).unwrap();

            assert_eq!(resolved.blob.as_ref(), fixture.data, "{descriptor:?}");
            assert_eq!(resolved.index, 0, "{descriptor:?}");
        }
    }

    #[test]
    fn font_registration_is_atomic() {
        let mut context = empty_font_context();
        register_bytes(&mut context, &[LILEX.data]).unwrap();
        let families_before = family_names(&mut context);

        assert!(register_bytes(&mut context, &[IBM_PLEX.data, b"not a font"]).is_err());
        assert_eq!(family_names(&mut context), families_before);

        let families = [FontFamilyName::Named(IBM_PLEX.family.into())];

        assert!(resolve_face(&mut context, &families, &font(IBM_PLEX.family)).is_none());
    }

    #[test]
    fn font_catalog_starts_empty_and_resolves_independent_fallback_families() {
        let system = ParleyTextSystem::new(TestTextSystem);
        assert_eq!(system.all_font_names(), [".SystemUIFont"]);
        assert!(system.font_id(&font(IBM_PLEX.family)).is_err());
        assert!(system.font_id(&font(".SystemUIFont")).is_err());

        assert_eq!(
            system.face_families(".SystemUIFont").collect::<Vec<_>>(),
            [FontFamilyName::Generic(GenericFamily::SystemUi)]
        );

        system
            .add_fonts(vec![Cow::Borrowed(IBM_PLEX.data)])
            .unwrap();

        let registered = system.font_id(&font(IBM_PLEX.family)).unwrap();
        assert!(system.font_id(&font(".SystemUIFont")).is_err());
        let system = system.with_system_fallback_family(IBM_PLEX.family);
        assert_eq!(system.font_id(&font(".SystemUIFont")).unwrap(), registered);
        assert!(system.font_id(&font("Missing family")).is_err());
        set_generic_family(&system, GenericFamily::SystemUi, IBM_PLEX.family);
        assert_eq!(system.font_id(&font(".SystemUIFont")).unwrap(), registered);

        for families in [
            [IBM_PLEX.family, LILEX.family],
            [LILEX.family, IBM_PLEX.family],
        ] {
            let system = test_system_with_fonts(&[IBM_PLEX, LILEX])
                .with_system_fallback_family(families[1])
                .with_fallback_families(families);

            let primary = system.font_id(&font(families[0])).unwrap();
            let secondary = system.font_id(&font(families[1])).unwrap();
            assert_ne!(primary, secondary);
            let mut authored = font("Missing family");
            authored.fallbacks = Some(FontFallbacks::from_fonts(vec![families[1].to_owned()]));

            for (generic, descriptor, expected) in [
                (None, font(".SystemUIFont"), secondary),
                (None, font("Missing family"), primary),
                (None, font(families[0]), primary),
                (None, authored, secondary),
                (Some(families[0]), font(".SystemUIFont"), primary),
            ] {
                if let Some(family) = generic {
                    set_generic_family(&system, GenericFamily::SystemUi, family);
                }

                assert_eq!(
                    system.font_id(&descriptor).unwrap(),
                    expected,
                    "{descriptor:?}"
                );

                let text = if generic.is_some() {
                    "system UI"
                } else {
                    "abc"
                };

                let run = TextRun {
                    len: text.len(),
                    font: descriptor,
                    ..Default::default()
                };

                let layout = layout_line(&system, text, px(18.), &[run]);
                assert_eq!(layout.paint_fragments[0].font_id, expected, "{families:?}");
            }
        }
    }
}

mod native_layout {
    use crate::text_system::IntoAffinity;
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
