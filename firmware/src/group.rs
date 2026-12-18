//! Group ride radio task: sends this rider's beacon in its slot, listens the
//! rest of the time, and keeps the roster for the ride screen.
//!
//! Runs on the interrupt executor: a beacon must go out within its slot,
//! while the main task can be busy drawing for a second. The SPI bus it
//! shares with the SD card may be mid-transaction when this task preempts
//! the main task; such calls fail with `spi::Error::Busy` and are retried
//! after yielding (see `spi`).

use core::cell::{Cell, RefCell};

use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::gpio::Input;
use ferrovelo_core::geo::LatLon;
use ferrovelo_core::ui::group::GroupView;
use ferrovelo_drivers::sx1262::{self, irq};
use ferrovelo_group::{FRAME_MS, GroupKey, Node, SLOT_MS, Status, beacon};
use log::{info, warn};

use crate::gnss;
use crate::lora::{self, Radio};
use crate::spi::{self, SharedDevice};

pub type GroupRadio = Radio<SharedDevice<'static>>;
type Error = sx1262::Error<spi::Error, core::convert::Infallible>;

static NODE: Mutex<CriticalSectionRawMutex, RefCell<Option<Node>>> = Mutex::new(RefCell::new(None));
static STATUS: Mutex<CriticalSectionRawMutex, Cell<Status>> = Mutex::new(Cell::new(Status {
    position: None,
    speed_mps: 0.0,
    heading_deg: 0.0,
    flags: 0,
    battery_pct: 0,
}));

/// This rider's state, for the next beacon.
pub fn set_status(status: Status) {
    STATUS.lock(|s| s.set(status));
}

/// The other riders, placed for the ride screen's map; `None` outside a
/// group ride.
pub fn view(me: LatLon, metres_per_pixel: f32, bearing_deg: f32) -> Option<GroupView> {
    let now = gnss::now_ms()?;
    NODE.lock(|n| {
        n.borrow()
            .as_ref()
            .map(|n| n.view(me, now, metres_per_pixel, bearing_deg))
    })
}

/// Number of riders heard, for the log.
pub fn peers() -> usize {
    NODE.lock(|n| n.borrow().as_ref().map_or(0, |n| n.peers().count()))
}

/// Times the radio found the bus taken by the SD card, for the log.
static BUS_WAITS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Runs `op` until the bus is free (it is busy only while the main task's
/// transaction is preempted, so yielding lets it finish).
async fn on_bus<T>(
    radio: &mut GroupRadio,
    mut op: impl FnMut(&mut GroupRadio) -> Result<T, Error>,
) -> Result<T, Error> {
    loop {
        match op(radio) {
            Err(sx1262::Error::Spi(spi::Error::Busy)) => {
                BUS_WAITS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                Timer::after_micros(500).await
            }
            other => return other,
        }
    }
}

/// A stable rider id from the chip's MAC address.
pub fn rider_id() -> u16 {
    let mac = esp_hal::efuse::base_mac_address();
    let b = mac.as_bytes();
    u16::from_be_bytes([b[4] ^ b[2] ^ b[0], b[5] ^ b[3] ^ b[1]])
}

#[embassy_executor::task]
pub async fn run(mut radio: GroupRadio, mut dio1: Input<'static>, key: GroupKey, name: [u8; 3]) {
    let config = lora::group_config();
    let set_up = on_bus(&mut radio, |r| r.reset())
        .await
        .and(on_bus(&mut radio, |r| r.configure(&config)).await);
    if let Err(e) = set_up {
        warn!("group ride: radio not ready ({e:?}); off");
        return;
    }
    info!(
        "group ride: group {:#06x}, rider {:#06x}; {} ms per beacon on air; waiting for GNSS time",
        key.tag,
        rider_id(),
        config.time_on_air_us(beacon::LEN) / 1000
    );
    let now = loop {
        if let Some(now) = gnss::now_ms() {
            break now;
        }
        Timer::after(Duration::from_secs(1)).await;
    };
    let name = core::str::from_utf8(&name).unwrap_or("");
    NODE.lock(|n| n.replace(Some(Node::new(key, rider_id(), name, now))));
    let with_node = |f: &mut dyn FnMut(&mut Node)| {
        NODE.lock(|n| {
            if let Some(n) = n.borrow_mut().as_mut() {
                f(n)
            }
        })
    };

    let mut packet = [0u8; 64];
    let mut sent = 0u32;
    let mut listening = false;
    loop {
        if !listening {
            if let Err(e) = on_bus(&mut radio, |r| r.receive_continuous()).await {
                warn!("group ride: {e:?}");
                Timer::after(Duration::from_secs(1)).await;
                continue;
            }
            listening = true;
        }
        let Some(now) = gnss::now_ms() else {
            Timer::after(Duration::from_secs(1)).await;
            continue;
        };
        let mut next = None;
        with_node(&mut |n| {
            n.tick(now);
            next = n.next_transmission(now);
        });
        // Wake for the next beacon, or at least once a second.
        let wake = next
            .and_then(gnss::instant_at)
            .unwrap_or(Instant::MAX)
            .min(Instant::now() + Duration::from_secs(1));

        match select(dio1.wait_for_high(), Timer::at(wake)).await {
            Either::First(()) => {
                let flags = match on_bus(&mut radio, |r| r.irq_status()).await {
                    Ok(f) => f,
                    Err(e) => {
                        warn!("group ride: {e:?}");
                        continue;
                    }
                };
                let _ = on_bus(&mut radio, |r| r.clear_irq(irq::ALL)).await;
                if flags & irq::RX_DONE == 0 || flags & (irq::CRC_ERR | irq::HEADER_ERR) != 0 {
                    if flags & (irq::CRC_ERR | irq::HEADER_ERR) != 0 {
                        info!("group ride: damaged packet ({flags:#06x})");
                    }
                    continue;
                }
                let Ok((len, signal)) = on_bus(&mut radio, |r| r.read_packet(&mut packet)).await
                else {
                    continue;
                };
                let at = gnss::now_ms().unwrap_or(now);
                let mut heard = None;
                with_node(&mut |n| heard = n.receive(at, &packet[..len], signal.rssi_dbm));
                match heard {
                    Some(b) => info!(
                        "group ride: {} (slot {}) at {} dBm, SNR {} dB; {} riders",
                        core::str::from_utf8(&b.name).unwrap_or("?"),
                        b.slot,
                        signal.rssi_dbm,
                        signal.snr_quarter_db / 4,
                        peers()
                    ),
                    None => info!(
                        "group ride: {len}-byte packet not ours, {} dBm",
                        signal.rssi_dbm
                    ),
                }
            }
            Either::Second(()) => {
                let Some(at) = next else { continue };
                let Some(now) = gnss::now_ms() else { continue };
                if now + 2 < at {
                    continue;
                }
                let status = STATUS.lock(Cell::get);
                let mut beacon = None;
                with_node(&mut |n| beacon = n.beacon(now, &status));
                let Some(beacon) = beacon else { continue };
                listening = false;
                let start = Instant::now();
                if let Err(e) = on_bus(&mut radio, |r| r.standby().and(r.transmit(&beacon))).await {
                    warn!("group ride: send failed: {e:?}");
                    continue;
                }
                let done = with_timeout(Duration::from_millis(600), dio1.wait_for_high()).await;
                let flags = on_bus(&mut radio, |r| r.irq_status()).await;
                if done.is_err() {
                    warn!(
                        "group ride: no DIO1 after sending; IRQ status {flags:?}, chip {:?}, packet type {:?}, errors {:?}",
                        on_bus(&mut radio, |r| r.status()).await,
                        on_bus(&mut radio, |r| r.packet_type()).await,
                        on_bus(&mut radio, |r| r.device_errors()).await,
                    );
                }
                let flags = flags.unwrap_or(0);
                let _ = on_bus(&mut radio, |r| r.clear_irq(irq::ALL)).await;
                sent += 1;
                // Log the first few, then now and then.
                if sent <= 5 || sent.is_multiple_of(30) {
                    let in_frame = now % FRAME_MS;
                    info!(
                        "group ride: beacon {sent} in slot {} at +{} ms, {} after {} ms; bus waits {}",
                        in_frame / SLOT_MS,
                        in_frame % SLOT_MS,
                        if done.is_ok() && flags & irq::TX_DONE != 0 {
                            "sent"
                        } else {
                            "NOT sent"
                        },
                        start.elapsed().as_millis(),
                        BUS_WAITS.load(core::sync::atomic::Ordering::Relaxed)
                    );
                }
            }
        }
    }
}
