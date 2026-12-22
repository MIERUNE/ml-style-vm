//! Two lanes of fdlibm pow specialized to the sRGB transfer exponent.
//! Preserve the scalar operation order and the high/low splits of log2 and exp2.
/* origin: FreeBSD /usr/src/lib/msun/src/e_pow.c */
/*
 * ====================================================
 * Copyright (C) 2004 by Sun Microsystems, Inc. All rights reserved.
 *
 * Permission to use, copy, modify, and distribute this
 * software is freely granted, provided that this notice
 * is preserved.
 * ====================================================
 */

#![allow(clippy::excessive_precision)]

use core::arch::wasm32::*;

const L1: f64 = 5.99999999999994648725e-01;
const L2: f64 = 4.28571428578550184252e-01;
const L3: f64 = 3.33333329818377432918e-01;
const L4: f64 = 2.72728123808534006489e-01;
const L5: f64 = 2.30660745775561754067e-01;
const L6: f64 = 2.06975017800338417784e-01;
const P1: f64 = 1.66666666666666019037e-01;
const P2: f64 = -2.77777777770155933842e-03;
const P3: f64 = 6.61375632143793436117e-05;
const P4: f64 = -1.65339022054652515390e-06;
const P5: f64 = 4.13813679705723846039e-08;
const LG2: f64 = core::f64::consts::LN_2;
const LG2_H: f64 = 6.93147182464599609375e-01;
const LG2_L: f64 = -1.90465429995776804525e-09;
const CP: f64 = 9.61796693925975554329e-01;
const CP_H: f64 = 9.61796700954437255859e-01;
const CP_L: f64 = -7.02846165095275826516e-09;

// Keep fdlibm's grouping visible. Each arithmetic operator is a single
// non-relaxed f64x2 instruction.
#[derive(Clone, Copy)]
struct Pair(v128);

macro_rules! op {
    ($trait:ident, $method:ident, $func:ident) => {
        impl core::ops::$trait for Pair {
            type Output = Self;
            #[inline(always)]
            fn $method(self, rhs: Self) -> Self {
                Pair($func(self.0, rhs.0))
            }
        }
    };
}
op!(Add, add, f64x2_add);
op!(Sub, sub, f64x2_sub);
op!(Mul, mul, f64x2_mul);
op!(Div, div, f64x2_div);

#[inline(always)]
fn sp(x: f64) -> Pair {
    Pair(f64x2_splat(x))
}

// Split off the top 21 significand bits exactly as in the scalar kernel.
#[inline(always)]
fn high(x: Pair) -> Pair {
    Pair(v128_and(x.0, i64x2_splat(-1 << 32)))
}

#[inline(always)]
fn masked(mask: v128, x: f64) -> Pair {
    Pair(v128_and(mask, f64x2_splat(x)))
}

/// Both channels must be on the nonlinear branch. Preserve the sign of
/// extended-gamut channels. The power function below requires 0.00304 < x <= 2.
pub(super) fn encode_pair(r: f64, g: f64, cutoff: f64) -> Option<[f64; 2]> {
    let rgb = f64x2(r, g);
    let abs = f64x2_abs(rgb);
    if !i64x2_all_true(v128_and(f64x2_gt(abs, f64x2_splat(cutoff.max(0.00304))), f64x2_le(abs, f64x2_splat(2.0)))) {
        return None;
    }
    let encoded = sp(1.055) * Pair(power(abs)) - sp(0.055);
    let signed = v128_or(encoded.0, v128_and(rgb, f64x2_splat(-0.0)));
    Some([f64x2_extract_lane::<0>(signed), f64x2_extract_lane::<1>(signed)])
}

#[inline(always)]
fn power(input: v128) -> v128 {
    const POWER: f64 = 1.0 / 2.4;
    const TWO52: f64 = 4_503_599_627_370_496.0;
    // Write x = 2^n * ax. Split at the same high words near sqrt(3/2)
    // and sqrt(3) as fdlibm, reducing ax around 1 or 1.5.
    let mant = v128_and(input, i64x2_splat(0x000f_ffff_ffff_ffff));
    let fold = i64x2_ge(mant, i64x2_splat(0xbb67a << 32));
    let mid = v128_andnot(i64x2_ge(mant, i64x2_splat(0x3988f << 32)), fold);
    // A set mask is -1, so subtracting fold increments the exponent.
    // Put the biased integer exponent in the low bits of 2^52 to convert
    // both lanes to doubles without a scalar round trip.
    let n = i64x2_sub(u64x2_shr(input, 52), fold);
    let n = Pair(v128_or(n, f64x2_splat(TWO52))) - sp(TWO52 + 1023.0);
    let ax = Pair(v128_or(mant, v128_bitselect(f64x2_splat(0.5), f64x2_splat(1.0), fold)));
    let bp = Pair(v128_bitselect(f64x2_splat(1.5), f64x2_splat(1.0), mid));
    let dh = masked(mid, 5.84962487220764160156e-01);
    let dl = masked(mid, 1.35003920212974897128e-08);
    // Evaluate log2(ax) using s = (ax - bp) / (ax + bp) in two parts.
    // dh + dl is log2(bp). th below holds the high part of ax + bp.
    let u = ax - bp;
    let v = sp(1.0) / (ax + bp);
    let ss = u * v;
    let sh = high(ss);
    let hi = v128_or(u64x2_shr(ax.0, 1), i64x2_splat(0x20000000 << 32));
    let th = high(Pair(i64x2_add(hi, v128_bitselect(i64x2_splat(0xc0000 << 32), i64x2_splat(0x80000 << 32), mid))));
    let sl = v * ((u - sh * th) - sh * (ax - (th - bp)));
    let t = ss * ss;
    let r = t * t * (sp(L1) + t * (sp(L2) + t * (sp(L3) + t * (sp(L4) + t * (sp(L5) + t * sp(L6)))))) + sl * (sh + ss);
    let t = sh * sh;
    let th = high(sp(3.0) + t + r);
    let tl = r - ((th - sp(3.0)) - t);
    let u = sh * th;
    let v = sl * th + tl * ss;
    let ph = high(u + v);
    let zh = ph * sp(CP_H);
    let zl = ph * sp(CP_L) + (v - (ph - u)) * sp(CP) + dl;
    let t1 = high(((zh + zl) + dh) + n);
    let t2 = zl - (((t1 - n) - dh) - zh);

    // Multiply the split log2(x) by the transfer exponent.
    let p = sp(POWER);
    let pl = (p - high(p)) * t1 + p * t2;
    let ph = high(p) * t1;
    let z = pl + ph;

    // -3.5 < log2(x) / 2.4 < 0.5 in the guarded range. The nearest
    // integer is 0, -1, -2 or -3. The first boundary uses fdlibm's
    // strict high-word comparison against 0.5.
    let m1 = f64x2_le(z.0, f64x2_splat(-f64::from_bits(0x3fe0_0001_0000_0000)));
    let m2 = f64x2_le(z.0, f64x2_splat(-1.5));
    let m3 = f64x2_le(z.0, f64x2_splat(-2.5));
    let scale = i64x2_shl(i64x2_add(i64x2_add(m1, m2), m3), 52);
    let ph = ph + (masked(m1, 1.0) + masked(m2, 1.0) + masked(m3, 1.0));

    // Evaluate exp2 on the remainder, then restore the exponent.
    let t = high(pl + ph);
    let u = t * sp(LG2_H);
    let v = (pl - (t - ph)) * sp(LG2) + t * sp(LG2_L);
    let z = u + v;
    let w = v - (z - u);
    let t = z * z;
    let z1 = z - t * (sp(P1) + t * (sp(P2) + t * (sp(P3) + t * (sp(P4) + t * sp(P5)))));
    let r = (z * z1) / (z1 - sp(2.0)) - (w + z * w);
    i64x2_add((sp(1.0) - (r - z)).0, scale)
}
