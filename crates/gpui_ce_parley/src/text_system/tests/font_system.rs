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
