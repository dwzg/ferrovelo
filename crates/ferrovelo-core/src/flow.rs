//! Which screen shows, and what the buttons do on it.
//!
//! Each button has one job (see `docs/ui-design.md`):
//!
//! - **BOOT** turns the page. On the ready screen it shows the ride pages,
//!   on the summary it goes back to the ready screen. It also wakes the
//!   board.
//! - **IO48** runs the ride. A press starts, pauses and resumes it (and
//!   resumes a ride just saved). Held 3 s while paused, it saves and ends
//!   it; the hold acts as soon as it is long enough, so the rider knows
//!   when to let go. From [`HOLD_SHOW_MS`] a bar fills up beside IO48
//!   (see [`Flow::hold`]); letting go before it is full does nothing.
//!
//! Before the ride, touching the ready screen's ROUTE row opens the list
//! of routes; touching one chooses it. BOOT goes back from the list.
//!
//! Either button acknowledges an alert (another rider's SOS). The board
//! goes to sleep by itself: [`SUMMARY_SLEEP_MS`] after a ride is saved, or
//! [`IDLE_SLEEP_MS`] after the last input with no ride going.

use crate::ui::ride::Page;

/// Hold IO48 this long to save and end a paused ride.
pub const LONG_HOLD_MS: u64 = 3_000;
/// After saving, the ride can be resumed for this long, and then the
/// board sleeps.
pub const SUMMARY_SLEEP_MS: u64 = 5 * 60 * 1000;
/// With no ride going, the board sleeps this long after the last input.
pub const IDLE_SLEEP_MS: u64 = 15 * 60 * 1000;
/// An IO48 hold while paused shows its bar from this long on.
pub const HOLD_SHOW_MS: u64 = 500;
/// The hold bar fills in this many steps: each a partial update.
pub const HOLD_STEPS: u8 = 5;
/// Presses shorter than this are contact bounce.
const BOUNCE_MS: u64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Ready,
    /// The ride pages, before, during or (paused) in a ride.
    Ride,
    /// After saving a ride.
    Summary,
    /// The routes on the card, to choose one before the ride.
    Routes,
    /// Another rider calls SOS: shown until acknowledged.
    SosReceived([u8; 3]),
}

/// Where the ride is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RideState {
    /// No ride yet: it starts with IO48, or by riding off.
    Idle,
    Riding,
    Paused,
}

/// What the firmware must do after an input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    /// The screen or page changed: redraw in full.
    Redraw,
    /// Start recording now, without waiting to ride off.
    Start,
    Pause,
    Resume,
    /// Save the ride and close it; keep it resumable.
    End,
    /// Reopen the ride that was just saved.
    ResumeEnded,
    /// The route list opened: read the routes, then call
    /// [`Flow::listed`].
    ListRoutes,
    /// Use this entry of the route list (0 is "no route").
    ChooseRoute(u16),
}

/// Rows of the route list on one page.
pub const LIST_ROWS: u16 = 5;

/// A button on the touch screen. The tabs beside BOOT and IO48 do what a
/// press of that button does; SAVE & END is the one touch-only button.
/// There are none on the ride pages while riding: touch is for before,
/// during a pause and after the ride.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Boot,
    Io48,
    SaveAndEnd,
    /// The ready screen's ROUTE row: opens the route list.
    Routes,
    /// A row of the route list, counted on the page shown.
    Row(u8),
    PrevPage,
    NextPage,
}

/// A press-or-hold button.
#[derive(Clone, Copy, Debug, Default)]
struct Key {
    pressed_at: Option<u64>,
    long_done: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gesture {
    None,
    /// Released before the long hold.
    Press,
    /// Released before the long hold, but after [`HOLD_SHOW_MS`].
    LetGo,
    /// Held for [`LONG_HOLD_MS`]: reported once, while still held.
    LongHold,
}

impl Key {
    fn update(&mut self, pressed: bool, now_ms: u64) -> Gesture {
        match (pressed, self.pressed_at) {
            (true, None) => {
                *self = Key {
                    pressed_at: Some(now_ms),
                    long_done: false,
                };
                Gesture::None
            }
            (true, Some(at)) if !self.long_done && now_ms - at >= LONG_HOLD_MS => {
                self.long_done = true;
                Gesture::LongHold
            }
            (false, Some(at)) => {
                self.pressed_at = None;
                match now_ms - at {
                    _ if self.long_done => Gesture::None,
                    ms if ms < BOUNCE_MS => Gesture::None,
                    ms if ms < HOLD_SHOW_MS => Gesture::Press,
                    _ => Gesture::LetGo,
                }
            }
            _ => Gesture::None,
        }
    }

    /// How long it has been held, if it is and the long hold is not done.
    fn held_ms(&self, now_ms: u64) -> Option<u64> {
        let at = self.pressed_at.filter(|_| !self.long_done)?;
        Some(now_ms.saturating_sub(at))
    }
}

#[derive(Clone, Debug)]
pub struct Flow {
    screen: Screen,
    /// Where an acknowledged alert returns to.
    back: Screen,
    page: Page,
    ride: RideState,
    in_group: bool,
    boot: Key,
    io48: Key,
    ended_at: Option<u64>,
    last_input: u64,
    /// The route list: entries, and the page shown.
    list_len: u16,
    list_page: u16,
    /// Riders whose SOS was acknowledged, so it does not come back.
    acked: [Option<[u8; 3]>; 8],
}

impl Flow {
    pub fn new(in_group: bool) -> Self {
        Flow {
            screen: Screen::Ready,
            back: Screen::Ready,
            page: Page::Data,
            ride: RideState::Idle,
            in_group,
            boot: Key::default(),
            io48: Key::default(),
            ended_at: None,
            last_input: 0,
            list_len: 0,
            list_page: 0,
            acked: [None; 8],
        }
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn ride(&self) -> RideState {
        self.ride
    }

    pub fn paused(&self) -> bool {
        self.ride == RideState::Paused
    }

    /// Whole minutes left to resume the saved ride, on the summary.
    pub fn resume_left_min(&self, now_ms: u64) -> Option<u8> {
        let ended = self.ended_at?;
        let left = (ended + SUMMARY_SLEEP_MS)
            .checked_sub(now_ms)
            .filter(|&ms| ms > 0)?;
        Some(left.div_ceil(60_000) as u8)
    }

    /// The page of the route list shown, and how many there are.
    pub fn list_page(&self) -> (u16, u16) {
        (self.list_page, self.list_len.div_ceil(LIST_ROWS).max(1))
    }

    /// The route list was read: `len` entries, with `chosen` the one in
    /// use. Opens the page with that one.
    pub fn listed(&mut self, len: u16, chosen: u16) {
        self.list_len = len;
        self.list_page = chosen.min(len.saturating_sub(1)) / LIST_ROWS;
    }

    /// How far the IO48 hold to save and end has got, in steps of
    /// [`HOLD_STEPS`] (the last one is when it acts), or `None` when there
    /// is no bar to show: not paused, not held, or not held long enough
    /// to be more than a press.
    pub fn hold(&self, now_ms: u64) -> Option<u8> {
        if self.screen != Screen::Ride || !self.paused() {
            return None;
        }
        let held = self.io48.held_ms(now_ms).filter(|&ms| ms >= HOLD_SHOW_MS)?;
        let span = LONG_HOLD_MS - HOLD_SHOW_MS;
        let step = 1 + (held - HOLD_SHOW_MS) * u64::from(HOLD_STEPS - 1) / span;
        Some(step.min(u64::from(HOLD_STEPS)) as u8)
    }

    /// Whether the board should go to sleep now.
    pub fn sleep_due(&self, now_ms: u64) -> bool {
        match (self.screen, self.ride) {
            (Screen::Summary, _) => self.resume_left_min(now_ms).is_none(),
            (Screen::Ready | Screen::Routes | Screen::Ride, RideState::Idle) => {
                now_ms.saturating_sub(self.last_input) >= IDLE_SLEEP_MS
            }
            _ => false,
        }
    }

    /// Some other input (a touch) that counts as using the board.
    pub fn activity(&mut self, now_ms: u64) {
        self.last_input = now_ms;
    }

    /// The ride started by itself (the bike moved): leave the ready screen
    /// or the summary of the last ride.
    pub fn ride_started(&mut self) -> Action {
        self.ride = RideState::Riding;
        self.ended_at = None;
        match (self.screen, self.back) {
            (Screen::Ready | Screen::Routes | Screen::Summary, _) => {
                self.screen = Screen::Ride;
                Action::Redraw
            }
            (Screen::SosReceived(_), Screen::Ready | Screen::Routes | Screen::Summary) => {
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

    /// BOOT's state at `now_ms`; call every 50 ms or so.
    pub fn boot(&mut self, pressed: bool, now_ms: u64) -> Action {
        if pressed {
            self.last_input = now_ms;
        }
        match self.boot.update(pressed, now_ms) {
            Gesture::Press | Gesture::LetGo => self.boot_press(),
            _ => Action::None,
        }
    }

    /// IO48's state at `now_ms`; call every 50 ms or so.
    pub fn io48(&mut self, pressed: bool, now_ms: u64) -> Action {
        if pressed {
            self.last_input = now_ms;
        }
        match self.io48.update(pressed, now_ms) {
            Gesture::None => Action::None,
            gesture => self.io48_gesture(gesture, now_ms),
        }
    }

    /// A button on the touch screen was tapped. Ignored on the ride pages
    /// while riding, where there are none.
    pub fn tap(&mut self, target: Target, now_ms: u64) -> Action {
        self.last_input = now_ms;
        if self.screen == Screen::Ride && self.ride == RideState::Riding {
            return Action::None;
        }
        match target {
            Target::Boot => self.boot_press(),
            Target::Io48 => self.io48_gesture(Gesture::Press, now_ms),
            Target::SaveAndEnd if self.screen == Screen::Ride && self.paused() => self.end(now_ms),
            Target::SaveAndEnd => Action::None,
            Target::Routes if self.screen == Screen::Ready => {
                self.screen = Screen::Routes;
                self.list_page = 0;
                Action::ListRoutes
            }
            Target::Row(row) if self.screen == Screen::Routes => {
                let entry = self.list_page * LIST_ROWS + u16::from(row);
                if u16::from(row) >= LIST_ROWS || entry >= self.list_len {
                    return Action::None;
                }
                self.screen = Screen::Ready;
                Action::ChooseRoute(entry)
            }
            Target::PrevPage if self.screen == Screen::Routes && self.list_page > 0 => {
                self.list_page -= 1;
                Action::Redraw
            }
            Target::NextPage
                if self.screen == Screen::Routes && self.list_page + 1 < self.list_page().1 =>
            {
                self.list_page += 1;
                Action::Redraw
            }
            Target::Routes | Target::Row(_) | Target::PrevPage | Target::NextPage => Action::None,
        }
    }

    fn boot_press(&mut self) -> Action {
        match self.screen {
            Screen::SosReceived(name) => self.acknowledge(name),
            Screen::Ready => self.screen = Screen::Ride,
            Screen::Routes => self.screen = Screen::Ready,
            Screen::Ride => self.page = self.page.next(self.in_group),
            Screen::Summary => {
                self.screen = Screen::Ready;
                self.ended_at = None;
            }
        }
        Action::Redraw
    }

    fn io48_gesture(&mut self, gesture: Gesture, now_ms: u64) -> Action {
        match (self.screen, self.ride, gesture) {
            (Screen::SosReceived(name), ..) => {
                self.acknowledge(name);
                Action::Redraw
            }
            (Screen::Ready | Screen::Routes | Screen::Ride, RideState::Idle, _) => {
                self.screen = Screen::Ride;
                self.ride = RideState::Riding;
                Action::Start
            }
            (Screen::Ride, RideState::Riding, _) => {
                self.ride = RideState::Paused;
                Action::Pause
            }
            // A hold to save let go of early: nothing, but the bar goes.
            (Screen::Ride, RideState::Paused, Gesture::LetGo) => Action::Redraw,
            (Screen::Ride, RideState::Paused, Gesture::Press) => {
                self.ride = RideState::Riding;
                Action::Resume
            }
            (Screen::Ride, RideState::Paused, _) => self.end(now_ms),
            (Screen::Summary, ..) if self.resume_left_min(now_ms).is_some() => self.resume_ended(),
            _ => Action::None,
        }
    }

    fn end(&mut self, now_ms: u64) -> Action {
        self.ride = RideState::Idle;
        self.screen = Screen::Summary;
        self.ended_at = Some(now_ms);
        Action::End
    }

    fn resume_ended(&mut self) -> Action {
        self.screen = Screen::Ride;
        self.ride = RideState::Riding;
        self.ended_at = None;
        Action::ResumeEnded
    }

    fn acknowledge(&mut self, name: [u8; 3]) {
        if let Some(slot) = self.acked.iter_mut().find(|a| a.is_none()) {
            *slot = Some(name);
        }
        self.screen = self.back;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boot(f: &mut Flow, at: u64) -> Action {
        f.boot(true, at);
        f.boot(false, at + 200)
    }

    fn io48(f: &mut Flow, at: u64) -> Action {
        f.io48(true, at);
        f.io48(false, at + 200)
    }

    fn io48_long(f: &mut Flow, at: u64) -> Action {
        let mut last = f.io48(true, at);
        for t in (at..=at + LONG_HOLD_MS).step_by(50) {
            let a = f.io48(true, t);
            if a != Action::None {
                last = a;
            }
        }
        assert_eq!(f.io48(false, at + LONG_HOLD_MS + 500), Action::None);
        last
    }

    #[test]
    fn a_whole_ride() {
        let mut f = Flow::new(false);
        assert_eq!(f.screen(), Screen::Ready);
        assert_eq!(io48(&mut f, 0), Action::Start);
        assert_eq!((f.screen(), f.ride()), (Screen::Ride, RideState::Riding));
        assert_eq!(boot(&mut f, 1_000), Action::Redraw);
        assert_eq!(f.page(), Page::Map);
        assert_eq!(io48(&mut f, 2_000), Action::Pause);
        assert!(f.paused());
        assert_eq!(io48(&mut f, 3_000), Action::Resume);
        assert_eq!(io48(&mut f, 4_000), Action::Pause);
        assert_eq!(io48_long(&mut f, 5_000), Action::End);
        assert_eq!(f.screen(), Screen::Summary);
        assert_eq!(f.resume_left_min(9_000), Some(5));
        assert_eq!(io48(&mut f, 60_000), Action::ResumeEnded);
        assert_eq!((f.screen(), f.ride()), (Screen::Ride, RideState::Riding));
    }

    #[test]
    fn boot_only_turns_pages() {
        let mut f = Flow::new(false);
        assert_eq!(boot(&mut f, 0), Action::Redraw);
        assert_eq!((f.screen(), f.ride()), (Screen::Ride, RideState::Idle));
        f.ride_started();
        for t in 1..4 {
            assert_eq!(boot(&mut f, t * 1_000), Action::Redraw);
            assert_eq!(f.ride(), RideState::Riding);
        }
        // A long hold of BOOT does nothing.
        f.boot(true, 10_000);
        assert_eq!(f.boot(true, 10_000 + LONG_HOLD_MS), Action::None);
    }

    #[test]
    fn the_hold_bar_fills_and_letting_go_early_does_nothing() {
        let mut f = Flow::new(false);
        f.ride_started();
        io48(&mut f, 0);
        assert!(f.paused());
        f.io48(true, 1_000);
        assert_eq!(f.hold(1_000 + HOLD_SHOW_MS - 1), None);
        assert_eq!(f.hold(1_000 + HOLD_SHOW_MS), Some(1));
        assert_eq!(f.hold(1_000 + LONG_HOLD_MS - 1), Some(HOLD_STEPS - 1));
        // Let go at 2 s: still paused, and the bar goes.
        f.io48(true, 3_000);
        assert_eq!(f.io48(false, 3_000), Action::Redraw);
        assert!(f.paused());
        assert_eq!(f.hold(3_000), None);
        // A slow BOOT press still turns the page.
        f.boot(true, 4_000);
        assert_eq!(f.boot(false, 5_000), Action::Redraw);
        // Held to the end, it saves; no bar on the summary.
        assert_eq!(io48_long(&mut f, 6_000), Action::End);
        assert_eq!(f.hold(6_000 + LONG_HOLD_MS + 100), None);
    }

    #[test]
    fn choosing_a_route() {
        let mut f = Flow::new(false);
        // Rows do nothing off the list.
        assert_eq!(f.tap(Target::Row(0), 0), Action::None);
        assert_eq!(f.tap(Target::Routes, 0), Action::ListRoutes);
        assert_eq!(f.screen(), Screen::Routes);
        // 12 entries, the 7th in use: three pages, open on the second.
        f.listed(12, 6);
        assert_eq!(f.list_page(), (1, 3));
        assert_eq!(f.tap(Target::NextPage, 0), Action::Redraw);
        assert_eq!(f.tap(Target::NextPage, 0), Action::None);
        // The last page has two rows.
        assert_eq!(f.tap(Target::Row(2), 0), Action::None);
        assert_eq!(f.tap(Target::Row(1), 0), Action::ChooseRoute(11));
        assert_eq!(f.screen(), Screen::Ready);
        // BOOT goes back; IO48 starts from the list too.
        f.tap(Target::Routes, 0);
        assert_eq!(boot(&mut f, 0), Action::Redraw);
        assert_eq!(f.screen(), Screen::Ready);
        f.tap(Target::Routes, 0);
        assert_eq!(io48(&mut f, 1_000), Action::Start);
        assert_eq!(f.screen(), Screen::Ride);
        // Not while riding.
        assert_eq!(f.tap(Target::Routes, 2_000), Action::None);
    }

    #[test]
    fn a_long_hold_while_riding_only_pauses() {
        let mut f = Flow::new(false);
        f.ride_started();
        assert_eq!(io48_long(&mut f, 0), Action::Pause);
        assert_eq!(f.screen(), Screen::Ride);
    }

    #[test]
    fn sleeps_by_itself_off_the_ride() {
        let mut f = Flow::new(false);
        assert!(!f.sleep_due(IDLE_SLEEP_MS - 1));
        assert!(f.sleep_due(IDLE_SLEEP_MS));
        boot(&mut f, IDLE_SLEEP_MS);
        assert!(!f.sleep_due(IDLE_SLEEP_MS + 1_000));
        f.ride_started();
        assert!(!f.sleep_due(10 * IDLE_SLEEP_MS));
    }

    #[test]
    fn summary_sleeps_when_the_resume_window_closes() {
        let mut f = Flow::new(false);
        f.ride_started();
        io48(&mut f, 0);
        io48_long(&mut f, 1_000);
        let ended = 1_000 + LONG_HOLD_MS;
        assert!(!f.sleep_due(ended + SUMMARY_SLEEP_MS - 1));
        assert!(f.sleep_due(ended + SUMMARY_SLEEP_MS));
        assert_eq!(io48(&mut f, ended + SUMMARY_SLEEP_MS), Action::None);
    }

    #[test]
    fn riding_off_from_the_summary_starts_a_new_ride() {
        let mut f = Flow::new(false);
        f.ride_started();
        io48(&mut f, 0);
        io48_long(&mut f, 1_000);
        assert_eq!(f.ride_started(), Action::Redraw);
        assert_eq!((f.screen(), f.ride()), (Screen::Ride, RideState::Riding));
    }

    #[test]
    fn sos_shows_once_until_it_ends() {
        let mut f = Flow::new(true);
        f.ride_started();
        assert_eq!(f.sos_from(Some(*b"ANN")), Action::Redraw);
        assert_eq!(f.screen(), Screen::SosReceived(*b"ANN"));
        // IO48 acknowledges rather than pausing.
        assert_eq!(io48(&mut f, 0), Action::Redraw);
        assert_eq!((f.screen(), f.ride()), (Screen::Ride, RideState::Riding));
        assert_eq!(f.sos_from(Some(*b"ANN")), Action::None);
        // Ended, then called again: shown again, and BOOT acknowledges too.
        f.sos_from(None);
        assert_eq!(f.sos_from(Some(*b"ANN")), Action::Redraw);
        assert_eq!(boot(&mut f, 1_000), Action::Redraw);
        assert_eq!((f.screen(), f.page()), (Screen::Ride, Page::Data));
    }

    #[test]
    fn taps_do_what_the_buttons_do_but_not_while_riding() {
        let mut f = Flow::new(false);
        assert_eq!(f.tap(Target::SaveAndEnd, 0), Action::None);
        assert_eq!(f.tap(Target::Io48, 0), Action::Start);
        // Riding: no touch.
        for t in [Target::Boot, Target::Io48, Target::SaveAndEnd] {
            assert_eq!(f.tap(t, 1_000), Action::None);
        }
        io48(&mut f, 2_000);
        assert_eq!(f.tap(Target::Boot, 2_500), Action::Redraw);
        assert_eq!(f.page(), Page::Map);
        assert_eq!(f.tap(Target::Io48, 3_000), Action::Resume);
        io48(&mut f, 4_000);
        assert_eq!(f.tap(Target::SaveAndEnd, 5_000), Action::End);
        assert_eq!(f.tap(Target::Io48, 6_000), Action::ResumeEnded);
        io48(&mut f, 7_000);
        f.tap(Target::SaveAndEnd, 8_000);
        assert_eq!(f.tap(Target::Boot, 9_000), Action::Redraw);
        assert_eq!(f.screen(), Screen::Ready);
    }

    #[test]
    fn bounce_does_nothing() {
        let mut f = Flow::new(false);
        f.io48(true, 0);
        assert_eq!(f.io48(false, 10), Action::None);
        assert_eq!(f.screen(), Screen::Ready);
    }
}
