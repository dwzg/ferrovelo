//! Row encoding on the second core: it claims rows from [`PIPELINE`]
//! whenever a frame is being driven. The driving core helps when it would
//! otherwise wait, so everything also works with the second core busy
//! elsewhere (see `probe`), only slower.
//!
//! Between display updates the core is stalled ([`pause`]), so it does not
//! spin for nothing. That is safe at any instruction: outside a frame no
//! row can be claimed, so the encoder holds nothing.

use core::cell::RefCell;

use critical_section::Mutex;
use esp_hal::peripherals::CPU_CTRL;
use esp_hal::system::{Cpu, CpuControl, Stack};
use ferrovelo_core::epd::pipeline::RowPipeline;

/// The panel's row pipeline, in internal RAM.
pub static PIPELINE: RowPipeline = RowPipeline::new();

/// The second core's control, once the encoder runs on it.
static CONTROL: Mutex<RefCell<Option<CpuControl<'static>>>> = Mutex::new(RefCell::new(None));

/// Starts the encoder on the second core, stalled until [`resume`].
pub fn start_worker(cpu: CPU_CTRL<'static>) {
    static mut STACK: Stack<8192> = Stack::new();
    let mut control = CpuControl::new(cpu);
    // SAFETY: the only reference to STACK, taken once.
    let stack = unsafe { &mut *core::ptr::addr_of_mut!(STACK) };
    let guard = control
        .start_app_core(stack, || {
            loop {
                if !PIPELINE.work() {
                    core::hint::spin_loop();
                }
            }
        })
        .expect("second core starts");
    // The guard would stall the core when dropped; `pause` does that now.
    core::mem::forget(guard);
    critical_section::with(|cs| CONTROL.borrow_ref_mut(cs).replace(control));
    pause();
}

/// Lets the second core encode again. Call before driving frames.
pub fn resume() {
    critical_section::with(|cs| {
        if let Some(c) = CONTROL.borrow_ref_mut(cs).as_mut() {
            c.unpark_core(Cpu::AppCpu);
        }
    });
}

/// Stalls the second core. Call only between frames (see the module docs).
pub fn pause() {
    critical_section::with(|cs| {
        if let Some(c) = CONTROL.borrow_ref_mut(cs).as_mut() {
            // SAFETY: called from the first core; the encoder is between frames.
            unsafe { c.park_core(Cpu::AppCpu) };
        }
    });
}
