//! A route prepared for following: projected points, cumulative distance,
//! elevation, and turn cues.

use alloc::vec::Vec;

use ferrovelo_core::geo::{EARTH_RADIUS_M, LatLon};

use crate::gpx::GpxPoint;

/// A point in metres on a local plane centred on the route's first point
/// (equirectangular, x east, y north). Accurate to a few percent of
/// cross-track distances even for long routes, which is plenty here.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Xy {
    pub x: f32,
    pub y: f32,
}

impl Xy {
    fn sub(self, o: Xy) -> Xy {
        Xy {
            x: self.x - o.x,
            y: self.y - o.y,
        }
    }

    fn dot(self, o: Xy) -> f32 {
        self.x * o.x + self.y * o.y
    }

    pub fn len(self) -> f32 {
        libm::sqrtf(self.dot(self))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Projection {
    origin: LatLon,
    cos_lat: f64,
}

impl Projection {
    pub fn new(origin: LatLon) -> Self {
        Self {
            origin,
            cos_lat: libm::cos(origin.lat().to_radians()),
        }
    }

    pub fn project(&self, p: LatLon) -> Xy {
        let r = EARTH_RADIUS_M as f64;
        let x = (p.lon() - self.origin.lon()).to_radians() * self.cos_lat * r;
        let y = (p.lat() - self.origin.lat()).to_radians() * r;
        Xy {
            x: x as f32,
            y: y as f32,
        }
    }
}

/// How sharp a turn is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnKind {
    SlightLeft,
    Left,
    SharpLeft,
    SlightRight,
    Right,
    SharpRight,
    UTurn,
}

impl TurnKind {
    /// From a signed heading change in degrees (positive = right).
    pub fn from_angle(delta: f32) -> Option<TurnKind> {
        let a = libm::fabsf(delta);
        let right = delta > 0.0;
        Some(match a {
            a if a < SLIGHT_TURN_DEG => return None,
            a if a < 60.0 => {
                if right {
                    TurnKind::SlightRight
                } else {
                    TurnKind::SlightLeft
                }
            }
            a if a < 125.0 => {
                if right {
                    TurnKind::Right
                } else {
                    TurnKind::Left
                }
            }
            a if a < 160.0 => {
                if right {
                    TurnKind::SharpRight
                } else {
                    TurnKind::SharpLeft
                }
            }
            _ => TurnKind::UTurn,
        })
    }
}

/// Heading changes below this are not announced.
pub const SLIGHT_TURN_DEG: f32 = 35.0;
/// Distance over which the heading before and after a vertex is averaged,
/// so GPS-drawn wiggles do not become turns.
const CUE_SPAN_M: f32 = 25.0;
/// Turns closer together than this merge into one cue.
const CUE_MERGE_M: f32 = 30.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cue {
    /// Distance along the route.
    pub at_m: f32,
    pub kind: TurnKind,
    /// Signed heading change in degrees.
    pub angle: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoutePoint {
    pub pos: LatLon,
    pub xy: Xy,
    /// Distance from the start along the route.
    pub dist_m: f32,
    pub ele_m: Option<f32>,
}

#[derive(Clone, Debug)]
pub struct Route {
    pub projection: Projection,
    pub points: Vec<RoutePoint>,
    pub cues: Vec<Cue>,
    /// Total ascent in metres, from point elevations (0 without them).
    pub ascent_m: f32,
}

impl Route {
    /// Builds a route, dropping repeated points. `None` for fewer than two distinct points.
    pub fn new(points: &[GpxPoint]) -> Option<Route> {
        let projection = Projection::new(points.first()?.pos);
        let mut out: Vec<RoutePoint> = Vec::with_capacity(points.len());
        for p in points {
            let xy = projection.project(p.pos);
            let dist_m = match out.last() {
                Some(last) => {
                    let step = xy.sub(last.xy).len();
                    if step < 0.5 {
                        continue;
                    }
                    last.dist_m + step
                }
                None => 0.0,
            };
            out.push(RoutePoint {
                pos: p.pos,
                xy,
                dist_m,
                ele_m: p.ele_m,
            });
        }
        if out.len() < 2 {
            return None;
        }
        let cues = find_cues(&out);
        let ascent_m = ascent(&out, 0, out.len());
        Some(Route {
            projection,
            points: out,
            cues,
            ascent_m,
        })
    }

    pub fn length_m(&self) -> f32 {
        self.points.last().map_or(0.0, |p| p.dist_m)
    }

    /// Position and direction (degrees from north) at a distance along the route.
    pub fn at(&self, dist_m: f32) -> (LatLon, f32) {
        let i = self.segment_at(dist_m);
        let (a, b) = (&self.points[i], &self.points[i + 1]);
        let t = ((dist_m - a.dist_m) / (b.dist_m - a.dist_m)).clamp(0.0, 1.0);
        let lerp = |u: i32, v: i32| u + ((v - u) as f32 * t) as i32;
        let pos = LatLon::from_e7(
            lerp(a.pos.lat_e7, b.pos.lat_e7),
            lerp(a.pos.lon_e7, b.pos.lon_e7),
        );
        (pos, bearing(a.xy, b.xy))
    }

    /// Index of the segment containing `dist_m`.
    pub fn segment_at(&self, dist_m: f32) -> usize {
        let i = self.points.partition_point(|p| p.dist_m <= dist_m);
        i.saturating_sub(1).min(self.points.len() - 2)
    }

    /// Ascent between two distances along the route.
    pub fn ascent_between(&self, from_m: f32, to_m: f32) -> f32 {
        let start = self.segment_at(from_m);
        let end = (self.segment_at(to_m) + 2).min(self.points.len());
        ascent(&self.points, start, end)
    }

    /// Projects `p` onto segment `i`: returns (distance along route, cross-track distance).
    pub fn project_onto(&self, i: usize, p: Xy) -> (f32, f32) {
        let (a, b) = (&self.points[i], &self.points[i + 1]);
        let ab = b.xy.sub(a.xy);
        let len2 = ab.dot(ab);
        let t = if len2 > 0.0 {
            (p.sub(a.xy).dot(ab) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let foot = Xy {
            x: a.xy.x + ab.x * t,
            y: a.xy.y + ab.y * t,
        };
        (a.dist_m + (b.dist_m - a.dist_m) * t, p.sub(foot).len())
    }
}

/// Compass bearing from `a` to `b` in degrees [0, 360).
pub fn bearing(a: Xy, b: Xy) -> f32 {
    let deg = libm::atan2f(b.x - a.x, b.y - a.y).to_degrees();
    if deg < 0.0 { deg + 360.0 } else { deg }
}

/// Signed smallest difference `to - from` in degrees, in (-180, 180].
pub fn angle_diff(from: f32, to: f32) -> f32 {
    let mut d = (to - from) % 360.0;
    if d > 180.0 {
        d -= 360.0;
    } else if d <= -180.0 {
        d += 360.0;
    }
    d
}

/// Total positive elevation change, ignoring changes under 2 m so that
/// noisy elevation data does not inflate it.
fn ascent(points: &[RoutePoint], start: usize, end: usize) -> f32 {
    let mut total = 0.0;
    let mut base: Option<f32> = None;
    for p in &points[start..end] {
        let Some(e) = p.ele_m else { continue };
        match base {
            None => base = Some(e),
            Some(b) if e - b >= 2.0 => {
                total += e - b;
                base = Some(e);
            }
            Some(b) if e < b => base = Some(e),
            _ => {}
        }
    }
    total
}

/// Point at distance `d` along the route, as plane coordinates.
fn xy_at(points: &[RoutePoint], d: f32) -> Xy {
    let i = points
        .partition_point(|p| p.dist_m <= d)
        .saturating_sub(1)
        .min(points.len() - 2);
    let (a, b) = (&points[i], &points[i + 1]);
    let t = ((d - a.dist_m) / (b.dist_m - a.dist_m)).clamp(0.0, 1.0);
    Xy {
        x: a.xy.x + (b.xy.x - a.xy.x) * t,
        y: a.xy.y + (b.xy.y - a.xy.y) * t,
    }
}

fn find_cues(points: &[RoutePoint]) -> Vec<Cue> {
    let total = points.last().map_or(0.0, |p| p.dist_m);
    let mut cues: Vec<Cue> = Vec::new();
    for p in &points[1..points.len() - 1] {
        let d = p.dist_m;
        if d < CUE_SPAN_M || d > total - CUE_SPAN_M {
            continue;
        }
        let before = bearing(xy_at(points, d - CUE_SPAN_M), p.xy);
        let after = bearing(p.xy, xy_at(points, d + CUE_SPAN_M));
        let angle = angle_diff(before, after);
        let Some(kind) = TurnKind::from_angle(angle) else {
            continue;
        };
        match cues.last_mut() {
            // Several vertices of one curve: keep the strongest.
            Some(last) if d - last.at_m < CUE_MERGE_M => {
                if libm::fabsf(angle) > libm::fabsf(last.angle) {
                    *last = Cue {
                        at_m: d,
                        kind,
                        angle,
                    };
                }
            }
            _ => cues.push(Cue {
                at_m: d,
                kind,
                angle,
            }),
        }
    }
    cues
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Builds a route from (east, north) offsets in metres around 47° N.
    pub fn route_from_metres(pts: &[(f64, f64)]) -> Route {
        let origin = LatLon::from_degrees(47.0, 9.5);
        let m_per_deg_lat = EARTH_RADIUS_M as f64 * core::f64::consts::PI / 180.0;
        let m_per_deg_lon = m_per_deg_lat * libm::cos(47f64.to_radians());
        let gpx: Vec<GpxPoint> = pts
            .iter()
            .map(|&(e, n)| GpxPoint {
                pos: LatLon::from_degrees(
                    origin.lat() + n / m_per_deg_lat,
                    origin.lon() + e / m_per_deg_lon,
                ),
                ele_m: None,
            })
            .collect();
        Route::new(&gpx).unwrap()
    }

    #[test]
    fn distances_and_interpolation() {
        let r = route_from_metres(&[(0.0, 0.0), (0.0, 100.0), (100.0, 100.0)]);
        assert!((r.length_m() - 200.0).abs() < 0.5, "{}", r.length_m());
        let (_, heading) = r.at(50.0);
        assert!(
            heading.abs() < 0.5 || (heading - 360.0).abs() < 0.5,
            "north: {heading}"
        );
        let (_, heading) = r.at(150.0);
        assert!((heading - 90.0).abs() < 0.5, "east: {heading}");
        assert_eq!(r.segment_at(-5.0), 0);
        assert_eq!(r.segment_at(500.0), 1);
    }

    #[test]
    fn right_angle_gives_one_right_cue() {
        let r = route_from_metres(&[(0.0, 0.0), (0.0, 100.0), (100.0, 100.0)]);
        assert_eq!(r.cues.len(), 1);
        assert_eq!(r.cues[0].kind, TurnKind::Right);
        assert!((r.cues[0].at_m - 100.0).abs() < 1.0);
    }

    #[test]
    fn gentle_curve_and_wiggles_are_not_cues() {
        // A 30° bend on a 400 m radius, with ±1 m sideways GPS wiggle.
        let mut pts = alloc::vec::Vec::new();
        for i in 0..=40 {
            let a = (i as f64 / 40.0 * 30.0).to_radians();
            let r = 400.0 + if i % 2 == 0 { 1.0 } else { -1.0 };
            pts.push((400.0 - r * libm::cos(a), r * libm::sin(a)));
        }
        let r = route_from_metres(&pts);
        assert!(r.cues.is_empty(), "{:?}", r.cues);
    }

    #[test]
    fn switchback_is_a_u_turn() {
        let r = route_from_metres(&[(0.0, 0.0), (0.0, 100.0), (5.0, 100.0), (5.0, 0.0)]);
        assert_eq!(r.cues.len(), 1, "{:?}", r.cues);
        assert_eq!(r.cues[0].kind, TurnKind::UTurn);
    }

    #[test]
    fn angle_wraps() {
        assert_eq!(angle_diff(350.0, 10.0), 20.0);
        assert_eq!(angle_diff(10.0, 350.0), -20.0);
        assert_eq!(TurnKind::from_angle(-90.0), Some(TurnKind::Left));
        assert_eq!(TurnKind::from_angle(20.0), None);
    }

    #[test]
    fn ascent_ignores_noise() {
        let gpx: Vec<GpxPoint> = [400.0, 401.0, 400.5, 410.0, 409.0, 420.0, 415.0]
            .iter()
            .enumerate()
            .map(|(i, &e)| GpxPoint {
                pos: LatLon::from_degrees(47.0 + i as f64 * 0.001, 9.5),
                ele_m: Some(e),
            })
            .collect();
        let r = Route::new(&gpx).unwrap();
        // 400 → 410, dip to 409, → 420: 10 + 11 m; the 1 m bumps do not count.
        assert!((r.ascent_m - 21.0).abs() < 0.01, "{}", r.ascent_m);
    }
}
