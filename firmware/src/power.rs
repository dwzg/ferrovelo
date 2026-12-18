//! Sleep: the board's "off" state. Deep sleep keeps only the RTC domain
//! powered; the BOOT button (GPIO0, a low-power pad) wakes the chip, which
//! then boots afresh.

use esp_hal::gpio::{Event, Input, WakeupConfig};
use esp_hal::peripherals::LPWR;
use esp_hal::rtc_cntl::sleep::{LowPower, RtcSleepConfig};
use log::info;

/// Sleeps until `button` (active low, pulled up) is pressed. Waits for the
/// button to be released first, so the press that asked for sleep does not
/// end it at once.
pub fn deep_sleep(mut button: Input<'static>, lpwr: LPWR<'static>) -> ! {
    let delay = esp_hal::delay::Delay::new();
    while button.is_low() {
        delay.delay_millis(10);
    }
    // Contact bounce after the release.
    delay.delay_millis(50);
    button.listen(Event::LowLevel);
    button
        .apply_wakeup_config(&WakeupConfig::default().with_low_power_path(true))
        .expect("GPIO0 is a low-power pad");
    info!("sleeping; BOOT wakes");
    LowPower::new(lpwr).sleep_deep(RtcSleepConfig::deep())
}
