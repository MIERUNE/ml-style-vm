//! Bounds for consecutive edges of a projected `within` polygon. Each
//! projected vertex is stored once, even at the boundary of two blocks.
use super::{BBox, P, bounds, point_in_edges, segments_cross_strictly, tile_coordinates, update_bbox};
use alloc::vec::Vec;

const EDGES: usize = 16;

#[derive(Debug)]
struct Block {
    bounds: BBox,
    start: usize,
    end: usize,
}

impl Block {
    fn overlaps(&self, query: BBox) -> bool {
        let [left, top, right, bottom] = self.bounds;
        // Include ties so that the exact boundary predicates still run.
        !(bottom < query[1] || top > query[3] || right < query[0] || left > query[2])
    }
}

#[derive(Debug)]
pub(super) struct Polygon {
    vertices: Vec<P>,
    blocks: Vec<Block>,
}

impl Polygon {
    pub(super) fn project(rings: &[Vec<P>], world: f64, extent: &mut BBox) -> Self {
        let mut vertices = Vec::with_capacity(rings.iter().map(Vec::len).sum());
        let mut blocks = Vec::new();
        for ring in rings {
            let first = vertices.len();
            for &point in ring {
                let p = tile_coordinates(point, world);
                update_bbox(extent, p);
                vertices.push(p);
            }
            let Some(last) = vertices.len().checked_sub(1) else { continue };
            // Adjacent blocks share an endpoint. Never join separate rings,
            // including rings that were supplied without a closing vertex.
            for start in (first..last).step_by(EDGES) {
                let end = (start + EDGES).min(last);
                let bounds = bounds(vertices[start..=end].iter().copied());
                blocks.push(Block { bounds, start, end });
            }
        }
        Self { vertices, blocks }
    }

    fn edges(&self, query: BBox) -> impl Iterator<Item = &[P]> {
        self.blocks
            .iter()
            .filter(move |block| block.overlaps(query))
            .flat_map(|block| self.vertices[block.start..=block.end].windows(2))
    }

    pub(super) fn contains(&self, p: P) -> bool {
        let ray = [p[0], p[1], f64::INFINITY, p[1]];
        if let [block] = self.blocks.as_slice() {
            return block.overlaps(ray) && point_in_edges(p, self.vertices[block.start..=block.end].windows(2), false);
        }
        point_in_edges(p, self.edges(ray), false)
    }

    pub(super) fn contains_line(&self, mut points: impl Iterator<Item = P>) -> bool {
        let Some(mut a) = points.next() else { return true };
        if !self.contains(a) {
            return false;
        }
        for b in points {
            let query = [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])];
            if !self.contains(b) || self.edges(query).any(|edge| segments_cross_strictly(a, b, edge[0], edge[1])) {
                return false;
            }
            a = b;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{EMPTY_BBOX, EXTENT, point_within_polygon};
    use core::f64::consts::TAU;

    #[test]
    fn single_block_ignores_isolated_vertices_and_excludes_boundaries() {
        let square = vec![[-5., -5.], [5., -5.], [5., 5.], [-5., 5.], [-5., -5.]];
        let rings = [vec![[20., 20.]], square, vec![], vec![[-20., -20.]]];
        let mut extent = EMPTY_BBOX;
        let poly = Polygon::project(&rings, EXTENT, &mut extent);
        assert_eq!(poly.blocks.len(), 1);
        let project = |p| tile_coordinates(p, EXTENT);
        assert!(poly.contains(project([0., 0.])));
        for p in [[-5., -5.], [5., 0.], [0., 5.], [-8., 0.], [8., 0.], [0., -8.]] {
            assert!(!poly.contains(project(p)), "{p:?}");
        }
        assert!(poly.contains_line([[-1., 0.], [2., 3.]].into_iter().map(project)));
        assert!(!poly.contains_line([[-1., 0.], [5., 3.]].into_iter().map(project)));
    }

    #[test]
    fn blocks_match_full_scans_for_points_and_segments() {
        for n in [5, EDGES, EDGES + 1, 2 * EDGES, 257] {
            let mut outer: Vec<P> = (0..n)
                .map(|i| {
                    let angle = i as f64 * TAU / n as f64;
                    [20. * angle.cos(), 20. * angle.sin()]
                })
                .collect();
            outer.push(outer[0]);
            let hole = vec![[-4., -4.], [4., -4.], [4., 4.], [-4., 4.], [-4., -4.]];
            let rings = [outer, vec![], hole, vec![[30., 0.]], vec![[31., 1.], [32., 1.]]];
            let mut extent = EMPTY_BBOX;
            let poly = Polygon::project(&rings, EXTENT, &mut extent);
            let projected: Vec<Vec<P>> =
                rings.iter().map(|ring| ring.iter().map(|&p| tile_coordinates(p, EXTENT)).collect()).collect();
            assert_eq!(poly.edges([f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY]).count(), n + 5);
            let inside = |p| point_within_polygon(p, &projected, false);
            let grid =
                (-6..=6).flat_map(|i| (-6..=6).map(move |j| tile_coordinates([4. * i as f64, 4. * j as f64], EXTENT)));
            for p in projected.iter().flatten().copied().chain(grid) {
                assert_eq!(poly.contains(p), inside(p), "point {p:?}, {n} outer edges");
                for end in [[-8., 0.], [3., 3.], [8., 0.], [0., -12.]] {
                    let q = tile_coordinates(end, EXTENT);
                    let expected = inside(p)
                        && inside(q)
                        && !projected
                            .iter()
                            .any(|ring| ring.windows(2).any(|e| segments_cross_strictly(p, q, e[0], e[1])));
                    assert_eq!(
                        poly.contains_line([p, q].into_iter()),
                        expected,
                        "segment {p:?} to {q:?}, {n} outer edges"
                    );
                }
            }
        }
    }
}
