use super::{
    assert_inline_geometry_is_contained, layout_line, positioned_box_bounds, test_system, text_run,
};
use crate::text_system::ParleyTextSystem;
use gpui::{
    InlineBoxRequest, InlineLayoutRequest, InlineTextMetrics, InlineTextStyle, Pixels,
    PlatformTextSystem, TestTextSystem, TextAlign, TextLayoutOptions, TextRun, VerticalAlign, font,
    hsla, px, size,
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

    let native = &layout.layout.platform_layout;
    let selection = native.selection_bounds(0..text.len(), request.line_height);
    let text_geometry = native.inline_geometry(0..text.len()).unwrap();

    assert!(!selection.is_empty());
    assert!(!text_geometry.is_empty());

    for inline_box in &layout.boxes {
        let center = inline_box.bounds.center().x;
        let row_y = request.line_height * inline_box.line_index;

        assert!(selection.iter().all(|bounds| {
            bounds.origin.y != row_y || center < bounds.origin.x || center > bounds.right()
        }));
        assert!(text_geometry.iter().all(|fragment| {
            fragment.visual_line_index != inline_box.line_index
                || center < fragment.bounds.origin.x
                || center > fragment.bounds.right()
        }));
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

    let fontless = ParleyTextSystem::new(TestTextSystem);
    let with_fonts = test_system();

    let request = InlineLayoutRequest {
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
    };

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
        assert!(layout.size.height >= px(48.0));
        assert_inline_geometry_is_contained(&layout, layout.size.width);
    }

    assert_eq!(fontless.all_font_names(), [".SystemUIFont"]);
    assert!(fontless.font_id(&font("GPUI Inline Objects")).is_err());
}
