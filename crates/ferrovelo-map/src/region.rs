//! Region files: one zoom-6 tile's worth of map, all zoom levels.
//!
//! ```text
//! header (32 bytes) | tile blobs | index
//! index entry (12 bytes): z:u8 dx:u8 dy:u8 flags:u8 offset:u32 len:u32
//! ```
//!
//! `dx`/`dy` are the tile's position inside the region at zoom `z`, which
//! fits a byte for up to 8 zoom levels below the region. Offsets are 32-bit,
//! matching FAT32's 4 GiB file limit. Entries are sorted by (z, Morton(dx, dy)).

use crate::{Error, Header, TileId};

pub const INDEX_ENTRY_LEN: usize = 12;

/// Where a tile's blob lives in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileLocation {
    pub offset: u32,
    pub len: u32,
    pub flags: u8,
}

fn key(z: u8, dx: u8, dy: u8) -> (u8, u64) {
    (z, TileId::new(z, dx as u32, dy as u32).morton())
}

/// Tile position relative to the region, if the tile lies inside it.
pub fn relative(region: TileId, tile: TileId) -> Option<(u8, u8)> {
    if tile.z < region.z || tile.z - region.z > 8 || tile.ancestor(region.z) != region {
        return None;
    }
    let shift = tile.z - region.z;
    Some((
        (tile.x - (region.x << shift)) as u8,
        (tile.y - (region.y << shift)) as u8,
    ))
}

/// A region's tile index, borrowed from the bytes read from the file.
pub struct RegionIndex<'a> {
    region: TileId,
    entries: &'a [u8],
}

impl<'a> RegionIndex<'a> {
    /// `index` is `header.tile_count * INDEX_ENTRY_LEN` bytes from `header.index_offset`.
    pub fn new(header: &Header, index: &'a [u8]) -> Result<Self, Error> {
        let len = header.tile_count as usize * INDEX_ENTRY_LEN;
        let entries = index.get(..len).ok_or(Error::Truncated)?;
        Ok(Self {
            region: header.region,
            entries,
        })
    }

    pub fn len(&self) -> usize {
        self.entries.len() / INDEX_ENTRY_LEN
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn entry(&self, i: usize) -> (u8, u8, u8, TileLocation) {
        let e = &self.entries[i * INDEX_ENTRY_LEN..(i + 1) * INDEX_ENTRY_LEN];
        let u32_at = |o: usize| u32::from_le_bytes([e[o], e[o + 1], e[o + 2], e[o + 3]]);
        (
            e[0],
            e[1],
            e[2],
            TileLocation {
                flags: e[3],
                offset: u32_at(4),
                len: u32_at(8),
            },
        )
    }

    /// Looks a tile up. `None` if the region has no data for it.
    pub fn find(&self, tile: TileId) -> Option<TileLocation> {
        let (dx, dy) = relative(self.region, tile)?;
        let target = key(tile.z, dx, dy);
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            let (z, ex, ey, loc) = self.entry(mid);
            match key(z, ex, ey).cmp(&target) {
                core::cmp::Ordering::Less => lo = mid + 1,
                core::cmp::Ordering::Greater => hi = mid,
                core::cmp::Ordering::Equal => return Some(loc),
            }
        }
        None
    }

    /// All tiles in the region, in index order.
    pub fn tiles(&self) -> impl Iterator<Item = (TileId, TileLocation)> + '_ {
        (0..self.len()).map(move |i| {
            let (z, dx, dy, loc) = self.entry(i);
            let shift = z - self.region.z;
            (
                TileId::new(
                    z,
                    (self.region.x << shift) + dx as u32,
                    (self.region.y << shift) + dy as u32,
                ),
                loc,
            )
        })
    }
}

/// Writing region files (used by `mapgen`).
#[cfg(feature = "std")]
pub mod write {
    use super::*;
    use crate::header::{FORMAT_VERSION, HEADER_LEN};
    use std::io::{self, Write};
    use std::vec::Vec;

    /// Writes a complete region file. `tiles` may be in any order.
    pub fn write_region<W: Write>(
        out: &mut W,
        region: TileId,
        detail_zoom: u8,
        tiles: &mut [(TileId, Vec<u8>)],
    ) -> io::Result<()> {
        let invalid = |msg: &str| io::Error::new(io::ErrorKind::InvalidInput, msg.to_owned());
        let mut keyed = Vec::with_capacity(tiles.len());
        for (tile, blob) in tiles.iter() {
            let (dx, dy) = relative(region, *tile).ok_or_else(|| invalid("tile outside region"))?;
            keyed.push((key(tile.z, dx, dy), tile.z, dx, dy, blob));
        }
        keyed.sort_by_key(|k| k.0);
        if keyed.windows(2).any(|w| w[0].0 == w[1].0) {
            return Err(invalid("duplicate tile"));
        }

        let mut offset = HEADER_LEN as u64;
        let mut index = Vec::with_capacity(keyed.len() * INDEX_ENTRY_LEN);
        for (_, z, dx, dy, blob) in &keyed {
            let off = u32::try_from(offset).map_err(|_| invalid("region file over 4 GiB"))?;
            index.extend_from_slice(&[*z, *dx, *dy, 0]);
            index.extend_from_slice(&off.to_le_bytes());
            index.extend_from_slice(&(blob.len() as u32).to_le_bytes());
            offset += blob.len() as u64;
        }
        let header = Header {
            version: FORMAT_VERSION,
            region,
            detail_zoom,
            tile_count: keyed.len() as u32,
            index_offset: offset,
        };
        out.write_all(&header.encode())?;
        for (.., blob) in &keyed {
            out.write_all(blob)?;
        }
        out.write_all(&index)
    }
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::write::write_region;
    use super::*;
    use crate::header::HEADER_LEN;
    use std::vec;
    use std::vec::Vec;

    #[test]
    fn relative_positions() {
        let region = TileId::new(6, 33, 22);
        assert_eq!(
            relative(region, TileId::new(14, 33 * 256 + 5, 22 * 256 + 255)),
            Some((5, 255))
        );
        assert_eq!(relative(region, TileId::new(6, 33, 22)), Some((0, 0)));
        assert_eq!(
            relative(region, TileId::new(14, 34 * 256, 22 * 256)),
            None,
            "neighbour region"
        );
        assert_eq!(relative(region, TileId::new(15, 0, 0)), None, "too deep");
    }

    #[test]
    fn write_then_find_every_tile() {
        let region = TileId::new(6, 33, 22);
        let mut tiles: Vec<(TileId, Vec<u8>)> = Vec::new();
        for z in [10u8, 12, 14] {
            let n = 1u32 << (z - 6);
            for i in 0..n.min(9) {
                let t = TileId::new(z, region.x * n + i, region.y * n + (i * 7) % n);
                tiles.push((t, vec![z, i as u8, 0xab]));
            }
        }
        let mut file = Vec::new();
        write_region(&mut file, region, 14, &mut tiles.clone()).unwrap();

        let header = Header::decode(&file).unwrap();
        assert_eq!(header.tile_count as usize, tiles.len());
        let index = RegionIndex::new(&header, &file[header.index_offset as usize..]).unwrap();
        for (tile, blob) in &tiles {
            let loc = index
                .find(*tile)
                .unwrap_or_else(|| panic!("{tile:?} missing"));
            let start = loc.offset as usize;
            assert!(start >= HEADER_LEN);
            assert_eq!(&file[start..start + loc.len as usize], &blob[..]);
        }
        assert_eq!(
            index.find(TileId::new(14, region.x * 256 + 200, region.y * 256 + 3)),
            None
        );
        assert_eq!(index.tiles().count(), tiles.len());
    }

    #[test]
    fn rejects_duplicates_and_outsiders() {
        let region = TileId::new(6, 33, 22);
        let t = TileId::new(14, 33 * 256, 22 * 256);
        let mut dup = vec![(t, vec![1]), (t, vec![2])];
        assert!(write_region(&mut Vec::new(), region, 14, &mut dup).is_err());
        let mut outside = vec![(TileId::new(14, 0, 0), vec![1])];
        assert!(write_region(&mut Vec::new(), region, 14, &mut outside).is_err());
    }
}
