//! Following a route: where along it the rider is, and what comes next.

use ferrovelo_core::geo::LatLon;

use crate::route::{Cue, Route, Xy};

/// Beyond this cross-track distance (m) the rider counts as off route.
pub const OFF_ROUTE_M: f32 = 50.0;
/// Back on route below this distance (hysteresis).
pub const ON_ROUTE_M: f32 = 25.0;
/// Consecutive far fixes needed before declaring off route (rides out GPS spikes).
const OFF_ROUTE_FIXES: u8 = 3;
/// How far behind / ahead of the last position to look for the rider.
const WINDOW_BACK_M: f32 = 50.0;
const WINDOW_AHEAD_M: f32 = 400.0;
/// If nothing in the window is this close, search the whole route.
const REJOIN_M: f32 = 100.0;
/// Matching cost per metre of route between a candidate and the current
/// progress, ahead and behind. Small enough that a point a few metres
/// closer wins, large enough to pick the right pass of an out-and-back.
const FORWARD_COST: f32 = 0.05;
const BACKWARD_COST: f32 = 0.2;
/// A cue stays "current" until it is this far behind.
const CUE_PASSED_M: f32 = 10.0;
/// Remaining distance at which the route counts as finished.
const FINISH_M: f32 = 30.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Status {
    /// Distance from the start along the route to the rider's projection.
    pub along_m: f32,
    pub remaining_m: f32,
    /// Distance from the rider to the route.
    pub cross_track_m: f32,
    pub off_route: bool,
    /// The next turn and the distance to it.
    pub next_cue: Option<(Cue, f32)>,
    /// Climbing left to the end, from route elevations.
    pub ascent_left_m: f32,
    pub finished: bool,
}

pub struct Tracker {
    route: Route,
    along_m: f32,
    started: bool,
    far_fixes: u8,
    off_route: bool,
}

impl Tracker {
    pub fn new(route: Route) -> Self {
        Self {
            route,
            along_m: 0.0,
            started: false,
            far_fixes: 0,
            off_route: false,
        }
    }

    pub fn route(&self) -> &Route {
        &self.route
    }

    /// Feeds a position fix.
    pub fn update(&mut self, pos: LatLon) -> Status {
        let p = self.route.projection.project(pos);
        let n = self.route.points.len() - 1;

        let mut best = if self.started {
            let lo = self.route.segment_at(self.along_m - WINDOW_BACK_M);
            let hi = self.route.segment_at(self.along_m + WINDOW_AHEAD_M);
            self.nearest(p, lo, hi + 1, true)
        } else {
            None
        };
        if best.is_none_or(|(_, cross)| cross > REJOIN_M) {
            best = self.nearest(p, 0, n, false);
        }
        let (along, cross) = best.expect("a route has at least one segment");

        // Far fixes say nothing reliable about progress. While off route,
        // only a clearly-on-route fix moves it again.
        let threshold = if self.off_route {
            ON_ROUTE_M
        } else {
            OFF_ROUTE_M
        };
        if cross <= threshold {
            self.along_m = along;
        }
        self.started = true;
        if cross > OFF_ROUTE_M {
            self.far_fixes = self.far_fixes.saturating_add(1);
            if self.far_fixes >= OFF_ROUTE_FIXES {
                self.off_route = true;
            }
        } else {
            self.far_fixes = 0;
            if cross < ON_ROUTE_M {
                self.off_route = false;
            }
        }

        let remaining_m = (self.route.length_m() - self.along_m).max(0.0);
        let next_cue = self
            .route
            .cues
            .iter()
            .find(|c| c.at_m > self.along_m - CUE_PASSED_M)
            .map(|c| (*c, (c.at_m - self.along_m).max(0.0)));
        Status {
            along_m: self.along_m,
            remaining_m,
            cross_track_m: cross,
            off_route: self.off_route,
            next_cue,
            ascent_left_m: self
                .route
                .ascent_between(self.along_m, self.route.length_m()),
            finished: remaining_m < FINISH_M && !self.off_route,
        }
    }

    /// Best projection onto segments `lo..hi`: (along, distance to route).
    ///
    /// With `near_progress`, candidates pay a little for being away from the
    /// current progress (more for going backwards), so where a route passes
    /// the same place twice the rider stays on the pass they are riding.
    /// The returned distance is the plain minimum, for off-route detection.
    fn nearest(&self, p: Xy, lo: usize, hi: usize, near_progress: bool) -> Option<(f32, f32)> {
        let hi = hi.min(self.route.points.len() - 1);
        let cost = |(along, cross): (f32, f32)| {
            if !near_progress {
                return cross;
            }
            let d = along - self.along_m;
            cross
                + if d >= 0.0 {
                    d * FORWARD_COST
                } else {
                    -d * BACKWARD_COST
                }
        };
        let mut best: Option<((f32, f32), f32)> = None;
        let mut min_cross = f32::INFINITY;
        for i in lo..hi {
            let c = self.route.project_onto(i, p);
            min_cross = min_cross.min(c.1);
            let k = cost(c);
            if best.is_none_or(|(_, bk)| k < bk) {
                best = Some((c, k));
            }
        }
        best.map(|((along, _), _)| (along, min_cross))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route::TurnKind;
    use crate::route::tests::route_from_metres;
    use alloc::vec::Vec;
    use ferrovelo_core::geo::EARTH_RADIUS_M;

    /// A position `e` metres east and `n` north of the test origin.
    fn at(e: f64, n: f64) -> LatLon {
        let m_per_deg_lat = EARTH_RADIUS_M as f64 * core::f64::consts::PI / 180.0;
        let m_per_deg_lon = m_per_deg_lat * libm::cos(47f64.to_radians());
        LatLon::from_degrees(47.0 + n / m_per_deg_lat, 9.5 + e / m_per_deg_lon)
    }

    fn l_route() -> Route {
        // North 500 m, then east 500 m.
        route_from_metres(&[(0.0, 0.0), (0.0, 500.0), (500.0, 500.0)])
    }

    #[test]
    fn progress_and_next_turn() {
        let mut t = Tracker::new(l_route());
        let s = t.update(at(3.0, 200.0));
        assert!((s.along_m - 200.0).abs() < 1.0, "{}", s.along_m);
        assert!((s.cross_track_m - 3.0).abs() < 0.5);
        assert!((s.remaining_m - 800.0).abs() < 1.5);
        let (cue, dist) = s.next_cue.unwrap();
        assert_eq!(cue.kind, TurnKind::Right);
        assert!((dist - 300.0).abs() < 2.0, "{dist}");
        assert!(!s.off_route && !s.finished);

        let s = t.update(at(200.0, 498.0));
        assert!((s.along_m - 700.0).abs() < 1.5);
        assert!(s.next_cue.is_none(), "turn passed");
    }

    #[test]
    fn off_route_needs_several_fixes_and_has_hysteresis() {
        let mut t = Tracker::new(l_route());
        t.update(at(0.0, 100.0));
        assert!(
            !t.update(at(80.0, 120.0)).off_route,
            "one spike is not enough"
        );
        t.update(at(80.0, 130.0));
        let s = t.update(at(80.0, 140.0));
        assert!(s.off_route);
        assert!(
            (s.along_m - 100.0).abs() < 1.0,
            "far fixes do not move progress: {}",
            s.along_m
        );
        assert!(
            t.update(at(40.0, 150.0)).off_route,
            "40 m is still off (hysteresis)"
        );
        assert!(!t.update(at(10.0, 160.0)).off_route);
    }

    #[test]
    fn out_and_back_follows_direction_of_travel() {
        // North 1 km and back the same way.
        let r = route_from_metres(&[(0.0, 0.0), (0.0, 1000.0), (1.0, 1000.0), (1.0, 0.0)]);
        let mut t = Tracker::new(r);
        for n in (0..=1000).step_by(50) {
            t.update(at(0.0, n as f64));
        }
        // Now riding back south: the same spot must map to the return leg.
        let mut s = t.update(at(1.0, 950.0));
        for n in (100..=900).rev().step_by(100) {
            s = t.update(at(1.0, n as f64));
        }
        assert!(s.along_m > 1800.0, "{}", s.along_m);
    }

    #[test]
    fn on_a_vertex_free_route_point_reports_zero_distance() {
        // Many short segments: progress must not stick to a previous vertex.
        let pts: Vec<(f64, f64)> = (0..=100).map(|i| (0.0, i as f64 * 7.0)).collect();
        let mut t = Tracker::new(route_from_metres(&pts));
        for n in [10.0, 52.5, 300.0, 301.0, 450.0] {
            let s = t.update(at(0.0, n));
            assert!((s.along_m - n as f32).abs() < 0.5, "{n}: {}", s.along_m);
            assert!(s.cross_track_m < 0.5, "{n}: {}", s.cross_track_m);
        }
    }

    #[test]
    fn joins_mid_route_and_finishes() {
        let mut t = Tracker::new(l_route());
        let s = t.update(at(300.0, 505.0));
        assert!((s.along_m - 800.0).abs() < 1.5);
        let s = t.update(at(490.0, 500.0));
        assert!(s.finished);
    }
}
