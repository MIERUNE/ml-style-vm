//! Batch evaluation for caller-selected properties and layers.
mod grouped;
mod layer;
pub(crate) mod matcher;
pub(crate) mod property;
mod selection;
mod tiles;

pub use layer::{LayerPlan, LayerPlanError, LayerPlanErrorKind, LayerScan};
pub use property::{Property, PropertyPlan, PropertyScan};

/// Missing inputs detected before a scan updates its outputs or invokes a visitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScanError {
    /// A state-dependent plan needs an explicit state in this evaluation mode.
    FeatureStateRequired,
    /// The caller did not supply a spatial evaluator.
    MissingEvaluator,
}

impl core::fmt::Display for ScanError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::FeatureStateRequired => "feature state required, pass it to evaluate_with_state or evaluate_spatial",
            Self::MissingEvaluator => "spatial evaluation requires a host",
        })
    }
}

impl core::error::Error for ScanError {}

impl ScanError {
    /// Batches have no per-feature state. Report that before a missing host
    /// so callers know they must switch to single-row evaluation.
    pub(crate) fn check_batch(inputs: crate::Dependencies) -> Result<(), Self> {
        if inputs.contains(crate::Dependencies::FEATURE_STATE) {
            return Err(Self::FeatureStateRequired);
        }
        Self::check_non_spatial(inputs)
    }

    pub(crate) fn check_non_spatial(inputs: crate::Dependencies) -> Result<(), Self> {
        if inputs.contains(crate::Dependencies::GEOMETRY) {
            return Err(Self::MissingEvaluator);
        }
        Ok(())
    }

    pub(crate) fn check_spatial_state(inputs: crate::Dependencies, state: Option<&crate::Object>) -> Result<(), Self> {
        if inputs.contains(crate::Dependencies::FEATURE_STATE) && state.is_none() {
            return Err(Self::FeatureStateRequired);
        }
        Ok(())
    }
}
