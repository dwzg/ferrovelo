//! This rider's calls to the group, from one button.
//!
//! - A short press asks the group to wait; it lasts [`WAIT_MS`], and
//!   another short press takes it back.
//! - Holding the button for [`SOS_HOLD_MS`] starts a countdown of
//!   [`SOS_COUNTDOWN_MS`], shown on screen; a new press of this button (or
//!   any button, see [`Calls::cancel_countdown`]) cancels it, else SOS goes
//!   out. It lasts until cancelled by holding again. The hold acts as soon
//!   as it is long enough, without waiting for the release, so the rider
//!   sees it work.

use crate::beacon::Flags;

/// How long "wait for me" stays on.
pub const WAIT_MS: u64 = 5 * 60 * 1000;
/// Hold this long to call or cancel SOS.
pub const SOS_HOLD_MS: u64 = 3_000;
/// Time to cancel a mistaken SOS before it goes out.
pub const SOS_COUNTDOWN_MS: u64 = 5_000;
/// Presses shorter than this are contact bounce.
const MIN_PRESS_MS: u64 = 30;

pub use ferrovelo_core::ui::group::Call;

#[derive(Clone, Copy, Debug, Default)]
pub struct Calls {
    sos: bool,
    wait_until: Option<u64>,
    pressed_at: Option<u64>,
    /// The current hold already toggled SOS.
    hold_used: bool,
    /// SOS goes out at this time unless cancelled.
    arming_until: Option<u64>,
}

impl Calls {
    /// The button's state at `now_ms` (pressed or not); call on every
    /// change and now and then while held.
    pub fn button(&mut self, pressed: bool, now_ms: u64) {
        self.settle(now_ms);
        match (pressed, self.pressed_at) {
            (true, None) => {
                self.pressed_at = Some(now_ms);
                // A new press during the countdown cancels it, and does
                // nothing else.
                self.hold_used = self.arming_until.take().is_some();
            }
            (true, Some(at)) => {
                if !self.hold_used && now_ms - at >= SOS_HOLD_MS {
                    if self.sos {
                        self.sos = false;
                    } else {
                        self.arming_until = Some(now_ms + SOS_COUNTDOWN_MS);
                    }
                    self.hold_used = true;
                    self.wait_until = None;
                }
            }
            (false, Some(at)) => {
                self.button(true, now_ms);
                let held = now_ms - at;
                if !self.hold_used && held >= MIN_PRESS_MS && !self.sos {
                    self.wait_until = match self.wait_until {
                        Some(until) if until > now_ms => None,
                        _ => Some(now_ms + WAIT_MS),
                    };
                }
                self.pressed_at = None;
            }
            (false, None) => {}
        }
    }

    /// A countdown that ran out sends the SOS.
    fn settle(&mut self, now_ms: u64) {
        if self.arming_until.is_some_and(|t| now_ms >= t) {
            self.arming_until = None;
            self.sos = true;
        }
    }

    /// Updates for the time: call now and then (the countdown ends).
    pub fn tick(&mut self, now_ms: u64) {
        self.settle(now_ms);
    }

    /// Seconds left before SOS goes out, while counting down.
    pub fn countdown(&self, now_ms: u64) -> Option<u8> {
        self.arming_until
            .filter(|&t| t > now_ms)
            .map(|t| (t - now_ms).div_ceil(1000) as u8)
    }

    /// Another button cancels the countdown. Returns whether one ran.
    pub fn cancel_countdown(&mut self) -> bool {
        self.arming_until.take().is_some()
    }

    /// When the button next needs a look while held (the SOS hold time).
    pub fn next_check(&self) -> Option<u64> {
        self.pressed_at
            .filter(|_| !self.hold_used)
            .map(|at| at + SOS_HOLD_MS)
    }

    pub fn current(&self, now_ms: u64) -> Option<Call> {
        if self.sos || self.arming_until.is_some_and(|t| now_ms >= t) {
            Some(Call::Sos)
        } else if self.wait_until.is_some_and(|until| until > now_ms) {
            Some(Call::Wait)
        } else {
            None
        }
    }

    /// For the beacon.
    pub fn flags(&self, now_ms: u64) -> u8 {
        match self.current(now_ms) {
            Some(Call::Sos) => Flags::SOS,
            Some(Call::Wait) => Flags::WAIT,
            None => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(c: &mut Calls, at: u64, ms: u64) {
        c.button(true, at);
        c.button(false, at + ms);
    }

    #[test]
    fn short_press_waits_and_takes_it_back() {
        let mut c = Calls::default();
        press(&mut c, 1_000, 200);
        assert_eq!(c.current(2_000), Some(Call::Wait));
        assert_eq!(c.flags(2_000), Flags::WAIT);
        press(&mut c, 5_000, 200);
        assert_eq!(c.current(6_000), None);
    }

    #[test]
    fn wait_expires() {
        let mut c = Calls::default();
        press(&mut c, 0, 200);
        assert_eq!(c.current(WAIT_MS - 1), Some(Call::Wait));
        assert_eq!(c.current(WAIT_MS + 200), None);
        // A press after it expired asks again rather than cancelling.
        press(&mut c, WAIT_MS + 1_000, 200);
        assert_eq!(c.current(WAIT_MS + 2_000), Some(Call::Wait));
    }

    #[test]
    fn hold_calls_sos_without_release_and_hold_again_cancels() {
        let mut c = Calls::default();
        c.button(true, 0);
        assert_eq!(c.next_check(), Some(SOS_HOLD_MS));
        c.button(true, 2_999);
        assert_eq!(c.current(2_999), None);
        c.button(true, 3_000);
        assert_eq!(c.countdown(3_000), Some(5));
        assert_eq!(c.current(3_000), None, "counting down");
        assert_eq!(c.next_check(), None);
        // Releasing after the hold does not also ask to wait, nor cancel.
        c.button(false, 4_000);
        assert_eq!(c.countdown(4_000), Some(4));
        assert_eq!(c.current(8_000), Some(Call::Sos));
        c.tick(8_000);
        assert_eq!(c.countdown(8_000), None);
        // A short press does not cancel SOS.
        press(&mut c, 10_000, 200);
        assert_eq!(c.current(11_000), Some(Call::Sos));
        // Holding again does.
        c.button(true, 20_000);
        c.button(true, 23_000);
        c.button(false, 23_100);
        assert_eq!(c.current(24_000), None);
    }

    #[test]
    fn sos_replaces_wait_and_bounce_is_ignored() {
        let mut c = Calls::default();
        press(&mut c, 0, 10);
        assert_eq!(c.current(100), None, "bounce");
        press(&mut c, 1_000, 100);
        assert_eq!(c.current(2_000), Some(Call::Wait));
        c.button(true, 3_000);
        c.button(true, 6_000);
        c.button(false, 6_500);
        c.tick(11_000);
        assert_eq!(c.current(11_000), Some(Call::Sos));
        c.button(true, 12_000);
        c.button(false, 15_500); // a long release also counts as a hold
        assert_eq!(c.current(16_000), None, "cancelled; the wait is gone too");
    }

    #[test]
    fn countdown_is_cancelled_by_a_new_press_or_another_button() {
        let mut c = Calls::default();
        c.button(true, 0);
        c.button(true, SOS_HOLD_MS);
        c.button(false, SOS_HOLD_MS + 300);
        press(&mut c, SOS_HOLD_MS + 2_000, 100);
        assert_eq!(c.countdown(SOS_HOLD_MS + 2_100), None);
        assert_eq!(c.current(60_000), None, "and it asked nothing else");
        c.button(true, 100_000);
        c.button(true, 100_000 + SOS_HOLD_MS);
        assert!(c.cancel_countdown());
        assert_eq!(c.current(200_000), None);
    }
}
