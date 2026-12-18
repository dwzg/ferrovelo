//! The SD card: map files `MAPS/6/<x>/<y>.FVM`, read on demand, and
//! routes in `ROUTES/*.GPX`.
//!
//! Region indexes are loaded into PSRAM the first time a region is touched.
//! Tile blobs go through a small byte-bounded LRU cache, because a map
//! redraw needs the same handful of tiles again and again.

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

use core::ops::ControlFlow;

use embedded_sdmmc::{
    BlockDevice, Mode, RawDirectory, RawFile, ShortFileName, TimeSource, Timestamp, VolumeIdx,
    VolumeManager,
};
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

/// A fixed timestamp: the store only reads.
pub struct NoClock;

impl TimeSource for NoClock {
    fn get_timestamp(&self) -> Timestamp {
        Timestamp {
            year_since_1970: 56,
            zero_indexed_month: 0,
            zero_indexed_day: 0,
            hours: 0,
            minutes: 0,
            seconds: 0,
        }
    }
}

struct Region {
    file: RawFile,
    header: Header,
    index: Vec<u8>,
    last_used: u32,
}

pub struct MapStore<D: BlockDevice> {
    volumes: VolumeManager<D, NoClock, 4, 4, 1>,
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
        let volumes = VolumeManager::new_with_limits(device, NoClock, 0);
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
    pub fn newest_route(&self) -> Result<Option<Vec<u8>>, Error<D::Error>> {
        let Ok(dir) = self.volumes.open_dir(self.root, ROUTE_DIR) else {
            return Ok(None);
        };
        let result = self.newest_route_in(dir);
        self.volumes.close_dir(dir)?;
        result
    }

    fn newest_route_in(&self, dir: RawDirectory) -> Result<Option<Vec<u8>>, Error<D::Error>> {
        let mut newest: Option<(ShortFileName, Timestamp, u32)> = None;
        self.volumes.iterate_dir(dir, |entry| {
            let is_gpx = entry.name.extension().eq_ignore_ascii_case(b"GPX");
            if is_gpx
                && !entry.attributes.is_directory()
                && newest.as_ref().is_none_or(|n| entry.mtime > n.1)
            {
                newest = Some((entry.name, entry.mtime, entry.size));
            }
            ControlFlow::Continue(())
        })?;
        let Some((name, _, size)) = newest else {
            return Ok(None);
        };
        if size > MAX_ROUTE_BYTES {
            warn!("route {name} is {size} bytes, more than the {MAX_ROUTE_BYTES} supported");
            return Ok(None);
        }
        let file = self.volumes.open_file_in_dir(dir, name, Mode::ReadOnly)?;
        let mut bytes = vec![0u8; size as usize];
        let read = self.read_at(file, 0, &mut bytes);
        self.volumes.close_file(file)?;
        read?;
        info!("route {name}: {size} bytes");
        Ok(Some(bytes))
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
