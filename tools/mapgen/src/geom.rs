//! Geometry for map building: Web Mercator projection, clipping to tiles,
//! simplification and multipolygon ring assembly.

use std::collections::HashMap;

use ferrovelo_map::TileId;
use ferrovelo_map::feature::{BUFFER, EXTENT};

/// A point in normalised Web Mercator space: x and y in [0, 1), y down.
pub type World = (f64, f64);

const MAX_LAT: f64 = 85.051_128_779_806_59;

/// Projects degrees × 10⁷ to normalised Web Mercator.
pub fn project(lat_e7: i32, lon_e7: i32) -> World {
    let lat = (lat_e7 as f64 / 1e7).clamp(-MAX_LAT, MAX_LAT).to_radians();
    let lon = lon_e7 as f64 / 1e7;
    let x = (lon + 180.0) / 360.0;
    let y = (1.0 - lat.tan().asinh() / std::f64::consts::PI) / 2.0;
    (x, y)
}

/// Bounding box in world space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bbox {
    pub min: World,
    pub max: World,
}

impl Bbox {
    pub fn of(points: &[World]) -> Option<Bbox> {
        let first = *points.first()?;
        let mut b = Bbox {
            min: first,
            max: first,
        };
        for &(x, y) in &points[1..] {
            b.min = (b.min.0.min(x), b.min.1.min(y));
            b.max = (b.max.0.max(x), b.max.1.max(y));
        }
        Some(b)
    }

    /// Tiles at zoom `z` whose buffered area this box touches.
    pub fn tiles(&self, z: u8) -> impl Iterator<Item = TileId> {
        let n = (1u64 << z) as f64;
        let pad = BUFFER as f64 / EXTENT as f64;
        let max_index = (1u32 << z) - 1;
        let to_tile = move |v: f64| ((v * n).floor().max(0.0) as u32).min(max_index);
        let (x0, y0) = (to_tile(self.min.0 - pad / n), to_tile(self.min.1 - pad / n));
        let (x1, y1) = (to_tile(self.max.0 + pad / n), to_tile(self.max.1 + pad / n));
        (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| TileId::new(z, x, y)))
    }

    /// Size in tile-grid units at zoom `z` (the larger side).
    pub fn extent_units(&self, z: u8) -> f64 {
        let scale = (1u64 << z) as f64 * EXTENT as f64;
        ((self.max.0 - self.min.0) * scale).max((self.max.1 - self.min.1) * scale)
    }
}

/// World → tile-local grid units (may be outside 0..EXTENT).
pub fn to_tile(p: World, tile: TileId) -> (f64, f64) {
    let n = (1u64 << tile.z) as f64;
    (
        (p.0 * n - tile.x as f64) * EXTENT as f64,
        (p.1 * n - tile.y as f64) * EXTENT as f64,
    )
}

/// The buffered clip rectangle in tile units.
const LO: f64 = -(BUFFER as f64);
const HI: f64 = (EXTENT + BUFFER) as f64;

/// Clips a polyline to the buffered tile, splitting it where it leaves.
pub fn clip_line(points: &[(f64, f64)]) -> Vec<Vec<(f64, f64)>> {
    let mut parts = Vec::new();
    let mut current: Vec<(f64, f64)> = Vec::new();
    for w in points.windows(2) {
        match clip_segment(w[0], w[1]) {
            Some((a, b)) => {
                if current.last() != Some(&a) {
                    if current.len() >= 2 {
                        parts.push(std::mem::take(&mut current));
                    }
                    current.clear();
                    current.push(a);
                }
                current.push(b);
            }
            None => {
                if current.len() >= 2 {
                    parts.push(std::mem::take(&mut current));
                }
                current.clear();
            }
        }
    }
    if current.len() >= 2 {
        parts.push(current);
    }
    parts
}

/// Liang–Barsky segment clipping against the buffered tile.
fn clip_segment(a: (f64, f64), b: (f64, f64)) -> Option<((f64, f64), (f64, f64))> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [
        (-dx, a.0 - LO),
        (dx, HI - a.0),
        (-dy, a.1 - LO),
        (dy, HI - a.1),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                t0 = t0.max(r);
            } else {
                t1 = t1.min(r);
            }
        }
    }
    (t0 <= t1).then_some((
        (a.0 + t0 * dx, a.1 + t0 * dy),
        (a.0 + t1 * dx, a.1 + t1 * dy),
    ))
}

/// Sutherland–Hodgman clipping of a closed ring against the buffered tile.
pub fn clip_ring(ring: &[(f64, f64)]) -> Vec<(f64, f64)> {
    type Edge = fn((f64, f64)) -> bool;
    let inside: [Edge; 4] = [|p| p.0 >= LO, |p| p.0 <= HI, |p| p.1 >= LO, |p| p.1 <= HI];
    let cross = |edge: usize, a: (f64, f64), b: (f64, f64)| -> (f64, f64) {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let t = match edge {
            0 => (LO - a.0) / dx,
            1 => (HI - a.0) / dx,
            2 => (LO - a.1) / dy,
            _ => (HI - a.1) / dy,
        };
        (a.0 + t * dx, a.1 + t * dy)
    };
    let mut out: Vec<(f64, f64)> = ring.to_vec();
    if out.first() == out.last() {
        out.pop();
    }
    for (edge, is_in) in inside.iter().enumerate() {
        if out.is_empty() {
            break;
        }
        let input = std::mem::take(&mut out);
        let mut prev = *input.last().unwrap();
        for &cur in &input {
            match (is_in(cur), is_in(prev)) {
                (true, true) => out.push(cur),
                (true, false) => {
                    out.push(cross(edge, prev, cur));
                    out.push(cur);
                }
                (false, true) => out.push(cross(edge, prev, cur)),
                (false, false) => {}
            }
            prev = cur;
        }
    }
    if let Some(&first) = out.first() {
        out.push(first);
    }
    out
}

/// Rounds to the integer grid and drops repeated points.
pub fn quantize(points: &[(f64, f64)]) -> Vec<(i32, i32)> {
    let mut out: Vec<(i32, i32)> = Vec::with_capacity(points.len());
    for &(x, y) in points {
        let p = (x.round() as i32, y.round() as i32);
        if out.last() != Some(&p) {
            out.push(p);
        }
    }
    out
}

/// Douglas–Peucker simplification with tolerance `epsilon` (grid units).
/// Keeps the endpoints, so closed rings stay closed.
pub fn simplify(points: &[(i32, i32)], epsilon: f64) -> Vec<(i32, i32)> {
    if points.len() < 3 || epsilon <= 0.0 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0, points.len() - 1)];
    while let Some((first, last)) = stack.pop() {
        let (mut index, mut max) = (0, 0.0);
        for i in first + 1..last {
            let d = perpendicular(points[i], points[first], points[last]);
            if d > max {
                index = i;
                max = d;
            }
        }
        if max > epsilon {
            keep[index] = true;
            stack.push((first, index));
            stack.push((index, last));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter(|(_, k)| *k)
        .map(|(p, _)| *p)
        .collect()
}

fn perpendicular(p: (i32, i32), a: (i32, i32), b: (i32, i32)) -> f64 {
    let (px, py) = (p.0 as f64, p.1 as f64);
    let (ax, ay, bx, by) = (a.0 as f64, a.1 as f64, b.0 as f64, b.1 as f64);
    let (dx, dy) = (bx - ax, by - ay);
    let len2 = dx * dx + dy * dy;
    if len2 == 0.0 {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }
    ((dy * px - dx * py + bx * ay - by * ax).abs()) / len2.sqrt()
}

/// Signed area (shoelace), for dropping slivers.
pub fn ring_area(ring: &[(i32, i32)]) -> f64 {
    ring.windows(2)
        .map(|w| w[0].0 as f64 * w[1].1 as f64 - w[1].0 as f64 * w[0].1 as f64)
        .sum::<f64>()
        / 2.0
}

/// Joins open ways (as node-coordinate lists) into closed rings, as needed
/// for multipolygon relations. Ways that cannot be closed are dropped.
pub fn assemble_rings(ways: Vec<Vec<(i32, i32)>>) -> Vec<Vec<(i32, i32)>> {
    let mut rings = Vec::new();
    let mut open: Vec<Vec<(i32, i32)>> = Vec::new();
    for w in ways.into_iter().filter(|w| w.len() >= 2) {
        if w.first() == w.last() {
            rings.push(w);
        } else {
            open.push(w);
        }
    }
    // Endpoint → indices of open ways touching it.
    while let Some(mut ring) = open.pop() {
        let mut by_end: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (i, w) in open.iter().enumerate() {
            by_end.entry(w[0]).or_default().push(i);
            by_end.entry(*w.last().unwrap()).or_default().push(i);
        }
        let mut used = vec![false; open.len()];
        loop {
            if ring.first() == ring.last() {
                break;
            }
            let end = *ring.last().unwrap();
            let Some(&i) = by_end.get(&end).and_then(|c| c.iter().find(|&&i| !used[i])) else {
                break;
            };
            used[i] = true;
            let next = &open[i];
            if next[0] == end {
                ring.extend_from_slice(&next[1..]);
            } else {
                ring.extend(next.iter().rev().skip(1));
            }
        }
        open = open
            .into_iter()
            .zip(used)
            .filter(|(_, u)| !u)
            .map(|(w, _)| w)
            .collect();
        if ring.first() == ring.last() && ring.len() >= 4 {
            rings.push(ring);
        }
    }
    rings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_matches_tile_math() {
        let p = project(481_371_540, 115_761_240);
        let t = TileId::containing(481_371_540, 115_761_240, 14);
        let local = to_tile(p, t);
        assert!((0.0..EXTENT as f64).contains(&local.0), "{local:?}");
        assert!((0.0..EXTENT as f64).contains(&local.1), "{local:?}");
    }

    #[test]
    fn line_clipping_splits_at_exits() {
        // In, out across the right edge, back in.
        let line = [
            (100.0, 100.0),
            (5000.0, 100.0),
            (5000.0, 200.0),
            (100.0, 200.0),
        ];
        let parts = clip_line(&line);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0], vec![(100.0, 100.0), (HI, 100.0)]);
        assert_eq!(parts[1], vec![(HI, 200.0), (100.0, 200.0)]);
        assert!(clip_line(&[(-9000.0, 0.0), (-8000.0, 10.0)]).is_empty());
    }

    #[test]
    fn ring_clipping_keeps_inside_part_closed() {
        let ring = [
            (-1000.0, -1000.0),
            (1000.0, -1000.0),
            (1000.0, 1000.0),
            (-1000.0, 1000.0),
            (-1000.0, -1000.0),
        ];
        let clipped = clip_ring(&ring);
        assert_eq!(clipped.first(), clipped.last());
        for &(x, y) in &clipped {
            assert!((LO..=HI).contains(&x) && (LO..=HI).contains(&y));
        }
        let area = ring_area(&quantize(&clipped)).abs();
        assert!((area - 1128.0 * 1128.0).abs() < 10.0, "{area}");
    }

    #[test]
    fn simplify_drops_collinear_points() {
        let pts = vec![(0, 0), (10, 0), (20, 1), (30, 0), (30, 30)];
        assert_eq!(simplify(&pts, 2.0), vec![(0, 0), (30, 0), (30, 30)]);
        assert_eq!(simplify(&pts, 0.3), pts);
    }

    #[test]
    fn assembles_ring_from_reversed_segments() {
        let ways = vec![
            vec![(0, 0), (10, 0)],
            vec![(10, 10), (10, 0)],
            vec![(10, 10), (0, 10), (0, 0)],
        ];
        let rings = assemble_rings(ways);
        assert_eq!(rings.len(), 1);
        let r = &rings[0];
        assert_eq!(r.first(), r.last());
        assert_eq!(ring_area(r).abs(), 100.0);
    }

    #[test]
    fn bbox_tiles_include_buffer_neighbours() {
        // A point exactly on a tile corner touches all four tiles' buffers.
        let p = (0.5, 0.5);
        let tiles: Vec<_> = Bbox { min: p, max: p }.tiles(1).collect();
        assert_eq!(tiles.len(), 4);
    }
}
