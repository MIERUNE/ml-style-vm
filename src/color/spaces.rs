//! Convert unpremultiplied color components without clipping out-of-gamut channels.

use crate::math;
use crate::value::js_round;

const XN: f64 = 0.96422;
const YN: f64 = 1.0;
const ZN: f64 = 0.82521;
const T0: f64 = 4.0 / 29.0;
const T1: f64 = 6.0 / 29.0;
const T2: f64 = 3.0 * T1 * T1;
const T3: f64 = T1 * T1 * T1;

fn constrain_angle(a: f64) -> f64 {
    let a = a % 360.0;
    if a < 0.0 { a + 360.0 } else { a }
}

pub(super) fn rgb_to_lab([r, g, b, alpha]: [f64; 4]) -> [f64; 4] {
    let xyz2lab = |t: f64| if t > T3 { math::powf(t, 1.0 / 3.0) } else { t / T2 + T0 };
    let (r, g, b) = (srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b));
    let y = xyz2lab((0.2225045 * r + 0.7168786 * g + 0.0606169 * b) / YN);
    let (x, z) = if r == g && g == b {
        (y, y)
    } else {
        (
            xyz2lab((0.4360747 * r + 0.3850649 * g + 0.1430804 * b) / XN),
            xyz2lab((0.0139322 * r + 0.0971045 * g + 0.7141733 * b) / ZN),
        )
    };
    let l = 116.0 * y - 16.0;
    [l, 500.0 * (x - y), 200.0 * (y - z), alpha]
}

pub(super) fn lab_to_rgb([l, a, b, alpha]: [f64; 4]) -> [f64; 4] {
    let lab2xyz = |t: f64| if t > T1 { t * t * t } else { T2 * (t - T0) };
    let xyz2rgb = |x: f64| {
        let abs = x.abs();
        if abs <= 0.00304 { 12.92 * x } else { js_sign(x) * (1.055 * math::powf(abs, 1.0 / 2.4) - 0.055) }
    };
    let y = (l + 16.0) / 116.0;
    let x = if a.is_nan() { y } else { y + a / 500.0 };
    let z = if b.is_nan() { y } else { y - b / 200.0 };
    let (y, x, z) = (YN * lab2xyz(y), XN * lab2xyz(x), ZN * lab2xyz(z));
    let r = 3.1338561 * x - 1.6168667 * y - 0.4906146 * z;
    let g = -0.9787684 * x + 1.9161415 * y + 0.033454 * z;
    let b = 0.0719453 * x - 0.2289914 * y + 1.4052427 * z;
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if let Some([red, green]) = super::gamma::encode_pair(r, g, 0.00304) {
        return [red, green, xyz2rgb(b), alpha];
    }
    [xyz2rgb(r), xyz2rgb(g), xyz2rgb(b), alpha]
}

/// Linearize sRGB, preserving the sign for extended-gamut channels.
fn srgb_to_linear(x: f64) -> f64 {
    let abs = x.abs();
    if abs <= 0.04045 { x / 12.92 } else { js_sign(x) * math::powf((abs + 0.055) / 1.055, 2.4) }
}

fn linear_to_srgb(x: f64) -> f64 {
    let abs = x.abs();
    if abs > 0.0031308 { js_sign(x) * (1.055 * math::powf(abs, 1.0 / 2.4) - 0.055) } else { 12.92 * x }
}

/// Use ECMAScript sign semantics so zero does not return a unit sign.
fn js_sign(x: f64) -> f64 {
    if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else {
        x
    }
}

type Matrix3 = [[f64; 3]; 3];

// CSS Color 4 sample conversion matrices. See https://drafts.csswg.org/css-color-4/#color-conversion-code.
const LINEAR_SRGB_TO_XYZ: Matrix3 = [
    [506752.0 / 1228815.0, 87881.0 / 245763.0, 12673.0 / 70218.0],
    [87098.0 / 409605.0, 175762.0 / 245763.0, 12673.0 / 175545.0],
    [7918.0 / 409605.0, 87881.0 / 737289.0, 1001167.0 / 1053270.0],
];
const XYZ_TO_LINEAR_SRGB: Matrix3 = [
    [12831.0 / 3959.0, -329.0 / 214.0, -1974.0 / 3959.0],
    [-851781.0 / 878810.0, 1648619.0 / 878810.0, 36519.0 / 878810.0],
    [705.0 / 12673.0, -2585.0 / 12673.0, 705.0 / 667.0],
];
const XYZ_TO_LMS: Matrix3 = [
    [0.819022437996703, 0.3619062600528904, -0.1288737815209879],
    [0.0329836539323885, 0.9292868615863434, 0.0361446663506424],
    [0.0481771893596242, 0.2642395317527308, 0.6335478284694309],
];
const LMS_TO_OKLAB: Matrix3 = [
    [0.210454268309314, 0.7936177747023054, -0.0040720430116193],
    [1.9779985324311684, -2.42859224204858, 0.450593709617411],
    [0.0259040424655478, 0.7827717124575296, -0.8086757549230774],
];
const OKLAB_TO_LMS: Matrix3 = [
    [1.0, 0.3963377773761749, 0.2158037573099136],
    [1.0, -0.1055613458156586, -0.0638541728258133],
    [1.0, -0.0894841775298119, -1.2914855480194092],
];
const LMS_TO_XYZ: Matrix3 = [
    [1.2268798758459243, -0.5578149944602171, 0.2813910456659647],
    [-0.0405757452148008, 1.112286803280317, -0.0717110580655164],
    [-0.0763729366746601, -0.4214933324022432, 1.5869240198367816],
];
const LINEAR_DISPLAY_P3_TO_XYZ: Matrix3 = [
    [608311.0 / 1250200.0, 189793.0 / 714400.0, 198249.0 / 1000160.0],
    [35783.0 / 156275.0, 247089.0 / 357200.0, 198249.0 / 2500400.0],
    [0.0, 32229.0 / 714400.0, 5220557.0 / 5000800.0],
];
const XYZ_TO_LINEAR_DISPLAY_P3: Matrix3 = [
    [446124.0 / 178915.0, -333277.0 / 357830.0, -72051.0 / 178915.0],
    [-14852.0 / 17905.0, 63121.0 / 35810.0, 423.0 / 17905.0],
    [11844.0 / 330415.0, -50337.0 / 660830.0, 316169.0 / 330415.0],
];

fn multiply(m: &Matrix3, [x, y, z]: [f64; 3]) -> [f64; 3] {
    m.map(|r| r[0] * x + r[1] * y + r[2] * z)
}

pub(super) fn rgb_to_oklab([r, g, b, alpha]: [f64; 4]) -> [f64; 4] {
    let lms =
        multiply(&XYZ_TO_LMS, multiply(&LINEAR_SRGB_TO_XYZ, [srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b)]));
    let [l, a, b] = multiply(&LMS_TO_OKLAB, lms.map(math::cbrt));
    [l, a, b, alpha]
}

/// Treat hue as missing at chroma up to 0.000004, per CSS Color 4.
/// See https://drafts.csswg.org/css-color-4/#powerless.
pub(super) fn rgb_to_oklch(rgb: [f64; 4]) -> [f64; 4] {
    let [l, a, b, alpha] = rgb_to_oklab(rgb);
    let c = math::sqrt(a * a + b * b);
    if c <= 0.000004 {
        return [l, 0.0, f64::NAN, alpha];
    }
    [l, c, constrain_angle(math::atan2(b, a).to_degrees()), alpha]
}

/// Retain out-of-gamut channels for interpolation. Cap extreme chroma to keep the conversion finite.
pub(super) fn oklch_to_rgb([l, c, h, alpha]: [f64; 4]) -> [f64; 4] {
    let hue = if h.is_nan() { 0.0 } else { h.to_radians() };
    let chroma = c.min(1e6);
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    let lms = {
        let (sin, cos) = super::hue::sin_cos(hue);
        multiply(&OKLAB_TO_LMS, [l, chroma * cos, chroma * sin])
    };
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    let lms = multiply(&OKLAB_TO_LMS, [l, chroma * math::cos(hue), chroma * math::sin(hue)]);
    let [r, g, b] = multiply(&XYZ_TO_LINEAR_SRGB, multiply(&LMS_TO_XYZ, lms.map(|v| v * v * v)));
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if let Some([red, green]) = super::gamma::encode_pair(r, g, 0.0031308) {
        return [red, green, linear_to_srgb(b), alpha];
    }
    [linear_to_srgb(r), linear_to_srgb(g), linear_to_srgb(b), alpha]
}

pub(super) fn oklab_to_rgb([l, a, b, alpha]: [f64; 4]) -> [f64; 4] {
    oklch_to_rgb([l, math::hypot(a, b), math::atan2(b, a).to_degrees(), alpha])
}

/// Apply the sRGB transfer curve to Display P3. See https://drafts.csswg.org/css-color-4/#predefined-display-p3.
pub(super) fn display_p3_to_rgb([r, g, b, alpha]: [f64; 4]) -> [f64; 4] {
    let linear = [r, g, b].map(|x| srgb_to_linear(x.clamp(-1e6, 1e6)));
    let [r, g, b] = multiply(&XYZ_TO_LINEAR_SRGB, multiply(&LINEAR_DISPLAY_P3_TO_XYZ, linear)).map(linear_to_srgb);
    [r, g, b, alpha]
}

pub(super) fn rgb_to_display_p3([r, g, b, alpha]: [f64; 4]) -> [f64; 4] {
    let linear = [r, g, b].map(|x| srgb_to_linear(x.clamp(-1e6, 1e6)));
    let [r, g, b] = multiply(&XYZ_TO_LINEAR_DISPLAY_P3, multiply(&LINEAR_SRGB_TO_XYZ, linear)).map(linear_to_srgb);
    [r, g, b, alpha]
}

pub(super) fn rgb_to_hcl(rgb: [f64; 4]) -> [f64; 4] {
    let [l, a, b, alpha] = rgb_to_lab(rgb);
    let c = math::sqrt(a * a + b * b);
    let h = if js_round(c * 10000.0) != 0.0 { constrain_angle(math::atan2(b, a).to_degrees()) } else { f64::NAN };
    [h, c, l, alpha]
}

pub(super) fn hcl_to_rgb([h, c, l, alpha]: [f64; 4]) -> [f64; 4] {
    let h = if h.is_nan() { 0.0 } else { h.to_radians() };
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        let (sin, cos) = super::hue::sin_cos(h);
        lab_to_rgb([l, cos * c, sin * c, alpha])
    }
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    lab_to_rgb([l, math::cos(h) * c, math::sin(h) * c, alpha])
}

pub(super) fn hsl_to_rgb([h, s, l, alpha]: [f64; 4]) -> [f64; 4] {
    let h = constrain_angle(h);
    let (s, l) = (s / 100.0, l / 100.0);
    let f = |n: f64| {
        let k = (n + h / 30.0) % 12.0;
        let a = s * l.min(1.0 - l);
        l - a * (-1f64).max((k - 3.0).min(9.0 - k).min(1.0))
    };
    [f(0.0), f(8.0), f(4.0), alpha]
}
