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
