use super::inline_layout::{box_request, inline_request};
use super::{
    assert_inline_geometry_is_contained, layout_line, layout_with_options, layout_wrapped,
    shaped_text_layout, test_system, text_run,
};
use crate::text_system::{ParleyLayoutParams, ParleyTextSystem, paragraphs::paragraph_ranges};
use gpui::{
    CaretAffinity, CaretPosition, CaretSelection, GlyphId, InlineLayoutRequest, InlineTextStyle,
    LineLayout, Pixels, PlatformTextSystem, TextAlign, TextBoundary as Boundary,
    TextDirection as Direction, TextLayoutOptions, TextLayoutRequest, TextRun, TextSelectionKind,
    UnderlineStyle, VerticalAlign, VisualDirection, font, hsla, point, px, size,
};
use gpui_fonts::{IBM_PLEX, LILEX, NOTO_ARABIC};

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

            assert_document_structure(&text, &document);
            assert_document_navigation(&text, &document);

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
    assert!(native.native_lines().is_none());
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
        white_space: None,
    }];
    let separator = text.find('\r').unwrap();
    let box_size = size(px(10.), px(12.));

    let boxes = [0, separator, separator + 1, separator + 2, text.len()]
        .into_iter()
        .enumerate()
        .map(|(idx, byte_idx)| box_request(idx as u64, byte_idx, box_size, VerticalAlign::Baseline))
        .collect::<Vec<_>>();

    for text_align in [TextAlign::Left, TextAlign::Center, TextAlign::Right] {
        let inline = system.layout_inline(InlineLayoutRequest {
            text_styles: &styles,
            boxes: &boxes,
            line_height: px(28.),
            options: TextLayoutOptions {
                wrap_width: Some(px(260.)),
                text_align,
                ..Default::default()
            },
            ..inline_request(text, &runs, &font(IBM_PLEX.family))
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
        assert!(inline.min_content_width < inline.max_content_width);
        assert!((inline.max_content_width - inline.size.width).abs() < px(0.01));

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
        assert!(regions.iter().all(|geometry| {
            let line = inline.lines[geometry.visual_line_index];

            geometry.bounds.bottom() > line.origin.y
                && geometry.bounds.origin.y < line.origin.y + line.size.height
        }));
    }
}

#[test]
fn paragraph_composition_preserves_existing_latin_wrapping_and_clamping() {
    let system = test_system();
    let text = "one two three four\nfive six seven eight\nnine ten\n";
    let runs = [text_run(text, "IBM Plex Sans")];

    for max_lines in [None, Some(0), Some(1), Some(3), Some(8)] {
        let document = layout_wrapped(&system, text, px(18.), &runs, px(80.), max_lines);

        assert_document_structure(text, &document);
        assert_document_navigation(text, &document);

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
                .collect::<Vec<_>>(),
            "line clamp {max_lines:?}"
        );
    }
}

struct DocumentCase {
    name: &'static str,
    text: &'static str,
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
            text,
            wrap_width: Some(width),
            line_clamp,
            minimum_lines,
            exact_line_count: line_clamp.is_some(),
        },
    )
    .collect::<Vec<_>>();

    cases.push(DocumentCase {
        name: "unwrapped empty",
        text: "",
        wrap_width: None,
        line_clamp: None,
        minimum_lines: 1,
        exact_line_count: false,
    });

    cases
}

fn layout_document_case(system: &ParleyTextSystem, case: &DocumentCase) -> LineLayout {
    let runs = (!case.text.is_empty())
        .then(|| text_run(case.text, IBM_PLEX.family))
        .into_iter()
        .collect::<Vec<_>>();

    layout_with_options(
        system,
        case.text,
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
fn document_layout_preserves_source_ranges_and_navigation() {
    let system = test_system();

    for case in document_cases() {
        let layout = layout_document_case(&system, &case);
        assert_document_structure(case.text, &layout);
        assert_document_navigation(case.text, &layout);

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

    assert_paragraph_break_interaction(&system);
    assert_native_cluster_interaction(&system);
}

#[test]
fn wrapped_arabic_word_preserves_source_caret_geometry() {
    let system = test_system();
    let text = "سلام\u{200b}عليكم";
    let split = "سلام\u{200b}".len();
    let font_size = px(24.);
    let line_height = px(32.);
    let run = text_run(text, NOTO_ARABIC.family);
    let layout = layout_wrapped(&system, text, font_size, &[run], px(75.), None);

    assert_document_structure(text, &layout);
    assert_eq!(layout.visual_lines.len(), 2);
    assert_eq!(layout.visual_lines[0].text_range.end, split);

    let native = &layout.platform_layout;

    for (line_idx, line) in layout.visual_lines.iter().enumerate() {
        let (offset, _) = text[line.text_range.clone()].char_indices().nth(1).unwrap();
        let caret = CaretPosition::attached_to_next_cluster(line.text_range.start + offset);
        let bounds = native.caret_bounds(caret, line_height).unwrap();

        assert_eq!(bounds.origin.y, line_height * line_idx);

        let hit = native
            .caret_from_pixel_point(
                bounds.origin + point(Pixels::ZERO, line_height / 2.),
                line_height,
            )
            .unwrap();

        assert_eq!(hit.index, caret.index);
    }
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
