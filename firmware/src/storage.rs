//! The SD card: map files `MAPS/6/<x>/<y>.FVM`, read on demand, and
//! routes in `ROUTES/*.GPX`.
//!
//! Region indexes are loaded into PSRAM the first time a region is touched.
//! Tile blobs go through a small byte-bounded LRU cache, because a map
//! redraw needs the same handful of tiles again and again.

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

use core::fmt::Write;
use core::ops::ControlFlow;
use core::sync::atomic::{AtomicU32, Ordering};

use embedded_sdmmc::{
    BlockDevice, Mode, RawDirectory, RawFile, ShortFileName, TimeSource, Timestamp, VolumeIdx,
    VolumeManager,
};
use ferrovelo_core::gnss::UtcTime;
use ferrovelo_core::record;
use ferrovelo_core::ui::StrBuf;
use ferrovelo_map::header::HEADER_LEN;
use ferrovelo_map::region::{INDEX_ENTRY_LEN, RegionIndex};
use ferrovelo_map::{Header, TileId};
use ferrovelo_render::TileSource;
use log::{info, warn};

pub const MAP_DIR: &str = "MAPS";
pub const ROUTE_DIR: &str = "ROUTES";
/// Larger GPX files are refused (≈ 50 000 points; PSRAM has room, the parse time is the limit).
const MAX_ROUTE_BYTES: u32 = 4 * 1024 * 1024;
const REGION_ZOOM: u8 = 6;
/// Region files kept open at once (embedded-sdmmc's file limit is 4).
const OPEN_REGIONS: usize = 3;
/// Tile cache budget in bytes (PSRAM).
const CACHE_BYTES: usize = 2 * 1024 * 1024;

/// Directory for ride logs.
pub const RIDE_DIR: &str = "RIDES";

/// A GPX file in `ROUTES`.
#[derive(Clone, Copy, Debug)]
pub struct RouteFile {
    /// The short (8.3) name: the card's long names are not read.
    pub name: ShortFileName,
    pub mtime: Timestamp,
    pub size: u32,
}

/// UTC from the GNSS for file timestamps, packed like a FAT date and time
/// (date in the high half). Zero until the first fix with a time.
static CLOCK: AtomicU32 = AtomicU32::new(0);

/// Sets the time used for file timestamps.
pub fn set_clock(t: &UtcTime) {
    if t.year < 1980 {
        return;
    }
    let date = ((t.year - 1980) << 9) | ((t.month as u16) << 5) | t.day as u16;
    let time = ((t.hour as u16) << 11) | ((t.minute as u16) << 5) | (t.second as u16 / 2);
    CLOCK.store(((date as u32) << 16) | time as u32, Ordering::Relaxed);
}

/// File timestamps from [`set_clock`], or 2026-01-01 before the first fix.
pub struct GnssClock;

impl TimeSource for GnssClock {
    fn get_timestamp(&self) -> Timestamp {
        match CLOCK.load(Ordering::Relaxed) {
            0 => Timestamp {
                year_since_1970: 56,
                zero_indexed_month: 0,
                zero_indexed_day: 0,
                hours: 0,
                minutes: 0,
                seconds: 0,
            },
            packed => Timestamp::from_fat((packed >> 16) as u16, packed as u16),
        }
    }
}

/// A ride log being written.
pub struct RideLog {
    file: RawFile,
    /// Length of the footer at the end of the file, which the next append
    /// writes over.
    footer_len: u32,
    pub name: ShortFileName,
}

struct Region {
    file: RawFile,
    header: Header,
    index: Vec<u8>,
    last_used: u32,
}

pub struct MapStore<D: BlockDevice> {
    // Files: map regions, plus a ride's GPX and FIT logs.
    volumes: VolumeManager<D, GnssClock, 4, 6, 1>,
    root: RawDirectory,
    /// `None` when the card has no map directory.
    maps: Option<RawDirectory>,
    /// `None` marks regions known to be absent, so they are not looked up again.
    regions: BTreeMap<TileId, Option<Region>>,
    cache: Vec<(TileId, Vec<u8>, u32)>,
    cache_bytes: usize,
    clock: u32,
}

#[derive(Debug)]
pub enum Error<E: core::error::Error> {
    Sd(embedded_sdmmc::Error<E>),
    BadMap(ferrovelo_map::Error),
}

impl<E: core::error::Error> From<embedded_sdmmc::Error<E>> for Error<E> {
    fn from(e: embedded_sdmmc::Error<E>) -> Self {
        Error::Sd(e)
    }
}

impl<D: BlockDevice> MapStore<D>
where
    D::Error: core::error::Error,
{
    /// Mounts the first FAT partition and opens the map directory if there is one.
    pub fn open(device: D) -> Result<Self, Error<D::Error>> {
        let volumes = VolumeManager::new_with_limits(device, GnssClock, 0);
        let volume = volumes.open_raw_volume(VolumeIdx(0))?;
        let root = volumes.open_root_dir(volume)?;
        let maps = volumes.open_dir(root, MAP_DIR).ok();
        if maps.is_none() {
            warn!("no {MAP_DIR} directory on the SD card");
        }
        Ok(Self {
            volumes,
            root,
            maps,
            regions: BTreeMap::new(),
            cache: Vec::new(),
            cache_bytes: 0,
            clock: 0,
        })
    }

    fn open_region(&self, region: TileId) -> Result<Option<Region>, Error<D::Error>> {
        let Some(maps) = self.maps else {
            return Ok(None);
        };
        let mut name = [0u8; 12];
        let level = self
            .volumes
            .open_dir(maps, fmt(&mut name, region.z as u32, ""));
        let Ok(level) = level else { return Ok(None) };
        let column = self.volumes.open_dir(level, fmt(&mut name, region.x, ""));
        self.volumes.close_dir(level)?;
        let Ok(column) = column else { return Ok(None) };
        let file =
            self.volumes
                .open_file_in_dir(column, fmt(&mut name, region.y, ".FVM"), Mode::ReadOnly);
        self.volumes.close_dir(column)?;
        let Ok(file) = file else { return Ok(None) };

        let mut head = [0u8; HEADER_LEN];
        self.read_at(file, 0, &mut head)?;
        let header = Header::decode(&head).map_err(Error::BadMap)?;
        let mut index = vec![0u8; header.tile_count as usize * INDEX_ENTRY_LEN];
        self.read_at(file, header.index_offset as u32, &mut index)?;
        info!(
            "map region 6/{}/{}: {} tiles",
            region.x, region.y, header.tile_count
        );
        Ok(Some(Region {
            file,
            header,
            index,
            last_used: self.clock,
        }))
    }

    /// Reads the most recently modified `ROUTES/*.GPX`, if any.
    /// Creates the log for a ride starting at `start`, named after the date
    /// (`RIDES/YYMMDDnn.GPX`, the first free `nn`), and writes `header`.
    pub fn create_ride(&self, start: &UtcTime, header: &[u8]) -> Result<RideLog, Error<D::Error>> {
        let dir = match self.volumes.open_dir(self.root, RIDE_DIR) {
            Ok(dir) => dir,
            Err(embedded_sdmmc::Error::NotFound) => {
                self.volumes.make_dir_in_dir(self.root, RIDE_DIR)?;
                self.volumes.open_dir(self.root, RIDE_DIR)?
            }
            Err(e) => return Err(e.into()),
        };
        let created = (1..100).find_map(|n| {
            let mut name = StrBuf::<12>::default();
            let _ = write!(name, "{}.GPX", record::file_stem(start, n).as_str());
            match self
                .volumes
                .open_file_in_dir(dir, name.as_str(), Mode::ReadWriteCreate)
            {
                Err(embedded_sdmmc::Error::FileAlreadyExists) => None,
                other => Some(other.map(|file| (file, name))),
            }
        });
        self.volumes.close_dir(dir)?;
        let Some(created) = created else {
            return Err(Error::Sd(embedded_sdmmc::Error::NotEnoughSpace));
        };
        let (file, name) = created?;
        let name = ShortFileName::create_from_str(name.as_str())
            .map_err(|e| Error::Sd(embedded_sdmmc::Error::FilenameError(e)))?;
        let mut log = RideLog {
            file,
            footer_len: 0,
            name,
        };
        self.append_ride(&mut log, header, &[])?;
        Ok(log)
    }

    /// Creates the log with the same name as `ride` but another extension,
    /// for the same ride in another format; replaces a stale one.
    pub fn create_companion(
        &self,
        ride: &RideLog,
        extension: &str,
        header: &[u8],
    ) -> Result<RideLog, Error<D::Error>> {
        let mut name = StrBuf::<12>::default();
        let stem = core::str::from_utf8(ride.name.base_name()).unwrap_or("RIDE");
        let _ = write!(name, "{stem}.{extension}");
        let dir = self.volumes.open_dir(self.root, RIDE_DIR)?;
        let file =
            self.volumes
                .open_file_in_dir(dir, name.as_str(), Mode::ReadWriteCreateOrTruncate);
        self.volumes.close_dir(dir)?;
        let name = ShortFileName::create_from_str(name.as_str())
            .map_err(|e| Error::Sd(embedded_sdmmc::Error::FilenameError(e)))?;
        let mut log = RideLog {
            file: file?,
            footer_len: 0,
            name,
        };
        self.append_ride(&mut log, header, &[])?;
        Ok(log)
    }

    /// Appends `body` to a ride log, then `footer`, which the next append
    /// writes over: the file stays complete between appends. Flushes, so
    /// a power cut loses at most what has not been appended yet.
    pub fn append_ride(
        &self,
        log: &mut RideLog,
        body: &[u8],
        footer: &[u8],
    ) -> Result<(), Error<D::Error>> {
        self.append_ride_with_head(log, &[], body, footer)
    }

    /// Like [`append_ride`](Self::append_ride), and also rewrites the start
    /// of the file with `head` (a header that counts the data), in the same
    /// flush.
    pub fn append_ride_with_head(
        &self,
        log: &mut RideLog,
        head: &[u8],
        body: &[u8],
        footer: &[u8],
    ) -> Result<(), Error<D::Error>> {
        if log.footer_len > 0 && body.is_empty() {
            return Ok(());
        }
        if !head.is_empty() {
            self.volumes.file_seek_from_start(log.file, 0)?;
            self.volumes.write(log.file, head)?;
        }
        if log.footer_len > 0 || !head.is_empty() {
            self.volumes.file_seek_from_end(log.file, log.footer_len)?;
        }
        self.volumes.write(log.file, body)?;
        self.volumes.write(log.file, footer)?;
        self.volumes.flush_file(log.file)?;
        log.footer_len = footer.len() as u32;
        Ok(())
    }

    /// Reads a ride log back in full, as it is on the card.
    pub fn read_ride(&self, log: &RideLog) -> Result<Vec<u8>, Error<D::Error>> {
        let len = self.volumes.file_length(log.file)?;
        let mut bytes = vec![0u8; len as usize];
        self.read_at(log.file, 0, &mut bytes)?;
        Ok(bytes)
    }

    /// Reads a small file in the card's root directory; `None` if it is not there.
    pub fn read_root_file(&self, name: &str) -> Result<Option<Vec<u8>>, Error<D::Error>> {
        let file = match self
            .volumes
            .open_file_in_dir(self.root, name, Mode::ReadOnly)
        {
            Ok(f) => f,
            Err(embedded_sdmmc::Error::NotFound) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let len = self.volumes.file_length(file);
        let read = len.map_err(Error::from).and_then(|len| {
            let mut bytes = vec![0u8; len as usize];
            self.read_at(file, 0, &mut bytes).map(|()| bytes)
        });
        self.volumes.close_file(file)?;
        read.map(Some)
    }

    /// Replaces a small file in the card's root directory.
    pub fn write_root_file(&self, name: &str, bytes: &[u8]) -> Result<(), Error<D::Error>> {
        let file =
            self.volumes
                .open_file_in_dir(self.root, name, Mode::ReadWriteCreateOrTruncate)?;
        let written = self.volumes.write(file, bytes);
        self.volumes.close_file(file)?;
        Ok(written?)
    }

    /// The GPX files in `ROUTES`, newest first.
    pub fn routes(&self) -> Result<Vec<RouteFile>, Error<D::Error>> {
        let Ok(dir) = self.volumes.open_dir(self.root, ROUTE_DIR) else {
            return Ok(Vec::new());
        };
        let mut routes = Vec::new();
        let listed = self.volumes.iterate_dir(dir, |entry| {
            let is_gpx = entry.name.extension().eq_ignore_ascii_case(b"GPX");
            if is_gpx && !entry.attributes.is_directory() {
                routes.push(RouteFile {
                    name: entry.name,
                    mtime: entry.mtime,
                    size: entry.size,
                });
            }
            ControlFlow::Continue(())
        });
        self.volumes.close_dir(dir)?;
        listed?;
        routes.sort_by_key(|r| core::cmp::Reverse(r.mtime));
        Ok(routes)
    }

    /// The bytes of a route from [`routes`](Self::routes), or `None` if it
    /// is gone or too big.
    pub fn read_route(&self, route: &RouteFile) -> Result<Option<Vec<u8>>, Error<D::Error>> {
        if route.size > MAX_ROUTE_BYTES {
            warn!(
                "route {} is {} bytes, more than the {MAX_ROUTE_BYTES} supported",
                route.name, route.size
            );
            return Ok(None);
        }
        let Ok(dir) = self.volumes.open_dir(self.root, ROUTE_DIR) else {
            return Ok(None);
        };
        let result = (|| {
            let Ok(file) = self
                .volumes
                .open_file_in_dir(dir, route.name, Mode::ReadOnly)
            else {
                return Ok(None);
            };
            let mut bytes = vec![0u8; route.size as usize];
            let read = self.read_at(file, 0, &mut bytes);
            self.volumes.close_file(file)?;
            read?;
            Ok(Some(bytes))
        })();
        self.volumes.close_dir(dir)?;
        result
    }

    fn read_at(&self, file: RawFile, offset: u32, buf: &mut [u8]) -> Result<(), Error<D::Error>> {
        self.volumes.file_seek_from_start(file, offset)?;
        let mut done = 0;
        while done < buf.len() {
            let n = self.volumes.read(file, &mut buf[done..])?;
            if n == 0 {
                return Err(Error::BadMap(ferrovelo_map::Error::Truncated));
            }
            done += n;
        }
        Ok(())
    }

    /// Makes sure the region is loaded, closing the least recently used one
    /// if too many files are open.
    fn region(&mut self, region: TileId) -> Option<&mut Region> {
        if !self.regions.contains_key(&region) {
            let open = self.regions.values().filter(|r| r.is_some()).count();
            if open >= OPEN_REGIONS {
                let oldest = self
                    .regions
                    .iter()
                    .filter_map(|(k, r)| r.as_ref().map(|r| (*k, r.last_used)))
                    .min_by_key(|(_, t)| *t)
                    .map(|(k, _)| k);
                if let Some(k) = oldest
                    && let Some(Some(r)) = self.regions.remove(&k)
                {
                    let _ = self.volumes.close_file(r.file);
                }
            }
            let loaded = self.open_region(region).unwrap_or_else(|e| {
                warn!("map region 6/{}/{}: {e:?}", region.x, region.y);
                None
            });
            self.regions.insert(region, loaded);
        }
        let clock = self.clock;
        let r = self.regions.get_mut(&region)?.as_mut()?;
        r.last_used = clock;
        Some(r)
    }

    fn load_tile(&mut self, tile: TileId) -> Option<Vec<u8>> {
        let region = self.region(tile.ancestor(REGION_ZOOM))?;
        let (file, loc) = {
            let index = RegionIndex::new(&region.header, &region.index).ok()?;
            (region.file, index.find(tile)?)
        };
        let mut blob = vec![0u8; loc.len as usize];
        match self.read_at(file, loc.offset, &mut blob) {
            Ok(()) => Some(blob),
            Err(e) => {
                warn!("tile {tile:?}: {e:?}");
                None
            }
        }
    }

    fn evict(&mut self) {
        while self.cache_bytes > CACHE_BYTES && !self.cache.is_empty() {
            let oldest = self
                .cache
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.2)
                .map(|(i, _)| i)
                .unwrap_or(0);
            let (_, blob, _) = self.cache.swap_remove(oldest);
            self.cache_bytes -= blob.len();
        }
    }
}

impl<D: BlockDevice> TileSource for MapStore<D>
where
    D::Error: core::error::Error,
{
    fn with_tile(&mut self, tile: TileId, f: &mut dyn FnMut(&[u8])) {
        if tile.z < REGION_ZOOM {
            return;
        }
        self.clock = self.clock.wrapping_add(1);
        if let Some(entry) = self.cache.iter_mut().find(|e| e.0 == tile) {
            entry.2 = self.clock;
            f(&entry.1);
            return;
        }
        let Some(blob) = self.load_tile(tile) else {
            return;
        };
        f(&blob);
        self.cache_bytes += blob.len();
        self.cache.push((tile, blob, self.clock));
        self.evict();
    }
}

/// Formats `n` plus a suffix into `buf` as a short file name.
fn fmt<'a>(buf: &'a mut [u8; 12], n: u32, suffix: &str) -> &'a str {
    let mut digits = [0u8; 10];
    let mut len = 0;
    let mut v = n;
    loop {
        digits[len] = b'0' + (v % 10) as u8;
        len += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    for i in 0..len {
        buf[i] = digits[len - 1 - i];
    }
    buf[len..len + suffix.len()].copy_from_slice(suffix.as_bytes());
    core::str::from_utf8(&buf[..len + suffix.len()]).unwrap_or("")
}
