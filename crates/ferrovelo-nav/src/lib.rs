//! Route following for Ferrovelo: GPX parsing, progress along the route,
//! off-route detection and turn cues from the route's geometry.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod gpx;
pub mod route;
pub mod tracker;

pub use gpx::Gpx;
pub use route::{Cue, Route, TurnKind};
pub use tracker::{Status, Tracker};

use ferrovelo_core::ui::nav::{NavPanel, TurnIcon};

impl From<TurnKind> for TurnIcon {
    fn from(k: TurnKind) -> Self {
        match k {
            TurnKind::SlightLeft => TurnIcon::SlightLeft,
            TurnKind::Left => TurnIcon::Left,
            TurnKind::SharpLeft => TurnIcon::SharpLeft,
            TurnKind::SlightRight => TurnIcon::SlightRight,
            TurnKind::Right => TurnIcon::Right,
            TurnKind::SharpRight => TurnIcon::SharpRight,
            TurnKind::UTurn => TurnIcon::UTurn,
        }
    }
}

impl Status {
    /// What the navigation panel shows for this status.
    pub fn panel(&self) -> NavPanel {
        let (icon, distance_m) = match (self.off_route, self.finished, self.next_cue) {
            (true, ..) => (TurnIcon::Straight, self.cross_track_m),
            (false, true, _) => (TurnIcon::Finish, self.remaining_m),
            (false, false, Some((cue, d))) => (cue.kind.into(), d),
            (false, false, None) => (TurnIcon::Finish, self.remaining_m),
        };
        NavPanel {
            icon,
            distance_m,
            remaining_m: self.remaining_m,
            off_route: self.off_route,
            street: Default::default(),
        }
    }
}
