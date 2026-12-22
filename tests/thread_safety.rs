//! Shared values must be `Send + Sync`, and worker-local scans must be `Send`.
use ml_style_vm::{
    Environment, EvalContext, Expression, ExpressionScan, Feature, GlobalState, Globals, PropertyValue, Value,
    plan::{FilterGroup, FilterPlan, FilterScan, LayerPlan, LayerScan, Matches, PropertyPlan, PropertyScan},
    style::{CompiledLayers, LayerEditor, Style},
};

fn shared<T: Send + Sync>() {}
fn worker<T: Send>() {}

#[test]
fn shared_values_and_worker_scans_cross_threads() {
    shared::<Globals>();
    shared::<Environment<'static>>();
    shared::<EvalContext<'static>>();
    shared::<GlobalState>();
    shared::<Value>();
    shared::<Feature>();
    shared::<Expression>();
    shared::<PropertyValue>();
    shared::<Style>();
    shared::<CompiledLayers>();
    shared::<LayerEditor>();
    shared::<FilterPlan>();
    shared::<FilterGroup>();
    shared::<Matches>();
    shared::<LayerPlan>();
    shared::<PropertyPlan>();
    worker::<ExpressionScan<'static>>();
    worker::<FilterScan<'static>>();
    worker::<LayerScan<'static>>();
    worker::<PropertyScan<'static>>();
}
