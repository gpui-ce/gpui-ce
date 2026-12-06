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
