//! Encoding panel rows on two cores.
//!
//! A frame's 540 rows are encoded into a small ring of slots by any number
//! of encoders (the second core, and the driving core while it would
//! otherwise wait), and taken out in order by the driver.
//!
//! - Rows are claimed with a compare-and-swap on `next`, and only once
//!   their slot is free (`row < consumed + RING`), so nobody ever blocks
//!   while holding a claim.
//! - Each slot carries a tag (frame generation, row): the driver knows the
//!   bytes it copies are for this frame's row.
//! - A frame ends only when the driver has taken all rows, so between
//!   frames no encoder touches the job's buffers.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use super::{
    Action, BUS_ROW_BYTES, FB_ROW_BYTES, FrameLut, PairLut, ROWS, encode_row_new_only,
    encode_row_pairs,
};

/// Slots in the ring: how far encoders may run ahead of the driver.
pub const RING: usize = 8;

/// One bit per row: rows whose old and new image differ.
pub type RowMask = [u32; ROWS.div_ceil(32)];

/// Marks the rows where `old` and `new` differ.
pub fn changed_rows(old: &[u8], new: &[u8]) -> RowMask {
    let mut mask = [0u32; ROWS.div_ceil(32)];
    for r in 0..ROWS {
        let span = r * FB_ROW_BYTES..(r + 1) * FB_ROW_BYTES;
        if old[span.clone()] != new[span] {
            mask[r / 32] |= 1 << (r % 32);
        }
    }
    mask
}

/// Whether every pixel that keeps its gray level is held in this frame,
/// so rows that did not change encode to all-hold.
pub fn holds_unchanged(lut: &FrameLut) -> bool {
    (0..16).all(|v| lut[v * 17] == Action::Hold)
}

/// Whether the LUT's action depends only on the new gray level.
pub fn ignores_old(lut: &FrameLut) -> bool {
    (0..256).all(|i| lut[i] == lut[i & 0x0f])
}

/// The frame's single action, if every entry of the LUT is the same.
pub fn uniform(lut: &FrameLut) -> Option<Action> {
    lut.iter().all(|&a| a == lut[0]).then_some(lut[0])
}

#[derive(Clone, Copy)]
struct Job {
    old: *const u8,
    new: *const u8,
    lut: *const PairLut,
    /// Rows to encode; the others are all-hold. Null: encode every row.
    changed: *const RowMask,
    new_only: bool,
}

/// What a frame's encoders read. The caller keeps all of it alive and
/// unchanged until every row of the frame has been taken.
pub struct Frame<'a> {
    pub old: &'a [u8],
    pub new: &'a [u8],
    pub lut: &'a PairLut,
    /// `Some`: rows not marked are encoded as all-hold without reading them.
    pub changed: Option<&'a RowMask>,
    /// The LUT ignores the old value ([`ignores_old`]): `old` is not read.
    pub new_only: bool,
}

pub struct RowPipeline {
    generation: AtomicU32,
    next: AtomicUsize,
    consumed: AtomicUsize,
    tags: [AtomicU32; RING],
    slots: [UnsafeCell<[u8; BUS_ROW_BYTES]>; RING],
    job: UnsafeCell<Job>,
}

// SAFETY: slots are written only by the encoder that claimed their row
// while the driver has released them (`consumed`), and read by the driver
// only after the tag says they are complete. The job is written only
// between frames, when no encoder holds a claim.
unsafe impl Sync for RowPipeline {}

impl Default for RowPipeline {
    fn default() -> Self {
        Self::new()
    }
}

fn tag(generation: u32, row: usize) -> u32 {
    (generation << 10) | row as u32
}

impl RowPipeline {
    pub const fn new() -> Self {
        Self {
            generation: AtomicU32::new(0),
            // Nothing to claim until the first frame starts.
            next: AtomicUsize::new(ROWS),
            consumed: AtomicUsize::new(ROWS),
            tags: [const { AtomicU32::new(u32::MAX) }; RING],
            slots: [const { UnsafeCell::new([0; BUS_ROW_BYTES]) }; RING],
            job: UnsafeCell::new(Job {
                old: core::ptr::null(),
                new: core::ptr::null(),
                lut: core::ptr::null(),
                changed: core::ptr::null(),
                new_only: false,
            }),
        }
    }

    /// Starts a frame. Driver only.
    ///
    /// # Safety
    ///
    /// The previous frame's rows must all have been taken, and `frame`'s
    /// buffers must stay alive and unchanged until this frame's are.
    pub unsafe fn start_frame(&self, frame: &Frame<'_>) {
        assert!(frame.old.len() >= ROWS * FB_ROW_BYTES && frame.new.len() >= ROWS * FB_ROW_BYTES);
        debug_assert!(self.consumed.load(Ordering::Relaxed) >= ROWS);
        // SAFETY: no encoder holds a claim (all rows were taken), and new
        // claims are impossible until `next` is reset below.
        unsafe {
            *self.job.get() = Job {
                old: frame.old.as_ptr(),
                new: frame.new.as_ptr(),
                lut: frame.lut,
                changed: frame
                    .changed
                    .map_or(core::ptr::null(), |m| m as *const RowMask),
                new_only: frame.new_only,
            };
        }
        let generation = self.generation.load(Ordering::Relaxed).wrapping_add(1) & 0x3f_ffff;
        self.generation.store(generation, Ordering::Relaxed);
        self.consumed.store(0, Ordering::Relaxed);
        // Publishes the job, generation and `consumed` to whoever claims row 0.
        self.next.store(0, Ordering::Release);
    }

    /// Encodes one row if one can be claimed. Any core; returns whether it
    /// did any work.
    pub fn work(&self) -> bool {
        let row = loop {
            let row = self.next.load(Ordering::Acquire);
            if row >= ROWS || row >= self.consumed.load(Ordering::Acquire) + RING {
                return false;
            }
            if self
                .next
                .compare_exchange_weak(row, row + 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                break row;
            }
        };
        let generation = self.generation.load(Ordering::Relaxed);
        // SAFETY: the claim synchronised with `start_frame` (Acquire on
        // `next`), so the job is this frame's and stays valid until row
        // `row` is taken, which needs the tag set below.
        let job = unsafe { *self.job.get() };
        // SAFETY: only the claimer of `row` writes this slot, and the driver
        // is done with the slot's previous row (`row < consumed + RING`).
        let slot = unsafe { &mut *self.slots[row % RING].get() };
        // SAFETY: `start_frame` checked the buffer lengths; the caller keeps them alive.
        let skip =
            !job.changed.is_null() && unsafe { (*job.changed)[row / 32] >> (row % 32) & 1 == 0 };
        if skip {
            slot.fill(0);
        } else {
            let span = row * FB_ROW_BYTES;
            // SAFETY: as above.
            let (old, new, lut) = unsafe {
                (
                    core::slice::from_raw_parts(job.old.add(span), FB_ROW_BYTES),
                    core::slice::from_raw_parts(job.new.add(span), FB_ROW_BYTES),
                    &*job.lut,
                )
            };
            if job.new_only {
                encode_row_new_only(new, lut, slot);
            } else {
                encode_row_pairs(old, new, lut, slot);
            }
        }
        self.tags[row % RING].store(tag(generation, row), Ordering::Release);
        true
    }

    /// Copies row `row` of the current frame into `out`, helping to encode
    /// while it is not ready. Driver only; rows must be taken in order.
    pub fn take(&self, row: usize, out: &mut [u8; BUS_ROW_BYTES]) {
        debug_assert_eq!(self.consumed.load(Ordering::Relaxed), row);
        let want = tag(self.generation.load(Ordering::Relaxed), row);
        while self.tags[row % RING].load(Ordering::Acquire) != want {
            if !self.work() {
                core::hint::spin_loop();
            }
        }
        // SAFETY: the tag says the slot holds this row, and no encoder
        // writes it again before `consumed` moves past `row`.
        out.copy_from_slice(unsafe { &*self.slots[row % RING].get() });
        self.consumed.store(row + 1, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::epd::{UpdateMode, UpdatePlan, Waveform, encode_row};
    use std::boxed::Box;
    use std::sync::atomic::AtomicBool;
    use std::vec::Vec;

    fn image(seed: u32) -> Vec<u8> {
        let mut x = seed;
        (0..ROWS * FB_ROW_BYTES)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect()
    }

    fn expected(
        old: &[u8],
        new: &[u8],
        lut: &FrameLut,
        mask: Option<&RowMask>,
    ) -> Vec<[u8; BUS_ROW_BYTES]> {
        (0..ROWS)
            .map(|r| {
                let mut out = [0u8; BUS_ROW_BYTES];
                let changed = mask.is_none_or(|m| m[r / 32] >> (r % 32) & 1 != 0);
                if changed {
                    let span = r * FB_ROW_BYTES..(r + 1) * FB_ROW_BYTES;
                    encode_row(&old[span.clone()], &new[span], lut, &mut out);
                }
                out
            })
            .collect()
    }

    fn pairs(lut: &FrameLut) -> Box<PairLut> {
        let mut p = Box::new(PairLut::new());
        p.fill(lut);
        p
    }

    #[test]
    fn driver_alone_encodes_every_row() {
        let (old, new) = (image(1), image(2));
        let plan = UpdatePlan::new(UpdateMode::Partial, Waveform::DEFAULT);
        let pipe = RowPipeline::new();
        for frame in [0, 3, 7] {
            let lut = plan.lut(frame);
            let p = pairs(&lut);
            unsafe {
                pipe.start_frame(&Frame {
                    old: &old,
                    new: &new,
                    lut: &p,
                    changed: None,
                    new_only: false,
                })
            };
            let want = expected(&old, &new, &lut, None);
            let mut out = [0u8; BUS_ROW_BYTES];
            for (r, w) in want.iter().enumerate() {
                pipe.take(r, &mut out);
                assert_eq!(&out, w, "frame {frame} row {r}");
            }
        }
    }

    #[test]
    fn unchanged_rows_are_hold_without_encoding() {
        let old = image(3);
        let mut new = old.clone();
        for r in [0usize, 17, 539] {
            new[r * FB_ROW_BYTES + 5] ^= 0x5a;
        }
        let mask = changed_rows(&old, &new);
        assert_eq!(mask.iter().map(|w| w.count_ones()).sum::<u32>(), 3);
        let plan = UpdatePlan::new(UpdateMode::Partial, Waveform::DEFAULT);
        let lut = plan.lut(0);
        assert!(holds_unchanged(&lut));
        let p = pairs(&lut);
        let pipe = RowPipeline::new();
        unsafe {
            pipe.start_frame(&Frame {
                old: &old,
                new: &new,
                lut: &p,
                changed: Some(&mask),
                new_only: false,
            })
        };
        // With the mask the result must equal a full encode, since unchanged
        // rows encode to all-hold anyway.
        let want = expected(&old, &new, &lut, None);
        let mut out = [0u8; BUS_ROW_BYTES];
        for (r, w) in want.iter().enumerate() {
            pipe.take(r, &mut out);
            assert_eq!(&out, w, "row {r}");
        }
    }

    #[test]
    fn worker_threads_and_driver_agree_with_serial_encode() {
        let (old, new) = (image(5), image(6));
        let plan = UpdatePlan::new(UpdateMode::Full, Waveform::DEFAULT);
        let pipe: &'static RowPipeline = Box::leak(Box::new(RowPipeline::new()));
        let stop: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
        let workers: Vec<_> = (0..2)
            .map(|_| {
                std::thread::spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        if !pipe.work() {
                            std::thread::yield_now();
                        }
                    }
                })
            })
            .collect();
        let mut new_only_frames = 0;
        for frame in 0..plan.frame_count() {
            let lut = plan.lut(frame);
            let p = pairs(&lut);
            let new_only = ignores_old(&lut);
            new_only_frames += new_only as usize;
            unsafe {
                pipe.start_frame(&Frame {
                    old: &old,
                    new: &new,
                    lut: &p,
                    changed: None,
                    new_only,
                })
            };
            let want = expected(&old, &new, &lut, None);
            let mut out = [0u8; BUS_ROW_BYTES];
            for (r, w) in want.iter().enumerate() {
                pipe.take(r, &mut out);
                assert_eq!(&out, w, "frame {frame} row {r}");
            }
        }
        assert!(
            new_only_frames > 0,
            "a full update has frames that ignore the old image"
        );
        stop.store(true, Ordering::Relaxed);
        for w in workers {
            w.join().unwrap();
        }
    }

    #[test]
    fn uniform_and_diagonal_checks() {
        let plan = UpdatePlan::new(UpdateMode::Full, Waveform::DEFAULT);
        assert_eq!(uniform(&plan.lut(0)), Some(Action::Lighten));
        let c = Waveform::DEFAULT.clear_frames as usize;
        assert_eq!(uniform(&plan.lut(c)), Some(Action::Darken));
        assert_eq!(uniform(&plan.lut(3 * c)), None);
        assert!(!holds_unchanged(&plan.lut(0)));
    }
}
