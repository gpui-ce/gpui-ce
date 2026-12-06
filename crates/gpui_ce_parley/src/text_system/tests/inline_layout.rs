use super::{
    assert_inline_geometry_is_contained, layout_line, positioned_box_bounds, test_system, text_run,
};
use crate::text_system::native_layout::ParleyLayout;
use crate::text_system::shaping::inline_visual_line;
use crate::text_system::{ParleyState, ParleyTextSystem, run_ranges};
use gpui::{
    Bounds, CaretPosition, Font, FontFeatures as GpuiFontFeatures, InlineBidiScope,
    InlineBoxRequest, InlineBoxStyle, InlineLayout, InlineLayoutRequest, InlineTextStyle,
    LineLayout, ParagraphDirection, Pixels, PlatformTextSystem, ResolvedDirection, Size,
    TestTextSystem, TextAlign, TextBoundary as Boundary, TextDirection as Direction,
    TextLayoutOptions, TextRun, TextSelectionKind, UnicodeBidi, VerticalAlign, WhiteSpace, font,
    hsla, is_paragraph_separator, point, px, size,
};
use gpui_fonts::{IBM_PLEX, LILEX, SOURCE_SERIF};
use parley::LineHeight;
use skrifa::instance::{LocationRef, Size as FontSize};
use skrifa::{FontRef, MetadataProvider};
use std::borrow::Cow;
use std::sync::Arc;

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

pub(super) fn box_request(
    box_id: u64,
    byte_idx: usize,
    size: Size<Pixels>,
    vertical_align: VerticalAlign,
) -> InlineBoxRequest {
    InlineBoxRequest {
        id: box_id,
        index: byte_idx,
        size,
        vertical_align,
        parent_style: None,
    }
}

pub(super) fn inline_request<'a>(
    text: &'a str,
    runs: &'a [TextRun],
    base_font: &'a Font,
) -> InlineLayoutRequest<'a> {
    InlineLayoutRequest {
        text,
        runs,
        base_font,
        white_space: WhiteSpace::PreWrap,
        font_size: px(18.),
        line_height: px(24.),
        text_styles: &[],
        boxes: &[],
        bidi_scopes: &[],
        anchors: &[],
        options: TextLayoutOptions {
            text_align: TextAlign::Left,
            ..Default::default()
        },
    }
}

#[test]
fn inline_whitespace_modes_control_breaks_and_intrinsic_widths() {
    let system = test_system();
    let font = font(IBM_PLEX.family);
    let text = "  café\t \r\n  beta   ";
    let runs = [TextRun {
        len: text.len(),
        font: font.clone(),
        ..Default::default()
    }];
    let request = inline_request(text, &runs, &font);
    let mut preserving_width = Pixels::ZERO;

    for (mode, expected) in [
        (WhiteSpace::Normal, vec!["café beta"]),
        (WhiteSpace::Nowrap, vec!["café beta"]),
        (WhiteSpace::Pre, vec!["  café\t \r\n", "  beta   "]),
        (WhiteSpace::PreWrap, vec!["  café\t \r\n", "  beta   "]),
        (WhiteSpace::PreLine, vec!["café\r\n", "beta"]),
        (WhiteSpace::BreakSpaces, vec!["  café\t \r\n", "  beta   "]),
    ] {
        let layout = system.layout_inline(InlineLayoutRequest {
            white_space: mode,
            ..request
        });
        let native = &layout.layout.platform_layout;
        let lines: Vec<_> = (0..native.line_count())
            .map(|idx| native.displayed_line_text(idx, text).unwrap())
            .collect();

        assert_eq!(lines, expected, "{mode:?}");
        assert_eq!(native.len(), text.len());
        assert!(layout.min_content_width <= layout.max_content_width);

        let narrow = system.layout_inline(InlineLayoutRequest {
            white_space: mode,
            options: TextLayoutOptions {
                wrap_width: Some(px(48.)),
                ..request.options
            },
            ..request
        });

        if !mode.wraps() {
            assert_eq!(narrow.lines.len(), layout.lines.len(), "{mode:?}");
            assert_eq!(layout.min_content_width, layout.max_content_width);
        }

        if mode == WhiteSpace::PreWrap {
            preserving_width = layout.min_content_width;
        }

        if mode == WhiteSpace::BreakSpaces {
            assert!(layout.min_content_width > preserving_width);
            assert!(narrow.lines.len() > layout.lines.len());
        }
    }
}

#[test]
fn whitespace_spans_preserve_breaks_and_share_collapsed_spaces() {
    let system = test_system();
    let font = font(IBM_PLEX.family);
    let text = "  plain \t  pre  \r\n next  tail  ";
    let runs = [text_run(text, IBM_PLEX.family)];
    let styles = [InlineTextStyle {
        range: text.find("pre").unwrap()..text.find("tail").unwrap() - 2,
        font_size: px(18.),
        line_height: px(24.),
        white_space: Some(WhiteSpace::Pre),
    }];
    let layout = system.layout_inline(InlineLayoutRequest {
        white_space: WhiteSpace::Normal,
        text_styles: &styles,
        ..inline_request(text, &runs, &font)
    });
    let native = &layout.layout.platform_layout;

    assert_eq!(native.line_count(), 2);
    assert_eq!(
        native.displayed_line_text(0, text).as_deref(),
        Some("plain pre  \r\n")
    );
    assert_eq!(
        native.displayed_line_text(1, text).as_deref(),
        Some(" next tail")
    );

    let text = "wide    word";
    let runs = [text_run(text, IBM_PLEX.family)];
    let styles = [InlineTextStyle {
        range: 5..8,
        font_size: px(18.),
        line_height: px(24.),
        white_space: Some(WhiteSpace::Normal),
    }];

    for unicode_bidi in [UnicodeBidi::Normal, UnicodeBidi::Isolate] {
        let layout = system.layout_inline(InlineLayoutRequest {
            white_space: WhiteSpace::Nowrap,
            text_styles: &styles,
            options: TextLayoutOptions {
                wrap_width: Some(px(46.)),
                direction: ParagraphDirection::LeftToRight,
                unicode_bidi,
                ..Default::default()
            },
            ..inline_request(text, &runs, &font)
        });

        assert_eq!(layout.lines.len(), 2, "{unicode_bidi:?}");
    }

    let text = " \t\r\n ";
    let runs = [text_run(text, IBM_PLEX.family)];
    let layout = system.layout_inline(InlineLayoutRequest {
        white_space: WhiteSpace::Normal,
        ..inline_request(text, &runs, &font)
    });

    assert_eq!(layout.layout.len, text.len());
    assert_eq!(layout.lines.len(), 1);
    assert_eq!(layout.max_content_width, Pixels::ZERO);
    assert_eq!(
        layout
            .layout
            .platform_layout
            .displayed_line_text(0, text)
            .as_deref(),
        Some("")
    );
}

#[test]
fn collapse_keeps_authored_offsets_and_paint_across_bidi_boxes_and_caches() {
    let system = test_system();
    let font = font(IBM_PLEX.family);

    for (text, color, width) in [
        ("  café\t  beta  ", hsla(0., 1., 0.5, 1.), 250.),
        ("café beta", hsla(0.66, 1., 0.5, 1.), 180.),
        ("  café\t  beta  ", hsla(0.33, 1., 0.5, 1.), 250.),
    ] {
        let beta = text.find("beta").unwrap();
        let gap = text.find('é').unwrap() + 'é'.len_utf8();

        let runs = [
            TextRun {
                len: gap,
                font: font.clone(),
                ..Default::default()
            },
            TextRun {
                len: text.len() - gap,
                font: font.clone(),
                color,
                ..Default::default()
            },
        ];
        let boxes = [
            box_request(21, beta, size(px(7.), px(8.)), VerticalAlign::Baseline),
            box_request(22, beta, size(px(7.), px(8.)), VerticalAlign::Baseline),
        ];
        let scopes = [InlineBidiScope {
            range: 0..text.len(),
            direction: ResolvedDirection::LeftToRight,
            unicode_bidi: UnicodeBidi::Isolate,
        }];

        let layout = system.layout_inline(InlineLayoutRequest {
            white_space: WhiteSpace::Normal,
            boxes: &boxes,
            bidi_scopes: &scopes,
            options: TextLayoutOptions {
                wrap_width: Some(px(width)),
                ..Default::default()
            },
            ..inline_request(text, &runs, &font)
        });
        let native = &layout.layout.platform_layout;

        assert_eq!(
            native.displayed_line_text(0, text).as_deref(),
            Some("café beta")
        );
        assert_eq!(layout.boxes.len(), 2);
        assert_eq!(layout.boxes[0].id, 21);
        assert_eq!(layout.boxes[1].id, 22);
        assert!(
            layout
                .layout
                .paint_fragments
                .iter()
                .any(|fragment| fragment.source_run == 1 && fragment.style.color == color)
        );

        let bounds = native.inline_geometry(beta..beta + 1).unwrap()[0].bounds;
        let hit = native
            .byte_index_from_pixel_point(bounds.center(), px(24.))
            .unwrap();

        assert_eq!(hit, beta);
    }
}

#[test]
fn line_lookup_preserves_native_boundaries_and_empty_rows() {
    let system = test_system();
    let font = font(IBM_PLEX.family);
    let text = "one two three four five six seven eight ".repeat(8);

    let mut state = system.parley.lock();

    let ParleyState {
        font_context,
        layout_context,
        ..
    } = &mut *state;

    let mut root = system.font_style(&font).unwrap();
    root.font_size = 16.;

    for (line_height, first_span_height) in [(0., 0.), (12., 32.)] {
        root.line_height = LineHeight::Absolute(line_height);

        let mut builder = layout_context.tree_builder(font_context, 1., false, &root);
        let first_span = LineHeight::Absolute(first_span_height).into();
        builder.push_style_modification_span(&[first_span]);
        builder.push_text(&text[..24]);
        builder.pop_style_span();
        builder.push_text(&text[24..]);

        let (mut layout, emitted) = builder.build();
        layout.break_all_lines(Some(60.));

        let lines = layout
            .lines()
            .map(|line| inline_visual_line(line.metrics(), None))
            .collect();

        let native = ParleyLayout::new(layout, emitted.into(), lines, true);

        let last_idx = native.layout.len() - 1;
        assert!(native.layout.len() > 8);

        let samples = native.layout.lines().flat_map(|line| {
            let metrics = line.metrics();

            [
                metrics.block_min_coord,
                (metrics.block_min_coord + metrics.block_max_coord) / 2.,
                metrics.block_max_coord,
            ]
        });

        for block in samples.chain([-1., native.layout.height(), f32::INFINITY, f32::NAN]) {
            let expected = native.layout.lines().position(|line| {
                let metrics = line.metrics();

                block >= metrics.block_min_coord && block < metrics.block_max_coord
            });
            let expected = if block < 0. {
                0
            } else {
                expected.unwrap_or(last_idx)
            };
            assert_eq!(native.line_index_at_block(block), expected);
        }
    }
}

#[test]
fn inline_alignment_uses_parent_font_and_keeps_it_in_both_caches() {
    let system = test_system();

    // OS/2 versions before 2 have no sxHeight. Keep the fixture's other metrics.
    let mut bytes = IBM_PLEX.data.to_vec();

    let offset = FontRef::new(&bytes)
        .unwrap()
        .table_directory()
        .table_records()
        .iter()
        .find(|record| record.tag() == *b"OS/2")
        .unwrap()
        .offset() as usize;

    bytes[offset..offset + 2].copy_from_slice(&1u16.to_be_bytes());

    assert!(
        FontRef::new(&bytes)
            .unwrap()
            .metrics(FontSize::unscaled(), LocationRef::default())
            .x_height
            .is_none()
    );

    let missing = ParleyTextSystem::new(TestTextSystem).with_fallback_families([IBM_PLEX.family]);

    missing
        .add_fonts(vec![Cow::Owned(bytes), Cow::Borrowed(SOURCE_SERIF.data)])
        .unwrap();

    let mut parent_font = font(SOURCE_SERIF.family);
    parent_font.features = GpuiFontFeatures(Arc::new(vec![("liga".into(), 0)]));

    let fonts = [
        parent_font,
        font(IBM_PLEX.family),
        font(SOURCE_SERIF.family),
    ];

    let box_size = size(px(8.), px(8.));
    let boxes = [box_request(1, 0, box_size, VerticalAlign::Middle)];

    let glyph_ids = |layout: &LineLayout| {
        layout
            .paint_fragments
            .iter()
            .flat_map(|fragment| fragment.glyphs.iter().map(|glyph| glyph.id))
            .collect::<Vec<_>>()
    };

    for (system, text, include_run) in [
        (system.as_ref(), "office", true),
        (system.as_ref(), "", false),
        (system.as_ref(), "", true),
        (&missing, "", false),
    ] {
        let runs = [text_run(text, SOURCE_SERIF.family)];
        let expected_glyphs = glyph_ids(&layout_line(system, text, px(18.), &runs));

        if text == "office" {
            assert!(
                expected_glyphs.len() < text.len(),
                "The fixture must form a ligature"
            );
        }

        let request = InlineLayoutRequest {
            boxes: &boxes,
            line_height: px(32.),
            ..inline_request(text, if include_run { &runs } else { &[] }, &fonts[0])
        };

        let clear_caches = || {
            system.paragraph_cache.lock().clear();
            system.paragraph_result_cache.lock().clear();
        };

        let layout_with_font = |base_font| {
            system.layout_inline(InlineLayoutRequest {
                base_font,
                ..request
            })
        };

        let uncached = fonts.each_ref().map(|base_font| {
            clear_caches();

            layout_with_font(base_font)
        });

        clear_caches();

        for (base_font, expected) in fonts.iter().zip(&uncached).cycle().take(2 * fonts.len()) {
            let metrics = system.font_metrics(system.font_id(base_font).unwrap());
            let x_height = metrics.x_height(request.font_size);
            assert!(x_height > Pixels::ZERO && x_height <= metrics.ascent(request.font_size));

            let layout = layout_with_font(base_font);
            assert_eq!(layout.boxes, expected.boxes, "{text:?}, {base_font:?}");
            assert_eq!(layout.lines, expected.lines, "{text:?}, {base_font:?}");
            assert_eq!(layout.size, layout.layout.platform_layout.size());

            assert_eq!(
                glyph_ids(&layout.layout),
                expected_glyphs,
                "{text:?}, {base_font:?}: child runs must retain their own font features",
            );
        }
    }
}

#[track_caller]
fn assert_metric_close(actual: Pixels, expected: Pixels) {
    assert!(
        (actual - expected).abs() < px(0.001),
        "{actual:?} != {expected:?}"
    );
}

#[test]
fn inline_content_extents_follow_fonts_independently_of_line_height() {
    let system = test_system();
    let parent = font(IBM_PLEX.family);

    let large_style = InlineTextStyle {
        range: 14..15,
        font_size: px(30.),
        line_height: px(40.),
        white_space: None,
    };

    for (pieces, line_height, style) in [
        (
            &["office ", "cafe\u{301} ", "x"][..],
            px(24.),
            Some(large_style),
        ),
        (&["x"][..], px(12.), None),
    ] {
        let text = pieces.concat();

        let runs = pieces
            .iter()
            .map(|piece| text_run(piece, IBM_PLEX.family))
            .collect::<Vec<_>>();

        let request = InlineLayoutRequest {
            line_height,
            text_styles: style.as_slice(),
            ..inline_request(&text, &runs, &parent)
        };

        let layout = system.layout_inline(request);
        let ranges = run_ranges(&runs);
        let platform = &layout.layout.platform_layout;

        assert_eq!(layout.lines.len(), 1, "{text:?}");
        let line = layout.lines[0];

        for fragment in &layout.layout.paint_fragments {
            let metrics = system.font_metrics(fragment.font_id);
            let content = fragment.background_range.as_ref().unwrap();
            let range = &ranges[fragment.source_run];
            let expected_size =
                [request.font_size, request.font_size, px(30.)][fragment.source_run];

            assert_eq!(fragment.font_size, expected_size, "{text:?}");

            assert_metric_close(
                content.start,
                fragment.baseline_offset - metrics.ascent(fragment.font_size),
            );

            assert_metric_close(
                content.end,
                fragment.baseline_offset + metrics.descent(fragment.font_size),
            );

            assert_eq!(fragment.glyphs[0].position.y, fragment.baseline_offset);

            let bounds = platform.inline_geometry(range.clone()).unwrap()[0].bounds;

            assert_metric_close(
                bounds.origin.y,
                line.origin.y + line.baseline + content.start,
            );

            assert_metric_close(bounds.size.height, content.end - content.start);
        }

        let expected_height = style
            .as_ref()
            .map_or(line_height, |style| style.line_height);
        assert_eq!(layout.lines[0].size.height, expected_height);
        assert_eq!(layout.size.height, expected_height);

        if style.is_none() {
            let metrics = system.font_metrics(system.font_id(&parent).unwrap());
            assert_metric_close(layout.layout.ascent, metrics.ascent(request.font_size));
            assert_metric_close(layout.layout.descent, metrics.descent(request.font_size));
            assert!(layout.layout.ascent + layout.layout.descent > layout.size.height);
        }
    }
}

#[test]
fn empty_inline_paragraphs_use_parent_struts_for_carets() {
    let system = test_system();

    let cases = [IBM_PLEX.family, SOURCE_SERIF.family, LILEX.family]
        .into_iter()
        .flat_map(|family| ["", "\n", "\r\n\n"].map(|text| (family, text)))
        .flat_map(|case| {
            [ParagraphDirection::Auto, ParagraphDirection::RightToLeft]
                .map(move |direction| (case, direction))
        });

    for ((family, text), direction) in cases {
        let parent = font(family);

        let inline = system.layout_inline(InlineLayoutRequest {
            options: TextLayoutOptions {
                direction,
                alignment_width: Some(px(180.)),
                text_align: TextAlign::Center,
                ..Default::default()
            },
            ..inline_request(text, &[], &parent)
        });

        let platform = &inline.layout.platform_layout;
        assert_eq!(platform.native_lines().unwrap(), inline.lines);
        assert!(inline.layout.paint_fragments.is_empty());
        assert!(inline.boxes.is_empty());
        assert_eq!(inline.size.height, px(24.) * inline.lines.len());

        for (line_idx, line) in inline.lines.iter().enumerate() {
            let caret = CaretPosition::attached_to_next_cluster(
                inline.layout.visual_lines[line_idx].text_range.start,
            );

            let bounds = platform.caret_bounds(caret, px(1.)).unwrap();
            assert_eq!(platform.visual_line_index(caret), line_idx);
            assert!(bounds.bottom() > line.origin.y);
            assert!(bounds.origin.y < line.origin.y + line.size.height);
            assert_eq!(bounds.origin.x, line.origin.x);
            assert_eq!(bounds, platform.caret_bounds(caret, px(80.)).unwrap());
            assert!(line.baseline > Pixels::ZERO);
        }
    }
}

#[test]
fn inline_interaction_uses_native_rows_and_wrap_affinities() {
    let system = test_system();

    let text = "small\nBIG words\nend";
    let runs = [text_run(text, IBM_PLEX.family)];

    let text_styles = [InlineTextStyle {
        range: 6..15,
        font_size: px(30.),
        line_height: px(46.),
        white_space: None,
    }];

    let layout = system.layout_inline(InlineLayoutRequest {
        text_styles: &text_styles,
        font_size: px(14.),
        line_height: px(20.),
        options: TextLayoutOptions {
            wrap_width: Some(px(300.)),
            text_align: TextAlign::Left,
            ..Default::default()
        },
        ..inline_request(text, &runs, &font(IBM_PLEX.family))
    });

    let platform = &layout.layout.platform_layout;
    assert_eq!(layout.lines.len(), 3);

    let native = platform.inline_geometry(16..19).unwrap();
    assert_eq!(native.len(), 1);
    assert_eq!(native[0].visual_line_index, 2);
    assert!(native[0].bounds.origin.y >= px(65.99), "{native:?}");

    let selection = platform.selection_bounds(16..19, px(20.));

    assert_eq!(
        selection[0].origin.y, layout.lines[2].origin.y,
        "selection follows the native line position"
    );

    let wrapped_text = "one two three four five six seven eight";

    let assert_rows = |text: &str, inline: &InlineLayout| {
        let platform = &inline.layout.platform_layout;
        assert!(inline.lines.len() > 1);
        assert_eq!(platform.native_lines().unwrap(), inline.lines);

        let assert_caret_row = |caret, line_idx: usize| {
            let bounds = platform.caret_bounds(caret, px(1.)).unwrap();
            let line = inline.lines[line_idx];

            assert_eq!(
                platform.visual_line_index(caret),
                line_idx,
                "{text:?}, {caret:?}"
            );

            assert_eq!(bounds.origin.y, line.origin.y, "{text:?}, {caret:?}");
            assert_eq!(bounds.size.height, line.size.height, "{text:?}, {caret:?}");

            bounds.origin.x
        };

        for (line_idx, visual) in inline.layout.visual_lines.iter().enumerate() {
            let caret = CaretPosition::attached_to_next_cluster(visual.text_range.start);
            let x = assert_caret_row(caret, line_idx);
            let line = inline.lines[line_idx];
            let position = point(x + px(0.1), line.origin.y + line.size.height / 2.);
            let hit = platform.caret_from_pixel_point(position, px(1.)).unwrap();

            let byte_idx = platform
                .byte_index_from_pixel_point(position, px(1.))
                .unwrap();

            assert_eq!(hit.index, caret.index, "{text:?}");
            assert_eq!(byte_idx, caret.index, "{text:?}");

            if line_idx == 0 || text[..caret.index].ends_with(is_paragraph_separator) {
                continue;
            }

            let upstream = CaretPosition::attached_to_previous_cluster(caret.index);
            assert_caret_row(upstream, line_idx - 1);
        }
    };

    assert_rows(text, &layout);

    for family in [IBM_PLEX.family, SOURCE_SERIF.family, LILEX.family] {
        let runs = [text_run(wrapped_text, family)];

        let wrapped = system.layout_inline(InlineLayoutRequest {
            line_height: px(32.),
            options: TextLayoutOptions {
                wrap_width: Some(px(75.)),
                unicode_bidi: UnicodeBidi::Isolate,
                ..Default::default()
            },
            ..inline_request(wrapped_text, &runs, &font(family))
        });

        assert_rows(wrapped_text, &wrapped);
    }

    let moved = platform.caret_movement(
        CaretPosition::attached_to_next_cluster(6),
        Direction::Down.with_boundary(Boundary::VisualLine),
        None,
    );

    assert_eq!(platform.visual_line_index(moved.result), 2);
    assert_eq!(moved.result.index, 16);

    let third = layout.lines[2];

    assert_eq!(
        platform.selection_from_pixel_point(
            point(
                third.origin.x + px(1.),
                third.origin.y + third.size.height / 2.
            ),
            px(1.),
            TextSelectionKind::Word,
        ),
        16..19,
    );

    assert!(
        platform.inline_geometry(5..6).unwrap().is_empty(),
        "newlines add no span hit region"
    );

    assert!(platform.inline_geometry(6..6).is_none());
    let batched = platform.inline_geometry_for_ranges(&[6..6, 5..6, 16..19]);
    assert_eq!(batched, vec![vec![], vec![], native]);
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
            color: first_color,
            ..text_run(&text[..split], IBM_PLEX.family)
        },
        TextRun {
            color: second_color,
            ..text_run(&text[split..], SOURCE_SERIF.family)
        },
    ];

    let boxes = [
        (7, "alpha ".len(), 28., 32., VerticalAlign::Baseline),
        (9, split, 18., 14., VerticalAlign::Middle),
        (11, "alpha beta gamma ".len(), 20., 18., VerticalAlign::Top),
        (
            13,
            "alpha beta gamma ".len(),
            16.,
            28.,
            VerticalAlign::Bottom,
        ),
    ]
    .map(|(box_id, byte_idx, width, height, align)| {
        box_request(box_id, byte_idx, size(px(width), px(height)), align)
    });

    let base_font = font(IBM_PLEX.family);
    let metrics = system.font_metrics(system.font_id(&base_font).unwrap());

    let request = InlineLayoutRequest {
        boxes: &boxes,
        options: TextLayoutOptions {
            wrap_width: Some(px(160.0)),
            text_align: TextAlign::Center,
            ..Default::default()
        },
        ..inline_request(text, &runs, &base_font)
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

    let native = &layout.layout.platform_layout;
    let selection_bounds = |range| native.selection_bounds(range, request.line_height);
    let selection = selection_bounds(0..text.len());
    let text_geometry = native.inline_geometry(0..text.len()).unwrap();
    let bounds_position = |bounds: &Bounds<Pixels>| (bounds.origin.y, bounds.origin.x);

    assert!(selection.iter().is_sorted_by_key(bounds_position));
    assert!(!text_geometry.is_empty());

    for (box_idx, inline_box) in layout.boxes.iter().enumerate() {
        let center = inline_box.bounds.center().x;
        let line = &layout.lines[inline_box.line_index];

        let mut row_selection = selection.iter().filter(|bounds| {
            bounds.bottom() > line.origin.y && bounds.origin.y < line.origin.y + line.size.height
        });

        assert!(
            row_selection
                .clone()
                .all(|bounds| center < bounds.origin.x || center > bounds.right()),
            "selection crossed box {}",
            inline_box.id
        );

        if box_idx == 0 {
            assert!(row_selection.clone().any(|bounds| bounds.right() < center));
            assert!(row_selection.any(|bounds| bounds.origin.x > center));
        }

        assert!(text_geometry.iter().all(|fragment| {
            fragment.visual_line_index != inline_box.line_index
                || center < fragment.bounds.origin.x
                || center > fragment.bounds.right()
        }));
    }

    for boundary in [boxes[0].index, boxes[2].index] {
        let mut partial = selection_bounds(0..boundary);
        partial.extend(selection_bounds(boundary..text.len()));
        partial.sort_by_key(bounds_position);

        assert_eq!(partial, selection);
    }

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

    for (request, inline_box) in boxes.iter().zip(&layout.boxes) {
        let bounds = positioned_box_bounds(&layout, inline_box);
        let line = layout.lines[inline_box.line_index];

        let expected_top = line.origin.y
            + match request.vertical_align {
                VerticalAlign::Baseline => line.baseline - bounds.size.height,
                VerticalAlign::Middle => {
                    line.baseline - metrics.x_height(px(18.)) / 2. - bounds.size.height / 2.
                }
                VerticalAlign::Top => Pixels::ZERO,
                VerticalAlign::Bottom => line.size.height - bounds.size.height,
            };

        assert!(
            (bounds.origin.y - expected_top).abs() < px(0.01),
            "box {}: {bounds:?}, expected top {expected_top:?}",
            request.id
        );
    }

    for lines in layout.lines.windows(2) {
        assert!(lines[0].origin.y + lines[0].size.height <= lines[1].origin.y);
    }

    assert_inline_geometry_is_contained(&layout, px(160.0));
}

#[test]
fn middle_aligned_box_uses_its_enclosing_span() {
    let system = test_system();
    let font = font(IBM_PLEX.family);
    let runs = [text_run("text", IBM_PLEX.family)];
    let request = inline_request("text", &runs, &font);
    let metrics = system.font_metrics(system.font_id(&font).unwrap());

    for font_size in [px(18.), px(32.), px(18.)] {
        let boxes = [InlineBoxRequest {
            parent_style: Some(InlineBoxStyle {
                font: font.clone(),
                font_size,
                line_height: px(40.),
                white_space: None,
            }),
            ..box_request(0, 0, size(px(16.), px(18.)), VerticalAlign::Middle)
        }];

        let layout = system.layout_inline(InlineLayoutRequest {
            boxes: &boxes,
            ..request
        });
        let inline_box = &layout.boxes[0];
        let line = layout.lines[inline_box.line_index];
        let baseline = line.origin.y + line.baseline;
        let expected = metrics.x_height(font_size) / 2.;

        assert!((baseline - inline_box.bounds.center().y - expected).abs() < px(0.01));
    }
}

#[test]
fn inline_layout_supports_documents_containing_only_boxes() {
    let boxes = [
        box_request(1, 0, size(px(30.), px(12.)), VerticalAlign::Baseline),
        box_request(2, 0, size(px(20.), px(36.)), VerticalAlign::Middle),
    ];

    let fontless = ParleyTextSystem::new(TestTextSystem);
    let with_fonts = test_system();

    let base_font = font(IBM_PLEX.family);
    let mut request = inline_request("", &[], &base_font);
    request.boxes = &boxes;
    request.options.wrap_width = Some(px(24.));

    for system in [&fontless, with_fonts.as_ref()] {
        let layout = system.layout_inline(request);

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
        assert_eq!(layout.min_content_width, px(30.0));
        assert_eq!(layout.max_content_width, px(50.0));
        assert!(layout.size.height >= px(48.0));
        assert_inline_geometry_is_contained(&layout, layout.size.width);
    }

    assert_eq!(fontless.all_font_names(), [".SystemUIFont"]);
    assert!(fontless.font_id(&font("GPUI Inline Objects")).is_err());
}
