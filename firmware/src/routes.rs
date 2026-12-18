//! Routes on the card: the list to choose from, loading one, and the
//! choice, which is kept in RTC memory so it survives deep sleep (but not
//! a power-off or reset).

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use embedded_sdmmc::BlockDevice;
use ferrovelo_core::fmt_buf;
use ferrovelo_core::ui::StrBuf;
use ferrovelo_nav::{Route, Tracker, gpx};
use log::{info, warn};

use crate::storage::{MapStore, RouteFile};

/// More routes than this are left off the list (the oldest).
pub const MAX_LISTED: usize = 60;

/// A route on the list, read once when the list is first opened.
pub struct Listed {
    pub file: RouteFile,
    /// The GPX `<name>`, else the file name.
    pub name: String,
    /// "84 km, 1240 m up, 14 Dec".
    pub detail: String,
}

/// Reads every route on the card for the list, newest first. Each file is
/// parsed in full for its length and climbing, so this takes a while
/// (≈ 1 ms per kB) and is done only when the list is first opened.
pub fn list<D>(store: &MapStore<D>) -> Vec<Listed>
where
    D: BlockDevice,
    D::Error: core::error::Error,
{
    let start = esp_hal::time::Instant::now();
    let mut files = store
        .routes()
        .inspect_err(|e| warn!("listing routes: {e:?}"))
        .unwrap_or_default();
    files.truncate(MAX_LISTED);
    let mut listed = Vec::with_capacity(files.len());
    for file in files {
        let mut detail = String::new();
        let mut name = None;
        if let Some((route, gpx_name)) = read(store, &file) {
            name = gpx_name;
            let _ = write!(
                detail,
                "{} km, {} m up",
                (route.length_m() / 1000.0 + 0.5) as u32,
                route.ascent_m as u32
            );
        } else {
            detail.push_str("Can't read this file");
        }
        let t = file.mtime;
        let month = MONTHS.get(t.zero_indexed_month as usize).unwrap_or(&"");
        let _ = write!(detail, ", {} {month}", t.zero_indexed_day + 1);
        let name = name.unwrap_or_else(|| {
            let mut s = String::new();
            let _ = write!(s, "{}", file.name);
            s
        });
        listed.push(Listed { file, name, detail });
    }
    info!(
        "{} routes listed in {} ms",
        listed.len(),
        start.elapsed().as_millis()
    );
    listed
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Reads and prepares a route: its points and cues, and its `<name>`.
pub fn read<D>(store: &MapStore<D>, file: &RouteFile) -> Option<(Route, Option<String>)>
where
    D: BlockDevice,
    D::Error: core::error::Error,
{
    let bytes = store
        .read_route(file)
        .inspect_err(|e| warn!("reading route {}: {e:?}", file.name))
        .ok()??;
    let gpx = gpx::parse(&bytes)
        .inspect_err(|e| warn!("bad GPX {}: {e:?}", file.name))
        .ok()?;
    drop(bytes);
    let route = Route::new(&gpx.points)?;
    Some((route, gpx.name))
}

/// The route to use after waking: the one chosen before, if it is still
/// on the card, else the newest.
pub fn chosen_or_newest<D>(store: &MapStore<D>) -> Option<(RouteFile, Tracker, String)>
where
    D: BlockDevice,
    D::Error: core::error::Error,
{
    let files = store
        .routes()
        .inspect_err(|e| warn!("listing routes: {e:?}"))
        .ok()?;
    let file = match remembered() {
        Some(Choice::NoRoute) => {
            info!("route: none, as chosen");
            return None;
        }
        Some(Choice::File((name, len))) => files
            .iter()
            .find(|f| same_name(f, &name[..len]))
            .or(files.first()),
        None => files.first(),
    }?;
    let start = esp_hal::time::Instant::now();
    let (route, name) = read(store, file)?;
    info!(
        "route {} ({}): {} m, {} m ascent, {} cues, prepared in {} ms",
        file.name,
        name.as_deref().unwrap_or("?"),
        route.length_m() as u32,
        route.ascent_m as u32,
        route.cues.len(),
        start.elapsed().as_millis()
    );
    let name = name.unwrap_or_else(|| short_name(file).as_str().into());
    Some((*file, Tracker::new(route), name))
}

/// The 8.3 name as text, "ROUTE1.GPX".
pub fn short_name(file: &RouteFile) -> StrBuf<12> {
    fmt_buf!(12, "{}", file.name)
}

fn same_name(file: &RouteFile, name: &[u8]) -> bool {
    short_name(file).as_str().as_bytes() == name
}

/// What the rider chose on the route list.
pub enum Choice {
    NoRoute,
    /// The 8.3 file name.
    File(([u8; 12], usize)),
}

/// Magic, kind (1 a file, 2 no route), length, 12 name bytes, checksum.
#[esp_hal::ram(unstable(rtc_fast, persistent))]
// Only the main task touches it.
static mut CHOICE: [u8; 16] = [0; 16];
const MAGIC: u8 = 0xA7;

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0x5Au8, |a, &b| a.rotate_left(1) ^ b)
}

/// Keeps the choice through deep sleep.
pub fn remember(choice: Option<&RouteFile>) {
    let mut bytes = [0u8; 16];
    bytes[0] = MAGIC;
    match choice {
        None => bytes[1] = 2,
        Some(file) => {
            let name = short_name(file);
            let name = name.as_str().as_bytes();
            bytes[1] = 1;
            bytes[2] = name.len() as u8;
            bytes[3..3 + name.len()].copy_from_slice(name);
        }
    }
    bytes[15] = checksum(&bytes[..15]);
    // SAFETY: only the main task reads or writes CHOICE.
    unsafe { (&raw mut CHOICE).write_volatile(bytes) }
}

/// The choice kept through deep sleep; `None` after a power-on, when RTC
/// memory holds noise.
pub fn remembered() -> Option<Choice> {
    // SAFETY: only the main task reads or writes CHOICE.
    let bytes = unsafe { (&raw const CHOICE).read_volatile() };
    if bytes[0] != MAGIC || checksum(&bytes[..15]) != bytes[15] {
        return None;
    }
    match bytes[1] {
        2 => Some(Choice::NoRoute),
        1 => {
            let len = (bytes[2] as usize).min(12);
            let mut name = [0u8; 12];
            name[..len].copy_from_slice(&bytes[3..3 + len]);
            Some(Choice::File((name, len)))
        }
        _ => None,
    }
}
