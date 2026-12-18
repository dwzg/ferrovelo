//! GNSS receiver task on UART0 (GPIO43 TX, GPIO44 RX).
//!
//! The board ships with either a u-blox MIA-M10Q (38400 baud) or a Quectel
//! L76K (9600 baud) and they look identical, so the task tries both rates.
//! Both speak NMEA by default, which is all this needs for now.

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::watch::Watch;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::Async;
use esp_hal::peripherals::{GPIO43, GPIO44, UART0};
use esp_hal::uart::{Config, Uart};
use ferrovelo_core::gnss::{Fix, LineBuffer, Sentence, verify};
use ferrovelo_core::record::Sample;
use log::{info, warn};

/// Latest fix, for any task that wants it.
pub static FIX: Watch<CriticalSectionRawMutex, Fix, 4> = Watch::new();

/// One sample per second with a usable fix, for the ride log: none is lost
/// while the main task is busy redrawing (up to a few seconds).
pub static SAMPLES: Channel<CriticalSectionRawMutex, Sample, 16> = Channel::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Module {
    UbloxM10,
    QuectelL76k,
}

const CANDIDATES: [(u32, Module); 2] = [(38_400, Module::UbloxM10), (9_600, Module::QuectelL76k)];
/// Long enough for two 1 Hz epochs.
const PROBE_WINDOW: Duration = Duration::from_millis(2_500);

/// UART settings for a baud rate.
pub fn uart_config(baud: u32) -> Config {
    Config::default().with_baudrate(baud)
}

/// Finds the module's baud rate by listening for checksum-valid NMEA.
async fn detect(uart: &mut Uart<'static, Async>) -> Option<(u32, Module)> {
    for (baud, module) in CANDIDATES {
        if uart.apply_config(&uart_config(baud)).is_err() {
            continue;
        }
        if valid_sentences(uart, PROBE_WINDOW).await >= 2 {
            return Some((baud, module));
        }
    }
    None
}

async fn valid_sentences(uart: &mut Uart<'static, Async>, window: Duration) -> usize {
    let deadline = Instant::now() + window;
    let mut lines = LineBuffer::default();
    let mut buf = [0u8; 64];
    let mut valid = 0;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match with_timeout(left, uart.read_async(&mut buf)).await {
            Ok(Ok(n)) => {
                for &b in &buf[..n] {
                    if lines.push(b).is_some_and(|line| verify(line).is_ok()) {
                        valid += 1;
                    }
                }
                if valid >= 2 {
                    break;
                }
            }
            Ok(Err(_)) => {} // framing errors are expected at the wrong rate
            Err(_) => break,
        }
    }
    valid
}

/// The UART pins: GPIO44 is the module's TX (our RX), GPIO43 our TX.
pub struct Pins {
    pub uart: UART0<'static>,
    pub rx: GPIO44<'static>,
    pub tx: GPIO43<'static>,
}

/// Reads the module forever, publishing fixes to [`FIX`]. Takes the raw
/// peripherals so it can be spawned on an interrupt executor (an async
/// `Uart` is not `Send`).
#[embassy_executor::task]
pub async fn run(pins: Pins) {
    let mut uart = Uart::new(pins.uart, uart_config(38_400))
        .expect("valid UART config")
        .with_rx(pins.rx)
        .with_tx(pins.tx)
        .into_async();
    let (baud, module) = loop {
        match detect(&mut uart).await {
            Some(found) => break found,
            None => {
                warn!("no NMEA from GNSS at 38400 or 9600 baud; retrying");
                Timer::after(Duration::from_secs(5)).await;
            }
        }
    };
    info!("GNSS: {module:?} at {baud} baud");

    let sender = FIX.sender();
    let mut fix = Fix::default();
    let mut lines = LineBuffer::default();
    let mut buf = [0u8; 128];
    let mut was_fixed = false;
    loop {
        let n = match uart.read_async(&mut buf).await {
            Ok(n) => n,
            Err(e) => {
                warn!("GNSS UART: {e:?}");
                continue;
            }
        };
        for &b in &buf[..n] {
            let Some(line) = lines.push(b) else { continue };
            let before = fix;
            let update = fix.update(line);
            // A new second has begun: the previous one is complete.
            if before.time.is_some()
                && fix.time.map(|t| (t.hour, t.minute, t.second))
                    != before.time.map(|t| (t.hour, t.minute, t.second))
                && let Some(sample) = Sample::from_fix(&before)
                && SAMPLES.try_send(sample).is_err()
            {
                warn!("ride log samples dropped: queue full");
            }
            match update {
                Ok(Sentence::Rmc | Sentence::Gga | Sentence::Gsa) => {
                    let fixed = fix.position.is_some();
                    if fixed != was_fixed {
                        info!(
                            "GNSS {}: {:?}, {} satellites",
                            if fixed { "fix" } else { "lost fix" },
                            fix.kind,
                            fix.satellites
                        );
                        was_fixed = fixed;
                    }
                    sender.send(fix);
                }
                Ok(Sentence::Other) => {}
                Err(e) => warn!("bad NMEA ({e:?}): {line}"),
            }
        }
    }
}
