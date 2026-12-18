//! Fixed-size file header of a `.fvm` region file.

use crate::{Error, TileId};

pub const MAGIC: [u8; 6] = *b"FVMAP\0";
pub const FORMAT_VERSION: u16 = 0;
/// Encoded header size in bytes.
pub const HEADER_LEN: usize = 32;

/// The header at the start of every region file. All integers little-endian.
///
/// | offset | size | field          |
/// |--------|------|----------------|
/// | 0      | 6    | magic          |
/// | 6      | 2    | version        |
/// | 8      | 1    | region zoom    |
/// | 9      | 1    | detail zoom    |
/// | 10     | 2    | reserved       |
/// | 12     | 4    | region x       |
/// | 16     | 4    | region y       |
/// | 20     | 4    | tile count     |
/// | 24     | 8    | index offset   |
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub version: u16,
    /// The region tile this file covers (zoom 6 for Europe extracts).
    pub region: TileId,
    /// Zoom of the most detailed tiles stored.
    pub detail_zoom: u8,
    pub tile_count: u32,
    /// Byte offset of the sorted tile index.
    pub index_offset: u64,
}

impl Header {
    pub fn decode(buf: &[u8]) -> Result<Self, Error> {
        let buf: &[u8; HEADER_LEN] = buf
            .get(..HEADER_LEN)
            .ok_or(Error::Truncated)?
            .try_into()
            .unwrap();
        if buf[..6] != MAGIC {
            return Err(Error::BadMagic);
        }
        let u16_at = |o: usize| u16::from_le_bytes([buf[o], buf[o + 1]]);
        let u32_at = |o: usize| u32::from_le_bytes(buf[o..o + 4].try_into().unwrap());
        let version = u16_at(6);
        if version != FORMAT_VERSION {
            return Err(Error::UnsupportedVersion(version));
        }
        Ok(Self {
            version,
            region: TileId::new(buf[8], u32_at(12), u32_at(16)),
            detail_zoom: buf[9],
            tile_count: u32_at(20),
            index_offset: u64::from_le_bytes(buf[24..32].try_into().unwrap()),
        })
    }

    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[..6].copy_from_slice(&MAGIC);
        out[6..8].copy_from_slice(&self.version.to_le_bytes());
        out[8] = self.region.z;
        out[9] = self.detail_zoom;
        out[12..16].copy_from_slice(&self.region.x.to_le_bytes());
        out[16..20].copy_from_slice(&self.region.y.to_le_bytes());
        out[20..24].copy_from_slice(&self.tile_count.to_le_bytes());
        out[24..32].copy_from_slice(&self.index_offset.to_le_bytes());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Header {
        Header {
            version: FORMAT_VERSION,
            region: TileId::new(6, 34, 22),
            detail_zoom: 14,
            tile_count: 12_345,
            index_offset: 5_000_000_000,
        }
    }

    #[test]
    fn round_trip() {
        let h = sample();
        assert_eq!(Header::decode(&h.encode()), Ok(h));
    }

    #[test]
    fn rejects_garbage() {
        let mut bytes = sample().encode();
        assert_eq!(Header::decode(&bytes[..10]), Err(Error::Truncated));
        bytes[6] = 9;
        assert_eq!(Header::decode(&bytes), Err(Error::UnsupportedVersion(9)));
        bytes[0] = b'X';
        assert_eq!(Header::decode(&bytes), Err(Error::BadMagic));
    }
}
