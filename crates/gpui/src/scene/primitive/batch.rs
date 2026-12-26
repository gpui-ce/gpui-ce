use crate::AtlasTextureId;
use std::ops::Range;

/// A contiguous range of one primitive type drawn by a single pipeline invocation.
#[derive(Clone, Debug, Eq, PartialEq)]
#[allow(missing_docs)]
pub enum PrimitiveBatch {
    Shadows {
        range: Range<usize>,
        smoothed: bool,
    },
    Quads {
        range: Range<usize>,
        smoothed: bool,
    },
    Paths {
        range: Range<usize>,
        rasterization_vertex_count: usize,
        sprite_count: usize,
    },
    Underlines(Range<usize>),
    MonochromeSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    SubpixelSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    PolychromeSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
        smoothed: bool,
    },
    Surfaces(Range<usize>),
    BackdropFilters(Range<usize>),
    FilterBoundary(usize),
}
