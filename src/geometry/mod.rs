//! Geometry predicates and approximate geographic distance for style expressions.

use crate::math;
use alloc::vec::Vec;
mod geojson;
mod projected;

use super::expr::CanonicalTileId;
use crate::GeometryType;
use crate::sync::Mutex;
use crate::value::number::js_min;
pub(crate) use geojson::distance_geometries;

pub const EXTENT: f64 = 8192.0;

type P = [f64; 2];
type BBox = [f64; 4];

#[derive(Debug, Clone)]
pub enum SimpleGeometry {
    Point(P),
    LineString(Vec<P>),
    Polygon(Vec<Vec<P>>),
}

fn mercator_x(lng: f64) -> f64 {
    (180.0 + lng) / 360.0
}

fn mercator_y(lat: f64) -> f64 {
    (180.0
        - (180.0 / core::f64::consts::PI)
            * math::ln(math::tan(core::f64::consts::PI / 4.0 + lat * core::f64::consts::PI / 360.0)))
        / 360.0
}

fn tile_coordinates(p: P, world: f64) -> P {
    let round = super::value::js_round;
    [round(mercator_x(p[0]) * world), round(mercator_y(p[1]) * world)]
}

fn tile_to_lnglat(c: CanonicalTileId) -> impl Fn(P) -> P + Copy {
    let tiles = math::powi(2.0, c.z as i32);
    move |p| {
        let x = (p[0] / EXTENT + c.x as f64) / tiles;
        let y = (p[1] / EXTENT + c.y as f64) / tiles;
        [
            x * 360.0 - 180.0,
            (360.0 / core::f64::consts::PI)
                * math::atan(math::exp((180.0 - y * 360.0) * core::f64::consts::PI / 180.0))
                - 90.0,
        ]
    }
}

fn update_bbox(b: &mut BBox, p: P) {
    b[0] = b[0].min(p[0]);
    b[1] = b[1].min(p[1]);
    b[2] = b[2].max(p[0]);
    b[3] = b[3].max(p[1]);
}

const EMPTY_BBOX: BBox = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];

fn bounds_strictly_inside(a: &BBox, b: &BBox) -> bool {
    !(a[0] <= b[0] || a[2] >= b[2] || a[1] <= b[1] || a[3] >= b[3])
}

fn ray_intersect(p: P, p1: P, p2: P) -> bool {
    (p1[1] > p[1]) != (p2[1] > p[1]) && p[0] < (p2[0] - p1[0]) * (p[1] - p1[1]) / (p2[1] - p1[1]) + p1[0]
}

fn point_on_boundary(p: P, p1: P, p2: P) -> bool {
    let (x1, y1, x2, y2) = (p[0] - p1[0], p[1] - p1[1], p[0] - p2[0], p[1] - p2[1]);
    x1 * y2 - x2 * y1 == 0.0 && x1 * x2 <= 0.0 && y1 * y2 <= 0.0
}

fn cross_product(a: P, b: P) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn endpoints_straddle_line(p1: P, p2: P, q1: P, q2: P) -> bool {
    let (x1, y1) = (p1[0] - q1[0], p1[1] - q1[1]);
    let (x2, y2) = (p2[0] - q1[0], p2[1] - q1[1]);
    let (x3, y3) = (q2[0] - q1[0], q2[1] - q1[1]);
    let d1 = x1 * y3 - x3 * y1;
    let d2 = x2 * y3 - x3 * y2;
    (d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0)
}

fn segments_cross_strictly(a: P, b: P, c: P, d: P) -> bool {
    let vp = [b[0] - a[0], b[1] - a[1]];
    let vq = [d[0] - c[0], d[1] - c[1]];
    if cross_product(vq, vp) == 0.0 {
        return false;
    }
    endpoints_straddle_line(a, b, c, d) && endpoints_straddle_line(c, d, a, b)
}

fn point_within_polygon(p: P, rings: &[Vec<P>], include_boundary: bool) -> bool {
    point_in_edges(p, rings.iter().flat_map(|ring| ring.windows(2)), include_boundary)
}

fn point_in_edges<'a>(p: P, mut edges: impl Iterator<Item = &'a [P]>, include_boundary: bool) -> bool {
    // On Wasm, driving flat_map with next() avoids a large nested block loop.
    #[cfg(target_arch = "wasm32")]
    let mut edges = core::iter::from_fn(|| edges.next());
    edges
        .try_fold(false, |inside, edge| {
            // Both endpoints strictly on the same side of the ray can neither
            // cross it nor contain the point. Keep ties for the boundary test.
            if (p[1] - edge[0][1]) * (p[1] - edge[1][1]) > 0. {
                return Some(inside);
            }
            if point_on_boundary(p, edge[0], edge[1]) {
                return None;
            }
            Some(inside ^ ray_intersect(p, edge[0], edge[1]))
        })
        .unwrap_or(include_boundary)
}

/// Wrap the feature point to a neighboring world when it brings the point closer to the polygon.
fn wrap_point(mut p: P, poly: &BBox, world: f64) -> P {
    if p[0] < poly[0] || p[0] > poly[2] {
        let half = world * 0.5;
        let mut shift = if p[0] - poly[0] > half {
            -world
        } else if poly[0] - p[0] > half {
            world
        } else {
            0.0
        };
        if shift == 0.0 {
            shift = if p[0] - poly[2] > half {
                -world
            } else if poly[2] - p[0] > half {
                world
            } else {
                0.0
            };
        }
        p[0] += shift;
    }
    p
}

#[derive(Debug)]
pub struct Within {
    pub(crate) polygons: Vec<Vec<Vec<P>>>,
    // Global tile coordinates depend only on zoom. Retain at most one projection per expression.
    projected: Mutex<Option<Projection>>,
}

#[derive(Debug)]
struct Projection {
    zoom: u8,
    world: f64,
    bbox: BBox,
    polygons: Vec<projected::Polygon>,
}

impl Within {
    pub fn parse(input: &serde_json::Value) -> Option<Self> {
        Some(Self { polygons: geojson::within_polygons(input)?, projected: Mutex::new(None) })
    }

    fn project(&self, zoom: u8) -> Projection {
        let world = math::powi(2.0, zoom as i32) * EXTENT;
        let mut bbox = EMPTY_BBOX;
        let polygons = self.polygons.iter().map(|poly| projected::Polygon::project(poly, world, &mut bbox)).collect();
        Projection { zoom, world, bbox, polygons }
    }

    pub fn contains<I, L>(&self, geometry_type: Option<GeometryType>, paths: impl Fn() -> I, c: CanonicalTileId) -> bool
    where
        I: Iterator<Item = L>,
        L: Iterator<Item = P> + Clone,
    {
        let is_line = match geometry_type {
            Some(GeometryType::Point) => false,
            Some(GeometryType::LineString) => true,
            _ => return false,
        };
        let mut local = None;
        let mut guard = crate::sync::try_lock(&self.projected);
        let cached = guard.as_deref_mut().unwrap_or(&mut local);
        if cached.as_ref().is_some_and(|p| p.zoom != c.z) {
            *cached = None;
        }
        let projected = cached.get_or_insert_with(|| self.project(c.z));
        // Even an empty point set must fit strictly inside the polygon bounds.
        if projected.bbox == EMPTY_BBOX {
            return false;
        }
        let shift = [c.x as f64 * EXTENT, c.y as f64 * EXTENT];
        let translate = |p: P| [p[0] + shift[0], p[1] + shift[1]];
        let points = || paths().flatten().map(translate);
        let wrap = |p| wrap_point(p, &projected.bbox, projected.world);
        if !is_line {
            return points().map(wrap).all(|p| {
                bounds_strictly_inside(&[p[0], p[1], p[0], p[1]], &projected.bbox)
                    && projected.polygons.iter().any(|poly| poly.contains(p))
            });
        }
        // Lines wider than half a world must keep their original X coordinates.
        let mut bbox = bounds(points());
        let wrap_line = bbox[2] - bbox[0] <= projected.world * 0.5;
        if wrap_line {
            bbox = bounds(points().map(wrap));
        }
        if !bounds_strictly_inside(&bbox, &projected.bbox) {
            return false;
        }
        paths().all(|line| {
            let line = line.map(translate).map(|p| if wrap_line { wrap(p) } else { p });
            projected.polygons.iter().any(|poly| poly.contains_line(line.clone()))
        })
    }
}

struct CheapRuler {
    kx: f64,
    ky: f64,
}

type Segment = [P; 2];

struct MetricSegment {
    ends: Segment,
    delta: P,
    length_squared: f64,
}

impl MetricSegment {
    fn new(ends: Segment, ruler: &CheapRuler) -> Self {
        let delta = ruler.displacement(ends[1], ends[0]);
        Self { ends, delta, length_squared: delta[0] * delta[0] + delta[1] * delta[1] }
    }

    fn squared_distance(&self, point: P, ruler: &CheapRuler) -> f64 {
        let [start, end] = self.ends;
        let [dx, dy] = self.delta;
        let closest = if self.delta == [0., 0.] {
            start
        } else {
            let [px, py] = ruler.displacement(point, start);
            let along = (px * dx + py * dy) / self.length_squared;
            if along > 1.0 {
                end
            } else if along > 0.0 {
                [start[0] + dx / ruler.kx * along, start[1] + dy / ruler.ky * along]
            } else {
                start
            }
        };
        ruler.squared_distance(point, closest)
    }

    fn squared_separation(&self, other: &Self, ruler: &CheapRuler) -> f64 {
        // A segment that cannot produce a finite distance contributes no
        // candidate, just as it does in a point-to-line search.
        let finite = |distance: f64| if distance.is_finite() { distance } else { f64::NAN };
        let to_other = self.ends.map(|point| finite(other.squared_distance(point, ruler)));
        let to_self = other.ends.map(|point| finite(self.squared_distance(point, ruler)));
        js_min(js_min(to_other[0], to_other[1]), js_min(to_self[0], to_self[1]))
    }
}

fn open_edges(points: &[P]) -> impl Iterator<Item = Segment> + Clone + '_ {
    points.windows(2).map(|pair| [pair[0], pair[1]])
}

fn polygon_edges(rings: &[Vec<P>]) -> impl Iterator<Item = Segment> + Clone + '_ {
    rings.iter().flat_map(|ring| {
        let closing = ring.last().zip(ring.first()).map(|(&end, &start)| [end, start]);
        closing.into_iter().chain(open_edges(ring))
    })
}

impl CheapRuler {
    fn new(lat: f64) -> Self {
        const RE: f64 = 6378.137;
        const FE: f64 = 1.0 / 298.257223563;
        const E2: f64 = FE * (2.0 - FE);
        let m = core::f64::consts::PI / 180.0 * RE * 1000.0;
        let coslat = math::cos(lat.to_radians());
        let w2 = 1.0 / (1.0 - E2 * (1.0 - coslat * coslat));
        let w = math::sqrt(w2);
        CheapRuler { kx: m * w * coslat, ky: m * w * w2 * (1.0 - E2) }
    }

    #[inline]
    fn wrap(d: f64) -> f64 {
        if d.abs() <= 180.0 { d } else { Self::wrap_across_dateline(d) }
    }

    #[cold]
    fn wrap_across_dateline(mut d: f64) -> f64 {
        // Repeated subtraction may not even change a very large f64.
        d %= 360.0;
        if d < -180.0 {
            d + 360.0
        } else if d > 180.0 {
            d - 360.0
        } else {
            d
        }
    }

    fn displacement(&self, to: P, from: P) -> P {
        [Self::wrap(to[0] - from[0]) * self.kx, (to[1] - from[1]) * self.ky]
    }

    fn squared_distance(&self, a: P, b: P) -> f64 {
        let [dx, dy] = self.displacement(a, b);
        dx * dx + dy * dy
    }

    fn distance(&self, a: P, b: P) -> f64 {
        math::sqrt(self.squared_distance(a, b))
    }

    fn distance_to_line(&self, point: P, line: &[P]) -> f64 {
        let nearest = open_edges(line)
            .map(|edge| MetricSegment::new(edge, self).squared_distance(point, self))
            .fold(f64::INFINITY, f64::min);
        if nearest.is_finite() { math::sqrt(nearest) } else { f64::NAN }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Connectivity {
    Points,
    Line,
}

impl Connectivity {
    fn scan_limit(self) -> usize {
        match self {
            Self::Points => 100,
            Self::Line => 50,
        }
    }

    // A line shares its middle vertex across halves so each edge occurs
    // exactly once. Independent points belong to just one half.
    fn partitions(self, points: &[P]) -> [Option<&[P]>; 2] {
        let overlap = usize::from(self == Self::Line);
        if points.len() <= 1 + overlap {
            return [Some(points), None];
        }
        let mid = points.len() / 2;
        [Some(&points[..mid + overlap]), Some(&points[mid..])]
    }

    fn bounded_parts(self, points: &[P]) -> [Option<(&[P], BBox)>; 2] {
        self.partitions(points).map(|part| part.map(|slice| (slice, bounds(slice.iter().copied()))))
    }
}

fn bounds(points: impl Iterator<Item = P>) -> BBox {
    let mut b = EMPTY_BBOX;
    for p in points {
        update_bbox(&mut b, p);
    }
    b
}

fn bbox_distance(a: &BBox, b: &BBox, ruler: &CheapRuler) -> f64 {
    let valid = |b: &BBox| {
        b[0] != f64::NEG_INFINITY && b[1] != f64::NEG_INFINITY && b[2] != f64::INFINITY && b[3] != f64::INFINITY
    };
    if !valid(a) || !valid(b) {
        return f64::NAN;
    }
    let mut dx = 0.0;
    let mut dy = 0.0;
    if a[2] < b[0] {
        dx = b[0] - a[2];
    }
    if a[0] > b[2] {
        dx = a[0] - b[2];
    }
    if a[1] > b[3] {
        dy = a[1] - b[3];
    }
    if a[3] < b[1] {
        dy = b[1] - a[3];
    }
    ruler.distance([0.0, 0.0], [dx, dy])
}

fn edge_set_distance(
    left: impl Iterator<Item = Segment>,
    right: impl Iterator<Item = Segment> + Clone,
    ruler: &CheapRuler,
) -> f64 {
    let mut nearest = f64::INFINITY;
    for edge in left {
        let metric = MetricSegment::new(edge, ruler);
        for other in right.clone() {
            if segments_cross_strictly(edge[0], edge[1], other[0], other[1]) {
                return 0.0;
            }
            nearest = js_min(nearest, metric.squared_separation(&MetricSegment::new(other, ruler), ruler));
        }
    }
    math::sqrt(nearest)
}

fn point_set_distance(left: &[P], right: &[P], ruler: &CheapRuler) -> f64 {
    let mut d = f64::INFINITY;
    for a in left {
        for b in right {
            d = js_min(d, ruler.distance(*a, *b));
            if d == 0.0 {
                return d;
            }
        }
    }
    d
}

fn point_to_polygon(p: P, poly: &[Vec<P>], ruler: &CheapRuler) -> f64 {
    if point_within_polygon(p, poly, true) {
        return 0.0;
    }
    let mut d = f64::INFINITY;
    for ring in poly {
        if let (Some(&front), Some(&back)) = (ring.first(), ring.last())
            && front != back
        {
            d = js_min(d, ruler.distance_to_line(p, &[back, front]));
            if d == 0.0 {
                return d;
            }
        }
        d = js_min(d, ruler.distance_to_line(p, ring));
        if d == 0.0 {
            return d;
        }
    }
    d
}

fn line_to_polygon(line: &[P], poly: &[Vec<P>], ruler: &CheapRuler) -> f64 {
    if line.iter().any(|&p| point_within_polygon(p, poly, true)) {
        return 0.0;
    }
    edge_set_distance(open_edges(line), polygon_edges(poly), ruler)
}

fn has_vertex_in_polygon(a: &[Vec<P>], b: &[Vec<P>]) -> bool {
    a.iter().flatten().any(|&p| point_within_polygon(p, b, true))
}

fn polygon_to_polygon(a: &[Vec<P>], b: &[Vec<P>], ruler: &CheapRuler, current: f64) -> f64 {
    let (b1, b2) = (bounds(a.iter().flatten().copied()), bounds(b.iter().flatten().copied()));
    if current != f64::INFINITY && bbox_distance(&b1, &b2, ruler) >= current {
        return current;
    }
    if bounds_strictly_inside(&b1, &b2) {
        if has_vertex_in_polygon(a, b) {
            return 0.0;
        }
    } else if has_vertex_in_polygon(b, a) {
        return 0.0;
    }
    edge_set_distance(polygon_edges(a), polygon_edges(b), ruler)
}

/// Process the candidate with the largest lower bound first to preserve search order.
fn pop_largest_lower_bound<T>(pending: &mut Vec<(f64, T)>) -> Option<(f64, T)> {
    let index = (0..pending.len())
        .max_by(|&a, &b| pending[a].0.partial_cmp(&pending[b].0).unwrap_or(core::cmp::Ordering::Equal))?;
    Some(pending.swap_remove(index))
}

fn distance_to_polygon(
    points: &[P],
    kind: Connectivity,
    polygon: &[Vec<P>],
    ruler: &CheapRuler,
    current: f64,
) -> Option<f64> {
    let first = *points.first()?;
    let mut best = js_min(ruler.distance(first, *polygon.first()?.first()?), current);
    if best == 0.0 {
        return Some(best);
    }
    if kind == Connectivity::Points && points.len() == 1 {
        return Some(js_min(best, point_to_polygon(first, polygon, ruler)));
    }
    let mut pending = Vec::new();
    let mut root = Some((0.0, points));
    let mut polygon_bounds = None;
    while let Some((lower_bound, part)) = root.take().or_else(|| pop_largest_lower_bound(&mut pending)) {
        if lower_bound >= best {
            continue;
        }
        if part.len() > kind.scan_limit() {
            let target = polygon_bounds.get_or_insert_with(|| bounds(polygon.iter().flatten().copied()));
            for (slice, bbox) in kind.bounded_parts(part).into_iter().flatten() {
                let bound = bbox_distance(&bbox, target, ruler);
                if bound < best {
                    pending.push((bound, slice));
                }
            }
        } else if kind == Connectivity::Line {
            let distance = line_to_polygon(part, polygon, ruler);
            if distance.is_nan() || distance == 0.0 {
                return Some(distance);
            }
            best = js_min(best, distance);
        } else {
            for &point in part {
                best = js_min(best, point_to_polygon(point, polygon, ruler));
                if best == 0.0 {
                    return Some(0.0);
                }
            }
        }
    }
    Some(best)
}

fn distance_between_parts(
    left: &[P],
    left_kind: Connectivity,
    right: &[P],
    right_kind: Connectivity,
    ruler: &CheapRuler,
    current: f64,
) -> Option<f64> {
    use Connectivity::{Line, Points};
    let mut best = js_min(current, ruler.distance(*left.first()?, *right.first()?));
    if best == 0.0 || (left_kind == Points && right_kind == Points && left.len() == 1 && right.len() == 1) {
        return Some(best);
    }
    // Scan the root directly so small inputs never allocate a work queue.
    let mut pending = Vec::new();
    let mut root = Some((0.0, (left, right)));
    while let Some((lower_bound, (a, b))) = root.take().or_else(|| pop_largest_lower_bound(&mut pending)) {
        if lower_bound >= best {
            continue;
        }
        if a.len() > left_kind.scan_limit() || b.len() > right_kind.scan_limit() {
            let right_parts = right_kind.bounded_parts(b);
            for (x, x_bounds) in left_kind.bounded_parts(a).into_iter().flatten() {
                for &(y, y_bounds) in right_parts.iter().flatten() {
                    let bound = bbox_distance(&x_bounds, &y_bounds, ruler);
                    if bound < best {
                        pending.push((bound, (x, y)));
                    }
                }
            }
            continue;
        }
        match (left_kind, right_kind) {
            (Line, Line) => best = js_min(best, edge_set_distance(open_edges(a), open_edges(b), ruler)),
            (Points, Points) => best = js_min(best, point_set_distance(a, b, ruler)),
            (Line, Points) | (Points, Line) => {
                let (line, points) = if left_kind == Line { (a, b) } else { (b, a) };
                for &point in points {
                    best = js_min(best, ruler.distance_to_line(point, line));
                    if best == 0.0 {
                        return Some(best);
                    }
                }
            }
        }
    }
    Some(best)
}

fn signed_area(ring: impl DoubleEndedIterator<Item = P> + Clone) -> f64 {
    let Some(mut prev) = ring.clone().next_back() else { return 0. };
    let mut sum = 0.0;
    for p in ring {
        sum += (prev[0] - p[0]) * (p[1] + prev[1]);
        prev = p;
    }
    sum
}

/// Classify in tile coordinates, projecting each retained ring directly into its polygon.
fn project_polygons<L: DoubleEndedIterator<Item = P> + Clone>(
    rings: impl ExactSizeIterator<Item = L>,
    c: CanonicalTileId,
) -> Vec<Vec<Vec<P>>> {
    let to_ll = tile_to_lnglat(c);
    let project = |ring: L| ring.map(to_ll).collect();
    let single = rings.len() == 1;
    let mut polygons: Vec<Vec<Vec<P>>> = Vec::new();
    let mut outer_ccw = None;
    for ring in rings {
        if single {
            return vec![vec![project(ring)]];
        }
        let area = signed_area(ring.clone());
        if area == 0.0 {
            continue;
        }
        let ccw = area < 0.0;
        if *outer_ccw.get_or_insert(ccw) == ccw {
            polygons.push(vec![project(ring)]);
        } else if let Some(poly) = polygons.last_mut() {
            poly.push(project(ring));
        }
    }
    polygons
}

/// Return `None` if a required vertex is missing. With no target geometries the
/// minimum stays at infinity, provided the feature itself can be evaluated.
pub fn distance<L: ExactSizeIterator<Item = P> + DoubleEndedIterator + Clone>(
    geometry_type: Option<GeometryType>,
    geometry: impl ExactSizeIterator<Item = L>,
    c: CanonicalTileId,
    geoms: &[SimpleGeometry],
) -> Option<f64> {
    let mut geometry = geometry.peekable();
    let count = geometry.len();
    let Some(first) = geometry.peek() else { return Some(f64::NAN) };
    match geometry_type {
        Some(t @ (GeometryType::Point | GeometryType::LineString)) => {
            let kind = if t == GeometryType::LineString { Connectivity::Line } else { Connectivity::Points };
            let to_ll = tile_to_lnglat(c);
            let single;
            let many;
            let pts: &[P] = if count == 1 && first.len() == 1 {
                single = to_ll(first.clone().next()?);
                core::slice::from_ref(&single)
            } else {
                many = geometry.flatten().map(to_ll).collect::<Vec<_>>();
                &many
            };
            let ruler = CheapRuler::new(pts.first()?[1]);
            let mut d = f64::INFINITY;
            for g in geoms {
                d = js_min(
                    d,
                    match g {
                        SimpleGeometry::Point(p) => {
                            distance_between_parts(pts, kind, &[*p], Connectivity::Points, &ruler, d)?
                        }
                        SimpleGeometry::LineString(l) => {
                            distance_between_parts(pts, kind, l, Connectivity::Line, &ruler, d)?
                        }
                        SimpleGeometry::Polygon(poly) => distance_to_polygon(pts, kind, poly, &ruler, d)?,
                    },
                );
                if d == 0.0 {
                    return Some(d);
                }
            }
            Some(d)
        }
        Some(GeometryType::Polygon) => {
            if first.len() == 0 {
                return Some(f64::NAN);
            }
            let polygons = project_polygons(geometry, c);
            let ruler = CheapRuler::new(polygons.first()?.first()?.first()?[1]);
            let mut d = f64::INFINITY;
            for g in geoms {
                for poly in &polygons {
                    d = js_min(
                        d,
                        match g {
                            SimpleGeometry::Point(p) => {
                                distance_to_polygon(&[*p], Connectivity::Points, poly, &ruler, d)?
                            }
                            SimpleGeometry::LineString(l) => {
                                distance_to_polygon(l, Connectivity::Line, poly, &ruler, d)?
                            }
                            SimpleGeometry::Polygon(p2) => polygon_to_polygon(poly, p2, &ruler, d),
                        },
                    );
                    if d == 0.0 {
                        return Some(d);
                    }
                }
            }
            Some(d)
        }
        _ => Some(f64::NAN),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ray_prefilter_preserves_boundary_and_crossing_tests() {
        let tiny = f64::from_bits(1);
        let ordinates = [-f64::MAX, -1., -tiny, -0., 0., tiny, 1., f64::MAX, f64::INFINITY, f64::NAN];
        for y in ordinates {
            for a in ordinates {
                for b in ordinates {
                    for (x1, x2) in [(-1., 1.), (1., -1.), (0., 0.), (1., 1.), (-1., -1.)] {
                        let p = [0., y];
                        let edge = [[x1, a], [x2, b]];
                        for include in [false, true] {
                            let expected = if point_on_boundary(p, edge[0], edge[1]) {
                                include
                            } else {
                                ray_intersect(p, edge[0], edge[1])
                            };
                            let actual = point_in_edges(p, core::iter::once(edge.as_slice()), include);
                            assert_eq!(actual, expected, "p={p:?} edge={edge:?} include={include}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn longitude_wrap_keeps_signed_half_turns_and_handles_large_offsets() {
        for (d, wrapped) in [(180., 180.), (181., -179.), (540., 180.), (900., 180.), (1081., 1.)] {
            assert_eq!(CheapRuler::wrap(d), wrapped);
            assert_eq!(CheapRuler::wrap(-d), -wrapped);
        }
        assert!(CheapRuler::wrap(f64::MAX).abs() <= 180.);
        assert!(CheapRuler::wrap(f64::INFINITY).is_nan());
    }

    #[test]
    fn distance_handles_degenerate_lines_and_dateline_crossings() {
        let ruler = CheapRuler::new(0.);
        let p = [180., 1.];
        assert!(ruler.distance_to_line(p, &[[0., 1.]]).is_nan());
        assert_eq!(ruler.distance_to_line(p, &[[179., 0.], [-179., 0.]]), ruler.ky);
        assert_eq!(ruler.distance_to_line(p, &[[179., 1.], [179., 1.]]), ruler.kx);
    }

    #[test]
    fn edge_search_checks_the_closing_edge_of_an_open_ring() {
        let ruler = CheapRuler::new(0.);
        let polygon = [vec![[0., 0.], [4., 0.], [4., 4.]]];
        let line = [[0., 2.], [3., 2.]];
        let outside_edge = [[0., 2.], [0.5, 2.]];
        assert_eq!(edge_set_distance(open_edges(&line), polygon_edges(&polygon), &ruler), 0.);
        assert!(edge_set_distance(open_edges(&outside_edge), polygon_edges(&polygon), &ruler) > 0.);
        assert!(edge_set_distance(open_edges(&[]), polygon_edges(&polygon), &ruler).is_infinite());
    }

    #[test]
    fn segment_distance_propagates_an_invalid_endpoint() {
        let ruler = CheapRuler::new(0.);
        let a = MetricSegment::new([[0., 0.], [1., 0.]], &ruler);
        let b = MetricSegment::new([[0., 1.], [f64::NAN, 1.]], &ruler);
        assert!(a.squared_separation(&b, &ruler).is_nan());
        assert!(b.squared_separation(&a, &ruler).is_nan());
    }

    #[test]
    fn line_partitions_keep_the_edge_across_the_midpoint() {
        use Connectivity::{Line, Points};
        let ruler = CheapRuler::new(0.);
        for len in [51, 52, 103, 204] {
            let line: Vec<_> = (0..len).map(|i| [(i as f64 - (len / 2) as f64) * 0.1, 0.]).collect();
            let point = [[-0.05, 1.]];
            let expected = Some(ruler.distance_to_line(point[0], &line));
            assert_eq!(distance_between_parts(&line, Line, &point, Points, &ruler, f64::INFINITY), expected);
            assert_eq!(distance_between_parts(&point, Points, &line, Line, &ruler, f64::INFINITY), expected);
            let crossing = [[-0.05, -1.], [-0.05, 1.]];
            assert_eq!(distance_between_parts(&line, Line, &crossing, Line, &ruler, f64::INFINITY), Some(0.));
            let polygon = [vec![[-0.06, -1.], [-0.04, -1.], [-0.05, 1.], [-0.06, -1.]]];
            assert_eq!(distance_to_polygon(&line, Line, &polygon, &ruler, f64::INFINITY), Some(0.));
        }
    }

    #[test]
    fn splitting_point_ranges_matches_exhaustive_search() {
        let ruler = CheapRuler::new(0.);
        let points: Vec<_> = (0..227).map(|i| [(i * 13 % 97) as f64, (i * 5 % 27) as f64]).collect();
        let other: Vec<_> = (0..115).map(|i| [(i * 7 % 73) as f64 + 0.25, (i * 11 % 19) as f64]).collect();
        let expected = point_set_distance(&points, &other, &ruler);
        assert_eq!(
            distance_between_parts(&points, Connectivity::Points, &other, Connectivity::Points, &ruler, f64::INFINITY),
            Some(expected)
        );
        let polygon = [vec![[10., -3.], [34., -3.], [25., -1.], [10., -3.]]];
        let expected = points.iter().map(|&p| point_to_polygon(p, &polygon, &ruler)).fold(f64::INFINITY, f64::min);
        assert_eq!(distance_to_polygon(&points, Connectivity::Points, &polygon, &ruler, f64::INFINITY), Some(expected));
    }
}

#[cfg(feature = "archive")]
variants!(SimpleGeometry {
    0 => Point(a),
    1 => LineString(a),
    2 => Polygon(a),
});

#[cfg(feature = "archive")]
record!(Within {
    polygons,
} skip { projected });
