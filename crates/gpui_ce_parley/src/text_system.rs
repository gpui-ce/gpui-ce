use crate::FontStore;
use anyhow::{Context as _, Result, bail};
use fontique::{
    Attributes, Blob, Collection, CollectionOptions, QueryFamily, QueryFont, SourceCache,
};
use gpui::{
    Bounds, CaretAffinity, CaretMovement, CaretPosition, ColorGlyphKind, Font, FontId, FontMetrics,
    FontStyle as GpuiFontStyle, FontVariation, GlyphId, GlyphRasterizer, InlineBidiScope,
    InlineBoxRequest, InlineLayout, InlineLayoutRequest, InlineRangeGeometry, InlineTextMetrics,
    InlineTextStyle, InlineVisualLine, LineLayout, PaintFragment, PaintStyle, ParagraphDirection,
    Pixels, PlatformTextLayout, PlatformTextSystem, Point, PositionedInlineBox,
    PreparedRasterStyle, RasterStyleRequest, RasterizedGlyph, RenderGlyphParams, ResolvedDirection,
    ShapedGlyph, Size, TextAlign, TextBoundary as Boundary, TextDirection as Direction,
    TextLayoutOptions, TextLayoutRequest, TextMovement, TextRangeExt, TextRenderingMode, TextRun,
    TextSelectionKind, UnicodeBidi, VisualDirection, VisualLine, align_inline_boxes,
    is_paragraph_separator, point, px, size,
};
use parking_lot::{Mutex, RwLock};
use parley::setting::Tag;
use parley::{
    Affinity, Alignment, AlignmentOptions, CHROMIUM_LINE_BREAK_OVERRIDE, Cluster, Cursor,
    FontContext, FontFamily, FontFamilyName, FontFeature, FontFeatures, FontStyle,
    FontVariation as ParleyFontVariation, FontWeight, FontWidth, GenericFamily, InlineBox,
    InlineBoxKind, Layout, LayoutContext, Line, LineHeight, PositionedLayoutItem, Selection,
    StyleProperty,
};
use skrifa::instance::NormalizedCoord;
use std::{
    borrow::Cow,
    cmp::Reverse,
    collections::{HashMap, HashSet, VecDeque},
    hash::Hash,
    ops::Range,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};
use unicode_segmentation::UnicodeSegmentation as _;

mod paragraphs;

use paragraphs::{ParagraphLayout, ParleyDocumentLayout, local_range, paragraph_ranges};

/// Creates an empty, unshared font context without discovering system fonts.
fn empty_font_context() -> FontContext {
    FontContext {
        collection: Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        }),
        source_cache: SourceCache::default(),
    }
}

/// Registers font blobs after validating the entire batch.
/// Returns an error without registering any blobs if one contains no supported font faces.
fn register_font_blobs(context: &mut FontContext, fonts: &[Blob<u8>]) -> Result<()> {
    let mut validator = Collection::new(CollectionOptions {
        shared: false,
        system_fonts: false,
    });

    for blob in fonts {
        if validator.register_fonts(blob.clone(), None).is_empty() {
            bail!("font data did not contain a supported font face");
        }
    }

    for blob in fonts {
        context.collection.register_fonts(blob.clone(), None);
    }

    Ok(())
}

/// Returns sorted, deduplicated names of the available font families.
fn family_names(context: &mut FontContext) -> Vec<String> {
    let mut names = context
        .collection
        .family_names()
        .map(str::to_owned)
        .collect::<Vec<_>>();

    names.sort_unstable();
    names.dedup();

    names
}

/// Returns the first matching face for the ordered families and requested attributes.
/// Returns `None` when Fontique cannot resolve a face.
fn resolve_face(
    context: &mut FontContext,
    families: &[FontFamilyName<'_>],
    font: &Font,
) -> Option<QueryFont> {
    let style = match font.style {
        GpuiFontStyle::Normal => FontStyle::Normal,
        GpuiFontStyle::Italic => FontStyle::Italic,
        GpuiFontStyle::Oblique => FontStyle::Oblique(None),
    };

    let mut query = context.collection.query(&mut context.source_cache);

    query.set_families(families.iter().map(|family| match family {
        FontFamilyName::Named(name) => QueryFamily::Named(name.as_ref()),
        FontFamilyName::Generic(generic) => QueryFamily::Generic(*generic),
    }));

    query.set_attributes(Attributes::new(
        FontWidth::from_percentage(font.width.0),
        style,
        FontWeight::new(font.weight.0),
    ));

    query.first_available_font()
}

struct ParleyState {
    font_context: FontContext,
    layout_context: LayoutContext<ParleyBrush>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct ParleyBrush {
    source_run: usize,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct ParleyShapingRun {
    len: usize,
    font: Font,
    letter_spacing: Option<Pixels>,
}

impl From<&TextRun> for ParleyShapingRun {
    fn from(run: &TextRun) -> Self {
        Self {
            len: run.len,
            font: run.font.clone(),
            letter_spacing: run.letter_spacing,
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct ParagraphCacheKey {
    font_generation: u64,
    text: Arc<str>,
    font_size: Pixels,
    runs: Vec<ParleyShapingRun>,
    inline_boxes: Vec<InlineBoxRequest>,
    text_styles: Vec<InlineTextStyle>,
    line_height: Option<Pixels>,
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

type ParagraphCache = BoundedCache<ParagraphCacheKey, Layout<ParleyBrush>, 512>;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct ParagraphResultCacheKey {
    paragraph: ParagraphCacheKey,
    source_map: SourceMap,
    wrap: Option<(Pixels, Option<usize>)>,
    inline_text_metrics: Option<InlineTextMetrics>,
    text_align: TextAlign,
    alignment_width: Option<Pixels>,
}

type ParagraphResultCache = BoundedCache<ParagraphResultCacheKey, ParleyLayoutResult, 512>;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct SourceMap {
    source_to_backend: Vec<usize>,
    backend_to_source: Vec<usize>,
}

impl SourceMap {
    /// Maps each byte offset to itself in both directions, including the end of the text.
    fn from_byte_len(byte_len: usize) -> Self {
        Self {
            source_to_backend: (0..=byte_len).collect(),
            backend_to_source: (0..=byte_len).collect(),
        }
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Reserved for composing preparation stages.")
    )]
    fn then(&self, next: &Self) -> Self {
        Self {
            source_to_backend: self
                .source_to_backend
                .iter()
                .map(|idx| next.backend_index(*idx))
                .collect(),
            backend_to_source: next
                .backend_to_source
                .iter()
                .map(|idx| self.source_index(*idx))
                .collect(),
        }
    }

    fn source_index(&self, backend_idx: usize) -> usize {
        self.backend_to_source
            .get(backend_idx)
            .copied()
            .unwrap_or_else(|| *self.backend_to_source.last().unwrap_or(&0))
    }

    fn backend_index(&self, source_idx: usize) -> usize {
        self.source_to_backend
            .get(source_idx)
            .copied()
            .unwrap_or_else(|| *self.source_to_backend.last().unwrap_or(&0))
    }

    fn source_caret(&self, caret: CaretPosition) -> CaretPosition {
        CaretPosition {
            index: self.source_index(caret.index),
            affinity: caret.affinity,
        }
    }

    fn backend_caret(&self, caret: CaretPosition) -> CaretPosition {
        CaretPosition {
            index: self.backend_index(caret.index),
            affinity: caret.affinity,
        }
    }

    fn source_range(&self, range: Range<usize>) -> Range<usize> {
        self.source_index(range.start)..self.source_index(range.end)
    }

    fn backend_range(&self, range: Range<usize>) -> Range<usize> {
        self.backend_index(range.start)..self.backend_index(range.end)
    }

    fn remap_runs(&self, text: &str, source_runs: &[TextRun]) -> (Vec<TextRun>, Vec<usize>) {
        let last_source_byte = self.source_to_backend.len().saturating_sub(2);
        let mut source_end = 0;
        let mut backend_end = 0;

        source_runs
            .iter()
            .enumerate()
            .filter_map(|(run_idx, run)| {
                source_end += run.len;
                let start = backend_end;

                // Clamp trailing controls to the final source byte, as for leading controls.
                backend_end = if run_idx + 1 == source_runs.len() {
                    text.len()
                } else {
                    text.ceil_char_boundary(
                        self.backend_to_source[..text.len()]
                            .partition_point(|idx| (*idx).min(last_source_byte) < source_end),
                    )
                };

                (backend_end > start).then(|| {
                    (
                        TextRun {
                            len: backend_end - start,
                            ..run.clone()
                        },
                        run_idx,
                    )
                })
            })
            .unzip()
    }
}

#[derive(Debug)]
struct SourceMappedLayout {
    source_len: usize,
    map: SourceMap,
    inner: Arc<dyn PlatformTextLayout>,
}

impl SourceMappedLayout {
    fn source_caret_for_point(
        &self,
        caret: CaretPosition,
        pixel_point: Point<Pixels>,
        line_height: Pixels,
    ) -> CaretPosition {
        let mapped = self.map.source_caret(caret);
        if self.inner.len() == self.source_len {
            return mapped;
        }

        let start = CaretPosition::attached_to_next_cluster(0);
        if self.source_len == 0 {
            return start;
        }

        let end = CaretPosition::attached_to_previous_cluster(self.source_len);
        let mapped = match mapped.index {
            0 => start,
            idx if idx == self.source_len => end,
            _ => return mapped,
        };

        // A synthetic bidi control can map a visual edge to the other source endpoint.
        let distance = |endpoint| {
            self.inner
                .caret_bounds(self.map.backend_caret(endpoint), line_height)
                .map(|bounds| (bounds.origin - pixel_point).magnitude())
        };

        match (distance(start), distance(end)) {
            (Some(start_distance), Some(end_distance)) if end_distance < start_distance => end,
            (Some(_), Some(_)) => start,
            _ => mapped,
        }
    }
}

impl PlatformTextLayout for SourceMappedLayout {
    fn len(&self) -> usize {
        self.source_len
    }

    fn line_count(&self) -> usize {
        self.inner.line_count()
    }

    fn size(&self) -> Size<Pixels> {
        self.inner.size()
    }

    fn min_content_width(&self) -> Pixels {
        self.inner.min_content_width()
    }

    fn byte_index_from_pixel_point(
        &self,
        pixel_point: Point<Pixels>,
        line_height: Pixels,
    ) -> Result<usize, usize> {
        self.inner
            .byte_index_from_pixel_point(pixel_point, line_height)
            .map(|idx| self.map.source_index(idx))
            .map_err(|idx| self.map.source_index(idx))
    }

    fn caret_from_pixel_point(
        &self,
        pixel_point: Point<Pixels>,
        line_height: Pixels,
    ) -> Result<CaretPosition, CaretPosition> {
        self.inner
            .caret_from_pixel_point(pixel_point, line_height)
            .map(|caret| self.source_caret_for_point(caret, pixel_point, line_height))
            .map_err(|caret| self.source_caret_for_point(caret, pixel_point, line_height))
    }

    fn caret_bounds(&self, caret: CaretPosition, line_height: Pixels) -> Option<Bounds<Pixels>> {
        self.inner
            .caret_bounds(self.map.backend_caret(caret), line_height)
    }

    fn normalized_caret(&self, caret: CaretPosition) -> CaretPosition {
        self.map
            .source_caret(self.inner.normalized_caret(self.map.backend_caret(caret)))
    }

    fn adjacent_visual_caret(
        &self,
        caret: CaretPosition,
        direction: VisualDirection,
    ) -> Option<CaretPosition> {
        let source_start = caret.index.min(self.source_len);
        let mut backend_caret = self.map.backend_caret(caret);

        for _attempt in 0..=self.inner.len() {
            backend_caret = self.inner.adjacent_visual_caret(backend_caret, direction)?;
            let source_caret = self.map.source_caret(backend_caret);

            if source_caret.index != source_start {
                return Some(source_caret);
            }
        }

        None
    }

    fn selection_bounds(
        &self,
        byte_range: Range<usize>,
        line_height: Pixels,
    ) -> Vec<Bounds<Pixels>> {
        self.inner
            .selection_bounds(self.map.backend_range(byte_range), line_height)
    }

    fn inline_geometry(&self, range: Range<usize>) -> Option<Vec<InlineRangeGeometry>> {
        if range.is_empty() {
            return None;
        }

        Some(
            self.inner
                .inline_geometry(self.map.backend_range(range))
                .unwrap_or_default(),
        )
    }

    fn inline_geometry_for_ranges(&self, ranges: &[Range<usize>]) -> Vec<Vec<InlineRangeGeometry>> {
        let ranges = ranges
            .iter()
            .cloned()
            .map(|range| {
                if range.is_empty() {
                    0..0
                } else {
                    self.map.backend_range(range)
                }
            })
            .collect::<Vec<_>>();

        self.inner.inline_geometry_for_ranges(&ranges)
    }

    fn logical_cluster_before(&self, caret: CaretPosition) -> Option<Range<usize>> {
        let mut backend_caret = self.map.backend_caret(caret);

        for _attempt in 0..=self.inner.len() {
            let range = self.inner.logical_cluster_before(backend_caret)?;
            let source = self.map.source_range(range.clone());

            if !source.is_empty() {
                return Some(source);
            }

            backend_caret.index = range.start;
        }

        None
    }

    fn logical_cluster_after(&self, caret: CaretPosition) -> Option<Range<usize>> {
        let mut backend_caret = self.map.backend_caret(caret);

        for _attempt in 0..=self.inner.len() {
            let range = self.inner.logical_cluster_after(backend_caret)?;
            let source = self.map.source_range(range.clone());

            if !source.is_empty() {
                return Some(source);
            }

            backend_caret.index = range.end;
        }

        None
    }

    fn caret_movement(
        &self,
        caret: CaretPosition,
        movement: TextMovement,
        vertical_navigation_x: Option<Pixels>,
    ) -> CaretMovement {
        let direction = match (movement.direction, movement.boundary) {
            (Direction::Left, Boundary::Cluster) => Some(VisualDirection::Left),
            (Direction::Right, Boundary::Cluster) => Some(VisualDirection::Right),
            _ => None,
        };

        if let Some(direction) = direction {
            return CaretMovement {
                result: self
                    .adjacent_visual_caret(caret, direction)
                    .unwrap_or(caret),
                vertical_navigation_x: None,
            };
        }

        let CaretMovement {
            result: caret,
            vertical_navigation_x,
        } = self.inner.caret_movement(
            self.map.backend_caret(caret),
            movement,
            vertical_navigation_x,
        );

        CaretMovement {
            result: self.map.source_caret(caret),
            vertical_navigation_x,
        }
    }

    fn selection_from_pixel_point(
        &self,
        pixel_point: Point<Pixels>,
        line_height: Pixels,
        kind: TextSelectionKind,
    ) -> Range<usize> {
        self.map.source_range(
            self.inner
                .selection_from_pixel_point(pixel_point, line_height, kind),
        )
    }
}

struct PreparedBidiText {
    text: String,
    runs: Vec<TextRun>,
    run_sources: Vec<usize>,
    text_styles: Vec<InlineTextStyle>,
    inline_boxes: Vec<InlineBoxRequest>,
    map: SourceMap,
}

impl PreparedBidiText {
    fn remap(
        text: String,
        map: SourceMap,
        source_runs: &[TextRun],
        text_styles: &[InlineTextStyle],
        inline_boxes: &[InlineBoxRequest],
    ) -> Self {
        let (runs, run_sources) = map.remap_runs(&text, source_runs);

        Self {
            text,
            runs,
            run_sources,
            text_styles: text_styles
                .iter()
                .map(|style| InlineTextStyle {
                    range: map.backend_range(style.range.clone()),
                    ..style.clone()
                })
                .collect(),
            inline_boxes: inline_boxes
                .iter()
                .map(|inline_box| InlineBoxRequest {
                    index: map.backend_index(inline_box.index),
                    ..*inline_box
                })
                .collect(),
            map,
        }
    }
}

// Unicode controls: https://www.unicode.org/reports/tr9/#Directional_Formatting_Characters
// CSS mappings: https://www.w3.org/TR/css-writing-modes-4/#propdef-unicode-bidi
fn controls_for_scope(
    direction: ResolvedDirection,
    unicode_bidi: UnicodeBidi,
) -> Option<(&'static str, &'static str)> {
    let (ltr, rtl, close) = match unicode_bidi {
        UnicodeBidi::Normal => return None,

        UnicodeBidi::Embed => (
            "\u{202a}", // Left-to-Right Embedding.
            "\u{202b}", // Right-to-Left Embedding.
            "\u{202c}", // Pop Directional Formatting.
        ),

        UnicodeBidi::Isolate => (
            "\u{2066}", // Left-to-Right Isolate.
            "\u{2067}", // Right-to-Left Isolate.
            "\u{2069}", // Pop Directional Isolate.
        ),

        UnicodeBidi::BidiOverride => (
            "\u{202d}", // Left-to-Right Override.
            "\u{202e}", // Right-to-Left Override.
            "\u{202c}", // Pop Directional Formatting.
        ),

        UnicodeBidi::IsolateOverride => (
            "\u{2068}\u{202d}", // First Strong Isolate, then Left-to-Right Override.
            "\u{2068}\u{202e}", // First Strong Isolate, then Right-to-Left Override.
            "\u{202c}\u{2069}", // Pop Directional Formatting, then Pop Directional Isolate.
        ),

        // The first strong character determines the isolate's direction.
        UnicodeBidi::Plaintext => (
            "\u{2068}", // First Strong Isolate.
            "\u{2068}", // First Strong Isolate.
            "\u{2069}", // Pop Directional Isolate.
        ),
    };

    Some((if direction.is_rtl() { rtl } else { ltr }, close))
}

fn prepare_bidi_text(
    text: &str,
    runs: &[TextRun],
    text_styles: &[InlineTextStyle],
    inline_boxes: &[InlineBoxRequest],
    direction: ParagraphDirection,
    unicode_bidi: UnicodeBidi,
    bidi_scopes: &[InlineBidiScope],
) -> PreparedBidiText {
    // Declaration order breaks ties between insertions at the same byte offset.
    #[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
    enum InsertionPhase {
        CloseBeforeOpen,
        Open,
        CloseAfterOpen,
    }

    let root_direction = match direction {
        ParagraphDirection::Auto => None,
        ParagraphDirection::LeftToRight => Some(ResolvedDirection::LeftToRight),
        ParagraphDirection::RightToLeft => Some(ResolvedDirection::RightToLeft),
    };

    let root_scope = root_direction.map(|direction| InlineBidiScope {
        range: 0..text.len(),
        direction,
        // Follow the CSS rule for a block container's root inline box and apply only the override.
        unicode_bidi: match unicode_bidi {
            UnicodeBidi::IsolateOverride => UnicodeBidi::BidiOverride,
            mode => mode,
        },
    });

    // Opens nest outermost first.
    let mut insertions = root_scope
        .iter()
        .chain(
            bidi_scopes
                .iter()
                .filter(|scope| text.contains_range(&scope.range)),
        )
        .enumerate()
        .filter_map(|(scope_idx, scope)| {
            controls_for_scope(scope.direction, scope.unicode_bidi)
                .map(|controls| (scope_idx, &scope.range, controls))
        })
        .flat_map(|(scope_idx, range, (open, close))| {
            let closing_phase = if range.end == text.len() || range.is_empty() {
                InsertionPhase::CloseAfterOpen
            } else {
                InsertionPhase::CloseBeforeOpen
            };

            let closing_order = if range.is_empty() && range.end < text.len() {
                scope_idx
            } else {
                usize::MAX - scope_idx
            };

            [
                (
                    range.start,
                    InsertionPhase::Open,
                    Reverse(range.end),
                    scope_idx,
                    open,
                ),
                (
                    range.end,
                    closing_phase,
                    Reverse(range.start),
                    closing_order,
                    close,
                ),
            ]
        })
        .collect::<Vec<_>>();

    insertions.sort_by_key(|insertion| (insertion.0, insertion.1, insertion.2, insertion.3));

    let mut prepared = match root_direction {
        Some(ResolvedDirection::LeftToRight) => "\u{200e}",
        Some(ResolvedDirection::RightToLeft) => "\u{200f}",
        None => "",
    }
    .to_owned();

    let mut map = SourceMap::from_byte_len(0);
    map.source_to_backend[0] = prepared.len();
    map.backend_to_source.resize(prepared.len() + 1, 0);

    let mut source_start = 0;

    let end = (
        text.len(),
        InsertionPhase::CloseAfterOpen,
        Reverse(0),
        0,
        "",
    );

    for (source_idx, phase, _boundary, _order, control) in
        insertions.into_iter().chain(std::iter::once(end))
    {
        let backend_start = prepared.len();
        prepared.push_str(&text[source_start..source_idx]);

        map.source_to_backend
            .extend(backend_start + 1..=prepared.len());

        map.backend_to_source.extend(source_start + 1..=source_idx);
        prepared.push_str(control);

        map.backend_to_source
            .extend(std::iter::repeat_n(source_idx, control.len()));

        if phase != InsertionPhase::CloseAfterOpen {
            map.source_to_backend[source_idx] = prepared.len();
        }

        source_start = source_idx;
    }

    PreparedBidiText::remap(prepared, map, runs, text_styles, inline_boxes)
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
    text_styles: &'a [InlineTextStyle],
    line_height: Pixels,
    text_metrics: InlineTextMetrics,
    bidi_scopes: &'a [InlineBidiScope],
}

#[derive(Clone)]
struct ParleyLayoutResult {
    layout: LineLayout,
    inline_lines: Vec<InlineVisualLine>,
    inline_boxes: Vec<PositionedInlineBox>,
    size: Size<Pixels>,
}

impl ParleyLayoutResult {
    fn apply_source_runs(&mut self, runs: &[TextRun], sources: &[usize]) {
        for fragment in &mut self.layout.paint_fragments {
            fragment.source_run = sources[fragment.source_run];
            fragment.style = PaintStyle::from(&runs[fragment.source_run]);
        }
    }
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

#[derive(Clone, Debug)]
struct ParleyLayout {
    layout: Layout<ParleyBrush>,
    inline_lines: Vec<InlineVisualLine>,
    text: Arc<str>,
    min_content_width: OnceLock<Pixels>,
    caret_stops: OnceLock<ParleyCaretStops>,
    graphemes: OnceLock<Vec<std::ops::Range<usize>>>,
}

#[derive(Clone, Copy, Debug)]
struct ParleyCaretStop {
    caret: CaretPosition,
    block: f64,
    inline: f64,
}

trait IntoAffinity<T> {
    fn into_affinity(self) -> T;
}

impl IntoAffinity<Affinity> for CaretAffinity {
    fn into_affinity(self) -> Affinity {
        match self {
            Self::Downstream => Affinity::Downstream,
            Self::Upstream => Affinity::Upstream,
        }
    }
}

impl IntoAffinity<CaretAffinity> for Affinity {
    fn into_affinity(self) -> CaretAffinity {
        match self {
            Self::Downstream => CaretAffinity::Downstream,
            Self::Upstream => CaretAffinity::Upstream,
        }
    }
}

#[derive(Clone, Debug)]
struct ParleyCaretStops {
    stops: Vec<ParleyCaretStop>,
    indices: HashMap<CaretPosition, usize>,
}

struct ParleyClusterGeometry {
    text_range: Range<usize>,
    bounds: Bounds<Pixels>,
    line_index: usize,
}

fn visit_line_clusters(
    line: Line<'_, ParleyBrush>,
    mut visit: impl FnMut(Cluster<'_, ParleyBrush>, Range<f32>),
) {
    let mut previous_run_index = None;

    for item in line.items() {
        let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
            continue;
        };

        let run = glyph_run.run();

        if previous_run_index == Some(run.index()) {
            continue;
        }

        previous_run_index = Some(run.index());
        let mut inline = glyph_run.offset();

        for cluster in run.visual_clusters() {
            let advance = inline..inline + cluster.advance();
            inline = advance.end;
            visit(cluster, advance);
        }
    }
}

impl ParleyLayout {
    fn new(
        layout: Layout<ParleyBrush>,
        text: Arc<str>,
        inline_lines: Vec<InlineVisualLine>,
    ) -> Self {
        Self {
            layout,
            inline_lines,
            text,
            min_content_width: OnceLock::new(),
            caret_stops: OnceLock::new(),
            graphemes: OnceLock::new(),
        }
    }

    fn graphemes(&self) -> &[Range<usize>] {
        self.graphemes.get_or_init(|| {
            self.text
                .grapheme_indices(true)
                .map(|(start, grapheme)| start..start + grapheme.len())
                .collect()
        })
    }

    fn caret_position(cursor: Cursor) -> CaretPosition {
        let gpui_affinity = cursor.affinity().into_affinity();
        CaretPosition {
            index: cursor.index(),
            affinity: gpui_affinity,
        }
    }

    fn cursor(&self, caret: CaretPosition) -> Cursor {
        let parley_affinity = caret.affinity.into_affinity();
        Cursor::from_byte_index(&self.layout, caret.index, parley_affinity)
    }

    fn cursor_position(layout: &Layout<ParleyBrush>, cursor: Cursor) -> (f64, f64) {
        let geometry = cursor.geometry(layout, 0.0);
        (geometry.y0, geometry.x0)
    }

    fn collect_caret_stops(
        layout: &Layout<ParleyBrush>,
        text_len: usize,
        graphemes: &[std::ops::Range<usize>],
    ) -> ParleyCaretStops {
        let mut stops = Vec::with_capacity((graphemes.len() + 2) * 2);
        let mut indices = HashMap::with_capacity((graphemes.len() + 2) * 2);
        let grapheme_boundaries = std::iter::once(0)
            .chain(graphemes.iter().map(|range| range.end))
            .collect::<HashSet<_>>();

        for line in layout.lines() {
            let block = f64::from(line.metrics().block_min_coord);
            visit_line_clusters(line, |cluster, advance| {
                let range = cluster.text_range();
                let (left, right) = if cluster.is_rtl() {
                    (
                        CaretPosition {
                            index: range.end,
                            affinity: CaretAffinity::Upstream,
                        },
                        CaretPosition {
                            index: range.start,
                            affinity: CaretAffinity::Downstream,
                        },
                    )
                } else {
                    (
                        CaretPosition {
                            index: range.start,
                            affinity: CaretAffinity::Downstream,
                        },
                        CaretPosition {
                            index: range.end,
                            affinity: CaretAffinity::Upstream,
                        },
                    )
                };

                for (caret, inline) in [(left, advance.start), (right, advance.end)] {
                    if grapheme_boundaries.contains(&caret.index) {
                        Self::push_caret_stop(
                            &mut stops,
                            &mut indices,
                            caret,
                            block,
                            f64::from(inline),
                        );
                    }
                }
            });
        }

        if stops.is_empty() {
            let cursor = Cursor::from_byte_index(layout, text_len, Affinity::Upstream);
            let (block, inline) = Self::cursor_position(layout, cursor);
            Self::push_caret_stop(
                &mut stops,
                &mut indices,
                Self::caret_position(cursor),
                block,
                inline,
            );
        }

        ParleyCaretStops { stops, indices }
    }

    fn push_caret_stop(
        stops: &mut Vec<ParleyCaretStop>,
        indices: &mut HashMap<CaretPosition, usize>,
        caret: CaretPosition,
        block: f64,
        inline: f64,
    ) {
        if stops.last().is_some_and(|stop| {
            Self::same_coordinate(stop.block, block) && Self::same_coordinate(stop.inline, inline)
        }) {
            indices.insert(caret, stops.len() - 1);

            return;
        }

        indices.insert(caret, stops.len());
        stops.push(ParleyCaretStop {
            caret,
            block,
            inline,
        });
    }

    fn same_coordinate(left: f64, right: f64) -> bool {
        let scale = 1.0 + left.abs().max(right.abs());

        (left - right).abs() <= f64::from(f32::EPSILON) * scale * 4.0
    }

    fn caret_stop_index(&self, caret: CaretPosition) -> Option<usize> {
        let stops = self.caret_stops.get_or_init(|| {
            Self::collect_caret_stops(&self.layout, self.text.len(), self.graphemes())
        });
        if let Some(idx) = stops.indices.get(&caret).copied() {
            return Some(idx);
        }

        let cursor = self.cursor(caret);
        if let Some(idx) = stops.indices.get(&Self::caret_position(cursor)).copied() {
            return Some(idx);
        }

        let (block, inline) = Self::cursor_position(&self.layout, cursor);

        let search = stops.stops.binary_search_by(|stop| {
            stop.block
                .total_cmp(&block)
                .then_with(|| stop.inline.total_cmp(&inline))
        });

        search.ok().or_else(|| {
            let insertion_idx = search.unwrap_err();
            [insertion_idx.checked_sub(1), Some(insertion_idx)]
                .into_iter()
                .flatten()
                .find(|idx| {
                    stops.stops.get(*idx).is_some_and(|stop| {
                        Self::same_coordinate(stop.block, block)
                            && Self::same_coordinate(stop.inline, inline)
                    })
                })
        })
    }

    fn adjacent_caret_stop(
        &self,
        caret: CaretPosition,
        direction: VisualDirection,
    ) -> Option<ParleyCaretStop> {
        let index = self.caret_stop_index(caret)?;
        let caret_stops = self.caret_stops.get()?;

        match direction {
            VisualDirection::Left => index
                .checked_sub(1)
                .and_then(|index| caret_stops.stops.get(index)),
            VisualDirection::Right => caret_stops.stops.get(index + 1),
        }
        .copied()
    }

    fn native_y_for_line(&self, line_index: usize) -> f32 {
        self.layout
            .get(line_index)
            .map(|line| {
                let metrics = line.metrics();
                (metrics.block_min_coord + metrics.block_max_coord) * 0.5
            })
            .unwrap_or_else(|| self.layout.height())
    }

    fn line_index_from_point(point: Point<Pixels>, line_height: Pixels) -> usize {
        if line_height > Pixels::ZERO && point.y >= Pixels::ZERO {
            (point.y / line_height) as usize
        } else {
            0
        }
    }

    fn line_index_at_block(&self, block: f32) -> usize {
        self.layout
            .lines()
            .position(|line| {
                let metrics = line.metrics();

                block >= metrics.block_min_coord && block < metrics.block_max_coord
            })
            .unwrap_or_else(|| self.layout.len().saturating_sub(1))
    }

    fn inline_cluster_geometry(&self) -> Vec<ParleyClusterGeometry> {
        let mut geometries = Vec::new();

        for (line_index, line) in self.layout.lines().enumerate() {
            let Some(inline_line) = self.inline_lines.get(line_index).copied() else {
                continue;
            };
            visit_line_clusters(line, |cluster, advance| {
                let left = px(advance.start);
                let right = px(advance.end);

                if right > left {
                    geometries.push(ParleyClusterGeometry {
                        text_range: cluster.text_range(),
                        bounds: Bounds::new(
                            point(left, inline_line.origin.y),
                            size(right - left, inline_line.size.height),
                        ),
                        line_index,
                    });
                }
            });
        }

        geometries
    }

    fn append_inline_geometry(
        output: &mut Vec<InlineRangeGeometry>,
        geometry: &ParleyClusterGeometry,
    ) {
        if let Some(previous) = output.last_mut()
            && previous.visual_line_index == geometry.line_index
            && previous.bounds.origin.y == geometry.bounds.origin.y
            && previous.bounds.size.height == geometry.bounds.size.height
            && geometry.bounds.origin.x <= previous.bounds.right()
        {
            previous.bounds = previous.bounds.union(&geometry.bounds);

            return;
        }

        output.push(InlineRangeGeometry {
            bounds: geometry.bounds,
            visual_line_index: geometry.line_index,
        });
    }
}

impl PlatformTextLayout for ParleyLayout {
    fn len(&self) -> usize {
        self.text.len()
    }

    fn line_count(&self) -> usize {
        self.layout.len()
    }

    fn size(&self) -> Size<Pixels> {
        let width = if self.text.is_empty() && self.layout.inline_boxes().len() == 0 {
            Pixels::ZERO
        } else {
            px(self.layout.width())
        };

        size(width, px(self.layout.height()))
    }

    fn min_content_width(&self) -> Pixels {
        *self
            .min_content_width
            .get_or_init(|| px(self.layout.calculate_content_widths().min))
    }

    fn byte_index_from_pixel_point(
        &self,
        pixel_point: gpui::Point<Pixels>,
        line_height: Pixels,
    ) -> std::result::Result<usize, usize> {
        let closest = self
            .caret_from_pixel_point(pixel_point, line_height)
            .map_err(|caret| caret.index)?
            .index;

        Cluster::from_point(
            &self.layout,
            pixel_point.x.into(),
            self.native_y_for_line(Self::line_index_from_point(pixel_point, line_height)),
        )
        .map(|(cluster, _)| cluster.text_range().start)
        .ok_or(closest)
    }

    fn caret_from_pixel_point(
        &self,
        pixel_point: gpui::Point<Pixels>,
        line_height: Pixels,
    ) -> std::result::Result<CaretPosition, CaretPosition> {
        let line_index = Self::line_index_from_point(pixel_point, line_height);

        let caret = Self::caret_position(Cursor::from_point(
            &self.layout,
            pixel_point.x.into(),
            self.native_y_for_line(line_index),
        ));

        if self.text.is_empty() {
            return Err(caret);
        }

        let Some(line) = self.layout.get(line_index) else {
            return Err(caret);
        };

        let metrics = line.metrics();
        let left = metrics.inline_min_coord + metrics.offset;
        let right = left + metrics.advance;

        if pixel_point.y >= Pixels::ZERO
            && line_height > Pixels::ZERO
            && f32::from(pixel_point.x) >= left
            && f32::from(pixel_point.x) < right
        {
            Ok(caret)
        } else {
            Err(caret)
        }
    }

    fn caret_bounds(&self, caret: CaretPosition, line_height: Pixels) -> Option<Bounds<Pixels>> {
        if caret.index > self.len() {
            return None;
        }

        if self.text.is_empty() && self.layout.inline_boxes().len() == 0 {
            return Some(Bounds::new(
                point(self.inline_lines[0].origin.x, Pixels::ZERO),
                size(Pixels::ZERO, line_height),
            ));
        }

        let cursor = self.cursor(caret);
        let geometry = cursor.geometry(&self.layout, 0.0);
        let line_index = self.line_index_at_block(geometry.y0 as f32);

        Some(Bounds::from_corners(
            point(px(geometry.x0 as f32), line_height * line_index),
            point(px(geometry.x1 as f32), line_height * (line_index + 1)),
        ))
    }

    fn normalized_caret(&self, caret: CaretPosition) -> CaretPosition {
        Self::caret_position(self.cursor(caret))
    }

    fn adjacent_visual_caret(
        &self,
        caret: CaretPosition,
        direction: VisualDirection,
    ) -> Option<CaretPosition> {
        if self.text.is_empty() && self.layout.inline_boxes().len() == 0 {
            return None;
        }

        self.adjacent_caret_stop(caret, direction)
            .map(|stop| stop.caret)
    }

    fn selection_bounds(
        &self,
        byte_range: std::ops::Range<usize>,
        line_height: Pixels,
    ) -> Vec<Bounds<Pixels>> {
        let anchor = Cursor::from_byte_index(&self.layout, byte_range.start, Affinity::Downstream);
        let focus = Cursor::from_byte_index(&self.layout, byte_range.end, Affinity::Upstream);
        Selection::new(anchor, focus)
            .geometry(&self.layout)
            .into_iter()
            .map(|(geometry, line_index)| {
                Bounds::from_corners(
                    point(px(geometry.x0 as f32), line_height * line_index),
                    point(px(geometry.x1 as f32), line_height * (line_index + 1)),
                )
            })
            .collect()
    }

    fn inline_geometry(&self, range: std::ops::Range<usize>) -> Option<Vec<InlineRangeGeometry>> {
        if range.is_empty() {
            return None;
        }

        Some(
            self.inline_geometry_for_ranges(std::slice::from_ref(&range))
                .pop()
                .unwrap(),
        )
    }

    fn inline_geometry_for_ranges(&self, ranges: &[Range<usize>]) -> Vec<Vec<InlineRangeGeometry>> {
        let geometries = self.inline_cluster_geometry();
        let mut owners = vec![Vec::new(); geometries.len()];
        let mut geometry_order = (0..geometries.len()).collect::<Vec<_>>();
        geometry_order.sort_unstable_by_key(|idx| geometries[*idx].text_range.start);

        let mut range_order = (0..ranges.len())
            .filter(|idx| !ranges[*idx].is_empty())
            .collect::<Vec<_>>();
        range_order.sort_unstable_by_key(|idx| ranges[*idx].start);

        let mut active_ranges: Vec<usize> = Vec::new();
        let mut next_range = 0;

        for geometry_idx in geometry_order {
            let text_range = &geometries[geometry_idx].text_range;
            active_ranges.retain(|range_idx| ranges[*range_idx].end > text_range.start);

            while let Some(range_idx) = range_order.get(next_range).copied()
                && ranges[range_idx].start < text_range.end
            {
                if ranges[range_idx].end > text_range.start {
                    active_ranges.push(range_idx);
                }

                next_range += 1;
            }

            owners[geometry_idx].extend(active_ranges.iter().copied());
        }

        let mut output = vec![Vec::new(); ranges.len()];

        for (geometry, owners) in geometries.iter().zip(owners) {
            for range_idx in owners {
                Self::append_inline_geometry(&mut output[range_idx], geometry);
            }
        }

        output
    }

    fn logical_cluster_before(&self, caret: CaretPosition) -> Option<std::ops::Range<usize>> {
        self.graphemes()
            .iter()
            .rev()
            .find(|range| range.start < caret.index)
            .cloned()
    }

    fn logical_cluster_after(&self, caret: CaretPosition) -> Option<std::ops::Range<usize>> {
        self.graphemes()
            .iter()
            .find(|range| range.end > caret.index)
            .cloned()
    }

    fn caret_movement(
        &self,
        caret: CaretPosition,
        movement: TextMovement,
        vertical_navigation_x: Option<Pixels>,
    ) -> CaretMovement {
        let cursor = self.cursor(caret);
        let moved = match (movement.direction, movement.boundary) {
            (Direction::Left | Direction::Right, Boundary::Cluster) => {
                let direction = if movement.direction == Direction::Left {
                    VisualDirection::Left
                } else {
                    VisualDirection::Right
                };

                return CaretMovement {
                    result: self
                        .adjacent_visual_caret(caret, direction)
                        .unwrap_or(caret),
                    vertical_navigation_x: None,
                };
            }
            (Direction::Left, Boundary::Word) => cursor.previous_visual_word(&self.layout),
            (Direction::Right, Boundary::Word) => cursor.next_visual_word(&self.layout),
            (Direction::Start, Boundary::VisualLine) => Selection::from(cursor)
                .line_start(&self.layout, false)
                .focus(),
            (Direction::End, Boundary::VisualLine) => Selection::from(cursor)
                .line_end(&self.layout, false)
                .focus(),
            (Direction::Start, Boundary::HardLine) => Selection::from(cursor)
                .hard_line_start(&self.layout, false)
                .focus(),
            (Direction::End, Boundary::HardLine) => Selection::from(cursor)
                .hard_line_end(&self.layout, false)
                .focus(),
            (Direction::Start | Direction::End, Boundary::Document) => {
                let delta = if movement.direction == Direction::Start {
                    isize::MIN
                } else {
                    isize::MAX
                };

                Selection::from(cursor)
                    .move_lines(&self.layout, delta, false)
                    .focus()
            }
            (Direction::Up | Direction::Down, Boundary::VisualLine) => {
                let delta = if movement.direction == Direction::Up {
                    -1
                } else {
                    1
                };

                let geometry = cursor.geometry(&self.layout, 0.0);
                let line_index = self.line_index_at_block(geometry.y0 as f32);
                let target_ix = line_index
                    .checked_add_signed(delta)
                    .filter(|&target_ix| self.layout.get(target_ix).is_some());
                let Some(target_ix) = target_ix else {
                    let selection = Selection::from(cursor);
                    let moved = if delta < 0 {
                        selection.previous_line(&self.layout, false)
                    } else {
                        selection.next_line(&self.layout, false)
                    };

                    return CaretMovement {
                        result: Self::caret_position(moved.focus()),
                        vertical_navigation_x,
                    };
                };

                let x = vertical_navigation_x
                    .map_or_else(|| cursor.geometry(&self.layout, 0.0).x0 as f32, f32::from);
                let moved = Cursor::from_point(&self.layout, x, self.native_y_for_line(target_ix));
                return CaretMovement {
                    result: Self::caret_position(moved),
                    vertical_navigation_x: Some(px(x)),
                };
            }
            _ => cursor,
        };

        CaretMovement {
            result: Self::caret_position(moved),
            vertical_navigation_x: None,
        }
    }

    fn selection_from_pixel_point(
        &self,
        pixel_point: gpui::Point<Pixels>,
        line_height: Pixels,
        kind: TextSelectionKind,
    ) -> std::ops::Range<usize> {
        let line_index = Self::line_index_from_point(pixel_point, line_height);

        let y = self.native_y_for_line(line_index);
        match kind {
            TextSelectionKind::Word => {
                Selection::word_from_point(&self.layout, pixel_point.x.into(), y)
            }
            TextSelectionKind::VisualLine => {
                Selection::line_from_point(&self.layout, pixel_point.x.into(), y)
            }
            TextSelectionKind::HardLine => {
                Selection::hard_line_from_point(&self.layout, pixel_point.x.into(), y)
            }
        }
        .text_range()
    }
}

impl ParleyState {
    fn new() -> Self {
        Self {
            font_context: empty_font_context(),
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

    fn face_families<'a>(&'a self, name: &'a str) -> impl Iterator<Item = FontFamilyName<'a>> {
        let is_system_font = name == ".SystemUIFont";

        let family = if is_system_font {
            self.system_fallback_family.as_deref()
        } else {
            Some(name)
        };

        is_system_font
            .then_some(FontFamilyName::Generic(GenericFamily::SystemUi))
            .into_iter()
            .chain(family.map(|family| FontFamilyName::Named(Cow::Borrowed(family))))
    }

    fn font_families<'a>(
        &'a self,
        descriptor: &'a Font,
    ) -> impl Iterator<Item = FontFamilyName<'a>> {
        std::iter::once(descriptor.family.as_ref())
            .chain(
                descriptor
                    .fallbacks
                    .iter()
                    .flat_map(|fallbacks| fallbacks.fallback_list().iter().map(String::as_str)),
            )
            .flat_map(|name| self.face_families(name))
    }

    fn resolve_canonical_font(&self, descriptor: &Font) -> Result<FontId> {
        let families = self
            .font_families(descriptor)
            .chain(
                self.fallback_families
                    .iter()
                    .flat_map(|name| self.face_families(name)),
            )
            .collect::<Vec<_>>();

        let resolved = {
            let mut state = self.parley.lock();

            resolve_face(&mut state.font_context, &families, descriptor)
                .with_context(|| format!("Fontique could not resolve '{}'", descriptor.family))?
        };

        self.font_instances.write().intern_synthesized(
            resolved.blob,
            resolved.index,
            resolved.synthesis,
        )
    }

    fn parley_layout(&self, params: ParleyLayoutParams<'_>) -> Result<ParleyLayoutResult> {
        let request = params.text;
        let (inline_boxes, text_styles, bidi_scopes) = params
            .inline
            .as_ref()
            .map_or((&[][..], &[][..], &[][..]), |inline| {
                (inline.boxes, inline.text_styles, inline.bidi_scopes)
            });

        // Parley 0.11 resolves one base direction per layout, including across newlines.
        if !request.text.chars().any(is_paragraph_separator) {
            return self.parley_paragraph_layout(params);
        }

        let TextLayoutRequest {
            text,
            font_size,
            runs,
            options,
        } = request;
        let run_ranges = run_ranges(runs);

        let mut paragraphs = Vec::new();
        let mut visual_lines = Vec::new();
        let mut paint_fragments = Vec::new();
        let mut inline_lines = Vec::new();
        let mut positioned_inline_boxes = Vec::new();

        let mut document_size = Size::<Pixels>::default();
        let mut width = Pixels::ZERO;
        let mut ascent = Pixels::ZERO;
        let mut descent = Pixels::ZERO;

        for source in paragraph_ranges(text) {
            let first_run = run_ranges.partition_point(|range| range.end <= source.content.start);
            let (mut paragraph_run_sources, mut paragraph_runs): (Vec<_>, Vec<_>) = run_ranges
                .iter()
                .enumerate()
                .skip(first_run)
                .take_while(|(_idx, range)| range.start < source.content.end)
                .filter_map(|(idx, range)| {
                    let local = local_range(range, &source.content)?;

                    Some((
                        idx,
                        TextRun {
                            len: local.len(),
                            ..runs[idx].clone()
                        },
                    ))
                })
                .unzip();
            let first_style =
                text_styles.partition_point(|style| style.range.end <= source.content.start);
            let mut paragraph_styles = text_styles[first_style..]
                .iter()
                .take_while(|style| style.range.start < source.content.end)
                .filter_map(|style| {
                    let range = local_range(&style.range, &source.content)?;

                    Some(InlineTextStyle {
                        range,
                        ..style.clone()
                    })
                })
                .collect::<Vec<_>>();

            if source.content.is_empty() {
                if let Some(run) = runs.get(first_run.min(runs.len().saturating_sub(1))) {
                    paragraph_run_sources.push(first_run.min(runs.len().saturating_sub(1)));
                    paragraph_runs.push(TextRun {
                        len: 0,
                        ..run.clone()
                    });
                }

                let style_idx = source.content.start.min(text.len().saturating_sub(1));
                paragraph_styles.extend(
                    text_styles
                        .iter()
                        .filter(|style| style.range.contains(&style_idx))
                        .map(|style| InlineTextStyle {
                            range: 0..0,
                            ..style.clone()
                        }),
                );
            }

            let first_box =
                inline_boxes.partition_point(|inline_box| inline_box.index < source.content.start);
            let paragraph_boxes = inline_boxes[first_box..]
                .iter()
                .take_while(|inline_box| {
                    inline_box.index < source.separator.end
                        || source.separator.is_empty() && inline_box.index == text.len()
                })
                .map(|inline_box| InlineBoxRequest {
                    index: inline_box.index.min(source.content.end) - source.content.start,
                    ..*inline_box
                })
                .collect::<Vec<_>>();
            let paragraph_bidi_scopes = bidi_scopes
                .iter()
                .filter_map(|scope| {
                    local_range(&scope.range, &source.content).map(|range| InlineBidiScope {
                        range,
                        direction: scope.direction,
                        unicode_bidi: scope.unicode_bidi,
                    })
                })
                .collect::<Vec<_>>();
            let mut result = self.parley_paragraph_layout(ParleyLayoutParams {
                text: TextLayoutRequest {
                    text: &text[source.content.clone()],
                    runs: &paragraph_runs,
                    options: TextLayoutOptions {
                        // Clamping stops soft wrapping after the budget, but preserves hard breaks.
                        line_clamp: options
                            .line_clamp
                            .map(|count| count.saturating_sub(visual_lines.len())),
                        ..options
                    },
                    ..request
                },
                inline: params
                    .inline
                    .as_ref()
                    .map(|inline| ParleyInlineLayoutParams {
                        boxes: &paragraph_boxes,
                        text_styles: &paragraph_styles,
                        bidi_scopes: &paragraph_bidi_scopes,
                        ..*inline
                    }),
            })?;

            for fragment in &mut result.layout.paint_fragments {
                fragment.source_run = paragraph_run_sources[fragment.source_run];
            }

            let first_line = visual_lines.len();
            let first_fragment = paint_fragments.len();
            let block_offset = document_size.height;

            for line in &mut result.layout.visual_lines {
                line.text_range.start += source.content.start;
                line.text_range.end += source.content.start;
                line.paint_fragment_range.start += first_fragment;
                line.paint_fragment_range.end += first_fragment;
            }

            if let Some(line) = result.layout.visual_lines.last_mut() {
                // Keep separators in document indices without adding native trailing rows.
                line.text_range.end = source.separator.end;
            }

            for line in &mut result.inline_lines {
                line.origin.y += block_offset;
            }

            for inline_box in &mut result.inline_boxes {
                inline_box.line_index += first_line;
                inline_box.bounds.origin.y += block_offset;
            }

            width = width.max(result.layout.width);
            ascent = ascent.max(result.layout.ascent);
            descent = descent.max(result.layout.descent);
            document_size.width = document_size.width.max(result.size.width);
            document_size.height += result.size.height;

            let last_line = result.inline_lines.last().unwrap();
            let newline_width = (result.layout.ascent + result.layout.descent) * 0.25;
            let newline = if result.layout.visual_lines[0].direction.is_rtl() {
                last_line.origin.x - newline_width..last_line.origin.x
            } else {
                let newline_x = last_line.origin.x + last_line.size.width;

                newline_x..newline_x + newline_width
            };

            paragraphs.push(ParagraphLayout {
                source,
                first_line,
                block_offset,
                native: result.layout.platform_layout,
                newline,
            });
            visual_lines.extend(result.layout.visual_lines);
            paint_fragments.extend(result.layout.paint_fragments);
            inline_lines.extend(result.inline_lines);
            positioned_inline_boxes.extend(result.inline_boxes);
        }

        let platform_layout = ParleyDocumentLayout::new(paragraphs, text, document_size);

        Ok(ParleyLayoutResult {
            layout: LineLayout {
                font_size,
                width,
                ascent,
                descent,
                visual_lines: visual_lines.into_iter().collect(),
                paint_fragments,
                len: text.len(),
                platform_layout: std::sync::Arc::new(platform_layout),
            },
            inline_lines,
            inline_boxes: positioned_inline_boxes,
            size: document_size,
        })
    }

    fn parley_paragraph_layout(
        &self,
        params: ParleyLayoutParams<'_>,
    ) -> Result<ParleyLayoutResult> {
        let request = params.text;
        let (inline_boxes, text_styles, line_height, inline_text_metrics, bidi_scopes) =
            match params.inline.as_ref() {
                Some(inline) => (
                    inline.boxes,
                    inline.text_styles,
                    Some(inline.line_height),
                    Some(inline.text_metrics),
                    inline.bidi_scopes,
                ),
                None => (&[][..], &[][..], None, None, &[][..]),
            };

        let TextLayoutRequest {
            text,
            font_size,
            runs,
            options,
        } = request;
        let TextLayoutOptions {
            wrap_width,
            line_clamp,
            text_align,
            alignment_width,
            direction,
            unicode_bidi,
        } = options;
        let wrap = (wrap_width.is_some() || line_clamp.is_some())
            .then_some((wrap_width.unwrap_or(Pixels::MAX), line_clamp));
        let source_text_len = text.len();
        let source_runs = runs;
        let prepared = prepare_bidi_text(
            text,
            runs,
            text_styles,
            inline_boxes,
            direction,
            unicode_bidi,
            bidi_scopes,
        );
        let text = prepared.text.as_str();
        let runs = prepared.runs.as_slice();
        let text_styles = prepared.text_styles.as_slice();
        let inline_boxes = prepared.inline_boxes.as_slice();
        let run_ranges = run_ranges(runs);
        let line_height = if text.is_empty() {
            text_styles
                .last()
                .map(|style| style.line_height)
                .or(line_height)
        } else {
            line_height
        };
        let paragraph_text: Arc<str> = text.into();
        let cache_key = ParagraphCacheKey {
            font_generation: self.font_generation.load(Ordering::Acquire),
            text: paragraph_text.clone(),
            font_size,
            runs: runs.iter().map(ParleyShapingRun::from).collect(),
            inline_boxes: inline_boxes.to_vec(),
            text_styles: text_styles.to_vec(),
            line_height,
        };
        let result_cache_key = ParagraphResultCacheKey {
            paragraph: cache_key.clone(),
            source_map: prepared.map.clone(),
            wrap,
            inline_text_metrics,
            text_align,
            alignment_width,
        };

        if let Some(mut result) = self.paragraph_result_cache.lock().get(&result_cache_key) {
            result.apply_source_runs(source_runs, &prepared.run_sources);

            return Ok(result);
        }

        let mut layout = if let Some(layout) = self.paragraph_cache.lock().get(&cache_key) {
            layout
        } else {
            let family_lists =
                runs.iter()
                    .map(|run| {
                        self.font_families(&run.font)
                            .chain(self.fallback_families.iter().map(|family| {
                                FontFamilyName::Named(Cow::Borrowed(family.as_str()))
                            }))
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>();
            let feature_lists = runs
                .iter()
                .map(|run| {
                    let descriptor = &run.font;
                    descriptor
                        .features
                        .tag_value_list()
                        .iter()
                        .map(|(tag, value)| {
                            let tag = Tag::parse(tag)
                                .with_context(|| format!("invalid OpenType feature tag '{tag}'"))?;
                            let value = (*value).try_into().with_context(|| {
                                format!("OpenType feature '{tag}' value is larger than u16")
                            })?;

                            Ok(FontFeature::new(tag, value))
                        })
                        .collect::<Result<Vec<_>>>()
                })
                .collect::<Result<Vec<_>>>()?;
            let inline_optical_settings = self.automatic_optical_sizing.then(|| {
                text_styles
                    .iter()
                    .map(|style| {
                        [ParleyFontVariation::new(
                            Tag::new(b"opsz"),
                            f32::from(style.font_size),
                        )]
                    })
                    .collect::<Vec<_>>()
            });

            let mut state = self.parley.lock();
            let ParleyState {
                font_context,
                layout_context,
            } = &mut *state;
            let mut builder = layout_context.ranged_builder(font_context, text, 1.0, false);
            builder.set_line_break_override(Some(CHROMIUM_LINE_BREAK_OVERRIDE));
            builder.push_default(StyleProperty::FontSize(f32::from(font_size)));

            let default_optical_settings = self.automatic_optical_sizing.then(|| {
                [ParleyFontVariation::new(
                    Tag::new(b"opsz"),
                    f32::from(font_size),
                )]
            });
            if let Some(settings) = &default_optical_settings {
                builder.push_default(StyleProperty::FontVariations(settings.as_slice().into()));
            }

            if let Some(line_height) = line_height {
                builder.push_default(StyleProperty::LineHeight(LineHeight::Absolute(f32::from(
                    line_height,
                ))));
            }

            let mut push_style = |property, range| {
                if text.is_empty() {
                    builder.push_default(property);
                } else {
                    builder.push(property, range);
                }
            };

            for (run_index, run) in runs.iter().enumerate() {
                let descriptor = &run.font;
                let range = run_ranges[run_index].clone();
                if range.is_empty() && !text.is_empty() {
                    continue;
                }

                for property in [
                    StyleProperty::FontFamily(FontFamily::from(family_lists[run_index].as_slice())),
                    StyleProperty::FontWeight(FontWeight::new(descriptor.weight.0)),
                    StyleProperty::FontWidth(parley::FontWidth::from_percentage(
                        descriptor.width.0,
                    )),
                    StyleProperty::FontStyle(match descriptor.style {
                        gpui::FontStyle::Normal => FontStyle::Normal,
                        gpui::FontStyle::Italic => FontStyle::Italic,
                        gpui::FontStyle::Oblique => FontStyle::Oblique(None),
                    }),
                    StyleProperty::Brush(ParleyBrush {
                        source_run: run_index,
                    }),
                ] {
                    push_style(property, range.clone());
                }

                if !feature_lists[run_index].is_empty() {
                    push_style(
                        StyleProperty::FontFeatures(FontFeatures::from(
                            feature_lists[run_index].as_slice(),
                        )),
                        range.clone(),
                    );
                }

                if let Some(letter_spacing) = run.letter_spacing {
                    push_style(
                        StyleProperty::LetterSpacing(f32::from(letter_spacing)),
                        range,
                    );
                }
            }

            for (style_idx, style) in text_styles.iter().enumerate() {
                push_style(
                    StyleProperty::FontSize(f32::from(style.font_size)),
                    style.range.clone(),
                );

                if let Some(settings) = &inline_optical_settings {
                    push_style(
                        StyleProperty::FontVariations(settings[style_idx].as_slice().into()),
                        style.range.clone(),
                    );
                }

                push_style(
                    StyleProperty::LineHeight(LineHeight::Absolute(f32::from(style.line_height))),
                    style.range.clone(),
                );
            }

            for inline_box in inline_boxes {
                if inline_box.index > text.len() || !text.is_char_boundary(inline_box.index) {
                    anyhow::bail!("inline box index does not align with the input text");
                }

                builder.push_inline_box(InlineBox {
                    id: inline_box.id,
                    kind: InlineBoxKind::InFlow,
                    index: inline_box.index,
                    width: f32::from(inline_box.size.width),
                    height: f32::from(inline_box.size.height),
                    baseline: None,
                    vertical_align: Default::default(),
                });
            }

            let layout = builder.build(text);
            self.paragraph_cache
                .lock()
                .insert(cache_key, layout.clone());

            layout
        };

        if let Some((wrap_width, max_lines)) = wrap {
            if let Some(max_lines) = max_lines {
                let mut breaker = layout.break_lines();
                breaker.state_mut().set_layout_max_advance(f32::MAX);
                breaker
                    .state_mut()
                    .set_line_max_advance(f32::from(wrap_width));

                for _ in 0..max_lines.saturating_sub(1) {
                    if breaker.break_next().is_none() {
                        break;
                    }
                }

                breaker.break_remaining(f32::MAX);
            } else {
                layout.break_all_lines(Some(f32::from(wrap_width)));
            }
        } else if let Some(alignment_width) = alignment_width {
            let mut breaker = layout.break_lines();
            breaker.state_mut().set_layout_max_advance(f32::INFINITY);
            breaker.state_mut().set_line_max_advance(f32::INFINITY);

            while breaker.break_next().is_some() {
                breaker.set_prior_line_width(f32::from(alignment_width));
            }

            breaker.finish();
        } else {
            layout.break_all_lines(None);
        }

        // Parley uses an unbounded line width for empty layouts. Align their empty
        // row here so centered and right-aligned carets stay inside the container.
        let empty_alignment = (text.is_empty() && inline_boxes.is_empty()).then(|| {
            let width = alignment_width
                .or_else(|| wrap.map(|(width, _max_lines)| width))
                .filter(|width| *width < Pixels::MAX)
                .unwrap_or_default();

            match text_align {
                TextAlign::Start if layout.is_rtl() => width,
                TextAlign::End if !layout.is_rtl() => width,
                TextAlign::Right => width,
                TextAlign::Center => width / 2.,
                _ => Pixels::ZERO,
            }
        });

        if empty_alignment.is_none() {
            let alignment = match text_align {
                TextAlign::Start => Alignment::Start,
                TextAlign::End => Alignment::End,
                TextAlign::Left => Alignment::Left,
                TextAlign::Center => Alignment::Center,
                TextAlign::Right => Alignment::Right,
            };

            layout.align(
                alignment,
                AlignmentOptions {
                    align_when_overflowing: true,
                    last_line_alignment: None,
                },
            );
        }

        let paragraph_direction = if layout.is_rtl() {
            ResolvedDirection::RightToLeft
        } else {
            ResolvedDirection::LeftToRight
        };
        let mut visual_lines = Vec::new();
        let mut paint_fragments = Vec::new();

        let mut positioned_inline_boxes = Vec::new();
        let mut inline_lines = Vec::new();
        let mut inline_line_metrics = Vec::new();
        let mut inline_text_bounds = Vec::new();

        let mut width = px(0.0);
        let mut ascent = px(0.0);
        let mut descent = px(0.0);

        for (line_index, line) in layout.lines().enumerate() {
            let fragment_start = paint_fragments.len();
            let metrics = *line.metrics();
            let line_x =
                empty_alignment.unwrap_or_else(|| px(metrics.inline_min_coord + metrics.offset));
            let line_advance = if empty_alignment.is_some() {
                Pixels::ZERO
            } else {
                px(metrics.advance)
            };

            let mut text_metrics = inline_text_metrics.unwrap_or_default();
            let leading =
                ((line_height.unwrap_or_default() - text_metrics.ascent - text_metrics.descent)
                    / 2.)
                    .max(Pixels::ZERO);

            let mut text_top = -text_metrics.ascent - leading;
            let mut text_bottom = text_metrics.descent + leading;

            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                    let PositionedLayoutItem::InlineBox(inline_box) = item else {
                        unreachable!();
                    };

                    positioned_inline_boxes.push(PositionedInlineBox {
                        id: inline_box.id,
                        line_index: line_index,
                        bounds: Bounds::new(
                            point(px(inline_box.x), px(inline_box.y)),
                            size(px(inline_box.width), px(inline_box.height)),
                        ),
                    });

                    continue;
                };

                let run = glyph_run.run();
                let normalized_coords = run
                    .normalized_coords()
                    .iter()
                    .map(|coord| NormalizedCoord::from_bits(coord.to_bits()))
                    .collect::<Vec<_>>();
                let shaping_variations = self
                    .automatic_optical_sizing
                    .then(|| [FontVariation::new(*b"opsz", run.font_size())]);

                let font_id = self.font_instances.write().intern(
                    run.font().data.clone(),
                    run.font().index,
                    &normalized_coords,
                    run.synthesis(),
                    shaping_variations.as_ref().map_or(&[], |settings| settings),
                )?;

                let baseline = glyph_run.baseline();
                let run_metrics = glyph_run.run().font_metrics();

                // Resolve leading from the input ranges. Parley 0.11 can report the
                // following style's line height in a shaped run's cached metrics.
                let range = run.text_range();
                let first_style =
                    text_styles.partition_point(|style| style.range.end <= range.start);
                let run_line_height = text_styles[first_style..]
                    .iter()
                    .take_while(|style| style.range.start < range.end)
                    .map(|style| f32::from(style.line_height))
                    .reduce(f32::max)
                    .unwrap_or_else(|| {
                        line_height.map(f32::from).unwrap_or(
                            run_metrics.ascent + run_metrics.descent + run_metrics.leading,
                        )
                    });

                let half_leading =
                    ((run_line_height - run_metrics.ascent - run_metrics.descent) / 2.).max(0.);

                text_metrics.ascent = text_metrics.ascent.max(px(run_metrics.ascent));
                text_metrics.descent = text_metrics.descent.max(px(run_metrics.descent));
                text_top = text_top.min(px(-run_metrics.ascent - half_leading));
                text_bottom = text_bottom.max(px(run_metrics.descent + half_leading));

                // Bidi preparation can add direction markers to an empty source string.
                if source_text_len == 0 {
                    continue;
                }

                let glyphs = {
                    let font_instances = self.font_instances.read();
                    let color_glyphs = font_instances
                        .get(font_id)
                        .context("canonical font missing after interning")?
                        .color_glyphs()?;
                    glyph_run
                        .positioned_glyphs()
                        .map(|glyph| {
                            let id = GlyphId(glyph.id);
                            ShapedGlyph {
                                id,
                                position: point(px(glyph.x) - line_x, px(glyph.y - baseline)),
                                is_emoji: color_glyphs
                                    .available_kinds(id)
                                    .any(|kind| self.color_glyph_formats.contains(&kind)),
                            }
                        })
                        .collect()
                };

                let start = px(glyph_run.offset()) - line_x;
                let source_run = glyph_run.style().brush.source_run;

                paint_fragments.push(PaintFragment {
                    source_run,
                    font_id,
                    font_size: px(run.font_size()),
                    glyphs,
                    x_range: start..start + px(glyph_run.advance()),
                    style: PaintStyle::default(),
                    // Parley reports font metrics y-up (an underline below the
                    // baseline is negative); gpui adds these to `baseline_y` in
                    // y-down space, so flip them.
                    underline_offset: Some(px(-run_metrics.underline_offset)),
                    strikethrough_offset: Some(px(-run_metrics.strikethrough_offset)),
                });
            }

            let parley_text_range = line.text_range();
            let text_range = prepared.map.source_range(
                parley_text_range.start.min(text.len())..parley_text_range.end.min(text.len()),
            );

            visual_lines.push(VisualLine {
                text_range,
                paint_fragment_range: fragment_start..paint_fragments.len(),
                advance_width: line_advance,
                offset: line_x,
                direction: paragraph_direction,
            });

            inline_lines.push(InlineVisualLine {
                origin: point(line_x, px(metrics.block_min_coord)),
                size: size(
                    line_advance,
                    px(metrics.block_max_coord - metrics.block_min_coord),
                ),
                baseline: px(metrics.baseline - metrics.block_min_coord),
            });

            inline_line_metrics.push(text_metrics);
            inline_text_bounds.push((text_top, text_bottom));

            width = width.max(line_advance);

            ascent = ascent.max(px(
                (metrics.baseline - metrics.content_block_min_coord).max(0.)
            ));

            descent = descent.max(px(
                (metrics.content_block_max_coord - metrics.baseline).max(0.)
            ));
        }

        if visual_lines.is_empty() {
            anyhow::bail!("Parley produced no line");
        }

        let mut size = size(px(layout.width()), px(layout.height()));

        if empty_alignment.is_some() {
            size.width = Pixels::ZERO;
        }

        if let (Some(text_metrics), Some(line_height)) = (inline_text_metrics, line_height) {
            align_inline_boxes(
                &mut inline_lines,
                &mut positioned_inline_boxes,
                &mut size,
                inline_boxes,
                &inline_line_metrics,
                &inline_text_bounds,
                text_metrics,
                line_height,
            );
        }

        let platform_layout = ParleyLayout::new(layout, paragraph_text, inline_lines.clone());
        let platform_layout: Arc<dyn PlatformTextLayout> = Arc::new(SourceMappedLayout {
            source_len: source_text_len,
            map: prepared.map,
            inner: Arc::new(platform_layout),
        });
        let line_layout = LineLayout {
            font_size,
            width,
            ascent,
            descent,
            visual_lines: visual_lines.into_iter().collect(),
            paint_fragments,
            len: source_text_len,
            platform_layout,
        };

        let mut result = ParleyLayoutResult {
            layout: line_layout,
            inline_lines,
            inline_boxes: positioned_inline_boxes,
            size,
        };

        // Keep prepared run indices in the cache, independent of authored empty runs.
        self.paragraph_result_cache
            .lock()
            .insert(result_cache_key, result.clone());

        result.apply_source_runs(source_runs, &prepared.run_sources);

        Ok(result)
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
                    text_styles: request.text_styles,
                    line_height: request.line_height,
                    text_metrics: request.text_metrics,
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
            size: result.size,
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
