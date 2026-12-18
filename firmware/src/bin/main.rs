#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

use alloc::vec;
use bt_hci::controller::ExternalController;
use embassy_executor::Spawner;
use embassy_time::{Duration, Instant, Timer};
use esp_backtrace as _;
use esp_hal::clock::CpuClock;
use esp_hal::timer::timg::TimerGroup;
use esp_radio::ble::controller::BleConnector;
use ferrovelo_core::framebuffer::{BUFFER_LEN, Framebuffer, Rotation};
use ferrovelo_core::ui::ride::{self, GpsFix, RideData};
use log::info;
use trouble_host::prelude::*;

extern crate alloc;

const CONNECTIONS_MAX: usize = 1;
const L2CAP_CHANNELS_MAX: usize = 1;

// This creates a default app-descriptor required by the esp-idf bootloader.
// For more information see: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/system/app_image_format.html#application-description>
esp_bootloader_esp_idf::esp_app_desc!();

#[allow(
    clippy::large_stack_frames,
    reason = "it's not unusual to allocate larger buffers etc. in main"
)]
#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    esp_println::logger::init_logger_from_env();

    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);

    // GPIO27..=37 are used by the module's flash and octal PSRAM and must not be touched.
    // GPIO0, 3, 45 and 46 are strapping pins.
    // TODO: board pin map (display bus, I2C, GPS UART, SD) in a `board` module.

    // Internal RAM first (fast, DMA-capable), then the 8 MB PSRAM for large buffers.
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 73744);
    // The ESP32-S3-WROOM-1 N16R8 module has octal PSRAM; skip auto-detection.
    let psram_config = esp_hal::psram::PsramConfig {
        mode: esp_hal::psram::PsramMode::OctalSpi,
        ..Default::default()
    };
    esp_alloc::psram_allocator!(peripherals.PSRAM, esp_hal::psram, psram_config);

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
    info!("ferrovelo {} starting", env!("CARGO_PKG_VERSION"));
    info!("heap: {}", esp_alloc::HEAP.stats());

    // Too big for internal RAM, so this lands in PSRAM.
    let mut frame = vec![0u8; BUFFER_LEN];
    let mut fb = Framebuffer::new(&mut frame, Rotation::Portrait);

    // BLE stack, not used yet; sensors and phone link come later.
    let transport = BleConnector::new(peripherals.BT, Default::default()).unwrap();
    let ble_controller = ExternalController::<_, 1>::new(transport);
    let mut resources: HostResources<_, DefaultPacketPool, CONNECTIONS_MAX, L2CAP_CHANNELS_MAX> =
        HostResources::new();
    let _stack = trouble_host::new(ble_controller, &mut resources).build();
    let _ = spawner;

    // Until the panel driver exists, render the ride screen as a benchmark.
    let mut data = RideData {
        battery_pct: 100,
        gps: GpsFix::None,
        ..Default::default()
    };
    loop {
        let start = Instant::now();
        ride::draw(&mut fb, &data).unwrap();
        info!("ride screen rendered in {} ms", start.elapsed().as_millis());

        data.speed_dkmh = (data.speed_dkmh + 13) % 600;
        data.moving_time_s += 1;
        Timer::after(Duration::from_secs(1)).await;
    }
}
