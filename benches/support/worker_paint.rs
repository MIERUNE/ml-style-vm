//! Shared line and fill attribute selection and packing for the GL JS worker checks.
use ml_style_vm::{
    Environment, Feature,
    internal_testing::PaintColumn,
    plan::PropertyPlan,
    style::{Key, Layer, LayerType, Layout, Paint},
};

const LINE: &[Paint] =
    &[Paint::LineWidth, Paint::LineOpacity, Paint::LineGapWidth, Paint::LineOffset, Paint::LineBlur, Paint::LineColor];
const FILL: &[Paint] = &[Paint::FillColor, Paint::FillOutlineColor, Paint::FillOpacity];

pub fn input_key(layer: &Layer, key: Paint) -> Paint {
    layer.paint_properties().fallback_key(key).unwrap_or(key)
}

// packUint8ToFloat floors and clamps each premultiplied channel before packing.
// Keep f64 until this step: an earlier f32 conversion can cross a byte boundary.
fn pack([r, g, b, a]: [f64; 4]) -> [u32; 2] {
    assert!([r, g, b, a].into_iter().all(f64::is_finite), "invalid color or unwritten row");
    let byte = |v: f64| (255. * v).floor().clamp(0., 255.) as u32;
    let pair = |x, y| ((256 * byte(x) + byte(y)) as f32).to_bits();
    [pair(r, g), pair(b, a)]
}

pub fn draw_order(layer: &Layer, env: &Environment, features: &[Feature], hits: &[usize]) -> Vec<usize> {
    let sort = match layer.layer_type() {
        LayerType::Fill => Layout::FillSortKey,
        LayerType::Line => Layout::LineSortKey,
        _ => unreachable!(),
    };
    let key = layer.layout(sort);
    assert!(!key.needs_geometry(), "{} {} needs coordinates", layer.id(), sort.name());
    if key.is_feature_constant() {
        return hits.to_vec();
    }
    let mut rows: Vec<_> = hits
        .iter()
        .map(|&i| {
            let rank = key.evaluate(&env.context().with_feature(&features[i])).as_f64().unwrap();
            (i, rank)
        })
        .collect();
    // Like Array.sort, retain tile order for ties, including signed zero.
    rows.sort_by(|a, b| a.1.partial_cmp(&b.1).expect("finite sort key"));
    rows.into_iter().map(|(i, _)| i).collect()
}

pub struct Plan<const N: usize> {
    pub keys: Vec<Paint>,
    pub properties: PropertyPlan,
}

impl<const N: usize> Plan<N> {
    pub fn new(layer: &Layer) -> Option<Self> {
        let properties = match layer.layer_type() {
            LayerType::Fill => FILL,
            LayerType::Line => LINE,
            _ => unreachable!(),
        };
        let keys: Vec<_> = properties
            .iter()
            .copied()
            .filter(|&key| {
                let p = layer.paint(input_key(layer, key));
                assert!(!p.needs_geometry(), "{} {} needs coordinates", layer.id(), key.name());
                !p.is_feature_constant() && p.is_zoom_constant() == (N == 1)
            })
            .collect();
        if keys.is_empty() {
            return None;
        }
        // GL JS gives an inherited fill outline its own color buffer.
        let properties = layer.property_plan(keys.iter().map(|&key| input_key(layer, key)));
        Some(Self { keys, properties })
    }

    pub fn buffers(&self, rows: usize) -> Vec<Buffer<N>> {
        self.keys
            .iter()
            .map(|key| match key {
                Paint::LineColor | Paint::FillColor | Paint::FillOutlineColor => {
                    Buffer::Color(vec![[[f64::NAN; 4]; N]; rows])
                }
                _ => Buffer::Number(vec![[f64::NAN; N]; rows]),
            })
            .collect()
    }
}

pub enum Buffer<const N: usize> {
    Number(Vec<[f64; N]>),
    Color(Vec<[[f64; 4]; N]>),
}

impl<const N: usize> Buffer<N> {
    pub fn column(&mut self) -> PaintColumn<'_, N, f64> {
        match self {
            Self::Number(v) => PaintColumn::Number(v),
            Self::Color(v) => PaintColumn::Color(v),
        }
    }

    pub fn bits(self) -> Vec<u32> {
        match self {
            Self::Number(v) => v.into_iter().flatten().map(|x| (x as f32).to_bits()).collect(),
            Self::Color(v) => v.into_iter().flatten().flat_map(pack).collect(),
        }
    }
}
