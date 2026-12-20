use ml_style_vm::color::parse_css_color;

#[test]
fn shorthand_and_full_hex_decode_the_same_bytes() {
    for digit in 0..16 {
        let byte = digit * 17;
        let short = format!("#{digit:X}bc{digit:x}");
        let full = format!("#{byte:02x}bbcc{byte:02X}");
        let expected = [byte, 187, 204, byte].map(|v| f64::from(v) / 255.);
        assert_eq!(parse_css_color(&short), Some(expected));
        assert_eq!(parse_css_color(&full), Some(expected));
    }
    assert_eq!(parse_css_color("#Fa0"), parse_css_color("#ffaa00ff"));
}

#[test]
fn both_legacy_and_space_separated_colors_support_alpha() {
    for input in ["RGB(255 0 0 / 25%)", " rgba(100%, 0%,0%,.25) ", "hsla(360deg,100%,50%,25%)", "hsl(0 100% 50%/.25)"] {
        assert_eq!(parse_css_color(input), Some([1., 0., 0., 0.25]), "{input}");
    }
    assert_eq!(parse_css_color("oklch(70% 25% .5turn / none)"), parse_css_color("oklch(.7 .1 180 / 0)"));
    assert_eq!(parse_css_color("color(display-p3 none 0 1 / 120%)").unwrap()[3], 1.);
}

#[test]
fn rejects_mixed_separators_bad_units_and_extra_fields() {
    for input in [
        "#+ab",
        "#12345",
        "#00é",
        "rgb(1 2,3)",
        "rgb(1,2,3 / .1)",
        "rgb(1 2 3 .5)",
        "rgb(1 2 3/)",
        "rgb(1 2% 3)",
        "rgb(10%% 20% 30%)",
        "rgba(1,2,3,4,5)",
        "hsl(5% 20% 30%)",
        "oklab(1. .1 .2)",
        "oklch(0 0 4%)",
        "oklch(0 0 nonedeg)",
        "color(display-p3 1 2 3 / 0 0)",
        "oklab(0 0 0 / 1e999)",
    ] {
        assert!(parse_css_color(input).is_none(), "{input}");
    }
}

#[test]
fn named_colors_match_maplibre_rgba_bytes() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!("compatibility/named-colors.json")).unwrap();
    let colors = fixture["colors"].as_object().unwrap();
    assert_eq!(colors.len(), 149); // CSS Color 4 keywords plus transparent.
    for (name, rgba) in colors {
        let bytes: [u8; 4] = serde_json::from_value(rgba.clone()).unwrap();
        let expected = bytes.map(|channel| f64::from(channel) / 255.);
        let mixed = format!("  {}{}\t", name[..1].to_uppercase(), &name[1..]);
        for input in [name, &mixed] {
            assert_eq!(parse_css_color(input), Some(expected), "{input}");
        }
        assert_eq!(parse_css_color(&format!("{name}x")), None, "{name}");
    }
}

#[test]
fn css_functions_follow_javascript_whitespace() {
    for space in ['\u{a0}', '\u{3000}', '\u{feff}', '\u{b}', '\u{2028}'] {
        for input in [format!("rgb(255{space}0 0 /{space}25%)"), format!("hsla(0,{space}100%,50%{space},.25)")] {
            assert_eq!(parse_css_color(&input), Some([1., 0., 0., 0.25]), "{input:?}");
        }
    }
    assert!(parse_css_color("rgb(255\u{85}0 0)").is_none());
}

#[test]
fn transparent_black_compares_by_color_not_construction_path() {
    use ml_style_vm::color::Color;
    let black = Color::TRANSPARENT;
    assert_eq!(Color::parse("transparent"), Some(black));
    assert_eq!(Color::parse("rgba(0,0,0,0)"), Some(black));
    assert_eq!(Color::new(0., 0., 0., 0.), black);
    // Premultiplication hides these differences, but interpolation observes them.
    assert_ne!(Color::new(1., 0., 0., 0.), black);
    assert_ne!(Color::new(-0.1, 0., 0., 0.), black);
    assert_ne!(Color::new(1.1, 0., 0., 1.), Color::new(1., 0., 0., 1.));
}

#[test]
fn display_p3_preserves_wide_gamut_and_clips_to_p3() {
    use ml_style_vm::color::{Color, ColorSpace};

    let close = |actual: [f64; 4], expected: [f64; 4], label: &str| {
        for i in 0..4 {
            assert!((actual[i] - expected[i]).abs() < 1e-12, "{label}[{i}]: {actual:?} vs {expected:?}");
        }
    };

    assert_eq!(Color::BLACK.display_p3(), [0., 0., 0., 1.]);
    assert_eq!(Color::TRANSPARENT.display_p3(), [0., 0., 0., 0.]);

    // Display P3 primaries clip in sRGB (`rgba`) but round-trip via `display_p3`.
    for (input, expected) in [
        ("color(display-p3 1 0 0)", [1., 0., 0., 1.]),
        ("color(display-p3 0 1 0)", [0., 1., 0., 1.]),
        ("color(display-p3 0 0 1)", [0., 0., 1., 1.]),
        ("color(display-p3 1 0.85 0 / 50%)", [1., 0.85, 0., 0.5]),
        ("color(display-p3 1 0 0 / 0)", [1., 0., 0., 0.]),
        ("color(display-p3 0.5 0.25 0.75)", [0.5, 0.25, 0.75, 1.]),
    ] {
        let color = Color::parse(input).unwrap();
        close(color.display_p3(), expected, input);
    }

    // Reference values matching MapLibre Style Spec 27.6.0 `rgbToDisplayP3`.
    for (input, expected) in [
        ("rgb(255 0 0 / 50%)", [0.9174875573251656, 0.20028680774084695, 0.13856059121111408, 0.5]),
        ("rgb(0 255 0)", [0.45840159019103016, 0.9852645833250543, 0.29829470783345857, 1.]),
        ("rgb(0 0 255)", [0., 0., 0.9595880266758096, 1.]),
        ("oklch(0.7 0.25 150 / 80%)", [0.16122169296180935, 0.7599243291129496, 0.3014926733505856, 0.8]),
        ("oklab(0.65 -0.18 0.12 / 60%)", [0.2612703856691611, 0.6755424524616283, 0.25315974908217287, 0.6]),
    ] {
        let color = Color::parse(input).unwrap();
        close(color.display_p3(), expected, input);
    }
    // Transparent sRGB retains original channels through `display_p3`.
    close(
        Color::new(1., 0., 0., 0.).display_p3(),
        [0.9174875573251656, 0.20028680774084695, 0.13856059121111408, 0.],
        "transparent srgb red",
    );

    // Wide-gamut channels survive interpolation and remain unclipped in Display P3.
    let p3_red = Color::parse("color(display-p3 1 0 0)").unwrap();
    let p3_green = Color::parse("color(display-p3 0 1 0)").unwrap();
    let mid = Color::interpolate(&p3_red, &p3_green, 0.5, ColorSpace::Oklch);
    assert_ne!(mid.display_p3(), Color::new(mid.rgba()[0], mid.rgba()[1], mid.rgba()[2], mid.rgba()[3]).display_p3());

    // Out-of-Display-P3 channels clip per channel to [0, 1] while preserving alpha.
    close(Color::parse("color(display-p3 1.5 -0.2 0.5 / 25%)").unwrap().display_p3(), [1., 0., 0.5, 0.25], "clipped");
    let wide = Color::parse("oklch(0.7 0.5 150 / 80%)").unwrap().display_p3();
    assert!(wide[..3].iter().all(|c| (0.0..=1.0).contains(c)), "{wide:?}");
    assert_eq!(wide[3], 0.8);
}

#[test]
fn color_spaces_and_interpolation_match_upstream_style_spec() {
    use ml_style_vm::color::{Color, ColorSpace};

    let fixture: serde_json::Value = serde_json::from_str(include_str!("compatibility/color-spaces.json")).unwrap();
    let close = |actual: [f64; 4], expected: &[serde_json::Value], label: &str| {
        for i in 0..4 {
            let want = expected[i].as_f64().unwrap();
            assert!((actual[i] - want).abs() < 1e-11, "{label}[{i}]: actual={} expected={want}", actual[i]);
        }
    };

    for case in fixture["parse"].as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        if case["valid"] == false {
            assert!(Color::parse(input).is_none(), "expected rejection for {input}");
            continue;
        }
        let color = Color::parse(input).unwrap_or_else(|| panic!("expected valid color for {input}"));
        close(color.rgba(), case["rgba"].as_array().unwrap(), &format!("parse({input}).rgba"));
        close(
            color.premultiplied_rgba(),
            case["premultiplied"].as_array().unwrap(),
            &format!("parse({input}).premultiplied"),
        );
        close(color.display_p3(), case["display_p3"].as_array().unwrap(), &format!("parse({input}).display_p3"));
    }

    for case in fixture["interpolate"].as_array().unwrap() {
        let from = Color::parse(case["from"].as_str().unwrap()).unwrap();
        let to = Color::parse(case["to"].as_str().unwrap()).unwrap();
        let space = match case["space"].as_str().unwrap() {
            "rgb" => ColorSpace::Rgb,
            "lab" => ColorSpace::Lab,
            "hcl" => ColorSpace::Hcl,
            "oklab" => ColorSpace::Oklab,
            "oklch" => ColorSpace::Oklch,
            other => panic!("unexpected color space {other}"),
        };
        let t = case["t"].as_f64().unwrap();
        let actual = Color::interpolate(&from, &to, t, space);
        let label = format!("interpolate({}, {}, {t}, {space:?})", case["from"], case["to"]);
        close(actual.rgba(), case["rgba"].as_array().unwrap(), &format!("{label}.rgba"));
        close(actual.premultiplied_rgba(), case["premultiplied"].as_array().unwrap(), &format!("{label}.premul"));
        close(actual.display_p3(), case["display_p3"].as_array().unwrap(), &format!("{label}.display_p3"));
    }
}
