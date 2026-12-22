//! Reuse a compiled step arm or pair of interpolation endpoints across zooms.
use super::*;
use crate::Expression;
use crate::sync::OnceLock;
use alloc::boxed::Box;

type Slot = OnceLock<Option<Arc<Program>>>;

#[derive(Debug, Clone, Default)]
pub(crate) struct ZoomPrograms(OnceLock<Box<[Slot]>>);

impl ZoomPrograms {
    pub(crate) fn prepare(&self, e: &Expression, z: f64) -> (Option<Arc<Program>>, f64) {
        let state = e.global_state.as_ref();
        if mode() == 0 {
            return (None, z);
        }
        if let Some(program) = &e.compiled
            && matches!(program.ramp, Some(color_match::Ramp::Matched(..)))
        {
            return (Some(program.clone()), z);
        }
        if e.single_zoom_read
            && let Some(root) = unwrapped(&e.expr)
        {
            match &root.node {
                Node::Step { input, labels, .. } if input.compound_name() == Some("zoom") && labels.len() <= 32 => {
                    let i = labels.partition_point(|&v| v <= z).saturating_sub(1);
                    if let Some(slot) = self.slot(labels.len(), i) {
                        return (slot.get_or_init(|| Program::build_at(&e.expr, state, Some(z))).clone(), z);
                    }
                }
                Node::Interpolate(n)
                    if root.ty == Type::Number
                        && n.input.compound_name() == Some("zoom")
                        && (2..=32).contains(&n.labels.len()) =>
                {
                    let labels = &n.labels;
                    // The first and last stops evaluate one endpoint. Interior stops
                    // evaluate both, even when their interpolation factor is zero.
                    let i = if z <= labels[0] { 0 } else { labels.partition_point(|&v| v <= z) };
                    if let Some(slot) = self.slot(labels.len() + 1, i) {
                        if i == 0 || i == labels.len() {
                            let output = &n.outputs[i.saturating_sub(1)];
                            return (slot.get_or_init(|| Program::build(output, state)).clone(), z);
                        }
                        let program = slot.get_or_init(|| Program::interval(&n.outputs[i - 1..=i], state));
                        if let Some(p) = program {
                            return (Some(p.clone()), n.factor(z, i - 1));
                        }
                        // A literal factor can still fit when the frame has no free slots.
                    }
                }
                _ => {}
            }
        }
        (Program::build_at(&e.expr, state, Some(z)), z)
    }

    fn slot(&self, count: usize, index: usize) -> Option<&Slot> {
        self.0.get_or_init(|| (0..count).map(|_| Slot::new()).collect()).get(index)
    }
}

impl Program {
    fn interval(ends: &[Expr], state: Option<&Arc<Object>>) -> Option<Arc<Self>> {
        count(0);
        let arena = Arena::default();
        let mut inputs = InputLayout::default();
        // This program has no other zoom reads. Pass the factor through the
        // zoom input, leaving the actual zoom in EvalContext for guards and errors.
        let factor = arena.data(inputs.field(InputField::Zoom)?);
        let ir = Lowering {
            arena: &arena,
            inputs: &mut inputs,
            state,
            on_error: None,
            filter_zoom: None,
            zoom: None,
            conditional: false,
        }
        .interval(ends, factor)?;
        Self::finish(arena, inputs, Number, None, ir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn programs_are_shared_per_interval_even_after_crossing_a_stop() {
        let v = json!(["number", ["get", "v"]]);
        for input in [
            json!(["interpolate", ["linear"], ["zoom"], 0, v, 5, ["*", 2, v], 10, v]),
            json!(["step", ["zoom"], v, 5, ["*", 2, v]]),
        ] {
            let expr = crate::compile_expression(&input, &json!({"type":"number"}), None).unwrap();
            let first = expr.prepare_zoom(2.).program.unwrap();
            let second = expr.prepare_zoom(5.).program.unwrap();
            assert!(!Arc::ptr_eq(&first, &second));
            assert!(Arc::ptr_eq(&first, &expr.prepare_zoom(3.125).program.unwrap()));
            assert!(Arc::ptr_eq(&second, &expr.prepare_zoom(8.).program.unwrap()));
        }
    }

    #[test]
    fn literal_factor_still_fits_a_full_frame() {
        let mut sum = vec![json!("+")];
        sum.extend((0..CAP).map(|i| json!(["number", ["get", i.to_string()]])));
        let input = json!(["interpolate", ["linear"], ["zoom"], 1, sum, 5, 1]);
        let expr = crate::compile_expression(&input, &json!({"type":"number"}), None).unwrap();
        let prepared = expr.prepare_zoom(2.);
        assert_eq!(prepared.program.unwrap().inputs.fields.len(), CAP);
    }
}
