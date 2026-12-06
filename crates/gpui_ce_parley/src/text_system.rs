use crate::FontStore;
use anyhow::{Context as _, Result};
use fontique::Blob;
use fonts::{empty_font_context, family_names, register_font_blobs};
use gpui::{
    Bounds, ColorGlyphKind, Font, FontId, FontMetrics, GlyphId, GlyphRasterizer,
    InlineAnchorRequest, InlineBidiScope, InlineBoxRequest, InlineLayout, InlineLayoutRequest,
    InlineTextStyle, InlineVisualLine, LineLayout, Pixels, PlatformTextSystem,
    PositionedInlineAnchor, PositionedInlineBox, PreparedRasterStyle, RasterStyleRequest,
    RasterizedGlyph, RenderGlyphParams, ResolvedDirection, Size, TextAlign, TextLayoutRequest,
    TextRenderingMode, TextRun, WhiteSpace, px,
};
use parking_lot::{Mutex, RwLock};
use parley::layout::ContentWidths;
use parley::{FontContext, LayoutContext};
use shaping::{ParagraphCache, ParagraphResultCache};

use std::{
    borrow::Cow,
    collections::{HashMap, VecDeque},
    hash::Hash,
    ops::Range,
    sync::atomic::{AtomicU64, Ordering},
};

mod bidi;
mod fonts;
mod native_layout;
mod paragraphs;
mod shaping;
mod whitespace;

struct ParleyState {
    font_context: FontContext,
    box_font_context: Option<FontContext>,
    layout_context: LayoutContext<usize>,
}

struct BoundedCache<Key, Value, const CAPACITY: usize> {
    entries: HashMap<Key, Value>,
    insertion_order: VecDeque<Key>,
}

impl<Key, Value, const CAPACITY: usize> Default for BoundedCache<Key, Value, CAPACITY> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            insertion_order: VecDeque::new(),
        }
    }
}

impl<Key, Value, const CAPACITY: usize> BoundedCache<Key, Value, CAPACITY>
where
    Key: Clone + Eq + Hash,
    Value: Clone,
{
    fn get(&self, key: &Key) -> Option<Value> {
        self.entries.get(key).cloned()
    }

    fn insert(&mut self, key: Key, value: Value) {
        if self.entries.contains_key(&key) {
            return;
        }

        if self.entries.len() == CAPACITY
            && let Some(expired) = self.insertion_order.pop_front()
        {
            self.entries.remove(&expired);
        }

        self.insertion_order.push_back(key.clone());
        self.entries.insert(key, value);
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.insertion_order.clear();
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct RasterStyleCacheKey {
    color: RasterStyleColorKey,
    requested_mode: gpui::GlyphRenderMode,
    foreground_dependency: gpui::ForegroundDependency,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum RasterStyleColorKey {
    Scene([u32; 4]),
    Normalized([u8; 4]),
}

impl From<RasterStyleRequest> for RasterStyleCacheKey {
    fn from(request: RasterStyleRequest) -> Self {
        let color = if request.requested_mode == gpui::GlyphRenderMode::Color {
            RasterStyleColorKey::Normalized(request.normalized_color().into())
        } else {
            RasterStyleColorKey::Scene([
                request.scene_color.red.to_bits(),
                request.scene_color.green.to_bits(),
                request.scene_color.blue.to_bits(),
                request.scene_color.alpha.to_bits(),
            ])
        };

        Self {
            color,
            requested_mode: request.requested_mode,
            foreground_dependency: request.foreground_dependency,
        }
    }
}

type RasterStyleCache = BoundedCache<RasterStyleCacheKey, PreparedRasterStyle, 256>;

struct ParleyLayoutParams<'a> {
    text: TextLayoutRequest<'a>,
    inline: Option<ParleyInlineLayoutParams<'a>>,
}

struct ParleyInlineLayoutParams<'a> {
    boxes: &'a [InlineBoxRequest],
    anchors: &'a [InlineAnchorRequest],
    text_styles: &'a [InlineTextStyle],
    line_height: Pixels,
    base_font: &'a Font,
    white_space: WhiteSpace,
    bidi_scopes: &'a [InlineBidiScope],
}

#[derive(Clone)]
struct ParleyLayoutResult {
    layout: LineLayout,
    inline_lines: Vec<InlineVisualLine>,
    inline_boxes: Vec<PositionedInlineBox>,
    anchors: Vec<PositionedInlineAnchor>,
    size: Size<Pixels>,
    content_widths: ContentWidths,
}

fn inline_alignment_offset(
    text_align: TextAlign,
    direction: ResolvedDirection,
    lines: &[InlineVisualLine],
) -> Pixels {
    let Some(line) = lines.first() else {
        return Pixels::ZERO;
    };

    match text_align {
        TextAlign::Start if direction.is_rtl() => line.origin.x + line.size.width,
        TextAlign::Start | TextAlign::Left => Pixels::ZERO,
        TextAlign::Center => line.origin.x + line.size.width / 2.,
        TextAlign::End if direction.is_rtl() => Pixels::ZERO,
        TextAlign::End | TextAlign::Right => line.origin.x + line.size.width,
    }
}

impl ParleyState {
    fn new() -> Self {
        Self {
            font_context: empty_font_context(),
            box_font_context: None,
            layout_context: LayoutContext::new(),
        }
    }
}

/// Shapes with Parley and paints exact font instances with an injected glyph rasterizer.
pub struct ParleyTextSystem {
    font_instances: RwLock<FontStore>,
    font_generation: AtomicU64,
    rasterizer: Mutex<Box<dyn GlyphRasterizer>>,
    raster_styles: Mutex<RasterStyleCache>,
    foreground_dependencies: Mutex<HashMap<(FontId, GlyphId), gpui::ForegroundDependency>>,
    color_glyph_formats: Vec<ColorGlyphKind>,
    recommended_rendering_mode: TextRenderingMode,
    automatic_optical_sizing: bool,
    parley: Mutex<ParleyState>,
    paragraph_cache: Mutex<ParagraphCache>,
    paragraph_result_cache: Mutex<ParagraphResultCache>,
    system_fallback_family: Option<String>,
    fallback_families: Vec<String>,
}

impl ParleyTextSystem {
    /// Creates a text system with an empty font catalog and the supplied glyph rasterizer.
    pub fn new(rasterizer: impl GlyphRasterizer + 'static) -> Self {
        let parley = ParleyState::new();

        let color_glyph_formats = [
            ColorGlyphKind::ColrV0,
            ColorGlyphKind::ColrV1,
            ColorGlyphKind::Cbdt,
            ColorGlyphKind::Sbix,
            ColorGlyphKind::Svg,
        ]
        .into_iter()
        .filter(|kind| rasterizer.supports_color_glyph(*kind))
        .collect();

        let recommended_rendering_mode = rasterizer.recommended_mode();

        Self {
            font_instances: RwLock::new(FontStore::default()),
            font_generation: AtomicU64::new(0),
            rasterizer: Mutex::new(Box::new(rasterizer)),
            raster_styles: Mutex::default(),
            foreground_dependencies: Mutex::default(),
            color_glyph_formats,
            recommended_rendering_mode,
            automatic_optical_sizing: false,
            parley: Mutex::new(parley),
            paragraph_cache: Mutex::default(),
            paragraph_result_cache: Mutex::default(),
            system_fallback_family: None,
            fallback_families: Vec::new(),
        }
    }

    /// Loads operating-system fonts and returns the text system.
    /// Fonts registered with `.add_fonts(...)` and their IDs are preserved across repeated calls.
    #[cfg(feature = "system-fonts")]
    pub fn with_system_fonts(mut self) -> Self {
        self.parley
            .get_mut()
            .font_context
            .collection
            .load_system_fonts();

        self.fonts_changed();

        self
    }

    /// Enables explicit optical sizing from each shaped run's logical font size.
    pub fn with_automatic_optical_sizing(mut self) -> Self {
        self.automatic_optical_sizing = true;

        self
    }

    /// Sets the fallback family for `.SystemUIFont` when the system UI family is unavailable.
    pub fn with_system_fallback_family(mut self, family: impl Into<String>) -> Self {
        self.system_fallback_family = Some(family.into());

        self
    }

    /// Sets ordered fallback families after those supplied by each text style.
    pub fn with_fallback_families(
        mut self,
        families: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.fallback_families = families.into_iter().map(Into::into).collect();

        self
    }

    fn fonts_changed(&self) {
        let _previous_generation = self.font_generation.fetch_add(1, Ordering::Release);
        self.paragraph_cache.lock().clear();
        self.paragraph_result_cache.lock().clear();
    }
}

impl PlatformTextSystem for ParleyTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        let blobs = fonts
            .into_iter()
            .map(|bytes| Blob::from(bytes.into_owned()))
            .collect::<Vec<_>>();

        {
            let mut state = self.parley.lock();
            register_font_blobs(&mut state.font_context, &blobs)?;

            self.fonts_changed();
        }

        Ok(())
    }

    fn all_font_names(&self) -> Vec<String> {
        let mut names = {
            let mut state = self.parley.lock();

            family_names(&mut state.font_context)
        };
        names.push(".SystemUIFont".to_owned());
        names.sort_unstable();
        names.dedup();

        names
    }

    fn font_generation(&self) -> u64 {
        self.font_generation.load(Ordering::Acquire)
    }

    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
        self.resolve_canonical_font(descriptor)
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.font_instances
            .read()
            .get(font_id)
            .expect("Parley FontId missing from its store")
            .metrics()
            .expect("stored font failed Skrifa metrics")
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        self.font_instances
            .read()
            .get(font_id)
            .context("Parley FontId missing from its store")?
            .glyph_bounds(glyph_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.font_instances
            .read()
            .get(font_id)
            .context("Parley FontId missing from its store")?
            .advance(glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.font_instances
            .read()
            .get(font_id)?
            .glyph_for_char(ch)
            .ok()?
    }

    fn rasterize_glyph(&self, params: &RenderGlyphParams) -> Result<RasterizedGlyph> {
        let font_instances = self.font_instances.read();
        let font = font_instances
            .get(params.font_id)
            .context("Parley FontId missing from its store")?;
        let data_identity = font.data_identity();
        let face_index = font.index;
        let variations = font.variations.clone();
        self.rasterizer
            .lock()
            .rasterize(font.raster_face(params.font_id), params)
            .with_context(|| {
                format!(
                    "glyph rasterization failed for FontId {:?}, data identity {data_identity}, face index {face_index}, variations {variations:?}",
                    params.font_id
                )
            })
    }

    fn prepare_raster_style(&self, mut request: RasterStyleRequest) -> PreparedRasterStyle {
        request.foreground_dependency = if request.requested_mode == gpui::GlyphRenderMode::Color {
            let dependency_key = (request.font_id, request.glyph_id);
            if let Some(dependency) = self
                .foreground_dependencies
                .lock()
                .get(&dependency_key)
                .copied()
            {
                dependency
            } else {
                let dependency = self
                    .font_instances
                    .read()
                    .get(request.font_id)
                    .and_then(|font| {
                        font.foreground_dependency(request.glyph_id, |kind| {
                            self.color_glyph_formats.contains(&kind)
                        })
                        .ok()
                    })
                    .unwrap_or(gpui::ForegroundDependency::Full);
                self.foreground_dependencies
                    .lock()
                    .insert(dependency_key, dependency);

                dependency
            }
        } else {
            gpui::ForegroundDependency::Full
        };

        let key = request.into();
        if let Some(style) = self.raster_styles.lock().get(&key) {
            return style;
        }

        let style = self.rasterizer.lock().prepare_style(request);
        self.raster_styles.lock().insert(key, style);
        style
    }

    fn recommended_rendering_mode(
        &self,
        _font_id: FontId,
        _font_size: Pixels,
    ) -> TextRenderingMode {
        self.recommended_rendering_mode
    }

    fn layout_text(&self, request: TextLayoutRequest<'_>) -> LineLayout {
        self.parley_layout(ParleyLayoutParams {
            text: request,
            inline: None,
        })
        .expect("Parley failed to lay out a validated GPUI document")
        .layout
    }

    fn layout_inline(&self, request: InlineLayoutRequest<'_>) -> InlineLayout {
        let result = self
            .parley_layout(ParleyLayoutParams {
                text: TextLayoutRequest {
                    text: request.text,
                    font_size: request.font_size,
                    runs: request.runs,
                    options: request.options,
                },
                inline: Some(ParleyInlineLayoutParams {
                    boxes: request.boxes,
                    anchors: request.anchors,
                    text_styles: request.text_styles,
                    line_height: request.line_height,
                    base_font: request.base_font,
                    white_space: request.white_space,
                    bidi_scopes: request.bidi_scopes,
                }),
            })
            .expect("Parley failed to lay out a validated GPUI inline document");

        let alignment_offset = inline_alignment_offset(
            request.options.text_align,
            result.layout.visual_lines[0].direction,
            &result.inline_lines,
        );

        InlineLayout {
            layout: std::sync::Arc::new(result.layout),
            alignment_offset,
            lines: result.inline_lines,
            boxes: result.inline_boxes,
            anchors: result.anchors,
            size: result.size,
            min_content_width: px(result.content_widths.min),
            max_content_width: px(result.content_widths.max),
        }
    }
}

fn run_ranges(runs: &[TextRun]) -> Vec<Range<usize>> {
    let mut start = 0;

    runs.iter()
        .map(|run| {
            let range = start..start + run.len;
            start = range.end;

            range
        })
        .collect()
}

#[cfg(test)]
mod tests;
