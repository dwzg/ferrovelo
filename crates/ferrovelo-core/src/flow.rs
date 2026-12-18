//! Which screen shows, and what MAIN does on it.
//!
//! MAIN (the BOOT button) has three gestures, each with one meaning per
//! screen (see `docs/ui-design.md`):
//!
//! | Screen  | press               | hold 1–3 s, released   | hold 3 s           |
//! |---------|---------------------|------------------------|--------------------|
//! | Ready   | ride pages          | start the ride         | sleep              |
//! | Ride    | next page           | pause                  | pause              |
//! | Paused  | next page           | resume                 | save and end       |
//! | Summary | ready               | resume (if in time)    | sleep              |
//!
//! A press first acknowledges an alert if one is showing (another rider's
//! SOS). The 3 s hold acts as soon as it is long enough, so the rider
//! knows when to let go; the shorter hold acts on release.

use crate::ui::ride::Page;

/// Hold at least this long for the "hold" gesture.
pub const HOLD_MS: u64 = 1_000;
/// Hold this long for the "long hold" gesture.
pub const LONG_HOLD_MS: u64 = 3_000;
/// After saving, the ride can be resumed for this long.
pub const RESUME_MS: u64 = 10 * 60 * 1000;
/// Presses shorter than this are contact bounce.
const BOUNCE_MS: u64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Ready,
    /// The ride pages (paused or not).
    Ride,
    /// After saving a ride.
    Summary,
    /// Another rider calls SOS: shown until acknowledged.
    SosReceived([u8; 3]),
}

/// What the firmware must do after an input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    /// The screen or page changed: redraw in full.
    Redraw,
    /// Start recording (if not started by moving already).
    Start,
    Pause,
    Resume,
    /// Save the ride and close it; keep it resumable.
    End,
    /// Reopen the ride that was just saved.
    ResumeEnded,
    Sleep,
}

#[derive(Clone, Debug)]
pub struct Flow {
    screen: Screen,
    /// Where an acknowledged alert returns to.
    back: Screen,
    page: Page,
    paused: bool,
    in_group: bool,
    pressed_at: Option<u64>,
    long_done: bool,
    ended_at: Option<u64>,
    /// Riders whose SOS was acknowledged, so it does not come back.
    acked: [Option<[u8; 3]>; 8],
}

impl Flow {
    pub fn new(in_group: bool) -> Self {
        Flow {
            screen: Screen::Ready,
            back: Screen::Ready,
            page: Page::Data,
            paused: false,
            in_group,
            pressed_at: None,
            long_done: false,
            ended_at: None,
            acked: [None; 8],
        }
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Whole minutes left to resume the saved ride, on the summary.
    pub fn resume_left_min(&self, now_ms: u64) -> Option<u8> {
        let ended = self.ended_at?;
        let left = (ended + RESUME_MS).checked_sub(now_ms)?;
        Some(left.div_ceil(60_000) as u8)
    }

    /// How long MAIN has been held, for a "keep holding" bar.
    pub fn held_ms(&self, now_ms: u64) -> Option<u64> {
        self.pressed_at
            .filter(|_| !self.long_done)
            .map(|t| now_ms.saturating_sub(t))
    }

    /// The ride started by itself (the bike moved): leave the ready screen.
    pub fn ride_started(&mut self) -> Action {
        match (self.screen, self.back) {
            (Screen::Ready, _) => {
                self.screen = Screen::Ride;
                Action::Redraw
            }
            (Screen::SosReceived(_), Screen::Ready) => {
                self.back = Screen::Ride;
                Action::None
            }
            _ => Action::None,
        }
    }

    /// The rider calling SOS nearest to us, if any. Shows the SOS screen
    /// for a rider not acknowledged yet; forgets riders who ended theirs.
    pub fn sos_from(&mut self, rider: Option<[u8; 3]>) -> Action {
        for a in self.acked.iter_mut() {
            if a.is_some() && *a != rider {
                *a = None;
            }
        }
        match (self.screen, rider) {
            (Screen::SosReceived(_), None) => {
                self.screen = self.back;
                Action::Redraw
            }
            (Screen::SosReceived(shown), Some(name)) if shown != name => {
                self.screen = Screen::SosReceived(name);
                Action::Redraw
            }
            (Screen::SosReceived(_), Some(_)) => Action::None,
            (screen, Some(name)) if !self.acked.contains(&Some(name)) => {
                self.back = screen;
                self.screen = Screen::SosReceived(name);
                Action::Redraw
            }
            _ => Action::None,
        }
    }

    /// MAIN's state at `now_ms`; call on every change and every 50 ms or
    /// so while held.
    pub fn main_button(&mut self, pressed: bool, now_ms: u64) -> Action {
        match (pressed, self.pressed_at) {
            (true, None) => {
                self.pressed_at = Some(now_ms);
                self.long_done = false;
                Action::None
            }
            (true, Some(at)) if !self.long_done && now_ms - at >= LONG_HOLD_MS => {
                self.long_done = true;
                self.long_hold(now_ms)
            }
            (true, Some(_)) => Action::None,
            (false, Some(at)) => {
                self.pressed_at = None;
                let held = now_ms - at;
                if self.long_done || held < BOUNCE_MS {
                    Action::None
                } else if held >= HOLD_MS {
                    self.hold(now_ms)
                } else {
                    self.press()
                }
            }
            (false, None) => Action::None,
        }
    }

    fn press(&mut self) -> Action {
        match self.screen {
            Screen::SosReceived(name) => {
                if let Some(slot) = self.acked.iter_mut().find(|a| a.is_none()) {
                    *slot = Some(name);
                }
                self.screen = self.back;
            }
            Screen::Ready => self.screen = Screen::Ride,
            Screen::Ride => self.page = self.page.next(self.in_group),
            Screen::Summary => {
                self.screen = Screen::Ready;
                self.ended_at = None;
            }
        }
        Action::Redraw
    }

    fn hold(&mut self, now_ms: u64) -> Action {
        match self.screen {
            Screen::Ready => {
                self.screen = Screen::Ride;
                Action::Start
            }
            Screen::Ride if self.paused => {
                self.paused = false;
                Action::Resume
            }
            Screen::Ride => {
                self.paused = true;
                Action::Pause
            }
            Screen::Summary if self.resume_left_min(now_ms).is_some() => {
                self.screen = Screen::Ride;
                self.ended_at = None;
                Action::ResumeEnded
            }
            Screen::Summary => {
                self.screen = Screen::Ready;
                Action::Redraw
            }
            Screen::SosReceived(_) => self.press(),
        }
    }

    fn long_hold(&mut self, now_ms: u64) -> Action {
        match self.screen {
            Screen::Ready | Screen::Summary => Action::Sleep,
            Screen::Ride if self.paused => {
                self.paused = false;
                self.screen = Screen::Summary;
                self.ended_at = Some(now_ms);
                Action::End
            }
            Screen::Ride => {
                self.paused = true;
                Action::Pause
            }
            Screen::SosReceived(_) => self.press(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap(f: &mut Flow, at: u64, ms: u64) -> Action {
        f.main_button(true, at);
        f.main_button(false, at + ms)
    }

    fn long(f: &mut Flow, at: u64) -> Action {
        f.main_button(true, at);
        let mut last = Action::None;
        for t in (at..=at + LONG_HOLD_MS).step_by(50) {
            let a = f.main_button(true, t);
            if a != Action::None {
                last = a;
            }
        }
        f.main_button(false, at + LONG_HOLD_MS + 500);
        last
    }

    #[test]
    fn a_whole_ride() {
        let mut f = Flow::new(false);
        assert_eq!(f.screen(), Screen::Ready);
        assert_eq!(tap(&mut f, 0, 1_500), Action::Start);
        assert_eq!(f.screen(), Screen::Ride);
        assert_eq!(tap(&mut f, 2_000, 200), Action::Redraw);
        assert_eq!(f.page(), Page::Map);
        assert_eq!(tap(&mut f, 3_000, 1_200), Action::Pause);
        assert!(f.paused());
        assert_eq!(tap(&mut f, 5_000, 1_200), Action::Resume);
        assert!(!f.paused());
        assert_eq!(tap(&mut f, 7_000, 1_200), Action::Pause);
        assert_eq!(long(&mut f, 9_000), Action::End);
        assert_eq!(f.screen(), Screen::Summary);
        assert_eq!(f.resume_left_min(12_000), Some(10));
        assert_eq!(tap(&mut f, 60_000, 1_200), Action::ResumeEnded);
        assert_eq!(f.screen(), Screen::Ride);
    }

    #[test]
    fn a_long_hold_while_riding_only_pauses() {
        let mut f = Flow::new(false);
        f.ride_started();
        assert_eq!(long(&mut f, 0), Action::Pause);
        assert_eq!(f.screen(), Screen::Ride);
    }

    #[test]
    fn sleep_only_off_the_ride() {
        let mut f = Flow::new(false);
        assert_eq!(long(&mut f, 0), Action::Sleep);
        f.ride_started();
        assert_ne!(long(&mut f, 10_000), Action::Sleep);
    }

    #[test]
    fn resume_window_closes() {
        let mut f = Flow::new(false);
        f.ride_started();
        tap(&mut f, 0, 1_200);
        long(&mut f, 2_000);
        let late = 2_000 + LONG_HOLD_MS + RESUME_MS + 1;
        assert_eq!(f.resume_left_min(late), None);
        assert_eq!(tap(&mut f, late, 1_200), Action::Redraw);
        assert_eq!(f.screen(), Screen::Ready);
    }

    #[test]
    fn sos_shows_once_until_it_ends() {
        let mut f = Flow::new(true);
        f.ride_started();
        assert_eq!(f.sos_from(Some(*b"ANN")), Action::Redraw);
        assert_eq!(f.screen(), Screen::SosReceived(*b"ANN"));
        // A press acknowledges rather than turning the page.
        assert_eq!(tap(&mut f, 0, 200), Action::Redraw);
        assert_eq!((f.screen(), f.page()), (Screen::Ride, Page::Data));
        assert_eq!(f.sos_from(Some(*b"ANN")), Action::None);
        // Ended, then called again: shown again.
        f.sos_from(None);
        assert_eq!(f.sos_from(Some(*b"ANN")), Action::Redraw);
    }

    #[test]
    fn bounce_does_nothing() {
        let mut f = Flow::new(false);
        assert_eq!(tap(&mut f, 0, 10), Action::None);
        assert_eq!(f.screen(), Screen::Ready);
    }
}
