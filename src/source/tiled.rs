//! Resolve inline source fields against an optional TileJSON document.

use alloc::borrow::ToOwned;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use serde_json::{Map, Value as Json};

/// Binary format of a vector tile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum VectorEncoding {
    /// Mapbox Vector Tile, the default vector format.
    #[default]
    Mvt,
    /// MapLibre Tile.
    Mlt,
}

impl VectorEncoding {
    /// The encoding name used in style JSON and TileJSON.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mvt => "mvt",
            Self::Mlt => "mlt",
        }
    }
}

/// A recognized encoding before applying a source-specific default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TileEncoding {
    /// Vector tile format.
    Vector(VectorEncoding),
    /// Elevation pixel encoding.
    Dem(DemEncoding),
}

impl TileEncoding {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "mvt" => Some(Self::Vector(VectorEncoding::Mvt)),
            "mlt" => Some(Self::Vector(VectorEncoding::Mlt)),
            _ => DemEncoding::parse(name).map(Self::Dem),
        }
    }
}

/// Pixel encoding for a raster elevation tile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DemEncoding {
    /// Mapbox Terrain-RGB, the default for raster-dem sources.
    #[default]
    Mapbox,
    /// Terrarium RGB elevation encoding.
    Terrarium,
    /// Use the coefficients in [`TiledSource::dem_factors`].
    Custom,
}

impl DemEncoding {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "mapbox" => Some(Self::Mapbox),
            "terrarium" => Some(Self::Terrarium),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    /// The encoding name used in style JSON and TileJSON.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mapbox => "mapbox",
            Self::Terrarium => "terrarium",
            Self::Custom => "custom",
        }
    }
}

/// A vector source's `promoteId` declaration. The tile reader supplies the
/// selected property's value as the feature ID.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PromoteId {
    /// One property name for every source layer.
    Property(String),
    /// Property names keyed by vector tile source layer.
    ByLayer(BTreeMap<String, String>),
}

impl PromoteId {
    fn parse(value: Json) -> Option<Self> {
        match value {
            Json::String(key) => Some(Self::Property(key)),
            Json::Object(map) => {
                let mut by_layer = BTreeMap::new();
                for (layer, key) in map {
                    let Json::String(key) = key else { return None };
                    by_layer.insert(layer, key);
                }
                Some(Self::ByLayer(by_layer))
            }
            _ => None,
        }
    }

    /// Look up the ID property by source layer name. An unlisted layer has no override.
    pub fn property_for_layer(&self, source_layer: &str) -> Option<&str> {
        match self {
            Self::Property(key) => Some(key),
            Self::ByLayer(map) => map.get(source_layer).map(String::as_str),
        }
    }
}

const TILE_FIELDS: [&str; 9] =
    ["tiles", "minzoom", "maxzoom", "scheme", "bounds", "tileSize", "encoding", "sparse", "attribution"];

/// A vector, raster or raster-dem source before TileJSON resolution.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TiledSource {
    /// TileJSON document to fetch, including when the style also lists `tiles`.
    /// Pass the document to [`Self::tile_json`], where fields set in the style take precedence.
    pub url: Option<String>,
    /// Feature ID selection from the vector style source, independent of TileJSON.
    pub promote_id: Option<PromoteId>,
    /// Red, green and blue factors followed by the base shift. These come
    /// exclusively from the style's raster-dem declaration.
    pub dem_factors: [f64; 4],
    overrides: Map<String, Json>,
}

impl TiledSource {
    pub(super) fn parse(mut fields: Map<String, Json>, promote_id: Option<Json>) -> Self {
        let promote_id = promote_id.and_then(PromoteId::parse);
        let url = super::take_url(&mut fields);
        let factor = |key: &str, default| fields.get(key).and_then(Json::as_f64).unwrap_or(default);
        let dem_factors =
            [factor("redFactor", 1.0), factor("greenFactor", 1.0), factor("blueFactor", 1.0), factor("baseShift", 0.0)];
        let overrides = TILE_FIELDS
            .into_iter()
            .filter_map(|key| fields.remove_entry(key))
            .filter(|(_, value)| !value.is_null())
            .collect();
        Self { url, promote_id, dem_factors, overrides }
    }

    /// Resolve each field before checking its type. A null style field lets
    /// the document supply a value. An invalid non-null field masks the
    /// document and falls back to the field's default.
    pub fn tile_json(&self, doc: Option<&Json>) -> TileJson {
        let field = |key: &str| self.overrides.get(key).or_else(|| doc?.get(key));
        let number = |key, default| field(key).and_then(Json::as_f64).unwrap_or(default);
        let tiles = field("tiles")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
            .map(str::to_owned)
            .collect();
        TileJson {
            tiles,
            min_zoom: number("minzoom", 0.0),
            max_zoom: number("maxzoom", 22.0),
            tms: field("scheme").and_then(Json::as_str) == Some("tms"),
            attribution: field("attribution").and_then(Json::as_str).map(str::to_owned),
            sparse: field("sparse").and_then(Json::as_bool).unwrap_or(false),
            bounds: field("bounds").and_then(parse_bounds),
            tile_size: number("tileSize", 512.0),
            encoding: field("encoding").and_then(Json::as_str).and_then(TileEncoding::parse),
        }
    }

    #[cfg(feature = "internal-testing")]
    #[doc(hidden)]
    /// Classify option-level differences against another tiled source before TileJSON resolution.
    pub fn diff_options(&self, other: &Self) -> super::SourceChanges {
        use super::SourceChanges as C;
        let mut out = C::NONE;
        let differs = |key: &str| self.overrides.get(key) != other.overrides.get(key);
        if self.url != other.url || differs("tiles") {
            out |= C::RESOURCE;
        }
        if self.promote_id != other.promote_id {
            out |= C::IDENTITY;
        }
        if differs("attribution") {
            out |= C::ATTRIBUTION;
        }
        if differs("minzoom") || differs("maxzoom") {
            out |= C::ZOOM_BOUNDS;
        }
        if differs("scheme") || differs("bounds") || differs("tileSize") || differs("sparse") {
            out |= C::TILING;
        }
        if differs("encoding") || !self.dem_factors.iter().zip(other.dem_factors).all(|(&a, b)| super::same_f64(a, b)) {
            out |= C::ENCODING;
        }
        out
    }
}

fn parse_bounds(value: &Json) -> Option<[f64; 4]> {
    let [west, south, east, north, ..] = value.as_array()?.as_slice() else { return None };
    Some([west.as_f64()?, south.as_f64()?, east.as_f64()?, north.as_f64()?])
}

/// Effective tile metadata after applying the style's overrides.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TileJson {
    /// Tile URL templates.
    pub tiles: Vec<String>,
    /// Lowest available tile zoom.
    pub min_zoom: f64,
    /// Highest available tile zoom.
    pub max_zoom: f64,
    /// True for the `tms` scheme.
    pub tms: bool,
    /// Raw attribution text, including empty strings and any HTML markup.
    /// The host must sanitize untrusted markup before rendering it as HTML.
    pub attribution: Option<String>,
    /// Whether a vector renderer should try ancestor tiles after a 404.
    /// Defaults to false. An explicit false in the style overrides TileJSON.
    pub sparse: bool,
    /// West, south, east and north bounds in degrees.
    pub bounds: Option<[f64; 4]>,
    /// Tile side length in pixels.
    pub tile_size: f64,
    /// Recognized encoding from the style or TileJSON. Missing or unknown names resolve to `None`.
    pub encoding: Option<TileEncoding>,
}

impl TileJson {
    /// Vector format, defaulting to MVT when no vector encoding is specified.
    pub fn vector_encoding(&self) -> VectorEncoding {
        match self.encoding {
            Some(TileEncoding::Vector(format)) => format,
            _ => VectorEncoding::default(),
        }
    }

    /// Elevation encoding, defaulting to Mapbox when no DEM encoding is specified.
    pub fn dem_encoding(&self) -> DemEncoding {
        match self.encoding {
            Some(TileEncoding::Dem(format)) => format,
            _ => DemEncoding::default(),
        }
    }
}

#[cfg(feature = "archive")]
variants!(VectorEncoding {
    0 => Mvt,
    1 => Mlt,
});

#[cfg(feature = "archive")]
variants!(TileEncoding {
    0 => Vector(a),
    1 => Dem(a),
});

#[cfg(feature = "archive")]
variants!(DemEncoding {
    0 => Mapbox,
    1 => Terrarium,
    2 => Custom,
});

#[cfg(feature = "archive")]
variants!(PromoteId {
    0 => Property(a),
    1 => ByLayer(a),
});

#[cfg(feature = "archive")]
record!(TiledSource { url, promote_id, dem_factors, overrides });

#[cfg(feature = "archive")]
record!(TileJson { tiles, min_zoom, max_zoom, tms, sparse, bounds, tile_size, encoding, attribution });
