//! Row encoding on the second core: it claims rows from [`PIPELINE`]
//! whenever a frame is being driven. The driving core helps when it would
//! otherwise wait, so everything also works with the second core busy
//! elsewhere (see `probe`), only slower.

use esp_hal::peripherals::CPU_CTRL;
use esp_hal::system::{CpuControl, Stack};
use ferrovelo_core::epd::pipeline::RowPipeline;

/// The panel's row pipeline, in internal RAM.
pub static PIPELINE: RowPipeline = RowPipeline::new();

/// Starts the encoder on the second core. It spins while idle.
// TODO(power): park the second core between updates.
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
    // Keep the core running for the rest of the program.
    core::mem::forget(guard);
}
