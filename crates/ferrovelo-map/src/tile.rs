//! Web Mercator (slippy map) tile addressing.

/// A tile in the standard XYZ scheme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileId {
    pub z: u8,
    pub x: u32,
    pub y: u32,
}

impl TileId {
    pub const fn new(z: u8, x: u32, y: u32) -> Self {
        Self { z, x, y }
    }

    /// The tile containing a WGS84 position (degrees × 10⁷) at zoom `z`.
    pub fn containing(lat_e7: i32, lon_e7: i32, z: u8) -> Self {
        let n = (1u64 << z) as f64;
        let lat = (lat_e7 as f64 / 1e7)
            .clamp(-85.051_128_78, 85.051_128_78)
            .to_radians();
        let lon = lon_e7 as f64 / 1e7;
        let x = ((lon + 180.0) / 360.0 * n) as i64;
        let merc = libm::asinh(libm::tan(lat));
        let y = ((1.0 - merc / core::f64::consts::PI) / 2.0 * n) as i64;
        let max = (1i64 << z) - 1;
        Self::new(z, x.clamp(0, max) as u32, y.clamp(0, max) as u32)
    }

    /// The ancestor of this tile at zoom `z` (which must not exceed `self.z`).
    pub const fn ancestor(self, z: u8) -> Self {
        let shift = self.z - z;
        Self::new(z, self.x >> shift, self.y >> shift)
    }

    /// Position along the Z-order (Morton) curve, so tiles that are close on
    /// the map are close in the file and in the sorted index.
    pub const fn morton(self) -> u64 {
        spread(self.x) | (spread(self.y) << 1)
    }
}

const fn spread(v: u32) -> u64 {
    let mut v = v as u64;
    v = (v | (v << 16)) & 0x0000_ffff_0000_ffff;
    v = (v | (v << 8)) & 0x00ff_00ff_00ff_00ff;
    v = (v | (v << 4)) & 0x0f0f_0f0f_0f0f_0f0f;
    v = (v | (v << 2)) & 0x3333_3333_3333_3333;
    (v | (v << 1)) & 0x5555_5555_5555_5555
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn munich_marienplatz_z14() {
        // 48.137154, 11.576124 → z14 tile 8718/5685 (checked with an independent Python implementation of the slippy map formula).
        let t = TileId::containing(481_371_540, 115_761_240, 14);
        assert_eq!(t, TileId::new(14, 8718, 5685));
        assert_eq!(t.ancestor(6), TileId::new(6, 34, 22));
    }

    #[test]
    fn southern_and_western_hemisphere() {
        // Rio de Janeiro, -22.9068, -43.1729 at z10 → 389/578.
        let t = TileId::containing(-229_068_000, -431_729_000, 10);
        assert_eq!(t, TileId::new(10, 389, 578));
    }

    #[test]
    fn morton_interleaves_bits() {
        assert_eq!(TileId::new(2, 0b11, 0b00).morton(), 0b0101);
        assert_eq!(TileId::new(2, 0b00, 0b11).morton(), 0b1010);
    }
}
