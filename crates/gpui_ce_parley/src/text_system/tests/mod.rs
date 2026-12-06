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
mod font_system;
mod inline_layout;
mod inline_reflow;
mod raster;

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

pub(super) fn text_run(text: &str, family: &str) -> TextRun {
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
