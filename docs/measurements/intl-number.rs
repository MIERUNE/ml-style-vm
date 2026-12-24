// Feed JSON expressions on stdin to compare results. Run without stdin for timings.
use ml_style_vm::{EvalContext, Feature, Properties, Value, compile_expression};
use serde_json::json;
use std::{hint::black_box, time::Instant};

fn row(tag: &str) -> Feature {
    let Value::Object(props) = Value::from_json(&json!({"locale":tag, "n":1234.567})) else { unreachable!() };
    Feature::new(Properties::Object(props))
}

fn main() {
    let spec = json!({"type":"string"});
    for line in std::io::stdin().lines() {
        let input = serde_json::from_str(&line.unwrap()).unwrap();
        let expr = compile_expression(&input, &spec, None).unwrap();
        println!("{}", expr.try_evaluate(&EvalContext::default()).unwrap().to_json());
    }
    let rows = [row("de-DE"), row("fr-FR"), row("es-ES")];
    let contexts = rows.each_ref().map(EvalContext::new);
    for (label, mut options) in
        [("decimal", json!({})), ("currency", json!({"currency":"EUR"})), ("unit", json!({"unit":"hour"}))]
    {
        options["locale"] = json!(["get", "locale"]);
        let expr = compile_expression(&json!(["number-format", ["get", "n"], options]), &spec, None).unwrap();
        assert!(!expr.is_feature_constant());
        for count in 1..=3 {
            let mut samples = [0; 7];
            for sample in &mut samples {
                let start = Instant::now();
                for i in 0..50_000 {
                    black_box(expr.try_evaluate(black_box(&contexts[i % count])).unwrap());
                }
                *sample = start.elapsed().as_nanos() / 50_000;
            }
            samples.sort_unstable();
            eprintln!("{label} {} locale(s) {} ns", count, samples[3]);
        }
    }
}
