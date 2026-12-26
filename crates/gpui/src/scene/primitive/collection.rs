use crate::{
    ScaledPixels,
    scene::{
        BackdropFilter, FilterBoundary, MonochromeSprite, PaintSurface, Path, PolychromeSprite,
        Primitive, PrimitiveIterators, PrimitiveType, Quad, Shadow, SubpixelSprite, Underline,
    },
};

/// Internal bins of [Primitive] enum by struct type.
#[derive(Default)]
pub struct PrimitiveCollections {
    shadows: Vec<Shadow>,
    quads: Vec<Quad>,
    paths: Vec<Path<ScaledPixels>>,
    underlines: Vec<Underline>,
    monochrome_sprites: Vec<MonochromeSprite>,
    subpixel_sprites: Vec<SubpixelSprite>,
    polychrome_sprites: Vec<PolychromeSprite>,
    surfaces: Vec<PaintSurface>,
    surface_opacities: Vec<f32>,
    backdrop_filters: Vec<BackdropFilter>,
    filter_boundaries: Vec<FilterBoundary>,
}
impl PrimitiveCollections {
    /// Empties the contents without changing allocated sizes.
    pub fn clear(&mut self) {
        self.paths.clear();
        self.shadows.clear();
        self.quads.clear();
        self.underlines.clear();
        self.monochrome_sprites.clear();
        self.subpixel_sprites.clear();
        self.polychrome_sprites.clear();
        self.surfaces.clear();
        self.surface_opacities.clear();
        self.backdrop_filters.clear();
        self.filter_boundaries.clear();
    }

    /// Adds a primitive to its corresponding collection.
    pub fn push(&mut self, primitive: Primitive) {
        match primitive {
            Primitive::Shadow(shadow) => {
                self.shadows.push(shadow);
            }
            Primitive::Quad(quad) => {
                self.quads.push(quad);
            }
            Primitive::Path(path) => {
                self.paths.push(path);
            }
            Primitive::Underline(underline) => {
                self.underlines.push(underline);
            }
            Primitive::MonochromeSprite(sprite) => {
                self.monochrome_sprites.push(sprite);
            }
            Primitive::SubpixelSprite(sprite) => {
                self.subpixel_sprites.push(sprite);
            }
            Primitive::PolychromeSprite(sprite) => {
                self.polychrome_sprites.push(sprite);
            }
            Primitive::Surface(surface) => {
                self.surfaces.push(surface);
                self.surface_opacities.push(1.0);
            }
            Primitive::BackdropFilter(filter) => {
                self.backdrop_filters.push(filter);
            }
            Primitive::FilterBoundary(boundary) => {
                self.filter_boundaries.push(boundary);
            }
        }
    }

    /// Sorts the collections by respective priorities/keys.
    pub fn sort(&mut self) {
        self.shadows.sort_by_key(|shadow| shadow.order);
        self.quads.sort_by_key(|quad| quad.order);
        self.paths.sort_by_key(|path| path.order);
        self.underlines.sort_by_key(|underline| underline.order);
        self.monochrome_sprites
            .sort_by_key(|sprite| (sprite.order, sprite.tile.tile_id));
        self.subpixel_sprites
            .sort_by_key(|sprite| (sprite.order, sprite.tile.tile_id));
        self.polychrome_sprites
            .sort_by_key(|sprite| (sprite.order, sprite.tile.tile_id));
        self.surfaces.sort_by_key(|surface| surface.order);
        self.surface_opacities.resize(self.surfaces.len(), 1.0);
        self.backdrop_filters.sort_by_key(|filter| filter.order);
        // Markers normally get distinct, monotonically-increasing orders (children overlap
        // their group bounds and so sort strictly between the start and end). The `!is_start`
        // tiebreak only matters for a degenerate empty group whose start and end tie: it keeps
        // the start (false = 0) ahead of the end (true = 1) so the pair stays well-formed.
        self.filter_boundaries
            .sort_by_key(|boundary| (boundary.order, !boundary.is_start));
    }
}

impl PrimitiveCollections {
    /// Returns a view of the [Shadow](Primitive::Shadow) entries.
    pub fn shadows(&self) -> &[Shadow] {
        &self.shadows
    }

    #[cfg(any(test, feature = "test-support"))]
    #[allow(missing_docs)]
    pub fn shadows_mut(&mut self) -> &mut Vec<Shadow> {
        &mut self.shadows
    }

    /// Returns a view of the [Quad](Primitive::Quad) entries.
    pub fn quads(&self) -> &[Quad] {
        &self.quads
    }

    #[cfg(any(test, feature = "test-support"))]
    #[allow(missing_docs)]
    pub fn quads_mut(&mut self) -> &mut Vec<Quad> {
        &mut self.quads
    }

    /// Returns a view of the [Path](Primitive::Path) entries.
    pub fn paths(&self) -> &[Path<ScaledPixels>] {
        &self.paths
    }

    #[cfg(any(test, feature = "test-support"))]
    #[allow(missing_docs)]
    pub fn paths_mut(&mut self) -> &mut Vec<Path<ScaledPixels>> {
        &mut self.paths
    }

    /// Returns a view of the [Underline](Primitive::Underline) entries.
    pub fn underlines(&self) -> &[Underline] {
        &self.underlines
    }

    #[cfg(any(test, feature = "test-support"))]
    #[allow(missing_docs)]
    pub fn underlines_mut(&mut self) -> &mut Vec<Underline> {
        &mut self.underlines
    }

    /// Returns a view of the [MonochromeSprite](Primitive::MonochromeSprite) entries.
    pub fn monochrome_sprites(&self) -> &[MonochromeSprite] {
        &self.monochrome_sprites
    }

    #[cfg(any(test, feature = "test-support"))]
    #[allow(missing_docs)]
    pub fn monochrome_sprites_mut(&mut self) -> &mut Vec<MonochromeSprite> {
        &mut self.monochrome_sprites
    }

    /// Returns a view of the [SubpixelSprite](Primitive::SubpixelSprite) entries.
    pub fn subpixel_sprites(&self) -> &[SubpixelSprite] {
        &self.subpixel_sprites
    }

    #[cfg(any(test, feature = "test-support"))]
    #[allow(missing_docs)]
    pub fn subpixel_sprites_mut(&mut self) -> &mut Vec<SubpixelSprite> {
        &mut self.subpixel_sprites
    }

    /// Returns a view of the [PolychromeSprite](Primitive::PolychromeSprite) entries.
    pub fn polychrome_sprites(&self) -> &[PolychromeSprite] {
        &self.polychrome_sprites
    }

    #[cfg(any(test, feature = "test-support"))]
    #[allow(missing_docs)]
    pub fn polychrome_sprites_mut(&mut self) -> &mut Vec<PolychromeSprite> {
        &mut self.polychrome_sprites
    }

    /// Returns a view of the [Surface](Primitive::Surface) entries.
    pub fn surfaces(&self) -> &[PaintSurface] {
        &self.surfaces
    }

    #[cfg(any(test, feature = "test-support"))]
    #[allow(missing_docs)]
    pub fn surfaces_mut(&mut self) -> &mut Vec<PaintSurface> {
        &mut self.surfaces
    }

    /// Returns the intrinsic opacity of each surface in [Self::surfaces()].
    ///
    /// The actual surface primitives are fully opaque. Opacity is applied during compositing.
    pub fn surface_opacities(&self) -> &[f32] {
        &self.surface_opacities
    }

    /// Returns a view of the [BackdropFilter](Primitive::BackdropFilter) entries.
    pub fn backdrop_filters(&self) -> &[BackdropFilter] {
        &self.backdrop_filters
    }

    #[cfg(any(test, feature = "test-support"))]
    #[allow(missing_docs)]
    pub fn backdrop_filters_mut(&mut self) -> &mut Vec<BackdropFilter> {
        &mut self.backdrop_filters
    }

    /// Returns a view of the [FilterBoundary](Primitive::FilterBoundary) entries.
    pub fn filter_boundaries(&self) -> &[FilterBoundary] {
        &self.filter_boundaries
    }

    #[cfg(any(test, feature = "test-support"))]
    #[allow(missing_docs)]
    pub fn filter_boundaries_mut(&mut self) -> &mut Vec<FilterBoundary> {
        &mut self.filter_boundaries
    }
}

impl PrimitiveCollections {
    /// Returns the length of the corresponding collection.
    pub fn len(&self, kind: PrimitiveType) -> usize {
        match kind {
            PrimitiveType::Shadow => self.paths.len(),
            PrimitiveType::Quad => self.shadows.len(),
            PrimitiveType::Path => self.quads.len(),
            PrimitiveType::Underline => self.underlines.len(),
            PrimitiveType::MonochromeSprite => self.monochrome_sprites.len(),
            PrimitiveType::SubpixelSprite => self.subpixel_sprites.len(),
            PrimitiveType::PolychromeSprite => self.polychrome_sprites.len(),
            PrimitiveType::Surface => self.surfaces.len(),
            PrimitiveType::BackdropFilter => self.backdrop_filters.len(),
            PrimitiveType::FilterBoundary => self.filter_boundaries.len(),
        }
    }

    /// Returns the length of each primitive collection.
    pub fn lengths(&self) -> PrimitiveCollectionLengths {
        PrimitiveCollectionLengths::from(self)
    }

    /// Returns an iterator over each primitive in the collection.
    pub fn iter(&self) -> PrimitiveIterators<'_> {
        PrimitiveIterators {
            shadows_start: 0,
            shadows_iter: self.shadows.iter().peekable(),
            quads_start: 0,
            quads_iter: self.quads.iter().peekable(),
            paths_start: 0,
            paths: &self.paths,
            paths_iter: self.paths.iter().peekable(),
            underlines_start: 0,
            underlines_iter: self.underlines.iter().peekable(),
            monochrome_sprites_start: 0,
            monochrome_sprites_iter: self.monochrome_sprites.iter().peekable(),
            subpixel_sprites_start: 0,
            subpixel_sprites_iter: self.subpixel_sprites.iter().peekable(),
            polychrome_sprites_start: 0,
            polychrome_sprites_iter: self.polychrome_sprites.iter().peekable(),
            surfaces_start: 0,
            surfaces_iter: self.surfaces.iter().peekable(),
            backdrop_filters_start: 0,
            backdrop_filters_iter: self.backdrop_filters.iter().peekable(),
            filter_boundaries_start: 0,
            filter_boundaries_iter: self.filter_boundaries.iter().peekable(),
        }
    }
}

/// The number of elements of each [PrimitiveType] in [PrimitiveCollections].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PrimitiveCollectionLengths(enum_map::EnumMap<PrimitiveType, usize>);
impl From<&PrimitiveCollections> for PrimitiveCollectionLengths {
    fn from(value: &PrimitiveCollections) -> Self {
        Self(enum_map::EnumMap::from_fn(|kind| value.len(kind)))
    }
}
impl std::ops::Index<PrimitiveType> for PrimitiveCollectionLengths {
    type Output = usize;
    fn index(&self, index: PrimitiveType) -> &Self::Output {
        &self.0[index]
    }
}
