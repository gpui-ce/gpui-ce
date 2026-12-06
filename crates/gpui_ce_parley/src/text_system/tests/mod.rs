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

#[test]
fn min_content_width_tracks_the_widest_unbreakable_run() {
    let system = test_system();
    let font_size = px(18.);
    let text = "alpha beta\nalphabetic gamma delta";
    let word = "alphabetic";
    let runs = [text_run(text, IBM_PLEX.family)];

    let unwrapped = layout_line(&system, text, font_size, &runs);

    let widest_word = layout_line(&system, word, font_size, &[text_run(word, IBM_PLEX.family)]);

    let min_width = unwrapped.platform_layout.min_content_width();
    assert!((min_width - widest_word.width).abs() < px(0.01));

    let wrapped = layout_wrapped(&system, text, font_size, &runs, min_width, None);

    assert_eq!(wrapped.platform_layout.min_content_width(), min_width);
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

mod bidi {
    use super::{layout_with_options, set_generic_family, test_system, text_run};
    use crate::text_system::{PreparedBidiText, SourceMap, prepare_bidi_text};
    use gpui::{
        CaretPosition, InlineBidiScope, InlineBoxRequest, InlineLayoutRequest, InlineTextMetrics,
        InlineTextStyle, ParagraphDirection, Pixels, PlatformTextSystem, ResolvedDirection, TextAlign,
        TextLayoutOptions, TextLayoutRequest, UnicodeBidi, VerticalAlign, point, px, size,
    };
    use gpui_fonts::IBM_PLEX;
    use parley::GenericFamily;

    #[test]
    fn empty_directional_text_without_runs_keeps_metrics_without_paint() {
        let system = test_system();

        // Give synthetic bidi markers a default font without relying on installed fonts.
        set_generic_family(&system, GenericFamily::SansSerif, IBM_PLEX.family);

        for (direction, expected_direction) in [
            (ParagraphDirection::Auto, ResolvedDirection::LeftToRight),
            (
                ParagraphDirection::LeftToRight,
                ResolvedDirection::LeftToRight,
            ),
            (
                ParagraphDirection::RightToLeft,
                ResolvedDirection::RightToLeft,
            ),
        ] {
            // Exercise both a fresh layout and the cached result.
            for _ in 0..2 {
                let layout = system.layout_text(TextLayoutRequest {
                    text: "",
                    font_size: px(16.0),
                    runs: &[],
                    options: TextLayoutOptions {
                        direction,
                        ..Default::default()
                    },
                });

                assert_eq!(layout.len, 0);
                assert_eq!(layout.width, Pixels::ZERO);
                assert!(layout.ascent > Pixels::ZERO);
                assert!(layout.descent > Pixels::ZERO);
                assert_eq!(layout.visual_lines.len(), 1);
                assert_eq!(layout.visual_lines[0].text_range, 0..0);
                assert_eq!(layout.visual_lines[0].paint_fragment_range, 0..0);
                assert_eq!(layout.visual_lines[0].direction, expected_direction);
                assert!(layout.paint_fragments.is_empty());
            }
        }
    }

    #[test]
    fn paragraph_direction_preserves_logical_alignment_and_source_endpoint_carets() {
        let system = test_system();
        let line_height = px(24.0);

        for (name, text, direction, align, right_aligned, endpoint_hits) in [
            (
                "RTL Latin",
                "English 123!",
                ParagraphDirection::RightToLeft,
                TextAlign::Start,
                true,
                false,
            ),
            (
                "RTL neutral",
                "123 …",
                ParagraphDirection::RightToLeft,
                TextAlign::Start,
                true,
                false,
            ),
            (
                "RTL empty",
                "",
                ParagraphDirection::RightToLeft,
                TextAlign::Start,
                true,
                false,
            ),
            (
                "opposing RTL",
                "English 123",
                ParagraphDirection::RightToLeft,
                TextAlign::Start,
                true,
                true,
            ),
            (
                "opposing LTR",
                "مرحبا",
                ParagraphDirection::LeftToRight,
                TextAlign::Start,
                false,
                true,
            ),
            (
                "matching LTR",
                "English 123",
                ParagraphDirection::LeftToRight,
                TextAlign::Start,
                false,
                true,
            ),
            (
                "matching RTL",
                "مرحبا",
                ParagraphDirection::RightToLeft,
                TextAlign::Start,
                true,
                true,
            ),
            (
                "RTL start",
                "English",
                ParagraphDirection::RightToLeft,
                TextAlign::Start,
                true,
                false,
            ),
            (
                "RTL end",
                "English",
                ParagraphDirection::RightToLeft,
                TextAlign::End,
                false,
                false,
            ),
            (
                "LTR start",
                "English",
                ParagraphDirection::LeftToRight,
                TextAlign::Start,
                false,
                false,
            ),
        ] {
            let layout = layout_with_options(
                &system,
                text,
                px(16.),
                &[text_run(text, IBM_PLEX.family)],
                TextLayoutOptions {
                    direction,
                    text_align: align,
                    alignment_width: Some(px(240.)),
                    ..Default::default()
                },
            );
            let native = &layout.platform_layout;
            let expected_direction = match direction {
                ParagraphDirection::RightToLeft => ResolvedDirection::RightToLeft,
                _ => ResolvedDirection::LeftToRight,
            };
            assert_eq!(layout.len, text.len(), "{name}");
            assert_eq!(native.len(), text.len(), "{name}");
            assert_eq!(
                layout.visual_lines[0].direction, expected_direction,
                "{name}"
            );

            let start = native
                .caret_bounds(CaretPosition::attached_to_next_cluster(0), line_height)
                .unwrap();
            assert_eq!(
                start.origin.x > px(100.0),
                right_aligned,
                "{name}: {start:?}"
            );

            if text.is_empty() {
                continue;
            }

            let selection = native.selection_bounds(0..text.len(), line_height);
            assert!(!selection.is_empty(), "{name}");

            if right_aligned {
                assert!(selection[0].origin.x > px(100.0), "{name}: {selection:?}");
            } else {
                assert!(selection[0].origin.x < px(1.0), "{name}: {selection:?}");
            }

            if !endpoint_hits {
                continue;
            }

            for expected in [
                CaretPosition::attached_to_next_cluster(0),
                CaretPosition::attached_to_previous_cluster(text.len()),
            ] {
                let bounds = native.caret_bounds(expected, line_height).unwrap();
                let hit = native
                    .caret_from_pixel_point(
                        bounds.origin + point(px(0.0), line_height / 2.0),
                        line_height,
                    )
                    .unwrap_or_else(|caret| caret);
                assert_eq!(hit, expected, "{name}");
            }
        }
    }

    #[test]
    fn source_maps_compose_multibyte_removal_and_inserted_controls() {
        let source = "é  中";
        let intermediate = "é 中";

        let first = SourceMap {
            source_to_backend: vec![0, 1, 2, 3, 3, 4, 5, 6],
            backend_to_source: vec![0, 1, 2, 4, 5, 6, 7],
        };

        let next = prepare_bidi_text(
            intermediate,
            &[text_run(intermediate, IBM_PLEX.family)],
            &[],
            &[],
            ParagraphDirection::LeftToRight,
            UnicodeBidi::Isolate,
            &[],
        );

        let composed = first.then(&next.map);

        assert_eq!(composed.source_to_backend, [6, 7, 8, 9, 9, 10, 11, 12]);

        assert_eq!(
            composed.backend_to_source,
            [0, 0, 0, 0, 0, 0, 0, 1, 2, 4, 5, 6, 7, 7, 7, 7]
        );

        for map in [SourceMap::from_byte_len(0), composed.clone()] {
            let source_identity = SourceMap::from_byte_len(map.source_to_backend.len() - 1);
            let backend_identity = SourceMap::from_byte_len(map.backend_to_source.len() - 1);

            assert_eq!(source_identity.then(&map), map);
            assert_eq!(map.then(&backend_identity), map);
        }

        assert_eq!(composed.backend_index(usize::MAX), 12);
        assert_eq!(composed.source_index(usize::MAX), source.len());

        let runs = ["é", " ", " ", "中"].map(|text| text_run(text, IBM_PLEX.family));

        let mut styles = [InlineTextStyle {
            range: 4..source.len(),
            font_size: px(20.),
            line_height: px(28.),
        }];

        let mut boxes = [InlineBoxRequest {
            id: 42,
            index: 4,
            size: size(px(12.), px(16.)),
            vertical_align: VerticalAlign::Baseline,
        }];

        let prepared = PreparedBidiText::remap(next.text, composed, &runs, &styles, &boxes);

        assert_eq!(prepared.run_sources, [0, 1, 3]);

        assert_eq!(
            prepared.runs.iter().map(|run| run.len).collect::<Vec<_>>(),
            [8, 1, 6]
        );

        styles[0].range = 9..12;
        boxes[0].index = 9;

        assert_eq!(prepared.text_styles, styles);
        assert_eq!(prepared.inline_boxes, boxes);
    }

    #[test]
    fn isolate_override_inserts_css_controls() {
        let scope = |range, direction| InlineBidiScope {
            range,
            direction,
            unicode_bidi: UnicodeBidi::IsolateOverride,
        };

        let inline = (ParagraphDirection::Auto, UnicodeBidi::Normal);

        let root = (
            ParagraphDirection::RightToLeft,
            UnicodeBidi::IsolateOverride,
        );

        for (name, text, (direction, unicode_bidi), scope, expected) in [
            (
                "right-to-left inline override",
                "A abc B",
                inline,
                Some(scope(2..5, ResolvedDirection::RightToLeft)),
                "A \u{2068}\u{202e}abc\u{202c}\u{2069} B",
            ),
            (
                "left-to-right inline override",
                "A אב B",
                inline,
                Some(scope(2..6, ResolvedDirection::LeftToRight)),
                "A \u{2068}\u{202d}אב\u{202c}\u{2069} B",
            ),
            (
                "root override",
                "abc",
                root,
                None,
                "\u{200f}\u{202e}abc\u{202c}",
            ),
            (
                "root wrapping a full-range inline override",
                "abc",
                root,
                Some(scope(0..3, ResolvedDirection::LeftToRight)),
                "\u{200f}\u{202e}\u{2068}\u{202d}abc\u{202c}\u{2069}\u{202c}",
            ),
        ] {
            let prepared = prepare_bidi_text(
                text,
                &[text_run(text, IBM_PLEX.family)],
                &[],
                &[],
                direction,
                unicode_bidi,
                scope.as_slice(),
            );

            assert_eq!(prepared.text, expected, "{name}");
        }
    }

    #[test]
    fn bidi_scope_overrides_reverse_visual_order_and_preserve_source_indices() {
        let system = test_system();

        for (text, range, alignment_width) in [("A אב B", 2..6, Some(px(240.0))), ("abc", 0..3, None)]
        {
            let runs = [text_run(text, IBM_PLEX.family)];

            let scopes = [InlineBidiScope {
                range: range.clone(),
                direction: ResolvedDirection::RightToLeft,
                unicode_bidi: UnicodeBidi::IsolateOverride,
            }];

            let layout = system.layout_inline(InlineLayoutRequest {
                text,
                font_size: px(16.0),
                runs: &runs,
                boxes: &[],
                text_styles: &[],
                line_height: px(24.0),
                text_metrics: InlineTextMetrics::default(),
                options: TextLayoutOptions {
                    alignment_width,
                    direction: ParagraphDirection::LeftToRight,
                    ..Default::default()
                },
                bidi_scopes: &scopes,
            });

            let native = &layout.layout.platform_layout;
            assert_eq!(layout.layout.len, text.len(), "{text:?}");
            assert_eq!(native.len(), text.len(), "{text:?}");

            assert_eq!(
                native.logical_cluster_after(CaretPosition::attached_to_next_cluster(0)),
                Some(0..1),
                "{text:?}"
            );

            for (idx, _character) in text
                .char_indices()
                .chain(std::iter::once((text.len(), '\0')))
            {
                let caret = native.normalized_caret(CaretPosition::attached_to_next_cluster(idx));
                assert!(text.is_char_boundary(caret.index), "{text:?}: {caret:?}");
            }

            assert!(
                !native.selection_bounds(0..text.len(), px(24.0)).is_empty(),
                "{text:?}"
            );

            let positions = text[range.clone()]
                .char_indices()
                .map(|(idx, character)| {
                    let start = range.start + idx;

                    native
                        .inline_geometry(start..start + character.len_utf8())
                        .unwrap()[0]
                        .bounds
                        .origin
                        .x
                })
                .collect::<Vec<_>>();

            assert!(
                positions.windows(2).all(|pair| pair[0] > pair[1]),
                "{text:?}: {positions:?}"
            );
        }
    }

    #[test]
    fn result_cache_keeps_source_maps_for_authored_directional_controls() {
        let system = test_system();
        let explicit = layout_with_options(
            &system,
            "a",
            px(16.),
            &[text_run("a", IBM_PLEX.family)],
            TextLayoutOptions {
                direction: ParagraphDirection::LeftToRight,
                text_align: TextAlign::Left,
                ..Default::default()
            },
        );
        let source = "\u{200e}a";
        let authored_control = system.layout_text(TextLayoutRequest {
            text: source,
            font_size: px(16.0),
            runs: &[text_run(source, "IBM Plex Sans")],
            options: TextLayoutOptions {
                text_align: TextAlign::Left,
                ..Default::default()
            },
        });

        assert_eq!(explicit.platform_layout.len(), 1);
        assert_eq!(authored_control.len, source.len());
        assert_eq!(authored_control.platform_layout.len(), source.len());
    }

    #[test]
    fn plaintext_resolves_each_hard_paragraph_and_neutral_lines_fall_back_to_ltr() {
        let system = test_system();
        let text = "مرحبا\n123 …\nEnglish\n";
        let layout = system.layout_text(TextLayoutRequest {
            text,
            font_size: px(16.0),
            runs: &[text_run(text, "IBM Plex Sans")],
            options: TextLayoutOptions {
                alignment_width: Some(px(240.0)),
                unicode_bidi: UnicodeBidi::Plaintext,
                ..Default::default()
            },
        });

        assert_eq!(
            layout
                .visual_lines
                .iter()
                .map(|line| line.direction)
                .collect::<Vec<_>>(),
            vec![
                ResolvedDirection::RightToLeft,
                ResolvedDirection::LeftToRight,
                ResolvedDirection::LeftToRight,
                ResolvedDirection::LeftToRight,
            ]
        );
        assert!(layout.visual_lines[0].offset > px(100.0));
        assert_eq!(layout.visual_lines[1].offset, Pixels::ZERO);
        assert_eq!(layout.visual_lines[3].text_range, text.len()..text.len());
    }
}

mod caches {
    use super::{layout_line, layout_with_options, layout_wrapped, test_system, text_run};
    use crate::text_system::run_ranges;
    use gpui::{
        FontFallbacks, FontFeatures as GpuiFontFeatures, FontWidth, LineLayout, PaintFragment,
        PaintStyle, ParagraphDirection, StrikethroughStyle, TextAlign, TextLayoutOptions, TextRun,
        UnderlineStyle, UnicodeBidi, font, hsla, px,
    };
    use gpui_fonts::{IBM_PLEX, NOTO_COLOR_EMOJI, NOTO_SANS, SOURCE_SERIF};
    use std::{ops::Range, sync::Arc};

    fn paint_geometry(layout: &LineLayout, runs: &[TextRun]) -> Vec<(Range<usize>, PaintFragment)> {
        let ranges = run_ranges(runs);
        let mut painted = vec![false; runs.len()];

        let geometry = layout
            .paint_fragments
            .iter()
            .map(|fragment| {
                let run_idx = fragment.source_run;

                assert_eq!(
                    fragment.style,
                    PaintStyle::from(&runs[run_idx]),
                    "paint for run {run_idx}"
                );

                painted[run_idx] = true;

                (
                    ranges[run_idx].clone(),
                    PaintFragment {
                        source_run: 0,
                        style: PaintStyle::default(),
                        ..fragment.clone()
                    },
                )
            })
            .collect();

        for (run_idx, run) in runs.iter().enumerate() {
            assert_eq!(painted[run_idx], run.len > 0, "authored run {run_idx}");
        }

        geometry
    }

    #[test]
    fn paint_changes_preserve_geometry_cache_identity_and_authored_run_boundaries() {
        let system = test_system();
        let text = "office café العربية";

        let mut base_runs = ["office ", "café ", "العربية"].map(|text| text_run(text, IBM_PLEX.family));

        base_runs[0].font = font(SOURCE_SERIF.family);
        base_runs[0].font.features = GpuiFontFeatures::disable_ligatures();

        base_runs[0].font.fallbacks = Some(FontFallbacks::from_fonts(vec![
            IBM_PLEX.family.into(),
            NOTO_COLOR_EMOJI.family.into(),
        ]));

        base_runs[0].letter_spacing = Some(px(0.4));
        base_runs[1].font = base_runs[1].font.clone().bold();

        let mut left = text_run("left ", NOTO_SANS.family);
        left.font.width = FontWidth::CONDENSED;
        let right = text_run("right", IBM_PLEX.family);

        for (name, text, original_runs, font_size) in [
            ("styled document", text, base_runs.to_vec(), px(20.)),
            (
                "multibyte bidi controls",
                "café  \tאב 🦀",
                vec![
                    text_run("café  \t", IBM_PLEX.family),
                    text_run("אב 🦀", IBM_PLEX.family),
                ],
                px(18.),
            ),
            (
                "identical paint boundaries",
                "left right",
                vec![left, right],
                px(18.),
            ),
        ] {
            let mut decorated_runs = original_runs.clone();

            for (idx, run) in decorated_runs.iter_mut().enumerate() {
                run.color = hsla(idx as f32 * 0.3 + 0.1, 0.8, 0.4, 1.0);
            }

            decorated_runs[0].background_color = Some(hsla(0.1, 0.5, 0.5, 0.3));

            decorated_runs[0].underline = Some(UnderlineStyle {
                thickness: px(1.5),
                color: None,
                wavy: true,
            });

            decorated_runs[1].strikethrough = Some(StrikethroughStyle {
                thickness: px(1.0),
                color: None,
            });

            let empty = text_run("", SOURCE_SERIF.family);

            let padded_runs = decorated_runs
                .iter()
                .flat_map(|run| [empty.clone(), empty.clone(), run.clone()])
                .chain(std::iter::once(empty.clone()))
                .collect::<Vec<_>>();

            let variants = [padded_runs, original_runs, decorated_runs];
            let shaped_paragraphs = system.paragraph_cache.lock().entries.len();
            let cached_results = system.paragraph_result_cache.lock().entries.len();

            for (width_idx, wrap_width) in [None, Some(px(75.))].into_iter().enumerate() {
                let options = TextLayoutOptions {
                    direction: ParagraphDirection::LeftToRight,
                    unicode_bidi: UnicodeBidi::Isolate,
                    text_align: TextAlign::Left,
                    wrap_width,
                    ..Default::default()
                };

                // Change authored boundaries when the new width reuses shaping.
                let original =
                    layout_with_options(&system, text, font_size, &variants[width_idx], options);

                let expected_geometry = paint_geometry(&original, &variants[width_idx]);

                for runs in variants.iter().cycle().take(6) {
                    let layout = layout_with_options(&system, text, font_size, runs, options);

                    assert_eq!(layout.width, original.width, "{name}");
                    assert_eq!(paint_geometry(&layout, runs), expected_geometry, "{name}");

                    assert!(
                        Arc::ptr_eq(&layout.platform_layout, &original.platform_layout),
                        "{name}"
                    );
                }

                assert_eq!(
                    system.paragraph_cache.lock().entries.len(),
                    shaped_paragraphs + 1
                );

                assert_eq!(
                    system.paragraph_result_cache.lock().entries.len(),
                    cached_results + width_idx + 1
                );
            }
        }
    }

    #[test]
    fn paragraph_caches_preserve_shaping_across_widths_and_edits() {
        let system = test_system();
        let text = "one two three four five";
        let runs = [text_run(text, NOTO_SANS.family)];
        let normal = layout_line(&system, text, px(18.0), &runs);
        let mut condensed_runs = runs.clone();
        condensed_runs[0].font.width = FontWidth::CONDENSED;
        let condensed = layout_line(&system, text, px(18.0), &condensed_runs);
        let wrap_width = (normal.width + condensed.width) / 2.0;

        assert!(condensed.width < normal.width);
        assert_eq!(
            layout_wrapped(&system, text, px(18.0), &runs, wrap_width, None)
                .visual_lines
                .len(),
            2
        );
        assert_eq!(
            layout_wrapped(&system, text, px(18.0), &condensed_runs, wrap_width, None)
                .visual_lines
                .len(),
            1
        );
        assert_eq!(system.paragraph_cache.lock().entries.len(), 2);
        assert_eq!(system.paragraph_result_cache.lock().entries.len(), 4);

        let restored = layout_line(&system, text, px(18.0), &runs);
        assert!(Arc::ptr_eq(
            &normal.platform_layout,
            &restored.platform_layout
        ));

        let first = "stable paragraph\nfirst ending";
        let second = "stable paragraph\nsecond ending";
        layout_wrapped(
            &system,
            first,
            px(18.0),
            &[text_run(first, "IBM Plex Sans")],
            px(120.0),
            None,
        );
        let cache_entries = system.paragraph_cache.lock().entries.len();
        layout_wrapped(
            &system,
            second,
            px(18.0),
            &[text_run(second, "IBM Plex Sans")],
            px(120.0),
            None,
        );

        assert_eq!(
            system.paragraph_cache.lock().entries.len(),
            cache_entries + 1,
            "the unchanged first paragraph should keep its cached shaping"
        );
    }
}

mod direction_layout {
    use super::test_system;
    use gpui::{
        AppContext, Bounds, Context, HeadlessAppContext, IntoElement, Pixels, Render, Window, div,
        prelude::*, px, size,
    };

    struct DirectionFlexView {
        direction: gpui::LayoutDirection,
        cached_child: gpui::Entity<CachedDirectionChild>,
        cached_arabic: gpui::Entity<CachedArabicChild>,
    }

    struct CachedDirectionChild;
    struct CachedArabicChild {
        text: gpui::SharedString,
    }

    impl Render for CachedDirectionChild {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().flex().justify_start().size_full().child(
                div()
                    .w(px(30.0))
                    .h(px(20.0))
                    .debug_selector(|| "cached-first".into()),
            )
        }
    }

    impl Render for CachedArabicChild {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.text.clone())
        }
    }

    impl Render for DirectionFlexView {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let item = |selector: &'static str| {
                div()
                    .w(px(30.0))
                    .h(px(20.0))
                    .debug_selector(move || selector.into())
            };

            div()
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    div()
                        .direction(self.direction)
                        .flex()
                        .flex_row_reverse()
                        .justify_start()
                        .w(px(200.0))
                        .h(px(20.0))
                        .debug_selector(|| "logical-row".into())
                        .child(item("logical-first"))
                        .child(item("logical-second")),
                )
                .child(
                    div()
                        .direction(self.direction)
                        .flex()
                        .flex_row_reverse()
                        .justify_flex_start()
                        .w(px(200.0))
                        .h(px(20.0))
                        .debug_selector(|| "flex-row".into())
                        .child(item("flex-first"))
                        .child(item("flex-second")),
                )
                .child(
                    div()
                        .direction(self.direction)
                        .grid()
                        .grid_cols(2)
                        .w(px(200.0))
                        .h(px(20.0))
                        .debug_selector(|| "grid-row".into())
                        .child(item("grid-first"))
                        .child(item("grid-second")),
                )
                .child(
                    div()
                        .direction(self.direction)
                        .w(px(200.0))
                        .h(px(20.0))
                        .debug_selector(|| "cached-row".into())
                        .child(
                            self.cached_child
                                .clone()
                                .cached(gpui::StyleRefinement::default().size_full()),
                        ),
                )
                .child(
                    div()
                        .direction(self.direction)
                        .w(px(200.0))
                        .h(px(20.0))
                        .debug_selector(|| "deferred-row".into())
                        .child(gpui::deferred(
                            div().flex().justify_start().size_full().child(
                                div()
                                    .w(px(30.0))
                                    .h(px(20.0))
                                    .debug_selector(|| "deferred-first".into()),
                            ),
                        )),
                )
                .child(
                    div()
                        .direction(gpui::LayoutDirection::Auto)
                        .flex()
                        .justify_start()
                        .w(px(200.0))
                        .h(px(20.0))
                        .debug_selector(|| "auto-cached-row".into())
                        .child(
                            div()
                                .w(px(30.0))
                                .h(px(20.0))
                                .debug_selector(|| "auto-cached-item".into())
                                .child(
                                    self.cached_arabic
                                        .clone()
                                        .cached(gpui::StyleRefinement::default().size_full()),
                                ),
                        ),
                )
        }
    }

    fn bounds(
        cx: &mut HeadlessAppContext,
        window: gpui::AnyWindowHandle,
        selector: &str,
    ) -> Bounds<Pixels> {
        cx.debug_bounds(window, selector)
            .unwrap()
            .unwrap_or_else(|| panic!("missing {selector}"))
    }

    #[test]
    fn direction_updates_logical_and_flex_relative_alignment() {
        let mut cx = HeadlessAppContext::new(test_system());
        let window = cx
            .open_window(size(px(320.0), px(160.0)), |_window, cx| {
                let cached_child = cx.new(|_| CachedDirectionChild);
                let cached_arabic = cx.new(|_| CachedArabicChild {
                    text: "مرحبا".into(),
                });
                cx.new(|_| DirectionFlexView {
                    direction: gpui::LayoutDirection::RightToLeft,
                    cached_child,
                    cached_arabic,
                })
            })
            .unwrap();
        cx.run_until_parked();

        let any_window = window.into();
        let logical_row = bounds(&mut cx, any_window, "logical-row");
        let logical_first = bounds(&mut cx, any_window, "logical-first");
        let flex_row = bounds(&mut cx, any_window, "flex-row");
        let flex_first = bounds(&mut cx, any_window, "flex-first");
        let grid_row = bounds(&mut cx, any_window, "grid-row");
        let grid_first = bounds(&mut cx, any_window, "grid-first");
        let cached_row = bounds(&mut cx, any_window, "cached-row");
        let cached_first = bounds(&mut cx, any_window, "cached-first");
        let auto_cached_row = bounds(&mut cx, any_window, "auto-cached-row");
        let auto_cached_item = bounds(&mut cx, any_window, "auto-cached-item");
        let deferred_row = bounds(&mut cx, any_window, "deferred-row");
        let deferred_first = bounds(&mut cx, any_window, "deferred-first");
        assert!(logical_first.origin.x > logical_row.center().x);
        assert!(flex_first.right() < flex_row.center().x);
        assert!(grid_first.origin.x > grid_row.center().x);
        assert!(cached_first.origin.x > cached_row.center().x);
        assert!(auto_cached_item.origin.x > auto_cached_row.center().x);
        assert!(deferred_first.origin.x > deferred_row.center().x);

        window
            .update(&mut cx, |view, _, cx| {
                view.direction = gpui::LayoutDirection::LeftToRight;
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();

        let logical_first = bounds(&mut cx, any_window, "logical-first");
        let flex_first = bounds(&mut cx, any_window, "flex-first");
        let grid_first = bounds(&mut cx, any_window, "grid-first");
        let cached_first = bounds(&mut cx, any_window, "cached-first");
        let auto_cached_item = bounds(&mut cx, any_window, "auto-cached-item");
        let deferred_first = bounds(&mut cx, any_window, "deferred-first");
        assert!(logical_first.right() < logical_row.center().x);
        assert!(flex_first.origin.x > flex_row.center().x);
        assert!(grid_first.right() < grid_row.center().x);
        assert!(cached_first.right() < cached_row.center().x);
        assert!(auto_cached_item.origin.x > auto_cached_row.center().x);
        assert!(deferred_first.right() < deferred_row.center().x);

        window
            .update(&mut cx, |view, _, cx| {
                view.cached_arabic.update(cx, |child, cx| {
                    child.text = "English".into();
                    cx.notify();
                });
            })
            .unwrap();
        cx.run_until_parked();

        let auto_cached_item = bounds(&mut cx, any_window, "auto-cached-item");
        assert!(auto_cached_item.right() < auto_cached_row.center().x);
    }
}

mod document {
    use super::{
        assert_inline_geometry_is_contained, layout_line, layout_with_options, layout_wrapped,
        shaped_text_layout, test_system, text_run,
    };
    use crate::text_system::{ParleyLayoutParams, ParleyTextSystem, paragraphs::paragraph_ranges};
    use gpui::{
        CaretAffinity, CaretPosition, CaretSelection, GlyphId, InlineBoxRequest, InlineLayoutRequest,
        InlineTextMetrics, InlineTextStyle, LineLayout, Pixels, PlatformTextSystem, TextAlign,
        TextBoundary as Boundary, TextDirection as Direction, TextLayoutOptions, TextLayoutRequest,
        TextRun, TextSelectionKind, UnderlineStyle, VerticalAlign, VisualDirection, hsla, point, px,
        size,
    };
    use gpui_fonts::{IBM_PLEX, LILEX};
    use std::borrow::Cow;

    fn assert_document_structure(text: &str, layout: &LineLayout) {
        assert_eq!(layout.len, text.len());
        assert!(!layout.visual_lines.is_empty());
        assert_eq!(layout.visual_lines[0].text_range.start, 0);
        assert_eq!(
            layout.visual_lines.last().unwrap().text_range.end,
            text.len()
        );
        assert_eq!(layout.visual_lines[0].paint_fragment_range.start, 0);
        assert_eq!(
            layout.visual_lines.last().unwrap().paint_fragment_range.end,
            layout.paint_fragments.len()
        );

        for pair in layout.visual_lines.windows(2) {
            assert_eq!(pair[0].text_range.end, pair[1].text_range.start);
            assert_eq!(
                pair[0].paint_fragment_range.end,
                pair[1].paint_fragment_range.start
            );
        }

        for line in &layout.visual_lines {
            assert!(text.is_char_boundary(line.text_range.start));
            assert!(text.is_char_boundary(line.text_range.end));
            assert!(f32::from(line.advance_width).is_finite() && line.advance_width >= Pixels::ZERO);
            for fragment in &layout.paint_fragments[line.paint_fragment_range.clone()] {
                assert!(f32::from(fragment.x_range.start).is_finite());
                assert!(f32::from(fragment.x_range.end).is_finite());
                assert!(fragment.x_range.start <= fragment.x_range.end);
                assert!(fragment.x_range.start >= -layout.font_size * 2.0);
                assert!(fragment.x_range.end <= line.advance_width + layout.font_size * 2.0);
                for glyph in &*fragment.glyphs {
                    assert!(f32::from(glyph.position.x).is_finite());
                    assert!(f32::from(glyph.position.y).is_finite());
                }
            }
        }
    }

    fn assert_document_navigation(text: &str, layout: &LineLayout) {
        let line_height = px(24.0);
        let wrapped = shaped_text_layout(layout.clone(), px(120.0));
        let mut caret = wrapped
            .closest_caret_for_pixel_point(point(px(-100.0), line_height * 0.5), line_height)
            .unwrap_err();
        let mut seen = Vec::new();
        let max_steps = text.chars().count() * 4 + wrapped.line_count() * 4 + 8;
        for _ in 0..max_steps {
            assert!(text.is_char_boundary(caret.index));
            assert!(!seen.contains(&caret), "visual caret traversal cycled");
            seen.push(caret);
            let Some(next) = wrapped.adjacent_visual_caret(caret, VisualDirection::Right) else {
                break;
            };

            caret = next;
        }

        assert!(
            wrapped
                .adjacent_visual_caret(caret, VisualDirection::Right)
                .is_none()
        );
        for _ in 0..max_steps {
            let Some(previous) = wrapped.adjacent_visual_caret(caret, VisualDirection::Left) else {
                break;
            };

            caret = previous;
        }

        assert!(
            wrapped
                .adjacent_visual_caret(caret, VisualDirection::Left)
                .is_none(),
            "visual traversal did not stop at the left edge of {text:?}: {caret:?}"
        );

        for caret in seen {
            let bounds = wrapped
                .visual_position_for_caret(caret, line_height)
                .expect("native caret must have geometry");
            assert!(f32::from(bounds.x).is_finite() && f32::from(bounds.y).is_finite());
        }

        if text.chars().any(|character| !character.is_whitespace()) {
            assert!(
                !wrapped
                    .selection_bounds(0..text.len(), line_height)
                    .is_empty()
            );
        }
    }

    fn paragraph_samples() -> [String; 4] {
        let sample = "שלום עולם\nمرحبا بالعالم\nabc אבג def\nx (مرحبا) y\nEnglish ثم عربي ثم English";

        [
            sample.to_string(),
            format!("Latin first\n{sample}\n\n"),
            "אבג\u{2028}abc אבג def\n123 (45)\n\u{2067}אבג\u{2069} abc\nمرحبا".to_string(),
            "שלום עולם\nabc אבג def\nx (مرحبا) y".to_string(),
        ]
    }

    #[test]
    fn paragraph_paint_and_carets_match_independent_layouts() {
        let system = test_system();
        for text in paragraph_samples() {
            for width in [px(500.), px(90.)] {
                let document = layout_wrapped(
                    &system,
                    &text,
                    px(18.),
                    &[text_run(&text, "IBM Plex Sans")],
                    width,
                    None,
                );

                if width == px(500.) && !text.contains('\u{2028}') {
                    let shaped = shaped_text_layout(document.clone(), width);

                    for (left, right) in [("abc", "def"), ("x", "y")] {
                        let Some((left_idx, right_idx)) = text.find(left).zip(text.find(right)) else {
                            continue;
                        };

                        let left_position = shaped
                            .visual_position_for_byte_index(left_idx, px(24.))
                            .unwrap();
                        let right_position = shaped
                            .visual_position_for_byte_index(right_idx, px(24.))
                            .unwrap();
                        assert_eq!(left_position.y, right_position.y);
                        assert!(
                            left_position.x < right_position.x,
                            "{left} must precede {right}"
                        );
                    }
                }

                let mut first_line = 0;

                for source in paragraph_ranges(&text) {
                    let content = &text[source.content.clone()];
                    let independent = layout_wrapped(
                        &system,
                        content,
                        px(18.),
                        &[text_run(content, "IBM Plex Sans")],
                        width,
                        None,
                    );

                    for (idx, expected) in independent.visual_lines.iter().enumerate() {
                        let actual = &document.visual_lines[first_line + idx];
                        assert_eq!(actual.advance_width, expected.advance_width);
                        assert_eq!(
                            document.paint_fragments[actual.paint_fragment_range.clone()],
                            independent.paint_fragments[expected.paint_fragment_range.clone()],
                            "{content:?} at {width:?}"
                        );
                    }

                    for (idx, _character) in content
                        .char_indices()
                        .chain(std::iter::once((content.len(), '\0')))
                    {
                        for affinity in [CaretAffinity::Downstream, CaretAffinity::Upstream] {
                            let local = CaretPosition {
                                index: idx,
                                affinity,
                            };
                            let global = CaretPosition {
                                index: source.content.start + idx,
                                affinity,
                            };
                            let mut expected = independent
                                .platform_layout
                                .caret_bounds(local, px(24.))
                                .unwrap();
                            expected.origin.y += px(24.) * first_line;

                            assert_eq!(
                                document.platform_layout.caret_bounds(global, px(24.)),
                                Some(expected)
                            );
                        }
                    }

                    first_line += independent.visual_lines.len();
                }

                assert_eq!(first_line, document.visual_lines.len());
                assert!(
                    document
                        .paint_fragments
                        .iter()
                        .flat_map(|fragment| fragment.glyphs.iter())
                        .all(|glyph| glyph.id != GlyphId(0)),
                    "fixtures must cover the sample"
                );
            }
        }

        let arabic = "مرحبا بالعالم";
        let layout = layout_line(
            &system,
            arabic,
            px(24.),
            &[text_run(arabic, "Noto Sans Arabic")],
        );
        let fragment = &layout.paint_fragments[0];
        let nominal = arabic
            .chars()
            .map(|character| system.glyph_for_char(fragment.font_id, character).unwrap())
            .collect::<Vec<_>>();

        assert!(
            fragment
                .glyphs
                .iter()
                .any(|glyph| !nominal.contains(&glyph.id)),
            "Arabic must use contextual forms"
        );
    }

    fn assert_paragraph_break_interaction(system: &ParleyTextSystem) {
        let text = "שלום עולם\r\n\nabc אבג def\u{2029}مرحبا بالعالم\n";
        let layout = layout_wrapped(
            system,
            text,
            px(18.),
            &[text_run(text, "IBM Plex Sans")],
            px(100.),
            None,
        );
        let native = &layout.platform_layout;
        let line_height = px(24.);
        let geometry = |caret| native.caret_bounds(caret, line_height).unwrap();
        let mut caret = native
            .caret_from_pixel_point(point(px(-100.), px(12.)), line_height)
            .unwrap_err();
        let mut steps = 0;

        while let Some(next) = native.adjacent_visual_caret(caret, VisualDirection::Right) {
            let previous = native
                .adjacent_visual_caret(next, VisualDirection::Left)
                .unwrap_or_else(|| panic!("cannot reverse {caret:?} -> {next:?}"));
            assert_eq!(
                geometry(previous),
                geometry(caret),
                "visual movement must reverse {caret:?} -> {next:?} -> {previous:?}"
            );

            let bounds = geometry(next);
            let hit = native
                .caret_from_pixel_point(
                    point(bounds.origin.x, bounds.origin.y + line_height / 2.),
                    line_height,
                )
                .unwrap_or_else(|caret| caret);
            assert_eq!(geometry(hit), bounds);
            assert!(text.is_char_boundary(next.index));
            caret = next;
            steps += 1;
            assert!(steps < text.len() * 4);
        }

        assert!(steps > text.chars().count() / 2);

        for source in paragraph_ranges(text) {
            if source.separator.is_empty() {
                continue;
            }

            let before = CaretPosition::attached_to_next_cluster(source.separator.start);
            let after = CaretPosition::attached_to_next_cluster(source.separator.end);
            assert_eq!(
                native.logical_cluster_after(before),
                Some(source.separator.clone())
            );
            assert_eq!(
                native.logical_cluster_before(after),
                Some(source.separator.clone())
            );
            assert!(
                !native
                    .selection_bounds(source.separator.clone(), line_height)
                    .is_empty()
            );
            assert!(
                native
                    .inline_geometry(source.separator.clone())
                    .unwrap()
                    .is_empty()
            );

            let position = geometry(before).origin + point(px(0.), line_height / 2.);
            let selected =
                native.selection_from_pixel_point(position, line_height, TextSelectionKind::HardLine);
            assert_eq!(selected, source.content.start..source.separator.end);

            for (movement, expected) in [
                (
                    Direction::Start.with_boundary(Boundary::HardLine),
                    source.content.start,
                ),
                (
                    Direction::End.with_boundary(Boundary::HardLine),
                    source.content.end,
                ),
            ] {
                assert_eq!(
                    native.caret_movement(before, movement, None).result.index,
                    expected
                );
            }
        }

        let crlf = text.find('\r').unwrap();
        let inside = CaretPosition::attached_to_next_cluster(crlf + 1);
        assert_eq!(native.normalized_caret(inside).index, crlf);

        let start = CaretPosition::default();
        let down = native.caret_movement(
            start,
            Direction::Down.with_boundary(Boundary::VisualLine),
            None,
        );
        assert_eq!(
            geometry(down.result).origin.y,
            geometry(start).origin.y + line_height
        );
        assert_eq!(down.vertical_navigation_x, Some(geometry(start).origin.x));

        let mut vertical_caret = start;
        let mut vertical_navigation_x = None;

        for line_index in 1..native.line_count() {
            let moved = native.caret_movement(
                vertical_caret,
                Direction::Down.with_boundary(Boundary::VisualLine),
                vertical_navigation_x,
            );
            vertical_caret = moved.result;
            vertical_navigation_x = moved.vertical_navigation_x;

            assert_eq!(geometry(vertical_caret).origin.y, line_height * line_index);
            assert_eq!(vertical_navigation_x, Some(geometry(start).origin.x));
        }

        for line_index in (0..native.line_count() - 1).rev() {
            let moved = native.caret_movement(
                vertical_caret,
                Direction::Up.with_boundary(Boundary::VisualLine),
                vertical_navigation_x,
            );
            vertical_caret = moved.result;
            vertical_navigation_x = moved.vertical_navigation_x;

            assert_eq!(geometry(vertical_caret).origin.y, line_height * line_index);
        }

        let document_start = native.caret_movement(
            CaretPosition::attached_to_previous_cluster(text.len()),
            Direction::Start.with_boundary(Boundary::Document),
            None,
        );
        assert_eq!(
            document_start.result,
            CaretPosition::attached_to_next_cluster(0)
        );

        let document_end = native.caret_movement(
            CaretPosition::attached_to_next_cluster(0),
            Direction::End.with_boundary(Boundary::Document),
            None,
        );
        assert_eq!(
            document_end.result,
            CaretPosition::attached_to_previous_cluster(text.len())
        );

        for direction in [VisualDirection::Left, VisualDirection::Right] {
            let movement = match direction {
                VisualDirection::Left => Direction::Left.with_boundary(Boundary::Word),
                VisualDirection::Right => Direction::Right.with_boundary(Boundary::Word),
            };
            let edge_x = match direction {
                VisualDirection::Left => px(-100.),
                VisualDirection::Right => px(10_000.),
            };
            let empty_row = native
                .caret_from_pixel_point(point(edge_x, line_height * 1.5), line_height)
                .unwrap_or_else(|caret| caret);
            let word = native.caret_movement(empty_row, movement, None).result;
            assert_ne!(geometry(word).origin.y, geometry(empty_row).origin.y);
        }

        let selected = native.selection_bounds(0..text.len(), line_height);
        assert!(
            selected
                .windows(2)
                .all(|pair| pair[0].origin.y <= pair[1].origin.y)
        );

        let mixed = "abc אבג\nאבג abc\n";
        let layout = layout_line(system, mixed, px(18.), &[text_run(mixed, "IBM Plex Sans")]);

        for (line_index, source) in paragraph_ranges(mixed).into_iter().take(2).enumerate() {
            let selection = layout
                .platform_layout
                .selection_bounds(source.separator, line_height);
            let bounds = selection[0];
            assert_eq!(bounds.origin.y, line_height * line_index);

            if line_index == 0 {
                assert!(bounds.origin.x >= layout.visual_lines[line_index].advance_width);
            } else {
                assert!(bounds.right() <= Pixels::ZERO);
            }
        }
    }

    #[test]
    fn paragraph_inline_layout_preserves_styles_empty_rows_and_boundary_boxes() {
        let system = test_system();
        let text = "אבג\r\nalpha مرحبا omega\r\n\r\n";
        let split = text.find("مرحبا").unwrap();
        let runs = [
            TextRun {
                len: split,
                color: hsla(0.2, 0.8, 0.5, 1.),
                underline: Some(UnderlineStyle {
                    thickness: px(1.),
                    ..Default::default()
                }),
                ..text_run(text, "IBM Plex Sans")
            },
            TextRun {
                len: text.len() - split,
                color: hsla(0.7, 0.8, 0.5, 1.),
                ..text_run(text, "IBM Plex Sans")
            },
        ];
        let styles = [InlineTextStyle {
            range: split..text.len(),
            font_size: px(26.),
            line_height: px(48.),
        }];
        let separator = text.find('\r').unwrap();
        let boxes = [0, separator, separator + 1, separator + 2, text.len()]
            .into_iter()
            .enumerate()
            .map(|(idx, index)| InlineBoxRequest {
                id: idx as u64,
                index,
                size: size(px(10.), px(12.)),
                vertical_align: VerticalAlign::Baseline,
            })
            .collect::<Vec<_>>();

        for text_align in [TextAlign::Left, TextAlign::Center, TextAlign::Right] {
            let inline = system.layout_inline(InlineLayoutRequest {
                text,
                runs: &runs,
                text_styles: &styles,
                boxes: &boxes,
                font_size: px(18.),
                line_height: px(28.),
                text_metrics: InlineTextMetrics {
                    ascent: px(16.),
                    descent: px(4.),
                    x_height: px(9.),
                },
                options: TextLayoutOptions {
                    wrap_width: Some(px(260.)),
                    text_align,
                    ..Default::default()
                },
                bidi_scopes: &[],
            });
            let mut ids = inline
                .boxes
                .iter()
                .map(|inline_box| inline_box.id)
                .collect::<Vec<_>>();
            ids.sort_unstable();

            assert_eq!(ids, vec![0, 1, 2, 3, 4]);
            assert_inline_geometry_is_contained(&inline, px(260.));
            assert_eq!(inline.layout.len, text.len());

            for inline_box in &inline.boxes {
                let expected_line = match inline_box.id {
                    0..=2 => 0,
                    3 => 1,
                    4 => inline.lines.len() - 1,
                    _ => unreachable!(),
                };

                assert_eq!(inline_box.line_index, expected_line);
            }

            for line in inline.lines.iter().rev().take(2) {
                assert!(
                    line.size.height >= px(47.99),
                    "empty rows must retain styled line height: {line:?}"
                );
            }

            let empty_line = inline.lines[inline.lines.len() - 2];
            let empty_caret = inline
                .layout
                .platform_layout
                .caret_bounds(
                    CaretPosition::attached_to_next_cluster(text.len() - 2),
                    px(28.),
                )
                .unwrap();
            assert_eq!(empty_line.size.width, Pixels::ZERO);
            assert_eq!(empty_caret.origin.x, empty_line.origin.x);

            assert!(
                inline
                    .layout
                    .paint_fragments
                    .iter()
                    .any(|fragment| fragment.style.color == runs[0].color
                        && fragment.style.underline.is_some())
            );
            assert!(
                inline
                    .layout
                    .paint_fragments
                    .iter()
                    .any(|fragment| fragment.style.color == runs[1].color
                        && fragment.font_size == px(26.))
            );

            let regions = inline
                .layout
                .platform_layout
                .inline_geometry(split..text.len())
                .unwrap();
            assert!(regions.iter().all(|geometry| geometry.bounds.origin.y
                >= inline.lines[geometry.visual_line_index].origin.y));
        }
    }

    #[test]
    fn paragraph_composition_preserves_existing_latin_wrapping_and_clamping() {
        let system = test_system();
        let text = "one two three four\nfive six seven eight\nnine ten\n";
        let runs = [text_run(text, "IBM Plex Sans")];

        for max_lines in [None, Some(0), Some(1), Some(3), Some(8)] {
            let document = layout_wrapped(&system, text, px(18.), &runs, px(80.), max_lines);
            let previous = system
                .parley_paragraph_layout(ParleyLayoutParams {
                    text: TextLayoutRequest {
                        text,
                        font_size: px(18.),
                        runs: &runs,
                        options: TextLayoutOptions {
                            wrap_width: Some(px(80.)),
                            line_clamp: max_lines,
                            ..TextLayoutOptions::default()
                        },
                    },
                    inline: None,
                })
                .unwrap();

            assert_eq!(
                document
                    .visual_lines
                    .iter()
                    .map(|line| line.text_range.clone())
                    .collect::<Vec<_>>(),
                previous
                    .layout
                    .visual_lines
                    .iter()
                    .map(|line| line.text_range.clone())
                    .collect::<Vec<_>>()
            );
        }
    }

    struct DocumentCase {
        name: &'static str,
        text: Cow<'static, str>,
        wrap_width: Option<Pixels>,
        line_clamp: Option<usize>,
        minimum_lines: usize,
        exact_line_count: bool,
    }

    fn document_cases() -> Vec<DocumentCase> {
        let mut cases = [
            ("empty", "", px(120.0), None, 1usize),
            ("hard breaks", "one\ntwo\nthree", px(500.0), None, 3),
            ("trailing break", "one\n", px(500.0), None, 2),
            ("latin wrap", "one two three four five", px(54.0), None, 2),
            (
                "clamped",
                "one two three four five six",
                px(45.0),
                Some(2),
                2,
            ),
            ("mixed bidi", "abc אבג العربية xyz", px(500.0), None, 1),
            ("cjk", "日本語中文テキスト", px(500.0), None, 1),
            ("thai", "ภาษาไทย ก้ กี", px(500.0), None, 1),
            ("ligatures", "office affine ffi", px(500.0), None, 1),
            ("emoji", "👩🏽‍💻 family 👨‍👩‍👧‍👦 🇬🇧", px(500.0), None, 1),
        ]
        .into_iter()
        .map(
            |(name, text, width, line_clamp, minimum_lines)| DocumentCase {
                name,
                text: Cow::Borrowed(text),
                wrap_width: Some(width),
                line_clamp,
                minimum_lines,
                exact_line_count: line_clamp.is_some(),
            },
        )
        .collect::<Vec<_>>();

        cases.push(DocumentCase {
            name: "unwrapped empty",
            text: Cow::Borrowed(""),
            wrap_width: None,
            line_clamp: None,
            minimum_lines: 1,
            exact_line_count: false,
        });

        for text in paragraph_samples() {
            for width in [px(500.), px(90.)] {
                cases.push(DocumentCase {
                    name: "paragraph composition",
                    text: Cow::Owned(text.clone()),
                    wrap_width: Some(width),
                    line_clamp: None,
                    minimum_lines: 1,
                    exact_line_count: false,
                });
            }
        }

        for line_clamp in [None, Some(0), Some(1), Some(3), Some(8)] {
            cases.push(DocumentCase {
                name: "Latin composition clamp",
                text: Cow::Borrowed("one two three four\nfive six seven eight\nnine ten\n"),
                wrap_width: Some(px(80.)),
                line_clamp,
                minimum_lines: 1,
                exact_line_count: false,
            });
        }

        cases
    }

    fn layout_document_case(system: &ParleyTextSystem, case: &DocumentCase) -> LineLayout {
        let runs = (!case.text.is_empty())
            .then(|| text_run(&case.text, IBM_PLEX.family))
            .into_iter()
            .collect::<Vec<_>>();

        layout_with_options(
            system,
            &case.text,
            px(18.),
            &runs,
            TextLayoutOptions {
                wrap_width: case.wrap_width,
                line_clamp: case.line_clamp,
                text_align: TextAlign::Left,
                ..Default::default()
            },
        )
    }

    #[test]
    fn document_structure_preserves_source_ranges_fragments_and_line_counts() {
        let system = test_system();

        for case in document_cases() {
            let layout = layout_document_case(&system, &case);
            assert_document_structure(&case.text, &layout);

            if case.exact_line_count {
                assert_eq!(
                    layout.visual_lines.len(),
                    case.minimum_lines,
                    "{}",
                    case.name
                );
            } else {
                assert!(
                    layout.visual_lines.len() >= case.minimum_lines,
                    "{}: {:?}",
                    case.name,
                    case.text
                );
            }

            if case.text.is_empty() {
                assert_eq!(layout.visual_lines[0].text_range, 0..0);
                assert_eq!(layout.width, Pixels::ZERO);
                assert!(layout.paint_fragments.is_empty());
            }
        }
    }

    #[test]
    fn document_navigation_preserves_source_boundaries_across_scripts_and_clamps() {
        let system = test_system();

        for case in document_cases() {
            let layout = layout_document_case(&system, &case);
            assert_document_navigation(&case.text, &layout);
        }

        assert_paragraph_break_interaction(&system);
        assert_native_cluster_interaction(&system);
    }

    #[test]
    fn wrapping_does_not_move_breaks_forward_as_width_shrinks() {
        let system = test_system();
        let cases = [
            (
                "code punctuation",
                "Lilex regular: fn main() { println!(\"hello\"); }",
                LILEX.family,
            ),
            (
                "prose punctuation",
                "One sentence with punctuation, followed by another.",
                IBM_PLEX.family,
            ),
            (
                "nested delimiters",
                "call(value, other_value) } trailing",
                IBM_PLEX.family,
            ),
            (
                "mixed scripts",
                "English العربية 日本語 punctuation.",
                IBM_PLEX.family,
            ),
        ];

        for (name, text, family) in cases {
            let runs = [text_run(text, family)];
            let mut previous_end = text.len();
            for half_width in (200..=1200).rev() {
                let width = px(half_width as f32 / 2.0);
                let layout = layout_wrapped(&system, text, px(16.0), &runs, width, None);
                let first_line_end = layout.visual_lines[0].text_range.end;
                assert!(
                    first_line_end <= previous_end,
                    "{name}: first break moved forward at {width:?}: {previous_end} -> {first_line_end}"
                );
                previous_end = first_line_end;
            }
        }
    }

    fn assert_native_cluster_interaction(system: &ParleyTextSystem) {
        for text in ["👩🏽‍💻", "👨‍👩‍👧‍👦", "🇬🇧", "ก้"] {
            let layout = layout_line(system, text, px(22.0), &[text_run(text, IBM_PLEX.family)]);
            let wrapped = shaped_text_layout(layout, px(500.0));
            assert_eq!(
                wrapped.logical_cluster_after(CaretPosition::default()),
                Some(0..text.len()),
                "{text:?} must be one editable cluster"
            );
            let end = wrapped
                .platform_layout
                .adjacent_visual_caret(CaretPosition::default(), VisualDirection::Right)
                .unwrap();
            assert_eq!(
                end.index,
                text.len(),
                "{text:?} must have no internal caret"
            );
            assert_eq!(
                wrapped
                    .platform_layout
                    .adjacent_visual_caret(end, VisualDirection::Left)
                    .unwrap()
                    .index,
                0,
                "{text:?} must be one visual caret step"
            );
        }

        let single_line_text = "abcd";
        let single_line = shaped_text_layout(
            layout_line(
                system,
                single_line_text,
                px(20.0),
                &[text_run(single_line_text, IBM_PLEX.family)],
            ),
            px(500.0),
        );
        let middle = CaretPosition::attached_to_next_cluster(2);
        assert_eq!(
            single_line
                .caret_movement(
                    middle,
                    Direction::Up.with_boundary(Boundary::VisualLine),
                    None,
                )
                .result
                .index,
            0
        );
        assert_eq!(
            single_line
                .caret_movement(
                    middle,
                    Direction::Down.with_boundary(Boundary::VisualLine),
                    None,
                )
                .result
                .index,
            single_line_text.len()
        );

        let text = "abc אבג العربية xyz";
        let layout = shaped_text_layout(
            layout_wrapped(
                system,
                text,
                px(20.0),
                &[text_run(text, IBM_PLEX.family)],
                px(90.0),
                None,
            ),
            px(90.0),
        );
        let line_height = px(26.0);
        let start = layout
            .closest_caret_for_pixel_point(point(px(-10.0), px(10.0)), line_height)
            .unwrap_err();
        let end = layout
            .closest_caret_for_pixel_point(point(px(10_000.0), px(10.0)), line_height)
            .unwrap_err();
        let selection = CaretSelection {
            anchor: end,
            caret: start,
        };
        let collapsed_left = layout.selection_movement(
            selection,
            Direction::Left.with_boundary(Boundary::Cluster),
            false,
            None,
            line_height,
        );
        assert!(collapsed_left.result.is_empty());
        assert_eq!(collapsed_left.result.caret, start);
        let collapsed_right = layout.selection_movement(
            selection,
            Direction::Right.with_boundary(Boundary::Cluster),
            false,
            None,
            line_height,
        );
        assert_eq!(collapsed_right.result.caret, end);

        let word = layout.selection_movement(
            start.into(),
            Direction::Right.with_boundary(Boundary::Word),
            true,
            None,
            line_height,
        );
        assert_eq!(word.result.anchor, start);
        assert_ne!(word.result.caret, start);
        let down = layout.selection_movement(
            word.result.caret.into(),
            Direction::Down.with_boundary(Boundary::VisualLine),
            false,
            None,
            line_height,
        );
        assert!(down.vertical_navigation_x.is_some());
        let maintained_x = layout
            .selection_movement(
                down.result,
                Direction::Down.with_boundary(Boundary::VisualLine),
                false,
                down.vertical_navigation_x,
                line_height,
            )
            .vertical_navigation_x;
        assert_eq!(maintained_x, down.vertical_navigation_x);
        let selection = layout.selection_from_pixel_point(
            point(px(12.0), px(10.0)),
            line_height,
            TextSelectionKind::Word,
        );
        assert!(!selection.is_empty());
        assert!(text.is_char_boundary(selection.start));
        assert!(text.is_char_boundary(selection.end));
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
