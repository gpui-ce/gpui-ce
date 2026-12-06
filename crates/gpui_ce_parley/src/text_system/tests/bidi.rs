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
