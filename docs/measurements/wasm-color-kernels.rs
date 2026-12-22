//! Differential checks for the private SIMD functions. See wasm-color-hue.md.
use core::primitive::f64 as math;
#[path = "../../src/color/gamma.rs"]
mod gamma;
#[path = "../../src/color/hue.rs"]
mod hue;

#[unsafe(no_mangle)]
pub extern "C" fn check_hue() -> usize {
    let mut count = 0;
    let mut check = |angle: f64| {
        let (s, c) = hue::sin_cos(angle);
        for (a, b) in [(s, angle.sin()), (c, angle.cos())] {
            assert!(a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()));
        }
        count += 1;
    };
    for i in -1_080_000..=1_080_000 {
        check((i as f64 * 0.001).to_radians());
    }
    for k in -16..=16 {
        for i in -52..=-2 {
            for sign in [-1.0, 0.0, 1.0] {
                check(k as f64 * core::f64::consts::FRAC_PI_4 + sign * 2f64.powi(i));
            }
        }
    }
    for x in [f64::NAN, -0.0, 1e200, -1e200, f64::NEG_INFINITY, f64::INFINITY, f64::from_bits(1), f64::MAX] {
        check(x);
    }
    count
}

#[unsafe(no_mangle)]
pub extern "C" fn check_gamma() -> usize {
    let mut count = 0;
    for cutoff in [0.00304_f64, 0.0031308] {
        let mut check = |x: f64, y: f64| {
            let inputs = [x, y];
            let actual = gamma::encode_pair(x, y, cutoff);
            if inputs.iter().all(|v| v.abs() > cutoff && v.abs() <= 2.0) {
                let expected = inputs.map(|v| v.signum() * (1.055 * v.abs().powf(1.0 / 2.4) - 0.055));
                assert_eq!(actual.unwrap().map(f64::to_bits), expected.map(f64::to_bits));
            } else {
                assert!(actual.is_none());
            }
            count += 1;
        };
        for i in 0..1_000_000 {
            let delta = (2.0 - cutoff) * i as f64 / 1_000_000.0;
            check(cutoff + delta, delta - 2.0);
        }
        let mut edge = |x: f64| {
            for v in [x.next_down(), x, x.next_up()] {
                check(v, -1.0);
                check(0.125, -v);
            }
        };
        for x in [0.0, cutoff, 1.0, 2.0, 1e30, f64::INFINITY, f64::NAN] {
            edge(x);
        }
        for e in -9..=1 {
            for word in [0x3ff00000_u64, 0x3ff3988f, 0x3ffbb67a] {
                edge(f64::from_bits(word << 32) * 2f64.powi(e));
            }
        }
        for z in [-0.5, -f64::from_bits(0x3fe0_0001_0000_0000), -1.5, -2.5] {
            edge(2f64.powf(2.4 * z));
        }
    }
    count
}
