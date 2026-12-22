//! Batch evaluation for caller-selected properties and layers.
mod grouped;
mod layer;
pub(crate) mod matcher;
pub(crate) mod property;
mod selection;
mod tiles;

pub use layer::{LayerPlan, LayerPlanError, LayerPlanErrorKind, LayerScan, LayerScanError};
pub use property::{Property, PropertyPlan, PropertyScan};
