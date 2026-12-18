//! Bluetooth LE sensors: finds power meters, speed/cadence sensors and heart
//! rate straps, connects to one of each and feeds their measurements into
//! [`SENSORS`].
//!
//! Which sensor: the first one heard of each kind with a strong enough
//! signal, so a sensor on the bike or on the rider wins over one passing by.
//! Once connected, that sensor is the only one used for its kind; the
//! firmware keeps the choice on the card ([`paired_if_changed`],
//! [`set_paired`]), so it holds across restarts.
//! A device offering several kinds (a trainer: power and cadence) serves
//! them all over one connection.

use core::cell::{Cell, RefCell};
use core::sync::atomic::{AtomicBool, Ordering};

use embassy_futures::join::{join, join4};
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, NoopRawMutex};
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_radio::ble::controller::BleConnector;
use ferrovelo_core::sensors::{
    DeviceAddress, Kind, Paired, Readings, Sensors, parse_advert, parse_measurement,
};
use log::{info, warn};
use static_cell::StaticCell;
use trouble_host::prelude::*;

/// The latest sensor values, and which kinds are connected.
pub static SENSORS: Mutex<CriticalSectionRawMutex, RefCell<(Sensors, [bool; 3])>> =
    Mutex::new(RefCell::new((Sensors::new(), [false; 3])));

/// Sensor values for the ride screen: `None` when no sensor is connected.
pub fn readings() -> Option<Readings> {
    SENSORS.lock(|s| {
        let s = s.borrow();
        s.1.iter().any(|c| *c).then(|| s.0.readings(now_ms()))
    })
}

fn now_ms() -> u32 {
    Instant::now().as_millis() as u32
}

/// Weaker adverts are ignored when choosing a new sensor (dBm).
const MIN_RSSI: i8 = -75;
const CONNECTIONS: usize = 3;
/// A connected sensor that sends nothing for this long is dropped.
const SILENT: Duration = Duration::from_secs(30);
/// L2CAP channels: one ATT channel per connection, plus signalling.
const CHANNELS: usize = CONNECTIONS + 1;

type Controller = ExternalController<BleConnector<'static>, 20>;
type Ble = Stack<'static, Controller, DefaultPacketPool>;

/// A device heard advertising sensor services we still need.
#[derive(Clone, Copy)]
struct Candidate {
    address: Address,
    /// The kinds it offers that are still missing; indexed by [`Kind::index`].
    kinds: [bool; 3],
}

/// Adverts of sensors we could use, from the scan.
static CANDIDATES: Channel<CriticalSectionRawMutex, Candidate, 4> = Channel::new();

/// Which kinds are still missing, and the devices that served each before.
struct Wanted {
    open: [Cell<bool>; 3],
    known: [Cell<Option<Address>>; 3],
}

static WANTED: Mutex<CriticalSectionRawMutex, Wanted> = Mutex::new(Wanted {
    open: [const { Cell::new(true) }; 3],
    known: [const { Cell::new(None) }; 3],
});

/// Set when a kind gets served by a device other than the remembered one.
static PAIRING_CHANGED: AtomicBool = AtomicBool::new(false);

/// Remembers sensors from an earlier run: only these are connected to for
/// their kinds. Call before [`run`].
pub fn set_paired(paired: &Paired) {
    WANTED.lock(|w| {
        for kind in Kind::ALL {
            let address = paired.0[kind.index()].map(|a| Address {
                kind: if a.random {
                    AddrKind::RANDOM
                } else {
                    AddrKind::PUBLIC
                },
                addr: BdAddr::new(a.bytes),
            });
            w.known[kind.index()].set(address);
        }
    });
}

/// The sensors to remember, if they changed since the last call.
pub fn paired_if_changed() -> Option<Paired> {
    PAIRING_CHANGED.swap(false, Ordering::Relaxed).then(|| {
        WANTED.lock(|w| {
            Paired(core::array::from_fn(|i| {
                w.known[i].get().map(|a| {
                    let mut bytes = [0; 6];
                    bytes.copy_from_slice(a.addr.raw());
                    DeviceAddress {
                        bytes,
                        random: a.kind == AddrKind::RANDOM,
                    }
                })
            }))
        })
    })
}

impl Wanted {
    /// Whether the device at `address` should serve `kind`: the kind is
    /// missing, and the device is the one that served it before or, for a
    /// kind never connected, is close.
    fn wants(&self, kind: Kind, address: Address, rssi: i8) -> bool {
        self.open[kind.index()].get()
            && match self.known[kind.index()].get() {
                Some(known) => known == address,
                None => rssi >= MIN_RSSI,
            }
    }

    fn any_open(&self) -> bool {
        self.open.iter().any(|o| o.get())
    }
}

struct Scan;

impl EventHandler for Scan {
    fn on_adv_reports(&self, reports: bt_hci::param::LeAdvReportsIter) {
        for report in reports.flatten() {
            let advert = parse_advert(report.data);
            let address = Address {
                kind: report.addr_kind,
                addr: report.addr,
            };
            let kinds = Kind::ALL.map(|kind| {
                advert.offers(kind) && WANTED.lock(|w| w.wants(kind, address, report.rssi))
            });
            if kinds.iter().any(|k| *k) {
                info!(
                    "BLE: sensor {:?} ({}) at {} dBm offers {kinds:?}",
                    address.addr,
                    advert.name.unwrap_or("?"),
                    report.rssi
                );
                let _ = CANDIDATES.try_send(Candidate { address, kinds });
            }
        }
    }
}

/// Attributes the board itself serves: only the GAP service with its name.
/// Peers (phones, laptops) read it after connecting, and drop a link whose
/// requests go unanswered.
type Server = AttributeServer<'static, NoopRawMutex, DefaultPacketPool, 8, CONNECTIONS>;

fn server() -> &'static Server {
    /// Appearance: cycling computer.
    static APPEARANCE: BluetoothUuid16 = BluetoothUuid16::new(0x0481);
    static SERVER: StaticCell<Server> = StaticCell::new();
    let mut table = AttributeTable::new();
    GapConfig::Central(CentralConfig {
        name: "Ferrovelo",
        appearance: &APPEARANCE,
    })
    .build(&mut table)
    .expect("GAP attributes fit");
    SERVER.init(AttributeServer::new(table))
}

type Slot = Channel<NoopRawMutex, (Connection<'static, DefaultPacketPool>, [bool; 3]), 1>;

/// Starts the Bluetooth controller. Call from thread mode: it waits on the
/// radio's own threads, which an interrupt-mode executor would hold off.
pub fn start(bt: esp_hal::peripherals::BT<'static>) -> Option<BleConnector<'static>> {
    BleConnector::new(bt, Default::default())
        .inspect_err(|e| warn!("BLE: no controller: {e:?}"))
        .ok()
}

/// Keeps sensors connected; never returns.
#[embassy_executor::task]
pub async fn run(connector: BleConnector<'static>) {
    static RESOURCES: StaticCell<
        HostResources<Controller, DefaultPacketPool, CONNECTIONS, CHANNELS, 1, 0>,
    > = StaticCell::new();
    static STACK: StaticCell<Ble> = StaticCell::new();
    let resources = RESOURCES.init(HostResources::new());
    let stack: &'static Ble =
        STACK.init(trouble_host::new(ExternalController::new(connector), resources).build());
    let mut runner = stack.runner();

    let server = server();
    let slots: [Slot; CONNECTIONS] = [const { Channel::new() }; CONNECTIONS];
    let free = Cell::new([true; CONNECTIONS]);
    let freed = Signal::<NoopRawMutex, ()>::new();
    let [a, b, c] = [0, 1, 2].map(|i| serve(stack, server, i, &slots[i], &free, &freed));
    join(
        async {
            if let Err(e) = runner.run_with_handler(&Scan).await {
                warn!("BLE host stopped: {e:?}");
            }
        },
        join4(find(stack, &slots, &free, &freed), a, b, c),
    )
    .await;
}

/// Scans while some kind of sensor is missing and connects to candidates.
async fn find(
    stack: &'static Ble,
    slots: &[Slot; CONNECTIONS],
    free: &Cell<[bool; CONNECTIONS]>,
    freed: &Signal<NoopRawMutex, ()>,
) {
    loop {
        let slot = free.get().iter().position(|f| *f);
        let (Some(slot), true) = (slot, WANTED.lock(|w| w.any_open())) else {
            freed.wait().await;
            continue;
        };
        while CANDIDATES.try_receive().is_ok() {}
        let candidate = {
            let mut scanner = Scanner::new(stack.central());
            let config = ScanConfig {
                active: true,
                interval: Duration::from_millis(100),
                window: Duration::from_millis(50),
                ..Default::default()
            };
            let _session = match scanner.scan(&config).await {
                Ok(s) => s,
                Err(e) => {
                    warn!("BLE scan: {e:?}");
                    Timer::after(Duration::from_secs(5)).await;
                    continue;
                }
            };
            // The scan stops when the session is dropped, at the end of this block.
            match select(CANDIDATES.receive(), freed.wait()).await {
                Either::First(c) => c,
                Either::Second(()) => continue,
            }
        };
        let config = ConnectConfig {
            scan_config: ScanConfig {
                filter_accept_list: &[candidate.address],
                ..Default::default()
            },
            connect_params: Default::default(),
        };
        let mut central = stack.central();
        match with_timeout(Duration::from_secs(10), central.connect(&config)).await {
            Ok(Ok(conn)) => {
                info!("BLE: connected to {:?}", candidate.address.addr);
                // Claim the kinds now, so the scan does not offer them again.
                WANTED.lock(|w| {
                    for kind in Kind::ALL.into_iter().filter(|k| candidate.kinds[k.index()]) {
                        w.open[kind.index()].set(false);
                    }
                });
                let mut f = free.get();
                f[slot] = false;
                free.set(f);
                slots[slot].send((conn, candidate.kinds)).await;
            }
            Ok(Err(e)) => warn!("BLE connect: {e:?}"),
            Err(_) => warn!("BLE connect: timed out"),
        }
    }
}

/// Serves the connections handed to one slot, one at a time.
async fn serve(
    stack: &'static Ble,
    server: &'static Server,
    index: usize,
    slot: &Slot,
    free: &Cell<[bool; CONNECTIONS]>,
    freed: &Signal<NoopRawMutex, ()>,
) {
    loop {
        let (conn, kinds) = slot.receive().await;
        let address = conn.peer_address().addr;
        let mut served = [false; 3];
        match conn.with_attribute_server(server) {
            Ok(conn) => {
                if let Err(e) = subscribe(stack, &conn, kinds, &mut served).await {
                    warn!("BLE: {address:?}: {e:?}");
                }
                conn.raw().disconnect();
            }
            Err(e) => warn!("BLE: {address:?}: {e:?}"),
        }
        WANTED.lock(|w| {
            for kind in Kind::ALL.into_iter().filter(|k| kinds[k.index()]) {
                w.open[kind.index()].set(true);
            }
        });
        SENSORS.lock(|s| {
            let connected = &mut s.borrow_mut().1;
            for (c, s) in connected.iter_mut().zip(served) {
                *c &= !s;
            }
        });
        let mut f = free.get();
        f[index] = true;
        free.set(f);
        freed.signal(());
    }
}

/// Subscribes to the measurements of each of `kinds` the device has, and
/// takes them in until it disconnects. `served` marks the kinds subscribed.
async fn subscribe(
    stack: &'static Ble,
    conn: &GattConnection<'static, 'static, DefaultPacketPool>,
    kinds: [bool; 3],
    served: &mut [bool; 3],
) -> Result<(), BleHostError<esp_radio::ble::controller::BleConnectorError>> {
    let client = GattClient::<Controller, DefaultPacketPool, 4>::new(stack, conn.raw()).await?;
    let address = conn.raw().peer_address();
    let notifications = async {
        // Measurement value handles, by kind.
        let mut handles = [None; 3];
        for kind in Kind::ALL.into_iter().filter(|k| kinds[k.index()]) {
            let services = client
                .services_by_uuid(&Uuid::new_short(kind.service()))
                .await?;
            let Some(service) = services.first() else {
                continue;
            };
            let measurement: Characteristic<[u8]> = match client
                .characteristic_by_uuid(service, &Uuid::new_short(kind.measurement()))
                .await
            {
                Ok(c) => c,
                Err(e) => {
                    warn!("BLE: {kind:?} measurement: {e:?}");
                    continue;
                }
            };
            // Writes the descriptor that enables notifications; the
            // listener it returns is not needed: one listens to all below.
            drop(client.subscribe(&measurement, false).await?);
            handles[kind.index()] = Some(measurement.handle);
            served[kind.index()] = true;
            WANTED.lock(|w| {
                if w.known[kind.index()].replace(Some(address)) != Some(address) {
                    PAIRING_CHANGED.store(true, Ordering::Relaxed);
                }
            });
            SENSORS.lock(|s| s.borrow_mut().1[kind.index()] = true);
            info!("BLE: {kind:?} measurements subscribed");
        }
        // Kinds advertised but not found are wanted again from elsewhere.
        WANTED.lock(|w| {
            for kind in Kind::ALL
                .into_iter()
                .filter(|k| kinds[k.index()] && !served[k.index()])
            {
                w.open[kind.index()].set(true);
            }
        });
        if !served.iter().any(|s| *s) {
            return Err(Error::NotFound.into());
        }
        let mut listener = client.listen_all()?;
        loop {
            // A silent sensor is no use: drop it, and find it (or another) again.
            let Ok(n) = with_timeout(SILENT, listener.next()).await else {
                warn!("BLE: {:?} silent, disconnecting", address.addr);
                return Ok(());
            };
            let Some(kind) = Kind::ALL
                .into_iter()
                .find(|k| handles[k.index()] == Some(n.handle()))
            else {
                continue;
            };
            match parse_measurement(kind, n.as_ref()) {
                Some(m) => SENSORS.lock(|s| s.borrow_mut().0.update(&m, now_ms())),
                None => warn!("BLE {kind:?}: short measurement {:?}", n.as_ref()),
            }
        }
    };
    // The link itself, and the peer's requests to our attributes. Both
    // need answers, or the peer drops the link.
    let events = async {
        loop {
            match conn.next().await {
                GattConnectionEvent::Disconnected { reason } => {
                    info!("BLE: {:?} disconnected: {reason:?}", address.addr);
                    return Ok(());
                }
                GattConnectionEvent::RequestConnectionParams(request) => {
                    if let Err(e) = request.accept(None, stack).await {
                        warn!("BLE: connection parameters: {e:?}");
                    }
                }
                GattConnectionEvent::Gatt { event } => match event.accept() {
                    Ok(reply) => reply.send().await,
                    Err(e) => warn!("BLE: attribute request: {e:?}"),
                },
                _ => {}
            }
        }
    };
    // Events first: on a disconnect they tell why.
    match select3(events, client.task(), notifications).await {
        Either3::First(r) | Either3::Second(r) | Either3::Third(r) => r,
    }
}
