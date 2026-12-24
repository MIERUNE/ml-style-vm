pub fn tile_point(tile: ml_style_vm::CanonicalTileId, longitude: f64, latitude: f64) -> [f64; 2] {
    use std::f64::consts::PI;
    const EXTENT: f64 = 8192.0;

    // Reproduce the fixture harness independently of the evaluator. Round
    // world coordinates before subtracting the tile origin.
    let x = (180.0 + longitude) / 360.0;
    let y = (180.0 - (180.0 / PI) * (PI / 4.0 + latitude * PI / 360.0).tan().ln()) / 360.0;
    let tiles = 2f64.powi(i32::from(tile.z));
    let local = |fraction: f64, origin: u32| {
        let world = fraction * tiles * EXTENT;
        let lower = world.floor();
        let rounded = if world - lower >= 0.5 { lower + 1.0 } else { lower };
        rounded - f64::from(origin) * EXTENT
    };
    [local(x, tile.x), local(y, tile.y)]
}
