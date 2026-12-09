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
