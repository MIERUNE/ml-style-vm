//! Borrowed spatial evaluation for `within` and `distance`.
//!
//! The VM owns the target in the style. The host owns feature geometry and may
//! use the bundled tile algorithms or return a previously prepared answer.
//! Target equality and hashing use allocation identity. Clones compare equal,
//! while recompiling or restoring a target may give it a new identity.
//! A cached handle retains the target, so limit the lifetime of host caches.
//!
//! Filter, property and layer scans reject a missing provider before evaluation.
//! Single-expression evaluation without a provider raises a runtime error if it reaches
//! a spatial operator. Defaulting entry points may mask that error. To represent
//! a feature without coordinates, return `Ok(false)` or `Ok(f64::NAN)` instead.

use crate::{CanonicalTileId, GeometryType, geometry};
use alloc::{sync::Arc, vec::Vec};

/// A single call into a host with caller-defined row numbering.
#[derive(Clone, Copy)]
pub struct SpatialRow<'a> {
    /// Original host index, independent of the feature ID and selection order.
    index: usize,
    /// Borrowed only for this evaluation.
    host: &'a dyn SpatialEvaluator,
}

impl<'a> SpatialRow<'a> {
    /// Pair an original host index with the evaluator borrowed for this call.
    pub fn new(index: usize, host: &'a dyn SpatialEvaluator) -> Self {
        Self { index, host }
    }

    pub(crate) fn within(&self, ctx: &crate::EvalContext, target: &WithinTarget) -> Result<bool, SpatialError> {
        self.host.within(ctx.spatial_index(self.index), target)
    }

    pub(crate) fn distance(&self, ctx: &crate::EvalContext, target: &DistanceTarget) -> Result<f64, SpatialError> {
        self.host.distance(ctx.spatial_index(self.index), target)
    }
}

/// Report a failure only when the expression reaches the affected operand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpatialError {
    /// The bundled distance algorithm required a missing vertex.
    MissingPoint,
    /// Host preprocessing of this target failed.
    PreparationFailed,
}

/// An immutable handle to a prepared polygon collection.
#[derive(Clone, Debug)]
pub struct WithinTarget(pub(crate) Arc<geometry::Within>);

/// An immutable handle to a prepared collection of distance targets.
#[derive(Clone, Debug)]
pub struct DistanceTarget(pub(crate) Arc<Vec<geometry::SimpleGeometry>>);

/// Normalized longitude/latitude coordinates for host preprocessing.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum GeometryRef<'a> {
    /// A single longitude and latitude pair.
    Point([f64; 2]),
    /// An ordered sequence of positions.
    LineString(&'a [[f64; 2]]),
    /// Exterior ring followed by any holes.
    Polygon(PolygonRef<'a>),
}

/// Borrowed polygon coordinates in longitude/latitude degrees.
#[derive(Clone, Copy, Debug)]
pub struct PolygonRef<'a>(&'a [Vec<[f64; 2]>]);

impl<'a> PolygonRef<'a> {
    /// Exterior ring followed by any holes, without copying coordinates.
    pub fn rings(&self) -> impl ExactSizeIterator<Item = &'a [[f64; 2]]> {
        self.0.iter().map(Vec::as_slice)
    }
}

/// Callbacks must return consistent answers for each row and target in the batch.
/// Results may be shared by repeated uses of one filter within a row.
pub trait SpatialEvaluator {
    /// Borrow the polygon target. Missing input returns Ok(false).
    fn within(&self, row: usize, target: &WithinTarget) -> Result<bool, SpatialError>;
    /// Borrow the distance target. Missing input returns Ok(NaN).
    fn distance(&self, row: usize, target: &DistanceTarget) -> Result<f64, SpatialError>;
}

impl WithinTarget {
    /// Polygon rings in longitude/latitude degrees.
    pub fn polygons(&self) -> impl ExactSizeIterator<Item = GeometryRef<'_>> {
        self.0.polygons.iter().map(|p| GeometryRef::Polygon(PolygonRef(p)))
    }

    /// The path factory must repeat the same coordinates at extent 8192 on each call.
    pub fn test<I, L>(&self, kind: Option<GeometryType>, tile: CanonicalTileId, paths: impl Fn() -> I) -> bool
    where
        I: Iterator<Item = L>,
        L: Iterator<Item = [f64; 2]> + Clone,
    {
        self.0.contains(kind, paths, tile)
    }
}
impl DistanceTarget {
    /// Components in the same order used by the bundled distance calculation.
    pub fn geometries(&self) -> impl ExactSizeIterator<Item = GeometryRef<'_>> {
        use geometry::SimpleGeometry::*;
        self.0.iter().map(|g| match g {
            Point(p) => GeometryRef::Point(*p),
            LineString(l) => GeometryRef::LineString(l),
            Polygon(p) => GeometryRef::Polygon(PolygonRef(p)),
        })
    }
    /// Measure metres using ordered paths in tile coordinates at extent 8192.
    pub fn measure<L>(
        &self,
        kind: Option<GeometryType>,
        tile: CanonicalTileId,
        paths: impl ExactSizeIterator<Item = L>,
    ) -> Result<f64, SpatialError>
    where
        L: ExactSizeIterator<Item = [f64; 2]> + DoubleEndedIterator + Clone,
    {
        geometry::distance(kind, paths, tile, &self.0).ok_or(SpatialError::MissingPoint)
    }
}

impl PartialEq for WithinTarget {
    fn eq(&self, b: &Self) -> bool {
        Arc::ptr_eq(&self.0, &b.0)
    }
}
impl Eq for WithinTarget {}
impl core::hash::Hash for WithinTarget {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        core::hash::Hash::hash(&Arc::as_ptr(&self.0), state)
    }
}
impl PartialEq for DistanceTarget {
    fn eq(&self, b: &Self) -> bool {
        Arc::ptr_eq(&self.0, &b.0)
    }
}
impl Eq for DistanceTarget {}
impl core::hash::Hash for DistanceTarget {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        core::hash::Hash::hash(&Arc::as_ptr(&self.0), state)
    }
}

impl crate::Expression {
    fn spatial_raw(&self, ctx: &crate::EvalContext, row: &SpatialRow) -> crate::expr::EvalResult {
        if !self.needs_geometry() {
            return self.evaluate_raw(ctx);
        }
        self.eval_tree_with_row(ctx, Some(row))
    }
    /// Evaluate against a worker-local provider for this call only.
    pub fn evaluate_spatial(&self, ctx: &crate::EvalContext, row: &SpatialRow) -> crate::Value {
        self.with_default(self.spatial_raw(ctx, row))
    }
    /// Preserve errors and short-circuit evaluation order.
    pub fn try_evaluate_spatial(
        &self,
        ctx: &crate::EvalContext,
        row: &SpatialRow,
    ) -> Result<crate::Value, crate::RuntimeError> {
        self.check_enum(self.spatial_raw(ctx, row))
    }
}
impl crate::PropertyValue {
    /// Evaluate using the supplied row without applying property defaults.
    pub fn try_evaluate_spatial(
        &self,
        ctx: &crate::EvalContext,
        row: &SpatialRow,
    ) -> Result<crate::Value, crate::RuntimeError> {
        match self.as_expression() {
            Some(e) => e.try_evaluate_spatial(ctx, row),
            None => self.try_evaluate(ctx),
        }
    }

    /// Use the host only for spatial expressions.
    pub fn evaluate_spatial(&self, ctx: &crate::EvalContext, row: &SpatialRow) -> crate::Value {
        match self.as_expression() {
            Some(e) => e.evaluate_spatial(ctx, row),
            None => self.evaluate(ctx),
        }
    }
}
