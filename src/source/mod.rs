//! Read style source declarations. The caller supplies any remote TileJSON
//! document and handles network access and data decoding.

use crate::{Errors, style::Diagnostic};
use alloc::string::String;
mod geojson;
mod tiled;

pub use geojson::{ClusterOptions, ClusterProperty, GeoJsonOptions, GeoJsonSource};
pub use tiled::{DemEncoding, PromoteId, TileEncoding, TileJson, TiledSource, VectorEncoding};

use serde_json::{Map, Value as Json};

/// Option-level differences between two parsed [`Source`] declarations.
///
/// Inline and remote GeoJSON `data` is excluded; compare or diff feature data
/// in the host. Fields that [`Source`] does not retain (such as GeoJSON
/// `heightMode` or custom extension keys) are not compared. For
/// [`Source::Unsupported`], options are not retained so [`Self::UNSUPPORTED`]
/// is always set.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct SourceChanges(u16);

impl SourceChanges {
    /// No option differences were detected.
    pub const NONE: Self = Self(0);
    /// The source type changed (for example `vector` to `geojson`).
    pub const TYPE: Self = Self(1 << 0);
    /// The `attribution` string changed.
    pub const ATTRIBUTION: Self = Self(1 << 1);
    /// Feature ID derivation changed (`promoteId` or GeoJSON `generateId`).
    pub const IDENTITY: Self = Self(1 << 2);
    /// `minzoom` or `maxzoom` changed.
    pub const ZOOM_BOUNDS: Self = Self(1 << 3);
    /// Tile layout or geometry processing options changed (`scheme`, `bounds`, `tileSize`, `sparse`, `buffer`, `tolerance`).
    pub const TILING: Self = Self(1 << 4);
    /// Tile binary format or DEM encoding/factors changed (`encoding`, `redFactor`, `greenFactor`, `blueFactor`, `baseShift`).
    pub const ENCODING: Self = Self(1 << 5);
    /// Source resource URLs changed (`url` or `tiles`).
    pub const RESOURCE: Self = Self(1 << 6);
    /// GeoJSON `lineMetrics` changed.
    pub const LINE_METRICS: Self = Self(1 << 7);
    /// GeoJSON clustering options or `clusterProperties` changed (conservative when non-empty properties differ by pointer).
    pub const CLUSTERING: Self = Self(1 << 8);
    /// GeoJSON `filter` changed (conservative when both filters are present and differ by pointer).
    pub const FILTER: Self = Self(1 << 9);
    /// Image corner `coordinates` changed.
    pub const COORDINATES: Self = Self(1 << 10);
    /// At least one source is [`Source::Unsupported`], whose options are not retained for comparison.
    pub const UNSUPPORTED: Self = Self(1 << 11);

    /// True when no differences were reported.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// True when every flag in `other` is present in `self`.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// True when `self` and `other` share at least one flag.
    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// Combine two change sets.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Retain only flags present in both sets.
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}

impl core::ops::BitOr for SourceChanges {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

impl core::ops::BitOrAssign for SourceChanges {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl core::ops::BitAnd for SourceChanges {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        self.intersection(rhs)
    }
}

impl core::fmt::Debug for SourceChanges {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        const FLAGS: [(&str, SourceChanges); 12] = [
            ("TYPE", SourceChanges::TYPE),
            ("ATTRIBUTION", SourceChanges::ATTRIBUTION),
            ("IDENTITY", SourceChanges::IDENTITY),
            ("ZOOM_BOUNDS", SourceChanges::ZOOM_BOUNDS),
            ("TILING", SourceChanges::TILING),
            ("ENCODING", SourceChanges::ENCODING),
            ("RESOURCE", SourceChanges::RESOURCE),
            ("LINE_METRICS", SourceChanges::LINE_METRICS),
            ("CLUSTERING", SourceChanges::CLUSTERING),
            ("FILTER", SourceChanges::FILTER),
            ("COORDINATES", SourceChanges::COORDINATES),
            ("UNSUPPORTED", SourceChanges::UNSUPPORTED),
        ];
        f.write_str("SourceChanges(")?;
        let mut first = true;
        for (name, flag) in FLAGS {
            if self.contains(flag) {
                if !first {
                    f.write_str(" | ")?;
                }
                f.write_str(name)?;
                first = false;
            }
        }
        if first {
            f.write_str("NONE")?;
        }
        f.write_str(")")
    }
}

pub(super) fn same_f64(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}

/// Source information needed to validate layers in a [`crate::style::LayerEdit`] batch.
/// The host keeps the source payload and compiled expressions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SourceMetadata {
    /// Vector tiles with named source layers.
    Vector,
    /// Raster image tiles.
    Raster,
    /// Raster elevation tiles.
    RasterDem,
    /// A georeferenced image.
    Image,
    /// Inline or remote GeoJSON.
    #[non_exhaustive]
    GeoJson {
        /// Whether the source provides line metrics for gradients.
        line_metrics: bool,
    },
}

/// A source declared in the style's `sources` object.
#[derive(Debug)]
#[non_exhaustive]
pub enum Source {
    /// Vector tiles containing named layers.
    Vector(TiledSource),
    /// Raster image tiles.
    Raster(TiledSource),
    /// Elevation tiles.
    RasterDem(TiledSource),
    /// Inline or remote GeoJSON.
    GeoJson(GeoJsonSource),
    /// An image positioned by four corners.
    Image(ImageSource),
    /// The original type name, or an empty string for a missing or invalid type.
    Unsupported(String),
}

impl Source {
    /// Validate one source declaration using the same checks as [`crate::style::Style::parse`].
    /// The ID supplies the path for diagnostics. Errors include any warnings.
    /// Warnings alone succeed, so valid video and custom sources become [`Self::Unsupported`].
    ///
    /// Compile GeoJSON filters and cluster properties once and move inline data into
    /// the result. The host checks feature geometry and fetches remote resources.
    /// Use [`crate::style::LayerEdit::add_source`] to register the metadata with an editor.
    pub fn parse(id: &str, input: Json) -> Result<Self, Errors<Diagnostic>> {
        let options = crate::style::check_source(id, &input)?;
        Ok(Self::assemble(input, options))
    }

    // Both strict parsing paths already compiled the source expressions for diagnostics.
    pub(crate) fn assemble(mut input: Json, options: Option<GeoJsonOptions>) -> Self {
        match options {
            Some(options) => Self::GeoJson(GeoJsonSource {
                data: input.get_mut("data").map(Json::take).unwrap_or_default(),
                options,
            }),
            None => Self::from_json(input),
        }
    }

    /// Read a source without validation. Unknown types become [Self::Unsupported].
    /// Take ownership so inline GeoJSON, URLs and tile lists can move into the source.
    pub fn from_json(input: Json) -> Self {
        let Json::Object(mut fields) = input else { return Self::Unsupported(String::new()) };
        let Some(Json::String(kind)) = fields.remove("type") else { return Self::Unsupported(String::new()) };
        match kind.as_str() {
            "vector" => {
                let promote_id = fields.remove("promoteId");
                Self::Vector(TiledSource::parse(fields, promote_id))
            }
            "raster" => Self::Raster(TiledSource::parse(fields, None)),
            "raster-dem" => Self::RasterDem(TiledSource::parse(fields, None)),
            "geojson" => Self::GeoJson(GeoJsonSource::parse(fields)),
            "image" => Self::Image(ImageSource::parse(fields)),
            _ => Self::Unsupported(kind),
        }
    }

    /// Tile metadata shared by vector, raster and elevation sources.
    pub fn tiled(&self) -> Option<&TiledSource> {
        match self {
            Self::Vector(source) | Self::Raster(source) | Self::RasterDem(source) => Some(source),
            _ => None,
        }
    }

    /// Classify option-level differences against another source declaration,
    /// excluding GeoJSON `data`.
    pub fn diff_options(&self, other: &Self) -> SourceChanges {
        match (self, other) {
            (Self::Vector(a), Self::Vector(b))
            | (Self::Raster(a), Self::Raster(b))
            | (Self::RasterDem(a), Self::RasterDem(b)) => a.diff_options(b),
            (Self::GeoJson(a), Self::GeoJson(b)) => a.options.diff_options(&b.options),
            (Self::Image(a), Self::Image(b)) => a.diff_options(b),
            (Self::Unsupported(a), Self::Unsupported(b)) => {
                if a == b {
                    SourceChanges::UNSUPPORTED
                } else {
                    SourceChanges::TYPE | SourceChanges::UNSUPPORTED
                }
            }
            (Self::Unsupported(_), _) | (_, Self::Unsupported(_)) => SourceChanges::TYPE | SourceChanges::UNSUPPORTED,
            _ => SourceChanges::TYPE,
        }
    }
}

fn take_url(fields: &mut Map<String, Json>) -> Option<String> {
    match fields.remove("url")? {
        Json::String(url) => Some(url),
        _ => None,
    }
}

/// An image placed at four geographic corners.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ImageSource {
    /// Location of the image resource. A source without one starts empty until the host sets an image.
    pub url: Option<String>,
    /// Longitude and latitude, clockwise from the top left.
    pub coordinates: [[f64; 2]; 4],
}

impl ImageSource {
    fn parse(mut fields: Map<String, Json>) -> Self {
        let url = take_url(&mut fields);
        let corners = fields.get("coordinates").unwrap_or(&Json::Null);
        let coordinates = core::array::from_fn(|corner| {
            core::array::from_fn(|axis| corners[corner][axis].as_f64().unwrap_or_default())
        });
        Self { url, coordinates }
    }

    /// Classify option-level differences against another image source.
    pub fn diff_options(&self, other: &Self) -> SourceChanges {
        let mut out = SourceChanges::NONE;
        if self.url != other.url {
            out |= SourceChanges::RESOURCE;
        }
        if !self.coordinates.iter().flatten().zip(other.coordinates.iter().flatten()).all(|(&a, &b)| same_f64(a, b)) {
            out |= SourceChanges::COORDINATES;
        }
        out
    }
}

#[cfg(test)]
mod parse_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value as J, json};

    fn tiled(src: J) -> TiledSource {
        match Source::from_json(src) {
            Source::Vector(t) | Source::Raster(t) | Source::RasterDem(t) => t,
            s => panic!("{s:?}"),
        }
    }

    #[test]
    fn sources_are_read_by_type() {
        let source = |ty: &str| Source::from_json(json!({"type": ty, "url": "/x"}));
        assert!(matches!(source("vector"), Source::Vector(_)));
        assert!(matches!(source("raster"), Source::Raster(_)));
        assert!(matches!(source("raster-dem"), Source::RasterDem(_)));
        assert!(matches!(source("geojson"), Source::GeoJson(_)));
        assert!(matches!(source("image"), Source::Image(_)));
        assert!(matches!(source("video"), Source::Unsupported(ty) if ty == "video"));
        assert!(source("raster-dem").tiled().is_some() && source("image").tiled().is_none());
    }

    #[test]
    fn vector_encoding_preserves_explicit_defaults_and_style_precedence() {
        let source = tiled(json!({"type":"vector","url":"tiles.json"}));
        for doc in [None, Some(json!({"encoding":"unknown"})), Some(json!({"encoding":false}))] {
            let meta = source.tile_json(doc.as_ref());
            assert_eq!(meta.encoding, None);
            assert_eq!(meta.vector_encoding(), VectorEncoding::Mvt);
        }
        for encoding in [VectorEncoding::Mvt, VectorEncoding::Mlt] {
            let meta = source.tile_json(Some(&json!({"encoding":encoding.as_str()})));
            assert_eq!(meta.encoding, Some(TileEncoding::Vector(encoding)));
            assert_eq!(meta.vector_encoding(), encoding);
            assert_eq!(meta.dem_encoding(), DemEncoding::Mapbox);
        }
        let doc = json!({"encoding":"mlt"});
        for (value, expected) in
            [(json!("mvt"), Some(VectorEncoding::Mvt)), (Json::Null, Some(VectorEncoding::Mlt)), (json!("bad"), None)]
        {
            let source = tiled(json!({"type":"vector","url":"tiles.json","encoding":value}));
            assert_eq!(source.tile_json(Some(&doc)).encoding, expected.map(TileEncoding::Vector));
        }
    }

    #[test]
    fn tilejson_tile_size_and_encoding() {
        // Style fields override the TileJSON raster size and DEM encoding.
        let tj = json!({"tiles": ["t/{z}/{x}/{y}.webp"], "tileSize": 512, "encoding": "terrarium"});
        let from_tilejson = tiled(json!({"type": "raster-dem", "url": "x"})).tile_json(Some(&tj));
        assert_eq!((from_tilejson.tile_size, from_tilejson.dem_encoding()), (512.0, DemEncoding::Terrarium));
        let overridden = tiled(json!({"type": "raster-dem", "url": "x", "tileSize": 256, "encoding": "mapbox"}))
            .tile_json(Some(&tj));
        assert_eq!((overridden.tile_size, overridden.encoding), (256.0, Some(TileEncoding::Dem(DemEncoding::Mapbox))));
        let dem = tiled(json!({"type": "raster-dem", "tiles": []}));
        for doc in [None, Some(json!({"encoding":"unknown"})), Some(json!({"encoding":false}))] {
            let meta = dem.tile_json(doc.as_ref());
            assert_eq!(meta.encoding, None);
            assert_eq!(meta.dem_encoding(), DemEncoding::Mapbox);
        }
        for encoding in [DemEncoding::Mapbox, DemEncoding::Terrarium, DemEncoding::Custom] {
            let meta = dem.tile_json(Some(&json!({"encoding":encoding.as_str()})));
            assert_eq!(meta.encoding, Some(TileEncoding::Dem(encoding)));
            assert_eq!(meta.dem_encoding(), encoding);
            assert_eq!(meta.vector_encoding(), VectorEncoding::Mvt);
        }
    }

    #[test]
    fn vector_id_properties_survive_document_assembly() {
        let doc = crate::style::Style::parse(json!({
            "version":8, "layers":[], "sources":{
                "shared":{"type":"vector","url":"tiles.json","promoteId":"fid"},
                "mapped":{"type":"vector","tiles":["tile"],"promoteId":{"roads":"rid","water":"wid"}}
            }
        }))
        .unwrap();
        let sources = doc.into_parts().sources;
        let ids = |name: &str| {
            sources.iter().find(|(id, _)| id == name).unwrap().1.tiled().unwrap().promote_id.as_ref().unwrap()
        };
        assert_eq!(ids("shared").property_for_layer("anything"), Some("fid"));
        assert_eq!(ids("mapped").property_for_layer("roads"), Some("rid"));
        assert_eq!(ids("mapped").property_for_layer("water"), Some("wid"));
        assert_eq!(ids("mapped").property_for_layer("missing"), None);
        assert!(tiled(json!({"type":"raster","promoteId":"fid"})).promote_id.is_none());
        assert!(tiled(json!({"type":"vector","promoteId":{"roads":42}})).promote_id.is_none());
        let options = GeoJsonOptions::from_json(&json!({"promoteId":{"roads":"rid"}}));
        assert_eq!(options.promote_id, None);
        assert_eq!(GeoJsonOptions::from_json(&json!({"promoteId":"fid"})).promote_id.as_deref(), Some("fid"));
    }

    #[test]
    fn listed_tiles_override_a_tilejson_that_is_still_fetched() {
        let listed = tiled(json!({"type": "vector", "url": "/x.json", "tiles": ["/t/{z}/{x}/{y}"], "minzoom": null}));
        assert_eq!(listed.url.as_deref(), Some("/x.json"));
        assert_eq!(listed.tile_json(None).tiles, ["/t/{z}/{x}/{y}"]);
        // Only the document knows these limits. The style's templates still win.
        let document = json!({"tiles": ["/other/{z}/{x}/{y}"], "minzoom": 3, "maxzoom": 9, "bounds": [1, 2, 3, 4]});
        let merged = listed.tile_json(Some(&document));
        assert_eq!(merged.tiles, ["/t/{z}/{x}/{y}"]);
        assert_eq!((merged.min_zoom, merged.max_zoom), (3., 9.));
        assert_eq!(merged.bounds, Some([1., 2., 3., 4.]));
        assert_eq!(tiled(json!({"type": "vector", "tiles": ["/t/{z}/{x}/{y}"]})).url, None);
    }

    #[test]
    fn image_sources_may_start_without_a_url() {
        let corners = json!([[0, 1], [1, 1], [1, 0], [0, 0]]);
        let Source::Image(empty) = Source::from_json(json!({"type": "image", "coordinates": corners})) else {
            panic!()
        };
        assert_eq!((empty.url, empty.coordinates[1]), (None, [1., 1.]));
        let Source::Image(image) = Source::from_json(json!({"type": "image", "url": "a.png", "coordinates": corners}))
        else {
            panic!()
        };
        assert_eq!(image.url.as_deref(), Some("a.png"));
    }

    #[test]
    fn dem_factors_come_from_the_style_source() {
        let src = tiled(json!({"type": "raster-dem", "url": "x", "redFactor": 2, "baseShift": -1}));
        assert_eq!(src.dem_factors, [2.0, 1.0, 1.0, -1.0]);
    }

    #[test]
    fn geojson_data_is_moved_out_with_the_options() {
        let src = Source::from_json(json!({
            "type": "geojson", "data": "/a.geojson", "maxzoom": 10, "cluster": true, "clusterRadius": 0,
            "clusterProperties": {"sum": ["+", ["get", "n"]]}, "filter": ["==", ["get", "k"], 1]
        }));
        let Source::GeoJson(g) = src else { panic!() };
        assert_eq!(g.data, json!("/a.geojson"));
        let cluster = g.options.cluster.unwrap();
        assert_eq!((cluster.max_zoom, cluster.min_points, cluster.radius), (9, 2, 50.0));
        assert_eq!(cluster.properties.len(), 1);
        assert!(g.options.filter.is_some());
        let empty = GeoJsonOptions::from_json(&json!({"filter": []}));
        assert!(empty.filter.is_none() && empty.cluster.is_none());
    }

    #[test]
    fn image_coordinates_default_independently() {
        let source = Source::from_json(json!({"type":"image", "coordinates":[[1,2], [3], [null,4]]}));
        let Source::Image(image) = source else { panic!() };
        assert_eq!(image.coordinates, [[1., 2.], [3., 0.], [0., 4.], [0., 0.]]);
    }

    #[test]
    fn tile_zoom_bounds_preserve_source_and_document_precision() {
        let source = tiled(json!({"type":"vector", "minzoom":1.5, "url":"tiles.json"}));
        let metadata = json!({"minzoom":2.25, "maxzoom":300.75});
        let merged = source.tile_json(Some(&metadata));
        assert_eq!((merged.min_zoom, merged.max_zoom), (1.5, 300.75));
        let raster = tiled(json!({"type":"raster","maxzoom":12.5}));
        let merged = raster.tile_json(Some(&metadata));
        assert_eq!((merged.min_zoom, merged.max_zoom), (2.25, 12.5));
    }

    #[test]
    fn attribution_resolves_before_type_checking() {
        let html = r#"<a href="https://example.org">© Example</a>"#;
        let doc = json!({"attribution": html});
        for kind in ["vector", "raster", "raster-dem"] {
            let source = tiled(json!({"type":kind, "url":"tiles.json"}));
            assert_eq!(source.tile_json(None).attribution, None);
            assert_eq!(source.tile_json(Some(&doc)).attribution.as_deref(), Some(html));
            assert_eq!(source.tile_json(Some(&json!({"attribution":false}))).attribution, None);
            for (value, expected) in
                [(J::Null, Some(html)), (json!(""), Some("")), (json!("style"), Some("style")), (json!(1), None)]
            {
                let source = tiled(json!({"type":kind, "url":"tiles.json", "attribution":value}));
                assert_eq!(source.tile_json(Some(&doc)).attribution.as_deref(), expected, "{kind} {value}");
            }
        }
    }

    #[test]
    fn geojson_keeps_raw_attribution() {
        for (value, expected) in
            [(J::Null, None), (json!(false), None), (json!(""), Some("")), (json!("<b>©</b>"), Some("<b>©</b>"))]
        {
            let options = GeoJsonOptions::from_json(&json!({"type":"geojson","attribution":value}));
            assert_eq!(options.attribution.as_deref(), expected);
        }
        assert!(GeoJsonOptions::from_json(&json!({})).attribution.is_none());
    }

    #[test]
    fn sparse_vector_tiles_resolve_style_before_tilejson() {
        let source = tiled(json!({"type":"vector","url":"tiles.json"}));
        let sparse = json!({"sparse":true});
        assert!(!source.tile_json(None).sparse);
        assert!(!source.tile_json(Some(&json!({"sparse":"true"}))).sparse);
        assert!(source.tile_json(Some(&sparse)).sparse);
        for (value, expected) in [(J::Null, true), (json!(false), false), (json!("true"), false)] {
            let source = tiled(json!({"type":"vector","url":"tiles.json","sparse":value}));
            assert_eq!(source.tile_json(Some(&sparse)).sparse, expected, "{value}");
        }
        let inline = tiled(json!({"type":"vector","tiles":["/{z}/{x}/{y}"],"sparse":true}));
        assert!(inline.tile_json(None).sparse);
        assert!(inline.tile_json(Some(&json!({"sparse":false}))).sparse);
    }

    #[test]
    fn null_and_invalid_tile_overrides_are_distinct() {
        let style = tiled(json!({"type":"raster", "url":"tiles.json", "tiles":null,
                                "minzoom":null, "maxzoom":"bad", "bounds":[1,2]}));
        assert_eq!(style.url.as_deref(), Some("tiles.json"));
        let document = json!({"tiles":["template"], "minzoom":5, "maxzoom":16, "bounds":[1,2,3,4]});
        let merged = style.tile_json(Some(&document));
        assert_eq!(merged.tiles, ["template"]);
        assert_eq!((merged.min_zoom, merged.max_zoom), (5., 22.));
        assert_eq!(merged.bounds, None);
    }

    #[test]
    fn geojson_layer_promote_id_and_source_equality() {
        let opts = GeoJsonOptions::from_json(&json!({"promoteId": {"_geojsonTileLayer": "fid"}}));
        assert_eq!(opts.promote_id, None);
        assert_eq!(opts.layer_promote_id.as_deref(), Some("fid"));

        let style = crate::style::Style::parse_lenient(json!({
            "version": 8,
            "sources": {"g": {"type": "geojson", "data": {}, "promoteId": {"_geojsonTileLayer": "fid"}}},
            "layers": [{"id": "pts", "type": "circle", "source": "g"}]
        }));
        let reqs = style.requirements(0.0..24.0);
        assert!(reqs[&("g".into(), None)].properties.contains("fid"));

        let a = tiled(json!({"type": "vector", "url": "a.json", "minzoom": 2}));
        let b = a.clone();
        let c = tiled(json!({"type": "vector", "url": "a.json", "minzoom": 3}));
        assert_eq!(a, b);
        assert_ne!(a, c);

        let Source::Image(img1) = Source::from_json(
            json!({"type": "image", "url": "a.png", "coordinates": [[0, 1], [1, 1], [1, 0], [0, 0]]}),
        ) else {
            panic!()
        };
        assert_eq!(img1, img1.clone());
    }
}

#[cfg(feature = "archive")]
variants!(Source {
    0 => Vector(a),
    1 => Raster(a),
    2 => RasterDem(a),
    3 => GeoJson(a),
    4 => Image(a),
    5 => Unsupported(a),
});

#[cfg(feature = "archive")]
record!(ImageSource { url, coordinates });
