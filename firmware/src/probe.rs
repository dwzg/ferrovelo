//! Bring-up logic analyzer: the second core samples the GPIO input
//! registers into a buffer when armed. Resolution is limited by how fast a
//! core can read GPIO_IN (a few MHz), enough for control signals and for a
//! slowed-down bus.

use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicUsize, Ordering};

use esp_hal::peripherals::CPU_CTRL;
use esp_hal::system::{CpuControl, Stack};

const GPIO_IN: *const u32 = 0x6000_403c as *const u32;
const GPIO_IN1: *const u32 = 0x6000_4040 as *const u32;
const IO_MUX_GPIO0: usize = 0x6000_9004;
const FUN_IE: u32 = 1 << 9;

pub type Sample = (u32, u32);

static BUF: AtomicPtr<Sample> = AtomicPtr::new(core::ptr::null_mut());
static LEN: AtomicUsize = AtomicUsize::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);
static ARMED: AtomicBool = AtomicBool::new(false);
static DONE: AtomicBool = AtomicBool::new(false);
/// CPU cycles (240 MHz) the last capture took.
static CYCLES: AtomicU32 = AtomicU32::new(0);

pub fn read() -> Sample {
    // SAFETY: plain reads of the GPIO input registers.
    unsafe { (GPIO_IN.read_volatile(), GPIO_IN1.read_volatile()) }
}

pub fn level(s: Sample, gpio: u8) -> bool {
    if gpio < 32 {
        s.0 >> gpio & 1 != 0
    } else {
        s.1 >> (gpio - 32) & 1 != 0
    }
}

/// Enables the input buffer of output pads so their level can be read back.
pub fn watch(pins: &[u8]) {
    for &g in pins {
        let reg = (IO_MUX_GPIO0 + 4 * g as usize) as *mut u32;
        // SAFETY: only the input-enable bit of the pad changes; outputs are unaffected.
        unsafe { reg.write_volatile(reg.read_volatile() | FUN_IE) };
    }
}

/// Starts the sampler on the second core, writing into `buf` on each capture.
pub fn start(cpu: CPU_CTRL<'static>, buf: &'static mut [Sample]) {
    LEN.store(buf.len(), Ordering::Relaxed);
    BUF.store(buf.as_mut_ptr(), Ordering::Release);
    static mut STACK: Stack<4096> = Stack::new();
    let mut control = CpuControl::new(cpu);
    // SAFETY: the only reference to STACK, taken once.
    let stack = unsafe { &mut *core::ptr::addr_of_mut!(STACK) };
    let guard = control
        .start_app_core(stack, move || {
            loop {
                while !ARMED.load(Ordering::Acquire) {
                    core::hint::spin_loop();
                }
                let t0 = esp_hal::xtensa_lx::timer::get_cycle_count();
                let (ptr, len) = (BUF.load(Ordering::Acquire), LEN.load(Ordering::Relaxed));
                for i in 0..len {
                    // SAFETY: the buffer is 'static and only this core writes
                    // it, while a capture is armed; core 0 reads only after DONE.
                    unsafe { ptr.add(i).write_volatile(read()) };
                }
                let t1 = esp_hal::xtensa_lx::timer::get_cycle_count();
                CYCLES.store(t1.wrapping_sub(t0), Ordering::Relaxed);
                ARMED.store(false, Ordering::Release);
                DONE.store(true, Ordering::Release);
            }
        })
        .expect("second core starts");
    // Keep the core running for the rest of the program.
    core::mem::forget(guard);
    STARTED.store(true, Ordering::Release);
}

/// Whether [`start`] has run; without it, captures are empty no-ops.
pub fn is_started() -> bool {
    STARTED.load(Ordering::Acquire)
}

/// Starts a capture; it runs while the caller does the thing to observe.
pub fn arm() {
    if !is_started() {
        return;
    }
    DONE.store(false, Ordering::Release);
    ARMED.store(true, Ordering::Release);
    // Let the sampler see the flag before the caller starts toggling pins.
    for _ in 0..200 {
        core::hint::spin_loop();
    }
}

/// Waits for the capture to finish; returns the samples and the capture's
/// duration in CPU cycles.
pub fn wait() -> (&'static [Sample], u32) {
    if !is_started() {
        return (&[], 0);
    }
    while !DONE.load(Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: the capture is over; the sampler does not write until re-armed.
    let samples = unsafe {
        core::slice::from_raw_parts(BUF.load(Ordering::Acquire), LEN.load(Ordering::Relaxed))
    };
    (samples, CYCLES.load(Ordering::Relaxed))
}

/// Logs every change of the given pins (as a bit string, in the given
/// order), up to `max` lines.
pub fn log_changes(samples: &[Sample], cycles: u32, pins: &[u8], max: usize) {
    let ns_per_sample = cycles as u64 * 1000 / 240 / samples.len().max(1) as u64;
    log::info!(
        "capture: {} samples, {} ns each; pins {:?}",
        samples.len(),
        ns_per_sample,
        pins
    );
    let bits = |s: Sample| {
        pins.iter()
            .fold(0u32, |acc, &p| acc << 1 | level(s, p) as u32)
    };
    let mut last = u32::MAX;
    let mut lines = 0;
    for (i, &s) in samples.iter().enumerate() {
        let b = bits(s);
        if b != last {
            let mut text = [b'0'; 32];
            for (k, t) in text.iter_mut().take(pins.len()).enumerate() {
                if b >> (pins.len() - 1 - k) & 1 != 0 {
                    *t = b'1';
                }
            }
            let text = core::str::from_utf8(&text[..pins.len()]).unwrap_or("?");
            log::info!("  t={:>8} ns  {}", i as u64 * ns_per_sample, text);
            last = b;
            lines += 1;
            if lines >= max {
                break;
            }
        }
    }
}
