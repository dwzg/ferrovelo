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

pub mod pipeline;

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
    /// Minimum gate on-time per row in microseconds, while the row's
    /// pixels charge to the source voltage.
    pub row_time_us: u16,
    /// Time from one row to the next in microseconds. A pixel keeps its
    /// voltage until the next frame rewrites its row, so every pulse lasts
    /// one frame period: `ROWS` × this, plus the driver's short gap between
    /// frames. The pulse counts are calibrated for it.
    pub row_period_us: u16,
    /// Lightening, which on this panel is not the mirror of darkening: for
    /// a pixel at the tone of `n` darken pulses from white (index `n`),
    /// how many lighten pulses from black reach that tone, in half pulses.
    /// A partial update lightens a pixel by the difference between its old
    /// and new entries.
    pub lighten_from_black: [u8; 16],
}

impl Waveform {
    /// ED047TC1 at room temperature, 24 ms frames, measured on a photo of
    /// the calibration screen. The first pulse barely darkens (the particles
    /// need a push to start moving); 2–6 pulses make most of the visible
    /// range; 8 is nearly black, 11 and more all the same black.
    ///
    /// The panel gives about ten distinct tones this way, fewer than 16
    /// levels. Light levels 9–15, which the map fills use, each get their own
    /// pulse count; the dark levels share the rest. Mid grays in photos come
    /// out darker than on a perceptually even panel.
    pub const DEFAULT: Waveform = Waveform {
        pulses: [12, 11, 10, 9, 9, 8, 8, 7, 7, 6, 5, 4, 3, 2, 1, 0],
        clear_frames: 12,
        mono_frames: 10,
        row_time_us: 12,
        row_period_us: 40,
        // Measured with the lighten calibration screen: from black, one
        // lighten pulse gives the tone of 4 darken pulses, two of 3, three
        // of 2, four of 1.5, five of 1, six almost white, seven white. The
        // first pulse does the most; near white each does half as much.
        // Checked against full updates: white takes 8 (7 left it light
        // gray; more cannot hurt there), and 6 pulses' tone (level 9,
        // nearly black) is best left black (one pulse made it dark gray).
        lighten_from_black: [16, 10, 6, 4, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    };

    /// For measuring the panel: gray level `l` gets 15 − l pulses, so a full
    /// update of the test pattern shows 15, 14, … 0 pulses from white.
    pub const CALIBRATION: Waveform = Waveform {
        pulses: [15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0],
        // Plain difference: lightening n pulses' worth takes n pulses.
        lighten_from_black: [30, 28, 26, 24, 22, 20, 18, 16, 14, 12, 10, 8, 6, 4, 2, 0],
        ..Waveform::DEFAULT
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
    /// Only changed pixels: darkened by the difference in pulses, lightened
    /// by [`Waveform::lighten_from_black`]. Fast; some ghosting builds up.
    Partial,
    /// Black and white only (threshold at mid-gray), fewest frames. For map panning.
    Mono,
}

/// The frame sequence for one update.
#[derive(Clone, Copy, Debug)]
pub struct UpdatePlan {
    pub mode: UpdateMode,
    pub waveform: Waveform,
    /// Frames needed for the pixels that actually change, if known (see
    /// [`fitted`](Self::fitted)); otherwise the worst case.
    frames: Option<usize>,
}

/// Lookup table for one frame: index `old << 4 | new` (both 4-bit lumas) → [`Action`].
pub type FrameLut = [Action; 256];

impl UpdatePlan {
    pub fn new(mode: UpdateMode, waveform: Waveform) -> Self {
        Self {
            mode,
            waveform,
            frames: None,
        }
    }

    /// Fits a partial update's length to the changes between `old` and
    /// `new` (framebuffers): a partial update's frames go to the slowest
    /// change actually present.
    pub fn fitted(mut self, old: &[u8], new: &[u8]) -> Self {
        if self.mode != UpdateMode::Partial {
            return self;
        }
        let mut present = [false; 256];
        for (&o, &n) in old.iter().zip(new) {
            if o != n {
                present[((o & 0x0f) << 4 | (n & 0x0f)) as usize] = true;
                present[((o & 0xf0) | (n >> 4)) as usize] = true;
            }
        }
        let frames = (0..256)
            .filter(|&i| present[i])
            .map(|i| self.partial_frames((i >> 4) as u8, (i & 0x0f) as u8))
            .max()
            .unwrap_or(0);
        self.frames = Some(frames);
        self
    }

    /// Frames a partial update needs to move a pixel from `old` to `new`.
    fn partial_frames(&self, old: u8, new: u8) -> usize {
        let p = &self.waveform.pulses;
        let (from, to) = (p[old as usize] as usize, p[new as usize] as usize);
        if to >= from {
            to - from
        } else {
            self.lighten_pulses(from, to)
        }
    }

    /// Lighten pulses from the tone of `from` darken pulses to that of `to`
    /// (fewer), rounded up.
    fn lighten_pulses(&self, from: usize, to: usize) -> usize {
        let table = &self.waveform.lighten_from_black;
        let at = |d: usize| table[d.min(15)] as usize;
        at(to).saturating_sub(at(from)).div_ceil(2)
    }

    /// Total frames this update takes.
    pub fn frame_count(&self) -> usize {
        let w = &self.waveform;
        match self.mode {
            UpdateMode::Full => 3 * w.clear_frames as usize + w.max_pulses() as usize,
            UpdateMode::Partial => self.frames.unwrap_or_else(|| {
                (0..256)
                    .map(|i| self.partial_frames((i >> 4) as u8, (i & 0x0f) as u8))
                    .max()
                    .unwrap_or(0)
            }),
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
                let (from, to) = (
                    w.pulses[old as usize] as usize,
                    w.pulses[new as usize] as usize,
                );
                if to >= from {
                    pulse(frame, to - from, Action::Darken)
                } else {
                    pulse(frame, self.lighten_pulses(from, to), Action::Lighten)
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
    // This runs 540 times per frame, so it is written for the compiler:
    // two framebuffer bytes (four pixels) per step, no per-pixel loop.
    let (old, _) = old.as_chunks::<2>();
    let (new, _) = new.as_chunks::<2>();
    let a = |i: u16| lut[i as usize] as u8;
    for ((o, n), byte) in old.iter().zip(new).zip(out.iter_mut()) {
        let o = u16::from_le_bytes(*o);
        let n = u16::from_le_bytes(*n);
        // Pixel k is nibble k (low first); index = old << 4 | new.
        let p0 = ((o & 0x000f) << 4) | (n & 0x000f);
        let p1 = (o & 0x00f0) | ((n >> 4) & 0x000f);
        let p2 = ((o >> 4) & 0x00f0) | ((n >> 8) & 0x000f);
        let p3 = ((o >> 8) & 0x00f0) | (n >> 12);
        *byte = (a(p0) << PIXEL_SHIFTS[0])
            | (a(p1) << PIXEL_SHIFTS[1])
            | (a(p2) << PIXEL_SHIFTS[2])
            | (a(p3) << PIXEL_SHIFTS[3]);
    }
}

/// Actions for two pixels at once, indexed by `old_byte << 8 | new_byte`,
/// giving the 4 bus bits for that framebuffer byte. 64 KiB: filled once per
/// frame, it halves the lookups per bus byte and removes all nibble shuffling.
pub struct PairLut([u8; 1 << 16]);

impl PairLut {
    pub const fn new() -> Self {
        Self([0; 1 << 16])
    }

    pub fn fill(&mut self, lut: &FrameLut) {
        for o in 0..256usize {
            // The first pixel of a byte is its low nibble and takes the higher bits.
            let first: [u8; 16] = core::array::from_fn(|n| (lut[((o & 0xf) << 4) | n] as u8) << 2);
            let second: [u8; 16] = core::array::from_fn(|n| lut[(o & 0xf0) | n] as u8);
            let row = &mut self.0[o << 8..(o + 1) << 8];
            for (hi, chunk) in row.as_chunks_mut::<16>().0.iter_mut().enumerate() {
                for (lo, entry) in chunk.iter_mut().enumerate() {
                    *entry = first[lo] | second[hi];
                }
            }
        }
    }
}

impl Default for PairLut {
    fn default() -> Self {
        Self::new()
    }
}

/// Same result as [`encode_row`], using a filled [`PairLut`]: about four
/// times faster on the ESP32-S3.
pub fn encode_row_pairs(old: &[u8], new: &[u8], lut: &PairLut, out: &mut [u8]) {
    debug_assert_eq!(old.len(), FB_ROW_BYTES);
    debug_assert_eq!(new.len(), FB_ROW_BYTES);
    debug_assert_eq!(out.len(), BUS_ROW_BYTES);
    let (old, _) = old.as_chunks::<2>();
    let (new, _) = new.as_chunks::<2>();
    let t = &lut.0;
    for ((o, n), byte) in old.iter().zip(new).zip(out.iter_mut()) {
        let a = t[((o[0] as usize) << 8) | n[0] as usize];
        let b = t[((o[1] as usize) << 8) | n[1] as usize];
        *byte = (a << 4) | b;
    }
}

/// Same result as [`encode_row_pairs`] for a table built from a LUT that
/// ignores the old value (see [`pipeline::ignores_old`]): reads only the
/// new image, half the memory traffic.
pub fn encode_row_new_only(new: &[u8], lut: &PairLut, out: &mut [u8]) {
    debug_assert_eq!(new.len(), FB_ROW_BYTES);
    debug_assert_eq!(out.len(), BUS_ROW_BYTES);
    let (new, _) = new.as_chunks::<2>();
    // Entries for old byte 0: the first 256.
    let t = &lut.0[..256];
    for (n, byte) in new.iter().zip(out.iter_mut()) {
        *byte = (t[n[0] as usize] << 4) | t[n[1] as usize];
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

    /// The straightforward per-pixel encoder, as a reference.
    fn encode_row_reference(old: &[u8], new: &[u8], lut: &FrameLut, out: &mut [u8]) {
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

    #[test]
    fn fast_encoder_matches_reference() {
        // Pseudo-random rows and a LUT with every action somewhere.
        let mut x = 0x1234_5678u32;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        };
        let actions = [Action::Hold, Action::Darken, Action::Lighten];
        for _ in 0..20 {
            let lut: FrameLut = core::array::from_fn(|_| actions[next() as usize % 3]);
            let old: [u8; FB_ROW_BYTES] = core::array::from_fn(|_| next());
            let new: [u8; FB_ROW_BYTES] = core::array::from_fn(|_| next());
            let (mut a, mut b) = ([0u8; BUS_ROW_BYTES], [0u8; BUS_ROW_BYTES]);
            encode_row(&old, &new, &lut, &mut a);
            encode_row_reference(&old, &new, &lut, &mut b);
            assert_eq!(a, b);
            let mut pairs = PairLut::new();
            pairs.fill(&lut);
            encode_row_pairs(&old, &new, &pairs, &mut a);
            assert_eq!(a, b);
        }
    }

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
        assert_eq!(plan.frame_count(), 3 * c + W.max_pulses() as usize);
        assert_eq!(plan.lut(0)[0x0f], Action::Lighten);
        assert_eq!(plan.lut(c)[0x0f], Action::Darken);
        assert_eq!(plan.lut(2 * c)[0x0f], Action::Lighten);
        // Every level darkens for exactly its pulse count after the flash.
        for (level, &pulses) in W.pulses.iter().enumerate() {
            let darkening = (3 * c..plan.frame_count())
                .filter(|&f| plan.lut(f)[level] == Action::Darken)
                .count();
            assert_eq!(darkening, pulses as usize, "level {level}");
        }
        // White never darkens after the flash.
        assert!((3 * c..plan.frame_count()).all(|f| plan.lut(f)[0x0f] == Action::Hold));
    }

    #[test]
    fn partial_update_darkens_by_difference_and_lightens_by_table() {
        let plan = UpdatePlan::new(UpdateMode::Partial, W);
        let total = |idx: usize, action| {
            (0..plan.frame_count())
                .filter(|&f| plan.lut(f)[idx] == action)
                .count()
        };
        let pulses = |l: usize| W.pulses[l] as usize;
        assert_eq!(total(0xf0, Action::Darken), pulses(0), "white → black");
        assert_eq!(total(0x0f, Action::Lighten), 8, "black → white: 8 pulses");
        assert_eq!(total(0x0f, Action::Darken), 0);
        assert_eq!(
            total(0xa2, Action::Darken),
            pulses(2) - pulses(10),
            "10 → 2"
        );
        // Black (12 pulses) to level 11 (4 pulses): one pulse.
        assert_eq!(total(0x0b, Action::Lighten), 1, "black → level 11");
        // Level 14 (1 pulse) to white: three pulses, lightening is weak there.
        assert_eq!(total(0xef, Action::Lighten), 3, "level 14 → white");
        // Dark to darkish (both saturated): nothing to do.
        assert_eq!(total(0x01, Action::Lighten), 0, "black → level 1");
        assert_eq!(
            total(0x77, Action::Darken) + total(0x77, Action::Lighten),
            0,
            "unchanged"
        );
        // Never longer than going from white to black.
        assert_eq!(plan.frame_count(), W.max_pulses() as usize);
        // The calibration waveform lightens by the plain difference.
        let cal = UpdatePlan::new(UpdateMode::Partial, Waveform::CALIBRATION);
        let lightened = (0..cal.frame_count())
            .filter(|&f| cal.lut(f)[0x0a] == Action::Lighten)
            .count();
        assert_eq!(lightened, 10, "black (15) → level 10 (5): 10 pulses");
    }

    #[test]
    fn fitted_partial_takes_only_the_frames_its_changes_need() {
        let plan = UpdatePlan::new(UpdateMode::Partial, W);
        let old = [0xffu8; 64];
        let mut new = old;
        assert_eq!(plan.fitted(&old, &new).frame_count(), 0, "no change");
        new[3] = 0xf0; // one pixel white → black
        assert_eq!(plan.fitted(&old, &new).frame_count(), W.pulses[0] as usize);
        let back = plan.fitted(&new, &old);
        assert_eq!(back.frame_count(), 8, "black → white");
        // The worst case covers any pair.
        assert!(plan.frame_count() >= back.frame_count());
        // Other modes are unaffected.
        let full = UpdatePlan::new(UpdateMode::Full, W);
        assert_eq!(full.fitted(&old, &new).frame_count(), full.frame_count());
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
