//! A single-row host for fixtures, fuzz inputs and the spatial benchmark.
use ml_style_vm::{
    CanonicalTileId, Feature, GeometryType,
    spatial::{DistanceTarget, SpatialError, SpatialEvaluator, SpatialRow, WithinTarget},
};

pub struct Shape {
    pub kind: Option<GeometryType>,
    pub tile: CanonicalTileId,
    pub paths: Vec<Vec<[f64; 2]>>,
}

impl Shape {
    pub fn new(feature: &Feature, tile: CanonicalTileId, paths: Vec<Vec<[f64; 2]>>) -> Self {
        Self { kind: feature.geometry_type, tile, paths }
    }

    pub fn row(&self) -> SpatialRow<'_> {
        SpatialRow::new(0, self)
    }
}

impl SpatialEvaluator for Shape {
    fn within(&self, row: usize, target: &WithinTarget) -> Result<bool, SpatialError> {
        assert_eq!(row, 0);
        Ok(target.test(self.kind, self.tile, || self.paths.iter().map(|p| p.iter().copied())))
    }

    fn distance(&self, row: usize, target: &DistanceTarget) -> Result<f64, SpatialError> {
        assert_eq!(row, 0);
        target.measure(self.kind, self.tile, self.paths.iter().map(|p| p.iter().copied()))
    }
}
