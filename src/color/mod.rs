//! CSS color parsing and interpolation between Style Spec color spaces.

use alloc::string::String;
mod css;
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod gamma;
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod hue;
mod interpolation;
mod named;
mod spaces;

use super::value::{js_number_to_string, js_round};
pub use css::parse_css_color;

/// Color stored as sRGB channels scaled by alpha. Use [Self::rgba] for straight
/// RGBA and [Self::premultiplied_rgba] for compositing.
///
/// ```
/// use ml_style_vm::color::Color;
/// let red = Color::new(1., 0., 0., 0.);
/// assert_eq!(red.rgba(), [1., 0., 0., 0.]);
/// assert_eq!(red.premultiplied_rgba(), [0.; 4]);
/// ```
///
/// ```compile_fail
/// let mut color = ml_style_vm::color::Color::BLACK;
/// color.a = 0.5;
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Color {
    r: f64,
    g: f64,
    b: f64,
    a: f64,
    extra: Extra,
}

/// Non-premultiplied components kept besides the premultiplied ones. One array holds both
/// cases since a color with alpha 0 outside sRGB keeps its clipped components anyway.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Extra {
    None,
    /// Constructed with alpha 0: the components would be lost (needed for interpolation).
    Original([f64; 4]),
    /// Outside sRGB: clipped to it channel by channel, but interpolates from where it is.
    Unclipped([f64; 4]),
    /// Both: the original components are the unclipped ones clipped to sRGB.
    UnclippedOriginal([f64; 4]),
}

impl PartialEq for Color {
    fn eq(&self, other: &Self) -> bool {
        // Equal compositing channels can still interpolate differently. Compare
        // the original channels only when the stored representations differ.
        self.premultiplied_rgba() == other.premultiplied_rgba()
            && (self.extra == other.extra || self.unclipped_rgb() == other.unclipped_rgb())
    }
}

/// Color space used to blend two stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ColorSpace {
    /// sRGB components.
    Rgb,
    /// Cylindrical CIELAB coordinates.
    Hcl,
    /// CIELAB coordinates.
    Lab,
    /// Cylindrical Oklab coordinates.
    Oklch,
    /// Oklab coordinates.
    Oklab,
}

impl Color {
    /// Opaque black.
    pub const BLACK: Color = Color::premultiplied(0.0, 0.0, 0.0, 1.0);
    /// Transparent black.
    pub const TRANSPARENT: Color = Color::premultiplied(0.0, 0.0, 0.0, 0.0);

    /// Stored red, green and blue channels multiplied by alpha, followed by alpha.
    pub const fn premultiplied_rgba(&self) -> [f64; 4] {
        [self.r, self.g, self.b, self.a]
    }

    /// Construct from channels already multiplied by alpha.
    pub const fn premultiplied(r: f64, g: f64, b: f64, a: f64) -> Color {
        Color { r, g, b, a, extra: Extra::None }
    }

    /// Construct from straight sRGB and alpha. Preserve transparent colors for interpolation.
    pub fn new(r: f64, g: f64, b: f64, a: f64) -> Color {
        let unclipped = [r, g, b].iter().any(|v| *v < 0.0 || *v > 1.0);
        let extra = match (unclipped, a == 0.0) {
            (false, false) => Extra::None,
            (false, true) => Extra::Original([r, g, b, a]),
            (true, false) => Extra::Unclipped([r, g, b, a]),
            (true, true) => Extra::UnclippedOriginal([r, g, b, a]),
        };
        let [r, g, b] = if unclipped { [r, g, b].map(clip) } else { [r, g, b] };
        Color { r: r * a, g: g * a, b: b * a, a, extra }
    }

    fn original(&self) -> Option<[f64; 4]> {
        match self.extra {
            Extra::Original(o) => Some(o),
            Extra::UnclippedOriginal([r, g, b, a]) => Some([clip(r), clip(g), clip(b), a]),
            Extra::None | Extra::Unclipped(_) => None,
        }
    }

    /// Parse a supported CSS color, returning `None` for invalid input.
    pub fn parse(input: &str) -> Option<Color> {
        parse_css_color(input).map(|[r, g, b, a]| Color::new(r, g, b, a))
    }

    /// Return straight sRGB channels and alpha in RGBA order.
    pub fn rgba(&self) -> [f64; 4] {
        if let Some(o) = self.original() {
            return o;
        }
        let f = if self.a == 0.0 { f64::INFINITY } else { self.a };
        [self.r / f, self.g / f, self.b / f, self.a]
    }

    /// Return straight Display P3 channels and alpha, clipped to the Display P3 gamut.
    ///
    /// Preserves wide-gamut `display-p3`, `oklch` and `oklab` channels that sRGB clips.
    pub fn display_p3(&self) -> [f64; 4] {
        let [r, g, b, a] = spaces::rgb_to_display_p3(self.unclipped_rgb());
        [clip(r), clip(g), clip(b), a]
    }

    pub(crate) fn structural_eq(&self, other: &Self) -> bool {
        self.premultiplied_rgba().map(f64::to_bits) == other.premultiplied_rgba().map(f64::to_bits)
            && self.rgba().map(f64::to_bits) == other.rgba().map(f64::to_bits)
            && self.unclipped_rgb().map(f64::to_bits) == other.unclipped_rgb().map(f64::to_bits)
    }

    fn unclipped_rgb(&self) -> [f64; 4] {
        match self.extra {
            Extra::Unclipped(u) | Extra::UnclippedOriginal(u) => u,
            Extra::None | Extra::Original(_) => self.rgba(),
        }
    }

    /// Serialize the color as a CSS string.
    pub fn to_css_string(&self) -> String {
        let [r, g, b, a] = self.rgba();
        format!(
            "rgba({},{},{},{})",
            js_number_to_string(js_round(r * 255.0)),
            js_number_to_string(js_round(g * 255.0)),
            js_number_to_string(js_round(b * 255.0)),
            js_number_to_string(a)
        )
    }
}

fn clip(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

#[cfg(feature = "archive")]
record!(Color { r, g, b, a, extra });

#[cfg(feature = "archive")]
variants!(Extra {
    0 => None,
    1 => Original(a),
    2 => Unclipped(a),
    3 => UnclippedOriginal(a),
});

#[cfg(feature = "archive")]
variants!(ColorSpace {
    0 => Rgb,
    1 => Hcl,
    2 => Lab,
    3 => Oklch,
    4 => Oklab,
});
