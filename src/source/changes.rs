/// Option-level differences between two parsed [`Source`](super::Source) declarations.
///
/// Inline and remote GeoJSON `data` is excluded; compare or diff feature data
/// in the host. Fields that [`Source`](super::Source) does not retain (such as GeoJSON
/// `heightMode` or custom extension keys) are not compared. For
/// [`Source::Unsupported`](super::Source::Unsupported), options are not retained so [`Self::UNSUPPORTED`]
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
    /// At least one source is [`Source::Unsupported`](super::Source::Unsupported), whose options are not retained for comparison.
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
