#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

use core::cell::RefCell;

use alloc::vec;
use alloc::vec::Vec;
use embassy_executor::Spawner;
use embassy_time::{Duration, Timer};
use embedded_graphics::prelude::{Point, Size};
use embedded_graphics::primitives::Rectangle;
use embedded_hal_bus::i2c::RefCellDevice;
use embedded_sdmmc::SdCard;
use embedded_sdmmc::sdcard::spi::AcquireOpts;
use esp_backtrace as _;
use esp_hal::clock::CpuClock;
use esp_hal::delay::Delay;
use esp_hal::dma_tx_buffer;
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::i2c::master::{Config as I2cConfig, I2c};
use esp_hal::interrupt::Priority;
use esp_hal::lcd_cam::{LcdCam, lcd::i8080::I8080};
use esp_hal::spi::Mode as SpiMode;
use esp_hal::spi::master::{Config as SpiConfig, Spi};
use esp_hal::time::Rate;
use esp_hal::timer::timg::TimerGroup;
use esp_rtos::embassy::InterruptExecutor;
use ferrovelo_core::epd::PairLut;
use ferrovelo_core::epd::{UpdateMode, UpdatePlan, Waveform};
use ferrovelo_core::flow::{Action, Flow, LIST_ROWS, Screen, Target};
use ferrovelo_core::fmt_buf;
use ferrovelo_core::framebuffer::{BUFFER_LEN, Framebuffer, Rotation};
use ferrovelo_core::geo::LatLon;
use ferrovelo_core::gnss::{Fix, FixKind, UtcTime};
use ferrovelo_core::record::{Log, MOVING_MPS, Recorder, Sample};
use ferrovelo_core::sensors::Paired;
use ferrovelo_core::time::Zone;
use ferrovelo_core::ui::Name;
use ferrovelo_core::ui::drawer;
use ferrovelo_core::ui::kit::{self, Status};
use ferrovelo_core::ui::ride::{self, GpsFix, Page, RideData};
use ferrovelo_core::ui::screens::{self, Check, ReadyItem};
use ferrovelo_core::ui::sleep::{self, RideSummary, SleepScreen};
use ferrovelo_core::ui::test_pattern;
use ferrovelo_drivers::bq27220::Bq27220;
use ferrovelo_drivers::pca9535::Pca9535;
use ferrovelo_drivers::tps65185::Tps65185;
use ferrovelo_firmware::board::{expander, i2c_addr};
use ferrovelo_firmware::display::{ControlPins, Panel, bus_config};
use ferrovelo_firmware::ride::RideFiles;
use ferrovelo_firmware::routes;
use ferrovelo_firmware::storage::{self, MapStore, RouteFile};
use ferrovelo_firmware::{gnss, sensors, touch};
use ferrovelo_firmware::{group, lora, power, spi};
use ferrovelo_nav::{Route, Tracker, gpx};
use ferrovelo_render::Renderer;
use ferrovelo_render::viewport::{Viewport, World};
use log::{error, info, warn};
use static_cell::StaticCell;

extern crate alloc;

// This creates a default app-descriptor required by the esp-idf bootloader.
// For more information see: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/system/app_image_format.html#application-description>
esp_bootloader_esp_idf::esp_app_desc!();

/// Partial updates between full (flashing) refreshes, to clear ghosting.
const PARTIALS_PER_FULL: u32 = 20;
/// Map zoom on the ride screen (≈ 1.6 m per pixel in central Europe).
const MAP_ZOOM: f64 = 15.0;
/// Below this speed (m/s) the GNSS course is unreliable.
const MIN_SPEED_FOR_COURSE: f32 = 1.5;
/// Show the test pattern for this many seconds after boot.
const TEST_PATTERN_SECS: Option<u64> = None;
/// Show the pattern with the calibration waveform: its gray bars get
/// 15, 14, … 0 pulses from white, labelled with the counts. A photo of it
/// is what the pulse table in `Waveform::DEFAULT` is fitted to.
const CALIBRATE: bool = false;
/// Show the lighten calibration (see `test_pattern::draw_lighten_calibration`)
/// for five minutes at start-up, to photograph.
const CALIBRATE_LIGHTEN: bool = false;
/// Show the check of partial lightening with the normal waveform instead
/// (see `test_pattern::draw_lighten_check`).
const CHECK_LIGHTEN: bool = false;
/// Capture the panel control lines during the first update (bring-up).
const PROBE: bool = false;
/// Ride the loaded route at 18 km/h instead of reading the GNSS: for
/// trying map following, navigation and recording indoors. Its log has
/// times from 2026-12-18 11:00 UTC.
const DEMO_RIDE: bool = false;
/// Seconds between screen updates.
const REDRAW_SECS: u32 = 5;
/// Local time zone for the clock. TODO: make configurable.
const ZONE: Zone = Zone::CET;
/// Standing still, the map stays put until the position moves this far (m).
const ANCHOR_M: f32 = 10.0;
/// Bring-up: check the LoRa chip and send one test packet at boot.
const LORA_PROBE: bool = false;
/// Without movement for this long on the battery, the board sleeps (s).
const AUTO_SLEEP_SECS: u32 = 30 * 60;
/// The paired sensors, in the card's root directory.
const SENSORS_FILE: &str = "SENSORS.TXT";
/// Group ride settings (see `ferrovelo_group::settings`).
const GROUP_FILE: &str = "GROUP.TXT";
/// Seconds between fuel gauge readings.
const BATTERY_SECS: u32 = 30;
/// Seconds between writes of the ride log to the card: at most this much
/// of a ride is lost to a power cut.
const LOG_FLUSH_SECS: u32 = 30;
/// Ride log bytes held before writing early (about 70 s of riding).
const LOG_FLUSH_BYTES: usize = 8 * 1024;

#[allow(
    clippy::large_stack_frames,
    reason = "it's not unusual to allocate larger buffers etc. in main"
)]
#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    esp_println::logger::init_logger_from_env();

    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let p = esp_hal::init(config);

    // Internal RAM first (fast, DMA-capable), then the 8 MB PSRAM for large buffers.
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 73744);
    // The ESP32-S3-WROOM-1 N16R8 module has octal PSRAM; skip auto-detection.
    let psram_config = esp_hal::psram::PsramConfig {
        mode: esp_hal::psram::PsramMode::OctalSpi,
        ..Default::default()
    };
    esp_alloc::psram_allocator!(p.PSRAM, esp_hal::psram, psram_config);

    let timg0 = TimerGroup::new(p.TIMG0);
    esp_rtos::start(timg0.timer0, p.FROM_CPU_INTR0);
    // Bring-up aid: after a reset the host needs a moment to reattach to the
    // USB serial port; without this the first log lines are lost. Not after
    // a wake from sleep: there the rider is waiting, not a log.
    let woke =
        esp_hal::system::reset_reason() == Some(esp_hal::rtc_cntl::SocResetReason::CoreDeepSleep);
    if !woke {
        Timer::after(Duration::from_millis(1500)).await;
    }
    info!(
        "ferrovelo {} starting{}",
        env!("CARGO_PKG_VERSION"),
        if woke { " (woken from sleep)" } else { "" }
    );
    info!("heap: {}", esp_alloc::HEAP.stats());

    // Shared I2C bus: expander, PMIC, touch, RTC, fuel gauge, charger.
    let i2c = I2c::new(
        p.I2C0,
        I2cConfig::default().with_frequency(Rate::from_khz(400)),
    )
    .unwrap()
    .with_sda(p.GPIO39)
    .with_scl(p.GPIO40);
    let i2c = RefCell::new(i2c);

    let mut pca = Pca9535::new(RefCellDevice::new(&i2c), i2c_addr::PCA9535);
    pca.init(expander::OUTPUTS, expander::INPUTS).unwrap();

    let lcd_cam = LcdCam::new(p.LCD_CAM);
    let bus = I8080::new(lcd_cam.lcd, p.DMA_CH0, bus_config())
        .unwrap()
        .with_wrx(p.GPIO4)
        .with_dc(p.GPIO41)
        .with_data0(p.GPIO5)
        .with_data1(p.GPIO6)
        .with_data2(p.GPIO7)
        .with_data3(p.GPIO15)
        .with_data4(p.GPIO16)
        .with_data5(p.GPIO17)
        .with_data6(p.GPIO18)
        .with_data7(p.GPIO8);
    let pins = ControlPins {
        le: Output::new(p.GPIO42, Level::Low, OutputConfig::default()),
        ckv: Output::new(p.GPIO48, Level::Low, OutputConfig::default()),
        stv: Output::new(p.GPIO45, Level::High, OutputConfig::default()),
    };
    let bufs = [dma_tx_buffer!(240).unwrap(), dma_tx_buffer!(240).unwrap()];
    // 64 KiB in internal RAM: the row encoder reads it ~260 000 times per frame.
    static mut PAIR_LUT: PairLut = PairLut::new();
    // SAFETY: the only reference to PAIR_LUT, taken once at start-up.
    let pair_lut = unsafe { &mut *core::ptr::addr_of_mut!(PAIR_LUT) };
    let mut panel = Panel::new(
        bus,
        bufs,
        pins,
        pca,
        Tps65185::new(RefCellDevice::new(&i2c)),
        pair_lut,
    );

    // GNSS: power its rail, then listen on UART0.
    panel.expander().set(expander::GNSS_LORA_EN, true).unwrap();
    // The GNSS reader runs in an interrupt-mode executor so it preempts the
    // display update, which busy-waits for over a second; at 9600 baud the
    // UART FIFO would otherwise overflow after ~130 ms.
    static GNSS_EXECUTOR: StaticCell<InterruptExecutor<1>> = StaticCell::new();
    let gnss_spawner = GNSS_EXECUTOR
        .init(InterruptExecutor::new(p.FROM_CPU_INTR1))
        .start(Priority::Priority2);
    if !DEMO_RIDE {
        gnss_spawner.spawn(
            gnss::run(gnss::Pins {
                uart: p.UART0,
                rx: p.GPIO44,
                tx: p.GPIO43,
            })
            .unwrap(),
        );
    }
    let mut fixes = gnss::FIX.receiver().unwrap();

    // SD card and LoRa share one SPI bus; each has its own chip select.
    let lora_cs = Output::new(p.GPIO46, Level::High, OutputConfig::default());
    let spi = Spi::new(
        p.SPI2,
        SpiConfig::default()
            .with_frequency(Rate::from_khz(400))
            .with_mode(SpiMode::_0),
    )
    .unwrap()
    .with_sck(p.GPIO14)
    .with_mosi(p.GPIO13)
    .with_miso(p.GPIO21);
    static SPI_BUS: StaticCell<spi::Bus> = StaticCell::new();
    let spi_bus: &'static spi::Bus = SPI_BUS.init(spi::Bus::new(spi));
    let sd_cs = Output::new(p.GPIO12, Level::High, OutputConfig::default());
    let sd_config = SpiConfig::default().with_mode(SpiMode::_0);
    // Few retries: with no card inserted, the default 50 hold up the boot.
    let card = SdCard::new_with_options(
        spi::SharedDevice::new(
            spi_bus,
            sd_cs,
            sd_config.with_frequency(Rate::from_khz(400)),
        ),
        Delay::new(),
        AcquireOpts {
            use_crc: true,
            acquire_retries: 3,
        },
    );
    // Probe with the card type rather than the size: reading the size parses
    // the CSD register, and some cards carry a wrong checksum in it, which
    // embedded-sdmmc rejects. The filesystem only needs the partition table.
    let mut maps = match card.get_card_type() {
        Some(kind) => {
            match card.num_bytes() {
                Ok(bytes) => info!("SD card: {kind:?}, {} MB", bytes / 1_000_000),
                Err(e) => info!("SD card: {kind:?}, size unknown ({e:?})"),
            }
            // Identification needs ≤ 400 kHz; data transfer can go much faster.
            card.spi(|dev| dev.set_config(sd_config.with_frequency(Rate::from_mhz(20))));
            MapStore::open(card)
                .inspect_err(|e| warn!("SD card not readable: {e:?}"))
                .ok()
        }
        None => {
            warn!("no SD card");
            None
        }
    };

    // LoRa: a group ride if GROUP.TXT says so, else asleep.
    let radio = lora::Radio::new(
        spi::SharedDevice::new(spi_bus, lora_cs, lora::spi_config()),
        Input::new(p.GPIO47, InputConfig::default()),
        Output::new(p.GPIO1, Level::High, OutputConfig::default()),
        Delay::new(),
    );
    let group_text = maps
        .as_ref()
        .and_then(|store| store.read_root_file(GROUP_FILE).ok().flatten());
    let group_settings = group_text
        .as_deref()
        .and_then(|t| ferrovelo_group::settings::parse(core::str::from_utf8(t).unwrap_or("")));
    let in_group = group_settings.is_some();
    match group_settings {
        _ if LORA_PROBE => {
            lora::probe(radio);
        }
        Some(settings) => {
            if settings.passphrase.len() < ferrovelo_group::settings::MIN_PASSPHRASE {
                warn!("group ride: the passphrase is short; others could guess it from the radio");
            }
            let mut name = [b' '; 3];
            for (d, s) in name.iter_mut().zip(settings.name.bytes()) {
                *d = s;
            }
            gnss_spawner.spawn(
                group::run(
                    radio,
                    Input::new(p.GPIO10, InputConfig::default()),
                    ferrovelo_group::GroupKey::from_passphrase(settings.passphrase),
                    name,
                )
                .unwrap(),
            );
        }
        None => {
            // Dropping the pins leaves them as they are: chip select high.
            lora::sleep(radio);
        }
    }

    // Sensors paired on an earlier ride.
    if let Some(text) = maps
        .as_ref()
        .and_then(|store| store.read_root_file(SENSORS_FILE).ok().flatten())
    {
        let paired = Paired::parse(core::str::from_utf8(&text).unwrap_or(""));
        info!("paired sensors: {paired:?}");
        sensors::set_paired(&paired);
    }
    // Bluetooth sensors, in this thread's executor: the host stack blocks on
    // the radio's threads, which an interrupt-mode executor would starve.
    // It runs between display updates; the controller keeps the links.
    if let Some(ble) = sensors::start(p.BT) {
        spawner.spawn(sensors::run(ble).unwrap());
    }
    let mut renderer = Renderer::new();
    // The ride screen is portrait, so screen columns are rows in the
    // panel's memory: area fills write whole runs of bytes.
    renderer.set_column_spans(true);
    renderer.set_clock(|| {
        esp_hal::time::Instant::now()
            .duration_since_epoch()
            .as_micros() as u32
    });

    match panel.temperature() {
        Ok(t) => info!("panel temperature {t} °C"),
        Err(e) => error!("PMIC not responding: {e:?}"),
    }

    // `shown` mirrors what is on the panel; `next` is drawn into. Both in PSRAM.
    let mut shown = vec![0xffu8; BUFFER_LEN];
    let mut next = vec![0xffu8; BUFFER_LEN];
    let waveform = Waveform::DEFAULT;

    // Bring-up logic analyzer on the second core, off by default: it keeps
    // a core spinning. See `ferrovelo_firmware::probe`.
    if PROBE {
        ferrovelo_firmware::probe::watch(&[4, 5, 6, 7, 8, 15, 16, 17, 18, 41, 42, 45, 48]);
        ferrovelo_firmware::probe::start(p.CPU_CTRL, Vec::leak(vec![(0, 0); 60_000]));
        panel.probe_next_update();
    } else {
        ferrovelo_firmware::encoder::start_worker(p.CPU_CTRL);
    }

    if CALIBRATE_LIGHTEN || CHECK_LIGHTEN {
        let cal = if CHECK_LIGHTEN {
            waveform
        } else {
            Waveform::CALIBRATION
        };
        for (lightened, mode) in [(false, UpdateMode::Full), (true, UpdateMode::Partial)] {
            let fb = &mut Framebuffer::new(&mut next, Rotation::Landscape);
            if CHECK_LIGHTEN {
                test_pattern::draw_lighten_check(fb, lightened).unwrap();
            } else {
                test_pattern::draw_lighten_calibration(fb, lightened).unwrap();
            }
            show(&mut panel, &mut shown, &next, mode, cal);
            Timer::after(Duration::from_secs(1)).await;
        }
        info!("lighten calibration on screen for 5 minutes");
        Timer::after(Duration::from_secs(300)).await;
    }

    if let Some(secs) = TEST_PATTERN_SECS {
        let fb = &mut Framebuffer::new(&mut next, Rotation::Landscape);
        let pattern = if CALIBRATE {
            test_pattern::draw_labelled(fb, &Waveform::CALIBRATION.pulses).unwrap();
            Waveform::CALIBRATION
        } else {
            test_pattern::draw(fb).unwrap();
            waveform
        };
        show(&mut panel, &mut shown, &next, UpdateMode::Full, pattern);
        Timer::after(Duration::from_secs(secs)).await;
    }

    let mut gauge = Bq27220::new(RefCellDevice::new(&i2c));
    let mut touch = touch::Touch::new(RefCellDevice::new(&i2c), p.GPIO9, p.GPIO3).await;
    // Diagnostics: IO48 held at start shows rulers to find the buttons
    // and marks touches. Leave with RST.
    if panel.expander().get(expander::BUTTON) == Ok(false) {
        info!("ruler screen");
        test_pattern::draw_ruler(&mut Framebuffer::new(&mut next, Rotation::Portrait)).unwrap();
        show(&mut panel, &mut shown, &next, UpdateMode::Full, waveform);
        let mut down = false;
        loop {
            Timer::after(Duration::from_millis(30)).await;
            let at = touch.as_mut().and_then(|t| t.at());
            if let (Some(p), false) = (at, down) {
                info!("touch at {p:?}");
                test_pattern::draw_touch(&mut Framebuffer::new(&mut next, Rotation::Portrait), p)
                    .unwrap();
                show(&mut panel, &mut shown, &next, UpdateMode::Partial, waveform);
            }
            down = at.is_some();
        }
    }
    let mut battery = gauge
        .battery()
        .inspect(|b| info!("battery: {b:?}"))
        .inspect_err(|e| warn!("fuel gauge: {e:?}"))
        .ok();
    let mut data = RideData {
        battery_pct: battery.map_or(0, |b| b.percent),
        gps: GpsFix::None,
        ..Default::default()
    };
    // The route: the one chosen on the route list before sleeping, else
    // the newest on the card. The list itself is read when first opened.
    let mut route_file: Option<RouteFile> = None;
    let mut route_list: Option<Vec<routes::Listed>> = None;
    let (mut tracker, mut route_name, mut route_km, mut route_world) = route_parts(None);
    if let Some((file, t, name)) = maps.as_ref().and_then(routes::chosen_or_newest) {
        (tracker, route_name, route_km, route_world) = route_parts(Some((t, &name)));
        route_file = Some(file);
    }
    let mut partials = 0;
    let mut bearing = 0.0f64;
    let mut position = None;
    let mut satellites = 0u8;
    let mut ticks = 0u32;
    let mut recorder = Recorder::new();
    let mut ride: Option<RideFiles> = None;
    // The ride just saved, kept for a while so it can be resumed.
    let mut ended: Option<(RideFiles, Recorder)> = None;
    // Elevation along the ride for the summary, thinned as it grows.
    let mut profile = Profile::default();
    let demo_start = esp_hal::time::Instant::now();
    let mut last_view: Option<(LatLon, f64)> = None;
    // BOOT and IO48: see `flow`. A BOOT press also wakes the board (see
    // `power`), so BOOT is armed only once seen released: the wake press
    // does not count.
    let boot_button = Input::new(p.GPIO0, InputConfig::default().with_pull(Pull::Up));
    let mut boot_armed = false;
    // A press that cancelled the SOS countdown: ignored until released.
    let mut swallowed = false;
    let mut flow = Flow::new(in_group);
    let mut action = Action::None;
    let mut clock_known = false;
    let mut last_moving = 0u32;
    let mut last_drawn: Option<Shown> = None;
    // Calls to the group (wait, SOS), made by touching the drawer.
    let mut calls = ferrovelo_group::Calls::default();
    let mut call_changed = false;
    // The IO48 hold bar on the paused panel, as drawn (see `Flow::hold`).
    let mut hold_drawn: Option<u8> = None;
    // Where the current touch started and where it is now.
    let mut touch_from: Option<Point> = None;
    let mut touch_at: Option<Point> = None;
    loop {
        // The first pass draws at once; then one pass a second. Meanwhile
        // the buttons and the touch screen are read every 50 ms, and what
        // they change is drawn at once.
        if ticks > 0 {
            let tick_at = embassy_time::Instant::now() + Duration::from_secs(1);
            let countdown = calls.countdown(embassy_time::Instant::now().as_millis());
            while !call_changed
                && action == Action::None
                && flow.hold(embassy_time::Instant::now().as_millis()) == hold_drawn
                && embassy_time::Instant::now() < tick_at
            {
                Timer::after(Duration::from_millis(50)).await;
                let now = embassy_time::Instant::now().as_millis();
                let boot = boot_button.is_low();
                boot_armed |= !boot;
                let boot = boot && boot_armed;
                let io48 = panel.expander().get(expander::BUTTON) == Ok(false);
                if (boot || io48) && !swallowed && calls.cancel_countdown() {
                    info!("SOS countdown cancelled");
                    swallowed = true;
                    call_changed = true;
                }
                swallowed &= boot || io48;
                if !swallowed {
                    for (name, a) in [
                        ("BOOT", flow.boot(boot, now)),
                        ("IO48", flow.io48(io48, now)),
                    ] {
                        if a != Action::None {
                            info!("{name}: {a:?}");
                            action = a;
                        }
                    }
                }
                let at = touch.as_mut().and_then(|t| t.at());
                match (touch_from, at) {
                    (None, Some(p)) => {
                        info!("touch at {p:?}");
                        flow.activity(now);
                        touch_from = Some(p);
                    }
                    (Some(from), None) => {
                        // A tap: down and up on the same button.
                        let target = |p: Point| {
                            touch_targets(&flow, data.calling.is_some(), maps.is_some(), now)
                                .into_iter()
                                .find(|(area, _)| area.contains(p))
                                .map(|(_, t)| t)
                        };
                        if let Some(t) =
                            target(from).filter(|&t| touch_at.and_then(target) == Some(t))
                        {
                            let a = flow.tap(t, now);
                            info!("tap {t:?}: {a:?}");
                            if a != Action::None {
                                action = a;
                            }
                        }
                        touch_from = None;
                    }
                    _ => {}
                }
                touch_at = at;
                // A touch on the drawer calls the group (but not on the
                // paused drawer, which has its own buttons); on the
                // countdown, a touch anywhere cancels it.
                if in_group {
                    let drawer_calls =
                        flow.screen() == Screen::Ride && (!flow.paused() || data.calling.is_some());
                    let on_drawer = at.is_some_and(|p| {
                        calls.countdown(now).is_some() || (drawer_calls && p.y >= kit::DRAWER_TOP)
                    });
                    let before = (calls.current(now), calls.countdown(now));
                    calls.button(on_drawer, now);
                    let after = (calls.current(now), calls.countdown(now));
                    if after != before {
                        info!("group ride: call {after:?}");
                        call_changed = true;
                    }
                }
                calls.tick(now);
                if calls.countdown(now) != countdown {
                    call_changed = true;
                }
            }
            if !call_changed
                && action == Action::None
                && flow.hold(embassy_time::Instant::now().as_millis()) == hold_drawn
            {
                Timer::at(tick_at).await;
            }
        }
        let now_ms = embassy_time::Instant::now().as_millis();

        match core::mem::replace(&mut action, Action::None) {
            Action::Start => {
                if !recorder.recording() {
                    recorder.arm();
                }
            }
            Action::End => {
                if let Some(mut r) = ride.take() {
                    if let Some(store) = maps.as_ref() {
                        r.flush(store, recorder.stats());
                    }
                    info!("ride saved");
                    ended = Some((r, core::mem::take(&mut recorder)));
                }
            }
            Action::ResumeEnded => {
                if let Some((r, rec)) = ended.take() {
                    info!("ride resumed");
                    ride = Some(r);
                    recorder = rec;
                }
            }
            Action::ListRoutes => {
                let list = route_list
                    .get_or_insert_with(|| maps.as_ref().map_or(Vec::new(), routes::list));
                // Entry 0 is "no route".
                let chosen = route_file
                    .as_ref()
                    .and_then(|f| list.iter().position(|l| l.file.name == f.name))
                    .map_or(0, |i| i + 1);
                flow.listed(list.len() as u16 + 1, chosen as u16);
            }
            Action::ChooseRoute(entry) => {
                let listed = (entry as usize)
                    .checked_sub(1)
                    .and_then(|i| route_list.as_ref()?.get(i));
                match listed {
                    None => {
                        info!("route: none");
                        (tracker, route_name, route_km, route_world) = route_parts(None);
                        route_file = None;
                        routes::remember(None);
                    }
                    Some(l) => match maps.as_ref().and_then(|s| routes::read(s, &l.file)) {
                        Some((route, _)) => {
                            info!("route: {} ({})", l.file.name, l.name);
                            (tracker, route_name, route_km, route_world) =
                                route_parts(Some((Tracker::new(route), &l.name)));
                            route_file = Some(l.file);
                            routes::remember(Some(&l.file));
                        }
                        None => warn!("route {} could not be read", l.file.name),
                    },
                }
                data.nav = None;
            }
            Action::None | Action::Redraw | Action::Pause | Action::Resume => {}
        }
        data.paused = flow.paused();
        if flow.screen() == Screen::Ready && flow.resume_left_min(now_ms).is_none() {
            // Past the resume window, the saved ride is closed for good.
            ended = None;
        }

        if DEMO_RIDE && let Some(t) = tracker.as_ref() {
            let fix = demo_fix(t.route(), demo_start.elapsed().as_secs() as u32);
            gnss::FIX.sender().send(fix);
            if let Some(sample) = Sample::from_fix(&fix) {
                let _ = gnss::SAMPLES.try_send(sample);
            }
        }
        while let Ok(sample) = gnss::SAMPLES.try_receive() {
            // Paused, the ride takes no points: the gap counts neither as
            // distance nor as riding time.
            if data.paused {
                continue;
            }
            match recorder.update(&sample) {
                Log::Skip => continue,
                Log::Start => {
                    // Riding off starts a new ride; the saved one is closed.
                    ended = None;
                    profile = Profile::default();
                    ride = maps
                        .as_ref()
                        .and_then(|store| RideFiles::create(store, &sample));
                    if flow.ride_started() != Action::None {
                        call_changed = true;
                    }
                }
                Log::Point => {}
            }
            if let Some(alt) = sample.altitude_m {
                profile.push(alt as i16);
            }
            if let Some(ride) = ride.as_mut() {
                let readings = sensors::readings().unwrap_or_default();
                ride.point(&sample, recorder.stats(), &readings);
            }
        }
        if let (Some(r), Some(store)) = (ride.as_mut(), maps.as_ref())
            && (ticks.is_multiple_of(LOG_FLUSH_SECS) || r.pending() >= LOG_FLUSH_BYTES)
            && r.pending() > 0
        {
            r.flush(store, recorder.stats());
            if DEMO_RIDE {
                // Check that what is on the card reads back: the GPX as a
                // track, the FIT by its CRC (0 over a whole valid file).
                match r.read_back(store) {
                    Ok((g, f)) => {
                        let points = gpx::parse(&g).map(|g| g.points.len());
                        let fit = f.map(|f| (f.len(), ferrovelo_core::fit::crc16(0, &f) == 0));
                        info!(
                            "on card: GPX {} bytes, points {points:?}; FIT (bytes, valid) {fit:?}",
                            g.len()
                        );
                    }
                    Err(e) => warn!("reading the ride back: {e:?}"),
                }
            }
        }
        if ticks.is_multiple_of(BATTERY_SECS)
            && let Ok(b) = gauge.battery()
        {
            if battery.is_none_or(|old| old.percent != b.percent) {
                info!("battery: {b:?}");
            }
            battery = Some(b);
            data.battery_pct = b.percent;
        }
        data.sensors = sensors::readings();
        if let (Some(paired), Some(store)) = (sensors::paired_if_changed(), maps.as_ref()) {
            let mut text = alloc::string::String::new();
            let _ = paired.write(&mut text);
            match store.write_root_file(SENSORS_FILE, text.as_bytes()) {
                Ok(()) => info!("sensors paired: {paired:?}"),
                Err(e) => warn!("saving the paired sensors: {e:?}"),
            }
        }
        let stats = *recorder.stats();
        data.distance_m = stats.distance_m as u32;
        data.moving_time_s = stats.moving_s;
        data.ascent_m = stats.ascent_m as u32;
        data.recording = ride.is_some();
        if let Some(fix) = fixes.try_changed() {
            satellites = fix.satellites;
            data.gps = match fix.kind {
                FixKind::None => GpsFix::None,
                FixKind::Fix2d => GpsFix::Fix2d,
                FixKind::Fix3d => GpsFix::Fix3d,
            };
            // Below walking pace the GNSS speed is noise: show 0.
            data.speed_dkmh = fix
                .speed_mps
                .filter(|&v| v >= MOVING_MPS)
                .map_or(0, |v| (v * 36.0) as u16);
            position = fix.position;
            // Course is noise at walking pace; keep the last good one.
            if let (Some(v), Some(c)) = (fix.speed_mps, fix.course_deg)
                && v > MIN_SPEED_FOR_COURSE
            {
                bearing = c as f64;
            }
            if let Some(t) = fix.time {
                data.clock = ZONE.local_hm(&t);
                clock_known = true;
                storage::set_clock(&t);
            }
            if let (Some(t), Some(pos), true) =
                (tracker.as_mut(), position, fix.kind != FixKind::None)
            {
                let status = t.update(pos);
                data.nav = Some(status.panel());
                if status.finished {
                    info!("route finished");
                    tracker = None;
                    route_world.clear();
                    data.nav = None;
                }
            }
        }
        // A wheel sensor measures speed better than GNSS, above all slowly.
        if let Some(v) = data.sensors.and_then(|r| r.speed_mps) {
            data.speed_dkmh = (v * 36.0) as u16;
        }
        data.calling = calls.current(now_ms);
        if in_group {
            group::set_status(ferrovelo_group::Status {
                position,
                speed_mps: data.speed_dkmh as f32 / 36.0,
                heading_deg: bearing as f32,
                flags: calls.flags(now_ms),
                battery_pct: data.battery_pct,
            });
            data.group = position.and_then(|me| {
                let mpp = Viewport::heading_up(
                    World::from_e7(me.lat_e7, me.lon_e7),
                    MAP_ZOOM,
                    bearing,
                    Rectangle::new(Point::zero(), Size::new(540, 540)),
                )
                .metres_per_pixel();
                group::view(me, mpp as f32, bearing as f32)
            });
            let sos = data.group.as_ref().and_then(|g| g.sos()).map(|r| r.name);
            if flow.sos_from(sos) != Action::None {
                info!("SOS from {sos:?}");
            }
        }
        // Sleep: asked for with BOOT, or no movement for a long time while
        // running on the battery (not on the desk on USB).
        if data.speed_dkmh > 0 {
            last_moving = ticks;
        }
        let on_battery = battery.is_some_and(|b| b.average_ma < 0);
        let idle = on_battery && ticks - last_moving >= AUTO_SLEEP_SECS;
        let done = flow.sleep_due(now_ms);
        if done || idle {
            info!(
                "going to sleep ({})",
                if idle { "not moving" } else { "idle" }
            );
            // The ride being recorded, else the one just saved.
            let last = match (ride.as_mut(), ended.as_ref()) {
                (Some(r), _) => {
                    if let Some(store) = maps.as_ref() {
                        r.flush(store, recorder.stats());
                    }
                    Some(*recorder.stats())
                }
                (None, Some((_, rec))) => Some(*rec.stats()),
                (None, None) => None,
            };
            sleep::draw(
                &mut Framebuffer::new(&mut next, Rotation::Portrait),
                &SleepScreen {
                    battery_pct: data.battery_pct,
                    since: clock_known.then_some(data.clock),
                    ride: last.map(|s| RideSummary {
                        distance_m: s.distance_m as u32,
                        moving_time_s: s.moving_s,
                        ascent_m: s.ascent_m as u32,
                    }),
                },
            )
            .unwrap();
            show(&mut panel, &mut shown, &next, UpdateMode::Full, waveform);
            let _ = panel.expander().set(expander::GNSS_LORA_EN, false);
            power::deep_sleep(boot_button, p.LPWR);
        }
        let redraw = ticks.is_multiple_of(REDRAW_SECS);
        ticks += 1;

        // What to show.
        let status = {
            let mut s = ride::status(&data, flow.page());
            if flow.screen() != Screen::Ride {
                s.page = (0, 1);
            }
            s
        };
        let wanted = if let Some(n) = calls.countdown(now_ms) {
            Shown::Countdown(n)
        } else {
            match flow.screen() {
                Screen::Ready => Shown::Ready {
                    status,
                    gps: (data.gps, satellites),
                    sensors: data.sensors.map(|r| {
                        (
                            r.heart_rate_bpm.is_some(),
                            r.power_w.is_some(),
                            r.cadence_rpm.is_some(),
                        )
                    }),
                    riders: data.group.map(|g| g.riders().count() as u8),
                },
                Screen::Summary => Shown::Summary(status, flow.resume_left_min(now_ms)),
                Screen::Routes => Shown::Routes(status, flow.list_page()),
                Screen::SosReceived(name) => {
                    let r = data
                        .group
                        .as_ref()
                        .and_then(|g| g.riders().find(|r| r.name == name).copied());
                    Shown::Sos(
                        name,
                        r.map(|r| {
                            let towards = r.bearing_deg();
                            (
                                (r.distance_m() / 10.0) as u32,
                                (towards - bearing as f32) as i32,
                                r.heard_s,
                            )
                        }),
                    )
                }
                Screen::Ride => {
                    // Before the first fix, preview the start of the route,
                    // if there is one.
                    let preview = || {
                        tracker.as_ref().map(|t| {
                            let (pos, heading) = t.route().at(0.0);
                            (pos, heading as f64)
                        })
                    };
                    // Standing still, keep the map where it was until the
                    // position has really moved: GNSS jitter would shift it
                    // a little every time.
                    let anchored = match (position, last_view) {
                        (Some(p), Some((last, _)))
                            if data.speed_dkmh == 0 && last.distance_m(p) < ANCHOR_M =>
                        {
                            Some(last)
                        }
                        _ => position,
                    };
                    let view_at = anchored.map(|p| (p, bearing)).or_else(preview);
                    last_view = view_at;
                    Shown::Ride(data, flow.page(), view_at)
                }
            }
        };
        // A change of screen or page is a natural moment for a full, clean
        // refresh; within a page, partial updates.
        let new_screen = last_drawn.is_none_or(|d| !d.same_screen(&wanted));
        // IO48 held to save: redraw only its row of the paused panel, with
        // a quick partial update, at each step of the bar.
        // (Not shown over another screen, such as the SOS countdown.)
        let hold = flow.hold(now_ms);
        if hold != hold_drawn {
            hold_drawn = hold;
            if !new_screen && matches!(wanted, Shown::Ride(..)) {
                next.copy_from_slice(&shown);
                let fb = &mut Framebuffer::new(&mut next, Rotation::Portrait);
                ride::draw_resume(fb, hold).unwrap();
                show(&mut panel, &mut shown, &next, UpdateMode::Partial, waveform);
                partials = (partials + 1) % PARTIALS_PER_FULL;
                continue;
            }
        }
        // A call on a ride page: redraw only the bottom band (the drawer)
        // over what is shown, with a quick partial update.
        if call_changed
            && !new_screen
            && let (Shown::Ride(d, page, _), Some(Shown::Ride(drawn, ..))) =
                (wanted, last_drawn.as_mut())
        {
            call_changed = false;
            let start = esp_hal::time::Instant::now();
            next.copy_from_slice(&shown);
            ride::draw_bottom(
                &mut Framebuffer::new(&mut next, Rotation::Portrait),
                &d,
                page,
            )
            .unwrap();
            drawn.calling = d.calling;
            show(&mut panel, &mut shown, &next, UpdateMode::Partial, waveform);
            info!("call shown in {} ms", start.elapsed().as_millis());
            partials = (partials + 1) % PARTIALS_PER_FULL;
            continue;
        }
        let urgent = core::mem::take(&mut call_changed) || new_screen;
        if !redraw && !urgent {
            continue;
        }
        // Nothing on screen would change: skip drawing and the panel update.
        if last_drawn == Some(wanted) {
            continue;
        }
        last_drawn = Some(wanted);
        // A full draw shows the paused panel with RESUME, not the hold bar.
        hold_drawn = None;

        let start = esp_hal::time::Instant::now();
        let fb = &mut Framebuffer::new(&mut next, Rotation::Portrait);
        match wanted {
            Shown::Ride(d, page, view_at) => {
                let draw_map = |fb: &mut Framebuffer, area| match (maps.as_mut(), view_at) {
                    (Some(store), Some((pos, heading))) => {
                        let view = Viewport::heading_up(
                            World::from_e7(pos.lat_e7, pos.lon_e7),
                            MAP_ZOOM,
                            heading,
                            area,
                        );
                        let t = esp_hal::time::Instant::now();
                        let stats = renderer.render_with_route(fb, &view, store, &route_world)?;
                        let [areas, casings, lines, points] = stats.pass_time.map(|us| us / 1000);
                        info!(
                            "map: {} tiles, {} features in {} ms (areas {areas}, casings \
                             {casings}, lines {lines}, points+route {points})",
                            stats.tiles,
                            stats.features,
                            t.elapsed().as_millis()
                        );
                        Ok(())
                    }
                    _ => ride::placeholder_map(fb, area),
                };
                ride::draw(fb, &d, page, draw_map).unwrap();
            }
            Shown::Ready { status, .. } => {
                let gps = match (data.gps, satellites) {
                    (GpsFix::None, n) => {
                        (Check::Waiting, fmt_buf!(40, "Searching, {} satellites", n))
                    }
                    (GpsFix::Fix2d, n) => (Check::Ok, fmt_buf!(40, "2D fix, {} satellites", n)),
                    (GpsFix::Fix3d, n) => (Check::Ok, fmt_buf!(40, "3D fix, {} satellites", n)),
                };
                let sensors = match data.sensors {
                    Some(r) => {
                        let names = [
                            (r.heart_rate_bpm.is_some(), "heart rate"),
                            (r.power_w.is_some(), "power"),
                            (r.cadence_rpm.is_some(), "cadence"),
                            (r.speed_mps.is_some(), "speed"),
                        ];
                        let mut text = alloc::string::String::from("Connected:");
                        for (i, (_, n)) in names.iter().filter(|(on, _)| *on).enumerate() {
                            text.push_str(if i == 0 { " " } else { ", " });
                            text.push_str(n);
                        }
                        (Check::Ok, text)
                    }
                    None => (
                        Check::Missing,
                        alloc::string::String::from("None connected"),
                    ),
                };
                let route = if tracker.is_some() {
                    let name = if route_name.is_empty() {
                        "Route"
                    } else {
                        route_name.as_str()
                    };
                    (Check::Ok, fmt_buf!(48, "{}, {} km", name, route_km))
                } else {
                    (Check::Missing, fmt_buf!(48, "None: ride freely"))
                };
                let map = if maps.is_some() {
                    (Check::Ok, "Maps on the card")
                } else {
                    (Check::Missing, "No card")
                };
                let group = match (in_group, data.group.map(|g| g.riders().count())) {
                    (false, _) => (Check::Missing, fmt_buf!(32, "No GROUP.TXT")),
                    (true, Some(n)) if n > 0 => (Check::Ok, fmt_buf!(32, "{} riders heard", n)),
                    (true, _) => (Check::Waiting, fmt_buf!(32, "Listening")),
                };
                screens::draw_ready(
                    fb,
                    &status,
                    &[
                        ReadyItem {
                            name: "GPS",
                            check: gps.0,
                            detail: gps.1.as_str(),
                            opens: false,
                        },
                        ReadyItem {
                            name: "SENSORS",
                            check: sensors.0,
                            detail: &sensors.1,
                            opens: false,
                        },
                        ReadyItem {
                            name: "ROUTE",
                            check: route.0,
                            detail: route.1.as_str(),
                            opens: maps.is_some(),
                        },
                        ReadyItem {
                            name: "MAP",
                            check: map.0,
                            detail: map.1,
                            opens: false,
                        },
                        ReadyItem {
                            name: "GROUP",
                            check: group.0,
                            detail: group.1.as_str(),
                            opens: false,
                        },
                    ],
                )
                .unwrap();
            }
            Shown::Summary(status, resume_min) => {
                let s = ended.as_ref().map_or(stats, |(_, rec)| *rec.stats());
                screens::draw_summary(
                    fb,
                    &status,
                    &screens::Summary {
                        distance_m: s.distance_m as u32,
                        moving_time_s: s.moving_s,
                        ascent_m: s.ascent_m as u32,
                        max_speed_dkmh: (s.max_speed_mps * 36.0) as u16,
                        profile: profile.points(),
                        resume_min,
                    },
                )
                .unwrap();
            }
            Shown::Routes(status, (page, pages)) => {
                let list = route_list.as_deref().unwrap_or_default();
                let none = screens::RouteRow {
                    name: "No route",
                    detail: "Ride freely, no navigation",
                    chosen: route_file.is_none(),
                };
                let rows: Vec<screens::RouteRow> = core::iter::once(none)
                    .chain(list.iter().map(|l| screens::RouteRow {
                        name: &l.name,
                        detail: &l.detail,
                        chosen: route_file.as_ref().is_some_and(|f| f.name == l.file.name),
                    }))
                    .skip((page * LIST_ROWS) as usize)
                    .take(LIST_ROWS as usize)
                    .collect();
                screens::draw_routes(fb, &status, &rows, (page, pages)).unwrap();
            }
            Shown::Countdown(n) => screens::draw_sos_countdown(fb, n).unwrap(),
            Shown::Sos(name, about) => {
                let name = core::str::from_utf8(&name).unwrap_or("???");
                let (dist, towards, heard) = about.unwrap_or((0, 0, 0));
                screens::draw_sos_received(fb, name, dist as f32 * 10.0, towards as f32, heard)
                    .unwrap();
            }
        }
        info!(
            "{:?} drawn in {} ms",
            wanted.name(),
            start.elapsed().as_millis()
        );

        if new_screen {
            partials = 0;
        }
        let mode = if partials == 0 {
            UpdateMode::Full
        } else {
            UpdateMode::Partial
        };
        show(&mut panel, &mut shown, &next, mode, waveform);
        partials = (partials + 1) % PARTIALS_PER_FULL;
    }
}

/// Where ROUTE is on the ready screen's checklist.
const READY_ROUTE_ROW: usize = 2;

/// The buttons on the touch screen as it is now: the tabs beside BOOT and
/// IO48, SAVE & END, the ready screen's ROUTE row and the route list. None
/// on the ride pages while riding.
fn touch_targets(
    flow: &Flow,
    calling: bool,
    can_choose_route: bool,
    now_ms: u64,
) -> Vec<(Rectangle, Target)> {
    let boot = (kit::BOOT_TAB, Target::Boot);
    match flow.screen() {
        Screen::Ready => {
            let mut t = vec![boot, (screens::READY_START, Target::Io48)];
            if can_choose_route {
                t.push((screens::ready_row(READY_ROUTE_ROW), Target::Routes));
            }
            t
        }
        Screen::Routes => {
            let (page, pages) = flow.list_page();
            let mut t = vec![boot, (screens::ROUTES_START, Target::Io48)];
            t.extend((0..LIST_ROWS).map(|i| (screens::route_row(i), Target::Row(i as u8))));
            if page > 0 {
                t.push((screens::ROUTES_PREV, Target::PrevPage));
            }
            if page + 1 < pages {
                t.push((screens::ROUTES_NEXT, Target::NextPage));
            }
            t
        }
        Screen::Ride if flow.paused() => {
            let band = Rectangle::new(
                Point::new(0, kit::DRAWER_TOP),
                Size::new(540, (960 - kit::DRAWER_TOP) as u32),
            );
            let mut t = vec![boot, (ride::PAUSED_RESUME, Target::Io48)];
            // The rider's own call covers SAVE & END.
            if !calling {
                t.push((drawer::save_button(band), Target::SaveAndEnd));
            }
            t
        }
        Screen::Summary if flow.resume_left_min(now_ms).is_some() => {
            vec![boot, (screens::SUMMARY_RESUME, Target::Io48)]
        }
        Screen::Summary => vec![boot],
        _ => Vec::new(),
    }
}

/// What is on the panel, to know when it needs drawing again.
// Two of these exist at a time; their size does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Ride(RideData, Page, Option<(LatLon, f64)>),
    Ready {
        status: Status,
        gps: (GpsFix, u8),
        sensors: Option<(bool, bool, bool)>,
        riders: Option<u8>,
    },
    Summary(Status, Option<u8>),
    /// The route list: page and pages.
    Routes(Status, (u16, u16)),
    Countdown(u8),
    /// The rider calling, and (distance in 10 m, direction, seconds since heard).
    Sos([u8; 3], Option<(u32, i32, u16)>),
}

impl Shown {
    fn same_screen(&self, other: &Shown) -> bool {
        match (self, other) {
            (Shown::Ride(_, a, _), Shown::Ride(_, b, _)) => a == b,
            (Shown::Sos(a, _), Shown::Sos(b, _)) => a == b,
            _ => core::mem::discriminant(self) == core::mem::discriminant(other),
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Shown::Ride(_, Page::Data, _) => "data page",
            Shown::Ride(_, Page::Map, _) => "map page",
            Shown::Ride(_, Page::Group, _) => "group page",
            Shown::Ready { .. } => "ready screen",
            Shown::Summary(..) => "summary",
            Shown::Routes(..) => "route list",
            Shown::Countdown(_) => "SOS countdown",
            Shown::Sos(..) => "SOS screen",
        }
    }
}

/// Elevation along the ride, at most [`Profile::MAX`] points: when full,
/// every other point goes and only every second new one is kept.
#[derive(Default)]
struct Profile {
    points: Vec<i16>,
    stride: u32,
    seen: u32,
}

impl Profile {
    const MAX: usize = 256;

    fn push(&mut self, elevation_m: i16) {
        let stride = self.stride.max(1);
        self.seen += 1;
        if !self.seen.is_multiple_of(stride) {
            return;
        }
        if self.points.len() == Self::MAX {
            let mut i = 0;
            self.points.retain(|_| {
                i += 1;
                i % 2 == 1
            });
            self.stride = stride * 2;
        }
        self.points.push(elevation_m);
    }

    fn points(&self) -> &[i16] {
        &self.points
    }
}

/// Where [`DEMO_RIDE`] is `secs` seconds after it started: on the route at
/// 5 m/s, from 11:00 UTC.
fn demo_fix(route: &Route, secs: u32) -> Fix {
    const SPEED_MPS: f32 = 5.0;
    let (pos, heading) = route.at(secs as f32 * SPEED_MPS);
    let day = 11 * 3600 + secs;
    Fix {
        kind: FixKind::Fix3d,
        position: Some(pos),
        speed_mps: Some(SPEED_MPS),
        course_deg: Some(heading),
        altitude_m: None,
        satellites: 9,
        hdop: Some(1.0),
        time: Some(UtcTime {
            year: 2026,
            month: 12,
            day: 18,
            hour: (day / 3600 % 24) as u8,
            minute: (day / 60 % 60) as u8,
            second: (day % 60) as u8,
            millis: 0,
        }),
    }
}

/// Loads and prepares the newest route on the card.
// Runs once at boot on the main stack; the frame is log formatting temporaries.
#[allow(clippy::large_stack_frames)]
/// What the loop keeps of a route: the tracker, its name, its length in
/// km, and its points for drawing on the map.
fn route_parts(route: Option<(Tracker, &str)>) -> (Option<Tracker>, Name<24>, u32, Vec<World>) {
    let Some((tracker, name)) = route else {
        return (None, Name::default(), 0, Vec::new());
    };
    let km = (tracker.route().length_m() / 1000.0 + 0.5) as u32;
    let world = tracker
        .route()
        .points
        .iter()
        .map(|p| World::from_e7(p.pos.lat_e7, p.pos.lon_e7))
        .collect();
    (Some(tracker), Name::new(name), km, world)
}

fn show<I2C: embedded_hal::i2c::I2c>(
    panel: &mut Panel<'_, I2C>,
    shown: &mut [u8],
    next: &[u8],
    mode: UpdateMode,
    waveform: Waveform,
) {
    match panel.update(
        shown,
        next,
        &UpdatePlan::new(mode, waveform).fitted(shown, next),
    ) {
        Ok(()) => shown.copy_from_slice(next),
        Err(e) => error!("display update failed: {e:?}"),
    }
}
