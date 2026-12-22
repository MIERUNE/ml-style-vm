use super::*;
use crate::{
    Properties,
    style::{Layout, Paint, Style},
};
use core::sync::atomic::Ordering::Relaxed;

#[test]
fn image_lookup_only_serializes_image_dependent_plans() {
    use serde_json::json;
    let features = ["cafe", "park"].map(|name| {
        let props = crate::Object::from_iter([("icon".into(), Value::String(name.into()))]);
        Feature::new(Properties::Object(Arc::new(props)))
    });
    for (icon, reads_images) in [
        (json!("cafe"), false),
        (json!("{icon}-11"), false),
        (json!(["get", "icon"]), false),
        (json!(["match", ["get", "icon"], "cafe", "cup", "tree"]), false),
        (json!({"stops":[[0,"small"],[10,"large"]]}), false),
        (json!(["image", ["get", "icon"]]), true),
    ] {
        let style = Style::parse(json!({"version":8,"sources":{"s":{"type":"geojson","data":"points.json"}},
            "layers":[{"id":"icons","type":"symbol","source":"s","filter":["has","icon"],
                "layout":{"icon-image":icon}}]}))
        .unwrap();
        let plan = LayerPlan::new(style.layers(), [Layout::IconImage]).unwrap();
        assert_eq!(plan.inputs.contains(D::AVAILABLE_IMAGES), reads_images, "{icon}");
        let calls = core::sync::atomic::AtomicUsize::new(0);
        let lookup = |name: &str| {
            calls.fetch_add(1, Relaxed);
            name == "cafe"
        };
        let env = Environment::at_zoom(5.).with_image_lookup(&lookup);
        let mut single = plan.scan(&env);
        let mut expected = Vec::new();
        for (i, feature) in features.iter().enumerate() {
            single
                .evaluate(feature, |layer, row| expected.push((i, layer, row[0].to_json(), calls.load(Relaxed))))
                .unwrap();
        }
        assert_eq!(expected.len(), features.len());
        calls.store(0, Relaxed);
        let mut bulk = plan.scan(&env);
        let mut actual = Vec::new();
        bulk.evaluate_many(&features, |i, layer, row| actual.push((i, layer, row[0].to_json(), calls.load(Relaxed))))
            .unwrap();
        assert_eq!(actual, expected, "{icon}");
        assert_eq!(calls.load(Relaxed), if reads_images { features.len() } else { 0 }, "{icon}");
        // One filter and two object features use two match slots only on the batch path.
        assert_eq!(bulk.matches.len(), if reads_images { 1 } else { features.len() }, "{icon}");
    }
}

#[test]
fn scan_allocates_only_for_expressions_and_reuses_only_repeated_scalars() {
    use serde_json::json;
    let doc = Style::parse_lenient(json!({"layers":[
        {"id":"a","type":"line","filter":["has","a"],"paint":{
            "line-width":["number",["get","w"],1],"line-offset":["number",["get","d"],0]}},
        {"id":"b","type":"line","paint":{"line-width":["number",["get","w"],1]}}
    ]}));
    let keys = [Paint::LineWidth, Paint::LineBlur, Paint::LineOffset];
    let plan = LayerPlan::new(doc.layers(), keys).unwrap();
    let mut scan = plan.scan(&Environment::at_zoom(3.));
    assert_eq!(scan.properties.storage_counts(), (2, 1, 0));
    for (w, first) in [(2., true), (4., false), (6., true)] {
        let mut props = crate::Object::from_iter([("w".into(), Value::Number(w)), ("d".into(), Value::Number(3.))]);
        if first {
            props.insert("a".into(), Value::Bool(true));
        }
        let feature = crate::Feature::new(Properties::Object(Arc::new(props)));
        let mut rows = Vec::new();
        scan.evaluate(&feature, |i, values| {
            rows.push(i);
            assert_eq!(values[0].as_f64(), Some(w));
            assert_eq!(values[1].as_f64(), Some(0.));
            assert_eq!(values[2].as_f64(), Some(if i == 0 { 3. } else { 0. }));
        })
        .unwrap();
        assert_eq!(rows, if first { vec![0, 1] } else { vec![1] });
        assert_eq!(scan.properties.storage_counts(), (2, 1, 1));
    }
}

#[test]
fn scans_select_filter_intervals_at_the_filter_zoom() {
    let doc = Style::parse_lenient(serde_json::json!({"layers":[
        {"id":"roads","type":"line","filter":["step",["zoom"],false,10,true,12,false]}
    ]}));
    let plan = LayerPlan::new(doc.layers(), [Paint::LineWidth]).unwrap();
    assert!(plan.filters.cached_count() == 0);
    let first = plan.scan(&Environment::at_zoom(10.));
    let adjacent = plan.scan(&Environment::at_zoom(12.));
    let overzoom = plan.scan(&Environment::at_zoom(15.).with_filter_zoom(11.75));
    assert_eq!(first.filters.filter_plan().zoom_range(), 10.0..12.0);
    assert!(core::ptr::eq(first.filters.filter_plan(), overzoom.filters.filter_plan()));
    assert!(!core::ptr::eq(first.filters.filter_plan(), adjacent.filters.filter_plan()));
    let mut nonfinite = plan.scan(&Environment::at_zoom(f64::NAN));
    assert!(nonfinite.filters.filter_plan().zoom_range().is_empty());
    nonfinite.evaluate(&Feature::default(), |_, _| {}).unwrap();
    assert_eq!(plan.filters.cached_count(), 2);
}

#[test]
#[cfg(all(feature = "std", not(target_family = "wasm")))]
fn concurrent_scans_share_warm_filter_intervals() {
    let doc = Style::parse_lenient(serde_json::json!({"layers":[
        {"id":"roads","type":"line","filter":["step",["zoom"],false,10,true]}
    ]}));
    let plan = LayerPlan::new(doc.layers(), [Paint::LineWidth]).unwrap();
    let warm = [9., 10.].map(|z| plan.filters.at(z));
    let start = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                start.wait();
                for i in 0..256 {
                    let scan = plan.scan(&Environment::at_zoom(9.5 + (i % 2) as f64));
                    assert!(core::ptr::eq(scan.filters.filter_plan(), warm[i % 2].as_ref()));
                }
            });
        }
    });
}

#[test]
fn step_intervals_are_bounded_and_eviction_preserves_live_scans() {
    let doc = Style::parse_lenient(serde_json::json!({"layers":[
        {"id":"roads","type":"line","filter":["step",["zoom"],true,10,false,10.2,false,10.4,false,10.6,false,10.8,false]}
    ]}));
    let plan = LayerPlan::new(doc.layers(), [Paint::LineWidth]).unwrap();
    let mut first = plan.scan(&Environment::at_zoom(9.5));
    for i in 0..10 {
        let zoom = 10. + i as f64 / 10.;
        let mut scan = plan.scan(&Environment::at_zoom(zoom));
        assert!(scan.filters.filter_plan().zoom_range().contains(&zoom));
        scan.evaluate(&Feature::default(), |_, _| panic!()).unwrap();
    }
    assert_eq!(plan.filters.cached_count(), 4);
    let again = plan.scan(&Environment::at_zoom(9.5));
    assert!(!core::ptr::eq(first.filters.filter_plan(), again.filters.filter_plan()));
    let mut hits = Vec::new();
    first.evaluate(&Feature::default(), |layer, _| hits.push(layer)).unwrap();
    assert_eq!(hits, [0]);
}

#[test]
fn script_support_observes_the_visitor_and_the_scan_environment() {
    use serde_json::json;
    let style = Style::parse(json!({"version":8,"sources":{"s":{"type":"geojson","data":"points.json"}},
        "layers":[{"id":"names","type":"symbol","source":"s","filter":["is-supported-script","東京"],
            "layout":{"text-size":["case",["is-supported-script","العربية"],20,10]}}]}))
    .unwrap();
    let plan = LayerPlan::new(style.layers(), [Layout::TextSize]).unwrap();
    let features = [Feature::default(), Feature::default(), Feature::default()];
    let count = core::sync::atomic::AtomicUsize::new(0);
    let check = |s: &str| match s {
        "東京" => count.load(Relaxed) < 2,
        "العربية" => count.load(Relaxed) == 1,
        _ => panic!("unexpected text"),
    };
    let env = Environment::default().with_supported_script(&check);
    let mut sizes = Vec::new();
    plan.scan(&env)
        .evaluate_many(&features, |i, _, row| {
            assert_eq!(i, count.load(Relaxed));
            sizes.push(row[0].as_f64().unwrap());
            count.store(i + 1, Relaxed);
        })
        .unwrap();
    assert_eq!(sizes, [10., 20.]);
    let mut defaults = Vec::new();
    plan.scan(&Environment::default())
        .evaluate_many(&features, |_, _, row| defaults.push(row[0].as_f64().unwrap()))
        .unwrap();
    assert_eq!(defaults, [20.; 3]);
}
