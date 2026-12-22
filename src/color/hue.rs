//! A single hue per sample. Evaluate the sine and cosine polynomials in parallel.
//! Keep the reduction tail and operation order of the Wasm math library, since
//! a last-bit change in a hue can be amplified in near-zero RGB channels.

// fdlibm's literals, kept as written there.
#![allow(clippy::excessive_precision)]

use crate::math;
use core::arch::wasm32::*;

// Adapted from fdlibm's k_sin.c, k_cos.c and e_rem_pio2.c (as in musl).
//
// Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.
//
// Developed at SunPro, a Sun Microsystems, Inc. business.
// Permission to use, copy, modify, and distribute this
// software is freely granted, provided that this notice
// is preserved.

const S1: f64 = -1.66666666666666324348e-01;
const S2: f64 = 8.33333333332248946124e-03;
const S3: f64 = -1.98412698298579493134e-04;
const S4: f64 = 2.75573137070700676789e-06;
const S5: f64 = -2.50507602534068634195e-08;
const S6: f64 = 1.58969099521155010221e-10;

const C1: f64 = 4.16666666666666019037e-02;
const C2: f64 = -1.38888888888741095749e-03;
const C3: f64 = 2.48015872894767294178e-05;
const C4: f64 = -2.75573143513906633035e-07;
const C5: f64 = 2.08757232129817482790e-09;
const C6: f64 = -1.13596475577881948265e-11;

#[inline]
pub(super) fn sin_cos(angle: f64) -> (f64, f64) {
    const PIO2_1: f64 = 1.57079632673412561417e+00;
    const PIO2_1T: f64 = 6.07710050650619224932e-11;
    let n = (angle.abs() * core::f64::consts::FRAC_2_PI + 0.5) as i32;
    let k = f64::from(n).copysign(angle);
    let head = angle - k * PIO2_1;
    let tail = k * PIO2_1T;
    let x = head - tail;
    // The shorter arc can reach 540°. With |k| <= 6, a remainder >= 2^-12
    // loses at most 15 exponent bits, so fdlibm needs only the first split.
    // Leave a 2^-17 margin at π/4 for its high-word quadrant comparisons.
    const MIN: f64 = 1.0 / 4096.0;
    const MAX: f64 = core::f64::consts::FRAC_PI_4 - 1.0 / 131072.0;
    if n > 6 || !(MIN..MAX).contains(&x.abs()) {
        return (math::sin(angle), math::cos(angle));
    }
    let y = (head - x) - tail;
    let z = x * x;
    let w = z * z;
    let zz = f64x2_splat(z);
    let step = |a, b, p| f64x2_add(f64x2(a, b), f64x2_mul(zz, p));
    let low = step(S2, C1, step(S3, C2, f64x2(S4, C3)));
    let high = step(S5, C4, step(S6, C5, f64x2(0.0, C6)));
    let r = f64x2_add(f64x2_mul(f64x2(1.0, z), low), f64x2_mul(f64x2(z * w, w * w), high));
    let rs = f64x2_extract_lane::<0>(r);
    let rc = f64x2_extract_lane::<1>(r);
    let v = z * x;
    let s = if n == 0 { x + v * (S1 + z * rs) } else { x - ((z * (0.5 * y - v * rs) - y) - v * S1) };
    let half = 0.5 * z;
    let t = 1.0 - half;
    let c = t + (((1.0 - t) - half) + (z * rc - x * y));
    match (k as i32) & 3 {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}
