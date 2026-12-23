// Four passes over the same Chicago roads, including two filtered overlays.
fn style(raw: bool) -> String {
    let mut layers = vec![json!({"id":"base","type":"background","paint":{"background-color":"#eef2f5"}})];
    for (id, filter, width, primary, other) in [
        ("casing", json!(true), 4.5, "#b79766", "#75818b"),
        ("road", json!(true), 3.0, "#fff4d5", "#ffffff"),
        ("oneway", json!(["has", "oneway"]), 0.8, "#df965a", "#76abcb"),
        ("bridge", json!(["==", ["get", "structure"], "bridge"]), 1.5, "#efaf54", "#285772"),
    ] {
        layers.push(json!({
            "id":id,"type":"line","source":"local","source-layer":"road",
            "filter":["all",["==",["geometry-type"],"LineString"],filter],
            "layout":{"line-join":"miter","line-miter-limit":if raw {2} else {5}},
            "paint":{
                "line-opacity":["case",["has","oneway"],0.8,1.0],
                "line-width":["match",["get","class"],"motorway",width*1.25,"primary",width,width*0.65],
                "line-color":["match",["get","class"],["motorway","primary"],primary,other],
                "line-blur":["case",["==",["get","type"],"service"],0.1,0.0]
            }
        }));
    }
    json!({
        "version":8,
        "sources":{"local":{"type":"vector","maxzoom":13,"tiles":["https://tiles.invalid/{z}/{x}/{y}.mvt"]}},
        "layers":layers
    })
    .to_string()
}
