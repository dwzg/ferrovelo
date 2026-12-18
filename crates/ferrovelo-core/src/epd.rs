//! Panel-independent e-paper update logic: waveforms and row encoding.
//!
//! An electrophoretic panel has no frame memory. Each *frame* the controller
//! scans every row and tells each pixel to move toward black, toward white,
//! or stay put. Gray levels come from how many frames a pixel is pushed. A
//! [`Waveform`] says how many pushes each of the 16 levels needs, and an
//! [`UpdatePlan`] turns an old and a new framebuffer into a frame sequence.
//!
//! This module is written from first principles and the panel datasheet; the
//! pulse counts are starting values that are tuned on real hardware.

use crate::framebuffer::{HEIGHT, WIDTH};

/// Bytes per framebuffer row (4 bits per pixel).
pub const FB_ROW_BYTES: usize = (WIDTH / 2) as usize;
/// Bytes per row on the panel's 8-bit bus (2 bits per pixel).
pub const BUS_ROW_BYTES: usize = (WIDTH / 4) as usize;
/// Rows per frame.
pub const ROWS: usize = HEIGHT as usize;

/// What one pixel does during one frame. Two bits on the bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Action {
    Hold = 0b00,
    Darken = 0b01,
    Lighten = 0b10,
}

/// Bit position of each of the four pixels within a bus byte, first pixel
/// first. To be confirmed on hardware with the test pattern; swapping this is
/// the only change needed if the panel shifts the other way.
const PIXEL_SHIFTS: [u8; 4] = [6, 4, 2, 0];

/// Per-level drive strengths and timing for one temperature range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waveform {
    /// Frames of darkening needed to bring a white pixel to each level
    /// (index = luma, 0 = black … 15 = white). Must be non-increasing.
    pub pulses: [u8; 16],
    /// Frames of the black/white flash that clears ghosting in a full update,
    /// per phase (lighten, darken, lighten).
    pub clear_frames: u8,
    /// Frames for the fast black/white mode.
    pub mono_frames: u8,
    /// Gate on-time per row in microseconds; the panel drives a row while its
    /// gate is on, so this scales the effect of each frame.
    pub row_time_us: u16,
}

impl Waveform {
    /// Starting point for ED047TC1 at room temperature. Linear in pulse count,
    /// which is not linear in perceived gray; calibrate on the device.
    pub const DEFAULT: Waveform = Waveform {
        pulses: [15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0],
        clear_frames: 8,
        mono_frames: 6,
        row_time_us: 12,
    };

    /// The deepest pulse count, i.e. frames to reach black from white.
    pub fn max_pulses(&self) -> u8 {
        self.pulses.iter().copied().max().unwrap_or(0)
    }
}

impl Default for Waveform {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// How an update moves the panel from the old image to the new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateMode {
    /// Flash to clear ghosting, then draw all levels from white. Slow, clean.
    Full,
    /// Only changed pixels, by the difference in pulses. Fast, builds up ghosting.
    Partial,
    /// Black and white only (threshold at mid-gray), fewest frames. For map panning.
    Mono,
}

/// The frame sequence for one update.
#[derive(Clone, Copy, Debug)]
pub struct UpdatePlan {
    pub mode: UpdateMode,
    pub waveform: Waveform,
}

/// Lookup table for one frame: index `old << 4 | new` (both 4-bit lumas) → [`Action`].
pub type FrameLut = [Action; 256];

impl UpdatePlan {
    pub fn new(mode: UpdateMode, waveform: Waveform) -> Self {
        Self { mode, waveform }
    }

    /// Total frames this update takes.
    pub fn frame_count(&self) -> usize {
        let w = &self.waveform;
        match self.mode {
            UpdateMode::Full => 3 * w.clear_frames as usize + w.max_pulses() as usize,
            UpdateMode::Partial => w.max_pulses() as usize,
            UpdateMode::Mono => w.mono_frames as usize,
        }
    }

    /// Builds the action table for frame `frame` (0-based).
    pub fn lut(&self, frame: usize) -> FrameLut {
        let mut lut = [Action::Hold; 256];
        for (i, slot) in lut.iter_mut().enumerate() {
            *slot = self.action(frame, (i >> 4) as u8, (i & 0x0f) as u8);
        }
        lut
    }

    fn action(&self, frame: usize, old: u8, new: u8) -> Action {
        let w = &self.waveform;
        match self.mode {
            UpdateMode::Full => {
                let clear = w.clear_frames as usize;
                match frame {
                    f if f < clear => Action::Lighten,
                    f if f < 2 * clear => Action::Darken,
                    f if f < 3 * clear => Action::Lighten,
                    f => pulse(
                        f - 3 * clear,
                        w.pulses[new as usize] as usize,
                        Action::Darken,
                    ),
                }
            }
            UpdateMode::Partial => {
                let (from, to) = (w.pulses[old as usize] as i16, w.pulses[new as usize] as i16);
                match to - from {
                    0 => Action::Hold,
                    d if d > 0 => pulse(frame, d as usize, Action::Darken),
                    d => pulse(frame, (-d) as usize, Action::Lighten),
                }
            }
            UpdateMode::Mono => {
                let (was_dark, is_dark) = (old < 8, new < 8);
                match (was_dark, is_dark) {
                    (a, b) if a == b => Action::Hold,
                    (_, true) => Action::Darken,
                    (_, false) => Action::Lighten,
                }
            }
        }
    }
}

#[inline]
fn pulse(frame: usize, count: usize, action: Action) -> Action {
    if frame < count { action } else { Action::Hold }
}

/// Encodes one framebuffer row into bus bytes for one frame.
///
/// `old` and `new` are native-orientation framebuffer rows (two pixels per
/// byte, even x in the low nibble); `out` receives four pixels per byte.
pub fn encode_row(old: &[u8], new: &[u8], lut: &FrameLut, out: &mut [u8]) {
    debug_assert_eq!(old.len(), FB_ROW_BYTES);
    debug_assert_eq!(new.len(), FB_ROW_BYTES);
    debug_assert_eq!(out.len(), BUS_ROW_BYTES);
    for (i, byte) in out.iter_mut().enumerate() {
        let (o, n) = (&old[2 * i..2 * i + 2], &new[2 * i..2 * i + 2]);
        let px = [
            (o[0] & 0x0f, n[0] & 0x0f),
            (o[0] >> 4, n[0] >> 4),
            (o[1] & 0x0f, n[1] & 0x0f),
            (o[1] >> 4, n[1] >> 4),
        ];
        let mut b = 0u8;
        for ((old, new), shift) in px.into_iter().zip(PIXEL_SHIFTS) {
            b |= (lut[((old << 4) | new) as usize] as u8) << shift;
        }
        *byte = b;
    }
}

/// Bus byte with the same action for all four pixels.
pub const fn uniform_byte(action: Action) -> u8 {
    let a = action as u8;
    (a << 6) | (a << 4) | (a << 2) | a
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: Waveform = Waveform::DEFAULT;

    fn row(value: u8) -> [u8; FB_ROW_BYTES] {
        [value; FB_ROW_BYTES]
    }

    #[test]
    fn default_waveform_is_monotonic() {
        assert!(W.pulses.windows(2).all(|p| p[0] >= p[1]));
        assert_eq!(W.pulses[15], 0, "white needs no pulses");
    }

    #[test]
    fn full_update_flashes_then_draws_gray() {
        let plan = UpdatePlan::new(UpdateMode::Full, W);
        let c = W.clear_frames as usize;
        assert_eq!(plan.frame_count(), 3 * c + 15);
        assert_eq!(plan.lut(0)[0x0f], Action::Lighten);
        assert_eq!(plan.lut(c)[0x0f], Action::Darken);
        assert_eq!(plan.lut(2 * c)[0x0f], Action::Lighten);
        // Mid gray (7 → 8 pulses) darkens for exactly 8 frames after the flash.
        let mid = 0x07;
        let darkening = (3 * c..plan.frame_count())
            .filter(|&f| plan.lut(f)[mid] == Action::Darken)
            .count();
        assert_eq!(darkening, 8);
        // White never darkens after the flash.
        assert!((3 * c..plan.frame_count()).all(|f| plan.lut(f)[0x0f] == Action::Hold));
    }

    #[test]
    fn partial_update_moves_by_difference() {
        let plan = UpdatePlan::new(UpdateMode::Partial, W);
        let total = |idx: usize, action| {
            (0..plan.frame_count())
                .filter(|&f| plan.lut(f)[idx] == action)
                .count()
        };
        assert_eq!(total(0xf0, Action::Darken), 15, "white → black");
        assert_eq!(total(0x0f, Action::Lighten), 15, "black → white");
        assert_eq!(total(0xa5, Action::Darken), 5, "10 → 5");
        assert_eq!(
            total(0x77, Action::Darken) + total(0x77, Action::Lighten),
            0,
            "unchanged"
        );
    }

    #[test]
    fn mono_thresholds_at_mid_gray() {
        let plan = UpdatePlan::new(UpdateMode::Mono, W);
        let lut = plan.lut(0);
        assert_eq!(lut[0xf3], Action::Darken);
        assert_eq!(lut[0x3f], Action::Lighten);
        assert_eq!(lut[0x89], Action::Hold, "both light");
        assert_eq!(lut[0x12], Action::Hold, "both dark");
    }

    #[test]
    fn encode_packs_four_pixels_first_in_high_bits() {
        let plan = UpdatePlan::new(UpdateMode::Mono, W);
        let lut = plan.lut(0);
        let old = row(0xff); // all white
        let mut new = row(0xff);
        // Pixels 0..4 = black, white, white, black.
        new[0] = 0xf0;
        new[1] = 0x0f;
        let mut out = [0u8; BUS_ROW_BYTES];
        encode_row(&old, &new, &lut, &mut out);
        assert_eq!(out[0], 0b01_00_00_01);
        assert!(out[1..].iter().all(|&b| b == 0));
    }

    #[test]
    fn uniform_bytes() {
        assert_eq!(uniform_byte(Action::Darken), 0x55);
        assert_eq!(uniform_byte(Action::Lighten), 0xaa);
        assert_eq!(uniform_byte(Action::Hold), 0x00);
    }
}
