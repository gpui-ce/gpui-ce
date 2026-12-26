use crate::{Bounds, ContentMask, ScaledFilter, ScaledPixels};

mod backdrop_filter;
mod batch;
mod collection;
mod filter_boundary;
mod iterator;
mod path;
mod quad;
mod shadow;
mod sprite_monochrome;
mod sprite_polychrome;
mod sprite_subpixel;
mod surface;
mod underline;

pub use backdrop_filter::*;
pub use batch::*;
pub use collection::*;
pub use filter_boundary::*;
pub use iterator::*;
pub use path::*;
pub use quad::*;
pub use shadow::*;
pub use sprite_monochrome::*;
pub use sprite_polychrome::*;
pub use sprite_subpixel::*;
pub use surface::*;
pub use underline::*;

/// Returns the largest blur radius in a scene-space filter chain.
///
/// This match is deliberately exhaustive so adding a filter requires one shared scheduling
/// decision instead of three backend-specific implementations that can drift.
fn max_blur_radius(filters: &[ScaledFilter]) -> f32 {
    filters.iter().fold(0.0, |radius, filter| match filter {
        ScaledFilter::Blur(filter_radius) => radius.max(filter_radius.0),
    })
}

/// Enum variant keys of [Primitive].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, enum_map::Enum)]
#[expect(missing_docs)]
pub enum PrimitiveType {
    Shadow,
    Quad,
    Path,
    Underline,
    MonochromeSprite,
    SubpixelSprite,
    PolychromeSprite,
    Surface,
    BackdropFilter,
    FilterBoundary,
}

/// The most fundamental rendered elements of [Scene].
#[derive(Clone)]
#[expect(missing_docs)]
pub enum Primitive {
    Shadow(Shadow),
    Quad(Quad),
    Path(Path<ScaledPixels>),
    Underline(Underline),
    MonochromeSprite(MonochromeSprite),
    SubpixelSprite(SubpixelSprite),
    PolychromeSprite(PolychromeSprite),
    Surface(PaintSurface),
    BackdropFilter(BackdropFilter),
    FilterBoundary(FilterBoundary),
}

#[expect(missing_docs)]
impl Primitive {
    pub fn kind(&self) -> PrimitiveType {
        match self {
            Self::Shadow(_) => PrimitiveType::Shadow,
            Self::Quad(_) => PrimitiveType::Quad,
            Self::Path(_) => PrimitiveType::Path,
            Self::Underline(_) => PrimitiveType::Underline,
            Self::MonochromeSprite(_) => PrimitiveType::MonochromeSprite,
            Self::SubpixelSprite(_) => PrimitiveType::SubpixelSprite,
            Self::PolychromeSprite(_) => PrimitiveType::PolychromeSprite,
            Self::Surface(_) => PrimitiveType::Surface,
            Self::BackdropFilter(_) => PrimitiveType::BackdropFilter,
            Self::FilterBoundary(_) => PrimitiveType::FilterBoundary,
        }
    }

    pub fn bounds(&self) -> &Bounds<ScaledPixels> {
        match self {
            Self::Shadow(shadow) => &shadow.bounds,
            Self::Quad(quad) => &quad.bounds,
            Self::Path(path) => &path.bounds,
            Self::Underline(underline) => &underline.bounds,
            Self::MonochromeSprite(sprite) => &sprite.bounds,
            Self::SubpixelSprite(sprite) => &sprite.bounds,
            Self::PolychromeSprite(sprite) => &sprite.bounds,
            Self::Surface(surface) => &surface.bounds,
            Self::BackdropFilter(filter) => &filter.bounds,
            Self::FilterBoundary(boundary) => &boundary.bounds,
        }
    }

    pub fn content_mask(&self) -> &ContentMask<ScaledPixels> {
        match self {
            Self::Shadow(shadow) => &shadow.content_mask,
            Self::Quad(quad) => &quad.content_mask,
            Self::Path(path) => &path.content_mask,
            Self::Underline(underline) => &underline.content_mask,
            Self::MonochromeSprite(sprite) => &sprite.content_mask,
            Self::SubpixelSprite(sprite) => &sprite.content_mask,
            Self::PolychromeSprite(sprite) => &sprite.content_mask,
            Self::Surface(surface) => &surface.content_mask,
            Self::BackdropFilter(filter) => &filter.content_mask,
            Self::FilterBoundary(boundary) => &boundary.content_mask,
        }
    }

    fn order_mut(&mut self) -> &mut u32 {
        match self {
            Self::Shadow(primitive) => &mut primitive.order,
            Self::Quad(primitive) => &mut primitive.order,
            Self::Path(primitive) => &mut primitive.order,
            Self::Underline(primitive) => &mut primitive.order,
            Self::MonochromeSprite(primitive) => &mut primitive.order,
            Self::SubpixelSprite(primitive) => &mut primitive.order,
            Self::PolychromeSprite(primitive) => &mut primitive.order,
            Self::Surface(primitive) => &mut primitive.order,
            Self::BackdropFilter(primitive) => &mut primitive.order,
            Self::FilterBoundary(primitive) => &mut primitive.order,
        }
    }

    pub(crate) fn set_order(&mut self, order: u32) {
        *self.order_mut() = order;
    }
}
