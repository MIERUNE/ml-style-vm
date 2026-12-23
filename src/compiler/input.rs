//! Frame layout, slot allocation and encoding of feature inputs.
use super::*;
use crate::{hash::HashMap, sync::OnceLock};
use alloc::{boxed::Box, vec::Vec};

// Bound the dense tables used for match outputs and cached string results.
pub(super) const MAX_STRING_IDS: usize = 256;
pub(super) const CAP: usize = 16;
pub(super) type InputFrame = [[f64; 2]; CAP];
pub(super) const MISSING: f64 = 0.;
pub(super) const NULL: f64 = 1.;
pub(super) const NUM: f64 = 2.;
pub(super) const BOOL: f64 = 3.;
pub(super) const STR: f64 = 4.;
pub(super) const OTHER: f64 = 5.;
#[derive(Debug, PartialEq, Eq)]
pub(super) enum InputField {
    Property(Arc<str>),
    Geometry,
    Zoom,
    // The same property, with strings encoded as their rank among `order_strings`.
    PropertyOrder(Arc<str>),
}

// Only property reads can be transformed. Keep raw fields in dictionary
// order and allocate transformed values independently at the tail.
pub(super) enum InputSource<'a> {
    Id,
    Field(InputField),
    Global(&'a str),
    State(&'a str),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum InputTransform {
    Length,
    Stringify,
    Number,
    SupportedScript,
    SupportedScriptStringify,
}

// Slots filled from EvalContext at the end of the frame. Batches that receive
// only dictionary values and geometry cannot supply these inputs.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ContextInput {
    Id,
    Property { key: Arc<str>, transform: InputTransform },
    // Compare original strings when two inputs may share the unknown string ID.
    Global { key: Arc<str>, compare_with: Option<Arc<str>> },
    // A literal `feature-state` key, read from the context's state object.
    State { key: Arc<str> },
    // Host script support check on a literal string or dynamic global-state string.
    SupportedScriptLiteral(Arc<str>),
    SupportedScriptGlobal(Arc<str>),
}

#[derive(Default, Debug)]
pub(super) struct InputLayout {
    pub(super) fields: Vec<InputField>,
    // Runtime only. Lowering assigns IDs before the first input is encoded.
    string_index: OnceLock<Box<HashMap<Arc<str>, usize>>>,
    pub(super) strings: Vec<Arc<str>>,
    pub(super) literals: Vec<Value>,
    pub(super) nodes: usize,
    pub(super) binding: tile_inputs::TileBinding,
    // Whether any field reads a feature property.
    pub(super) properties: bool,
    // Once the dictionary has filled the property slots, only these two
    // feature inputs can remain. Remember their positions at compile time.
    pub(super) zoom_slot: Option<u8>,
    pub(super) geometry_slot: Option<u8>,
    // Expressions without a feature can still use global state.
    pub(super) uses_globals: bool,
    pub(super) context_inputs: Vec<ContextInput>,
    // String literals of ordering comparisons, sorted in ECMAScript order without
    // duplicates. Each needs a lowered comparison, so the 256-node limit bounds the list.
    pub(super) order_strings: Vec<Arc<str>>,
}

// A filter may fail after appending inputs and IR to a shared prefix.
// Only lowering uses this checkpoint, before any runtime caches are populated.
pub(super) struct InputCheckpoint {
    arena: (usize, usize),
    fields: usize,
    strings: usize,
    literals: usize,
    context_inputs: usize,
    order_strings: usize,
    nodes: usize,
    properties: bool,
    zoom_slot: Option<u8>,
    geometry_slot: Option<u8>,
    uses_globals: bool,
}

impl InputLayout {
    pub(super) fn checkpoint(&self, arena: &Arena) -> InputCheckpoint {
        InputCheckpoint {
            arena: arena.checkpoint(),
            fields: self.fields.len(),
            strings: self.strings.len(),
            literals: self.literals.len(),
            context_inputs: self.context_inputs.len(),
            order_strings: self.order_strings.len(),
            nodes: self.nodes,
            properties: self.properties,
            zoom_slot: self.zoom_slot,
            geometry_slot: self.geometry_slot,
            uses_globals: self.uses_globals,
        }
    }

    // A new ordering literal can shift thresholds in pre-existing IR. In
    // that case discard the entire attempt and lower the prefix again.
    #[must_use]
    pub(super) fn try_rollback(&mut self, arena: &Arena, saved: InputCheckpoint) -> bool {
        if self.order_strings.len() != saved.order_strings {
            return false;
        }
        arena.rollback(saved.arena);
        self.fields.truncate(saved.fields);
        self.strings.truncate(saved.strings);
        self.literals.truncate(saved.literals);
        self.context_inputs.truncate(saved.context_inputs);
        self.nodes = saved.nodes;
        self.properties = saved.properties;
        self.zoom_slot = saved.zoom_slot;
        self.geometry_slot = saved.geometry_slot;
        self.uses_globals = saved.uses_globals;
        true
    }

    // Fused programs receive only raw properties, geometry type and zoom.
    // Bound globals are constants, but a tail slot needs the full EvalContext.
    pub(super) fn supports_batch(&self) -> bool {
        self.context_inputs.is_empty()
    }

    // The cache key is frame[0]. It cannot distinguish a second input or zoom.
    pub(super) fn single_property(&self) -> bool {
        self.supports_batch() && matches!(self.fields.as_slice(), [InputField::Property(_)])
    }

    pub(super) fn camera_only(&self) -> bool {
        self.context_inputs.is_empty() && !self.uses_globals && !self.properties && self.geometry_slot.is_none()
    }

    pub(super) fn field(&mut self, field: InputField) -> Option<usize> {
        if let Some(i) = self.fields.iter().position(|k| k == &field) {
            return Some(i);
        }
        if self.fields.len() + self.context_inputs.len() >= CAP {
            #[cfg(feature = "internal-filter-profile")]
            diagnostics::reject(diagnostics::Fallback::InputLimit);
            return None;
        }
        let slot = self.fields.len() as u8;
        match field {
            InputField::Property(_) | InputField::PropertyOrder(_) => self.properties = true,
            InputField::Zoom => self.zoom_slot = Some(slot),
            InputField::Geometry => self.geometry_slot = Some(slot),
        }
        self.fields.push(field);
        Some(self.fields.len() - 1)
    }
    pub(super) fn global(&mut self, key: &str, compare_with: Option<Arc<str>>) -> Option<usize> {
        self.uses_globals = true;
        self.context(ContextInput::Global { key: key.into(), compare_with })
    }

    pub(super) fn reads_dynamic_globals(&self) -> bool {
        self.context_inputs
            .iter()
            .any(|v| matches!(v, ContextInput::Global { .. } | ContextInput::SupportedScriptGlobal(_)))
    }

    pub(super) fn reads_supported_script(&self) -> bool {
        self.context_inputs.iter().any(|v| {
            matches!(
                v,
                ContextInput::SupportedScriptLiteral(_)
                    | ContextInput::SupportedScriptGlobal(_)
                    | ContextInput::Property {
                        transform: InputTransform::SupportedScript | InputTransform::SupportedScriptStringify,
                        ..
                    }
            )
        })
    }

    pub(super) fn supported_script_literal(&mut self, text: Arc<str>) -> Option<usize> {
        self.uses_globals = true;
        self.context(ContextInput::SupportedScriptLiteral(text))
    }

    pub(super) fn supported_script_global(&mut self, key: &str) -> Option<usize> {
        self.uses_globals = true;
        self.context(ContextInput::SupportedScriptGlobal(key.into()))
    }

    pub(super) fn state(&mut self, key: &str) -> Option<usize> {
        self.context(ContextInput::State { key: key.into() })
    }

    pub(super) fn id(&mut self) -> Option<usize> {
        self.context(ContextInput::Id)
    }

    pub(super) fn transform(&mut self, key: Arc<str>, transform: InputTransform) -> Option<usize> {
        self.context(ContextInput::Property { key, transform })
    }

    fn context(&mut self, input: ContextInput) -> Option<usize> {
        let index = self.context_inputs.iter().position(|g| g == &input);
        if let Some(i) = index {
            return Some(CAP - 1 - i);
        }
        if self.fields.len() + self.context_inputs.len() >= CAP {
            #[cfg(feature = "internal-filter-profile")]
            diagnostics::reject(diagnostics::Fallback::InputLimit);
            return None;
        }
        self.context_inputs.push(input);
        Some(CAP - self.context_inputs.len())
    }
    // A constant that keeps `rank(v) <op> threshold` equivalent to `v <op> s` for every string `v`.
    pub(super) fn order_threshold(&mut self, arena: &Arena, s: &str) -> Option<NodeId> {
        let index = match self.order_strings.binary_search_by(|k| crate::expr::js_string_cmp(k, s)) {
            Ok(i) => i,
            Err(i) => {
                if self.order_strings.len() >= 256 {
                    return None;
                }
                self.order_strings.insert(i, s.into());
                arena.shift_thresholds(i);
                i
            }
        };
        Some(arena.threshold(index))
    }
    // Twice the number of smaller literals, plus one if `s` equals a literal.
    pub(super) fn rank(&self, s: &str) -> f64 {
        match self.order_strings.binary_search_by(|k| crate::expr::js_string_cmp(k, s)) {
            Ok(i) => (2 * i + 1) as f64,
            Err(i) => (2 * i) as f64,
        }
    }
    pub(super) fn string(&mut self, s: &str) -> f64 {
        if let Some(i) = self.strings.iter().position(|k| &**k == s) {
            return i as f64;
        }
        self.strings.push(s.into());
        (self.strings.len() - 1) as f64
    }
    #[inline]
    pub(super) fn fill(
        &self,
        local: Option<&mut tile_inputs::BoundDictionary>,
        zoom: f64,
        geometry: Option<&str>,
        props: Option<&crate::Properties>,
        frame: &mut InputFrame,
    ) -> Option<()> {
        if self.properties
            && let Some(crate::Properties::Tags(crate::TagRange { table, start, end })) = props
            && self.binding.enabled(table, *start, *end)
        {
            self.binding.fill(self, table, *start, *end, frame, local)?;
            if let Some(i) = self.zoom_slot {
                frame[i as usize] = [NUM, zoom];
            }
            if let Some(i) = self.geometry_slot {
                frame[i as usize] = geometry.map_or([NULL, 0.], |s| [STR, self.string_id(s)]);
            }
            return Some(());
        }
        if let [InputField::Property(key)] = self.fields.as_slice() {
            frame[0] = match props.and_then(|p| property_value(p, key)) {
                None => [MISSING, 0.],
                Some(v) => encode(v, |s| self.string_id(s))?,
            };
            return Some(());
        }
        self.fill_fields(zoom, geometry, props, frame)
    }

    pub(super) fn fill_context(
        &self,
        ctx: &EvalContext,
        defaults: Option<&Object>,
        frame: &mut InputFrame,
    ) -> Option<()> {
        if self.context_inputs.is_empty() {
            return Some(());
        }
        let property =
            |key: &str| ctx.properties().and_then(|p| property_value(p, key)).unwrap_or(crate::PropertyRef::Null);
        let script_ok = |s: &str| ctx.environment.supported_script.is_none_or(|check| check(s));
        for (dst, input) in frame.iter_mut().rev().zip(&self.context_inputs) {
            *dst = match input {
                ContextInput::Id => {
                    encode(ctx.feature_id().unwrap_or(crate::PropertyRef::Null), |s| self.string_id(s))?
                }
                ContextInput::Property { key, transform } => {
                    let value = property(key);
                    match transform {
                        InputTransform::Length => [NUM, value.sequence_length()? as f64],
                        InputTransform::Stringify => {
                            let id = match value {
                                crate::PropertyRef::String(s) => self.string_id(&s),
                                v @ (crate::PropertyRef::Null
                                | crate::PropertyRef::Number(_)
                                | crate::PropertyRef::Bool(_)) => self.string_id(&v.to_js_string()),
                                // Complex values may exceed the string limit. Let the tree report the original error.
                                _ => return None,
                            };
                            [STR, id]
                        }
                        InputTransform::Number => [NUM, value.to_js_number()],
                        InputTransform::SupportedScript => match value {
                            crate::PropertyRef::String(s) => [BOOL, flag(script_ok(&s))],
                            _ => return None,
                        },
                        InputTransform::SupportedScriptStringify => match value {
                            crate::PropertyRef::String(s) => [BOOL, flag(script_ok(&s))],
                            v @ (crate::PropertyRef::Null
                            | crate::PropertyRef::Number(_)
                            | crate::PropertyRef::Bool(_)) => [BOOL, flag(script_ok(&v.to_js_string()))],
                            _ => return None,
                        },
                    }
                }
                ContextInput::State { key } => {
                    let value = ctx.feature_state.and_then(|st| st.get(key)).unwrap_or(&Value::Null);
                    encode(value.into(), |s| self.string_id(s))?
                }
                ContextInput::Global { key, compare_with } => {
                    let value = ctx.environment.globals.lookup_state(key, defaults);
                    if let Some(other) = compare_with {
                        [BOOL, flag(property(other).strict_eq(value))]
                    } else {
                        encode(value.into(), |s| self.string_id(s))?
                    }
                }
                ContextInput::SupportedScriptLiteral(text) => [BOOL, flag(script_ok(text))],
                ContextInput::SupportedScriptGlobal(key) => match ctx.environment.globals.lookup_state(key, defaults) {
                    Value::String(s) => [BOOL, flag(script_ok(s))],
                    _ => return None,
                },
            };
        }
        Some(())
    }
    fn fill_fields(
        &self,
        zoom: f64,
        geometry: Option<&str>,
        props: Option<&crate::Properties>,
        frame: &mut InputFrame,
    ) -> Option<()> {
        for (dst, src) in frame.iter_mut().zip(&self.fields) {
            *dst = match src {
                InputField::Zoom => [NUM, zoom],
                InputField::Geometry => geometry.map_or([NULL, 0.], |s| [STR, self.string_id(s)]),
                InputField::Property(k) => match props.and_then(|p| property_value(p, k)) {
                    None => [MISSING, 0.],
                    Some(v) => encode(v, |s| self.string_id(s))?,
                },
                // Filled below, so programs without string ordering keep this loop.
                InputField::PropertyOrder(_) => continue,
            };
        }
        if !self.order_strings.is_empty() {
            self.fill_order_fields(props, frame)?;
        }
        Some(())
    }
    // Kept out of the shared field loop, which is sensitive to inlining.
    #[cold]
    #[inline(never)]
    fn fill_order_fields(&self, props: Option<&crate::Properties>, frame: &mut InputFrame) -> Option<()> {
        for (dst, src) in frame.iter_mut().zip(&self.fields) {
            if let InputField::PropertyOrder(k) = src {
                *dst = match props.and_then(|p| property_value(p, k)) {
                    None => [MISSING, 0.],
                    Some(v) => encode(v, |s| self.rank(s))?,
                };
            }
        }
        Some(())
    }
    pub(super) fn string_id(&self, s: &str) -> f64 {
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|p| p.string_ids += 1);
        // Small pools are faster to scan and need no extra allocation.
        if self.strings.len() >= 12 {
            let index = self
                .string_index
                .get_or_init(|| Box::new(self.strings.iter().cloned().enumerate().map(|(i, k)| (k, i)).collect()));
            return index.get(s).map_or(-1., |&i| i as f64);
        }
        self.strings.iter().position(|k| &**k == s).map_or(-1., |i| i as f64)
    }
}
#[inline]
pub(super) fn property_value<'a>(props: &'a crate::Properties, name: &str) -> Option<crate::PropertyRef<'a>> {
    match props {
        // Scanning dense entries avoids hashing keys on small objects.
        crate::Properties::Object(o) if o.len() <= 4 => {
            o.iter().find_map(|(key, v)| (key.as_ref() == name).then_some(v.into()))
        }
        _ => props.get(name),
    }
}
#[inline]
pub(super) fn encode(value: crate::PropertyRef<'_>, id: impl FnOnce(&str) -> f64) -> Option<[f64; 2]> {
    use crate::PropertyRef as P;
    Some(match value {
        P::Null => [NULL, 0.],
        P::Number(n) => [NUM, n],
        P::Bool(b) => [BOOL, flag(b)],
        P::String(s) => [STR, id(&s)],
        P::Other(Value::ResolvedImage(_)) => return None,
        _ => [OTHER, 0.],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_property_and_multi_field_frames_agree() {
        let mut one = InputLayout::default();
        let mut many = InputLayout::default();
        for layout in [&mut one, &mut many] {
            layout.field(InputField::Property("x".into())).unwrap();
            layout.string("listed");
        }
        many.field(InputField::Zoom).unwrap();
        for value in [
            None,
            Some(Value::Null),
            Some(Value::Bool(false)),
            Some(Value::Number(-0.)),
            Some(Value::from("listed")),
            Some(Value::from("unknown")),
            Some(Value::ResolvedImage(Arc::new(crate::value::ResolvedImage { name: "x".into(), available: true }))),
        ] {
            let mut obj = Object::new();
            if let Some(v) = value {
                obj.insert("x".into(), v);
            }
            let props = crate::Properties::Object(Arc::new(obj));
            let first = |layout: &InputLayout| {
                let mut frame = [[-1.; 2]; CAP];
                layout.fill(None, 9., None, Some(&props), &mut frame)?;
                Some(frame[0].map(f64::to_bits))
            };
            assert_eq!(first(&one), first(&many), "{props:?}");
        }
    }

    #[test]
    fn rollback_restores_inputs_and_only_rebuilds_for_new_order_literals() {
        let arena = Arena::default();
        let mut inputs = InputLayout::default();
        inputs.field(InputField::PropertyOrder("class".into())).unwrap();
        let threshold = inputs.order_threshold(&arena, "m").unwrap();
        inputs.count_node().unwrap();
        let saved = inputs.checkpoint(&arena);
        inputs.field(InputField::Zoom).unwrap();
        inputs.field(InputField::Geometry).unwrap();
        inputs.global("theme", None).unwrap();
        inputs.string("road");
        inputs.literals.push(Value::Null);
        inputs.count_node().unwrap();
        inputs.order_threshold(&arena, "m").unwrap();
        assert!(inputs.try_rollback(&arena, saved));
        assert_eq!(arena.nodes().len(), 1);
        assert_eq!(inputs.fields.len(), 1);
        assert_eq!(inputs.nodes, 1);
        assert!(inputs.properties && inputs.supports_batch() && !inputs.uses_globals);
        assert!(inputs.geometry_slot.is_none() && inputs.zoom_slot.is_none());
        assert!(inputs.strings.is_empty() && inputs.literals.is_empty());

        let saved = inputs.checkpoint(&arena);
        inputs.order_threshold(&arena, "a").unwrap();
        assert_eq!(arena.constant(threshold), Some(3.));
        assert!(!inputs.try_rollback(&arena, saved));
    }

    #[test]
    fn transforms_use_distinct_slots_and_disable_raw_tag_reuse() {
        let mut inputs = InputLayout::default();
        let key: Arc<str> = "value".into();
        assert_eq!(inputs.field(InputField::Property(key.clone())), Some(0));
        assert!(inputs.single_property());
        for (i, op) in
            [InputTransform::Number, InputTransform::Length, InputTransform::Stringify].into_iter().enumerate()
        {
            assert_eq!(inputs.transform(key.clone(), op), Some(CAP - 1 - i));
        }
        assert_eq!(inputs.transform(key, InputTransform::Number), Some(CAP - 1));
        assert!(!inputs.single_property());
        assert!(!inputs.supports_batch());
    }
}

#[cfg(feature = "archive")]
variants!(InputField {
    0 => Property(a),
    1 => Geometry,
    2 => Zoom,
    3 => PropertyOrder(a),
});

#[cfg(feature = "archive")]
variants!(InputTransform {
    0 => Length,
    1 => Stringify,
    2 => Number,
    3 => SupportedScript,
    4 => SupportedScriptStringify,
});

#[cfg(feature = "archive")]
variants!(ContextInput {
    0 => Id,
    1 => Property{key, transform},
    2 => Global{key, compare_with},
    3 => State{key},
    4 => SupportedScriptLiteral(a),
    5 => SupportedScriptGlobal(a),
});

#[cfg(feature = "archive")]
record!(InputLayout {
    fields,
    strings,
    literals,
    nodes,
    properties,
    zoom_slot,
    geometry_slot,
    uses_globals,
    context_inputs,
    order_strings,
} skip { binding, string_index });
