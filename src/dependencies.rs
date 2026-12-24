//! Inputs read by a compiled expression.
use crate::{Expr, Node};

/// A conservative set of evaluation inputs, including all branches and let bindings.
/// Combine sets with `|`. An empty set means no external inputs are needed.
/// Evaluation can still fail or produce values with observable object identity.
///
/// ```
/// use ml_style_vm::{analysis::Dependencies as D, compile_expression};
/// use serde_json::json;
///
/// let input = json!(["==", ["get", "class"], ["global-state", "selected"]]);
/// let spec = json!({"type": "boolean"});
/// let dynamic = compile_expression(&input, &spec, None).unwrap();
/// assert_eq!(dynamic.dependencies(), D::FEATURE_PROPERTIES | D::GLOBAL_STATE);
/// let bound = compile_expression(&input, &spec, Some(&ml_style_vm::GlobalState::from_values(&json!({"selected": "park"})).unwrap())).unwrap();
/// assert_eq!(bound.dependencies(), D::FEATURE_PROPERTIES);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Dependencies(u16);

impl Dependencies {
    /// Feature property values.
    pub const FEATURE_PROPERTIES: Self = Self(1 << 0);
    /// Feature identifier.
    pub const FEATURE_ID: Self = Self(1 << 1);
    /// State associated with the current feature.
    pub const FEATURE_STATE: Self = Self(1 << 2);
    /// Geometry kind without coordinate access.
    pub const GEOMETRY_TYPE: Self = Self(1 << 3);
    /// Spatial predicates that require answers from a host.
    pub const GEOMETRY: Self = Self(1 << 4);
    /// Evaluation zoom.
    pub const ZOOM: Self = Self(1 << 5);
    /// Global state supplied through the evaluation context.
    pub const GLOBAL_STATE: Self = Self(1 << 6);
    /// Fractional position along a line.
    pub const LINE_PROGRESS: Self = Self(1 << 7);
    /// Density at the current heatmap sample.
    pub const HEATMAP_DENSITY: Self = Self(1 << 8);
    /// Elevation at the current sample.
    pub const ELEVATION: Self = Self(1 << 9);
    /// Running value of a cluster reduction.
    pub const ACCUMULATED: Self = Self(1 << 10);
    /// Image availability in the current sprite set.
    pub const AVAILABLE_IMAGES: Self = Self(1 << 11);
    /// Host script support. Defaults to supported when the host supplies no callback.
    pub const SUPPORTED_SCRIPT: Self = Self(1 << 12);
    pub(crate) const HOST_CALLBACKS: Self = Self(Self::AVAILABLE_IMAGES.0 | Self::SUPPORTED_SCRIPT.0);
    /// Camera pitch in degrees.
    pub const PITCH: Self = Self(1 << 13);
    /// Camera bearing in degrees.
    pub const BEARING: Self = Self(1 << 14);

    /// Camera-relative symbol depth, normalized to one at the map center.
    pub const DISTANCE_FROM_CAMERA: Self = Self(1 << 15);

    pub(crate) const CAMERA_FILTER_INPUTS: Self = Self(Self::PITCH.0 | Self::BEARING.0 | Self::DISTANCE_FROM_CAMERA.0);

    /// Inputs shared by every feature of a frame: the camera, global state and sprite set.
    pub const ENVIRONMENT_INPUTS: Self = Self(
        Self::ZOOM.0
            | Self::GLOBAL_STATE.0
            | Self::AVAILABLE_IMAGES.0
            | Self::SUPPORTED_SCRIPT.0
            | Self::PITCH.0
            | Self::BEARING.0,
    );
    /// Inputs that belong to one feature, including its state and its tile.
    pub const FEATURE_INPUTS: Self = Self(
        Self::FEATURE_PROPERTIES.0
            | Self::FEATURE_ID.0
            | Self::FEATURE_STATE.0
            | Self::GEOMETRY_TYPE.0
            | Self::GEOMETRY.0,
    );
    /// Inputs that vary within a feature: a position along a line, a heatmap or
    /// elevation sample, a cluster reduction step or the depth of one symbol.
    pub const SAMPLE_INPUTS: Self = Self(
        Self::LINE_PROGRESS.0
            | Self::HEATMAP_DENSITY.0
            | Self::ELEVATION.0
            | Self::ACCUMULATED.0
            | Self::DISTANCE_FROM_CAMERA.0,
    );

    /// The narrowest context that determines the result. A result can be kept
    /// for as long as the inputs of its scope, and of every wider scope, stay the same.
    ///
    /// Intersect with [`Self::ENVIRONMENT_INPUTS`] or [`Self::FEATURE_INPUTS`] to
    /// find which inputs of that scope to compare.
    ///
    /// ```
    /// use ml_style_vm::{analysis::{Dependencies as D, Scope}, compile_expression};
    /// use serde_json::json;
    ///
    /// let spec = json!({"type": "number"});
    /// let width = json!(["interpolate", ["linear"], ["zoom"], 5, 1, 10, ["get", "width"]]);
    /// let inputs = compile_expression(&width, &spec, None).unwrap().dependencies();
    /// assert_eq!(inputs.scope(), Scope::Feature);
    /// // Keep the value per feature and evaluate again when the zoom changes.
    /// assert_eq!(inputs & D::ENVIRONMENT_INPUTS, D::ZOOM);
    /// assert_eq!(inputs & D::FEATURE_INPUTS, D::FEATURE_PROPERTIES);
    /// ```
    pub const fn scope(self) -> Scope {
        if self.intersects(Self::SAMPLE_INPUTS) {
            Scope::Sample
        } else if self.intersects(Self::FEATURE_INPUTS) {
            Scope::Feature
        } else if self.intersects(Self::ENVIRONMENT_INPUTS) {
            Scope::Environment
        } else {
            Scope::Constant
        }
    }

    /// Whether evaluation requires no external inputs.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether every input in `other` is present.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether at least one input in `other` is present.
    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    pub(crate) fn feature_constant(self) -> bool {
        !self.intersects(Self::FEATURE_INPUTS)
    }

    // The parser also uses this table before folding a node with constant operands.
    pub(crate) fn direct(e: &Expr) -> Self {
        match &e.node {
            Node::GlobalState(_) => Self::GLOBAL_STATE,
            Node::Image(_) => Self::AVAILABLE_IMAGES,
            Node::Distance { .. } | Node::Within { .. } => Self::GEOMETRY_TYPE | Self::GEOMETRY,
            Node::Compound { evaluation, .. } => evaluation.dependencies(),
            // These nodes depend only on their children. A variable's binding is visited at its let.
            Node::Literal(_)
            | Node::Assertion { .. }
            | Node::Coercion { .. }
            | Node::Let { .. }
            | Node::Var { .. }
            | Node::At { .. }
            | Node::In { .. }
            | Node::IndexOf { .. }
            | Node::Slice { .. }
            | Node::Length { .. }
            | Node::Case { .. }
            | Node::Match { .. }
            | Node::Coalesce(_)
            | Node::Step { .. }
            | Node::Interpolate(_)
            | Node::Comparison { .. }
            | Node::FixedCollator(_)
            | Node::Collator { .. }
            | Node::Format(_)
            | Node::NumberFormat { .. }
            | Node::Semiliteral(_) => Self::default(),
        }
    }

    pub(crate) fn without_global_state(self) -> Self {
        Self(self.0 & !Self::GLOBAL_STATE.0)
    }
}

impl core::ops::BitOr for Dependencies {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl core::ops::BitAnd for Dependencies {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}

/// How widely one evaluated result can be shared, from widest to narrowest.
/// See [`Dependencies::scope`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    /// No external inputs. The result never changes.
    Constant,
    /// Only [`Dependencies::ENVIRONMENT_INPUTS`]. One result serves every feature of a frame.
    Environment,
    /// Reads [`Dependencies::FEATURE_INPUTS`]. One result serves a feature until
    /// that feature or an environment input it reads changes.
    Feature,
    /// Reads [`Dependencies::SAMPLE_INPUTS`]. Evaluate for every sample.
    Sample,
}

// Both endpoint caches require the curve input to be the only zoom read.
// Count it during dependency analysis, which visits let bindings once and
// does not follow references back through var.
#[derive(Default)]
pub(super) struct InputAnalysis {
    pub(super) dependencies: Dependencies,
    pub(super) single_zoom_read: bool,
}

impl InputAnalysis {
    pub(super) fn collect(root: &Expr) -> Self {
        fn visit(e: &Expr, analysis: &mut InputAnalysis) {
            let direct = Dependencies::direct(e);
            if direct.contains(Dependencies::ZOOM) {
                analysis.single_zoom_read = !analysis.dependencies.contains(Dependencies::ZOOM);
            }
            analysis.dependencies = analysis.dependencies | direct;
            e.each_child(|child| visit(child, analysis));
        }
        let mut analysis = Self::default();
        visit(root, &mut analysis);
        analysis
    }
}

#[cfg(feature = "archive")]
wrapper!(Dependencies);

#[cfg(test)]
mod tests {
    use super::{Dependencies as D, Scope};

    #[test]
    fn every_input_belongs_to_exactly_one_scope() {
        let scopes = [D::ENVIRONMENT_INPUTS, D::FEATURE_INPUTS, D::SAMPLE_INPUTS];
        for bit in 0..u16::BITS {
            let input = D(1 << bit);
            assert_eq!(scopes.iter().filter(|scope| scope.contains(input)).count(), 1, "bit {bit}");
        }
    }

    #[test]
    fn the_narrowest_input_decides_the_scope() {
        assert_eq!(D::default().scope(), Scope::Constant);
        assert_eq!((D::ZOOM | D::GLOBAL_STATE).scope(), Scope::Environment);
        assert_eq!(D::AVAILABLE_IMAGES.scope(), Scope::Environment);
        assert_eq!((D::ZOOM | D::FEATURE_STATE).scope(), Scope::Feature);
        assert_eq!(D::GEOMETRY_TYPE.scope(), Scope::Feature);
        assert_eq!((D::FEATURE_PROPERTIES | D::LINE_PROGRESS).scope(), Scope::Sample);
        assert_eq!((D::PITCH | D::DISTANCE_FROM_CAMERA).scope(), Scope::Sample);
        assert!(Scope::Constant < Scope::Environment && Scope::Feature < Scope::Sample);
        assert_eq!((D::ZOOM | D::FEATURE_ID) & D::FEATURE_INPUTS, D::FEATURE_ID);
    }
}
