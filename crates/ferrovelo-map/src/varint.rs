//! LEB128 varints and zigzag encoding for delta-coded geometry.

use crate::Error;

/// Maps signed to unsigned so small magnitudes encode small: 0, -1, 1, -2 → 0, 1, 2, 3.
#[inline]
pub const fn zigzag(v: i32) -> u32 {
    ((v << 1) ^ (v >> 31)) as u32
}

#[inline]
pub const fn unzigzag(v: u32) -> i32 {
    ((v >> 1) as i32) ^ -((v & 1) as i32)
}

/// Reads a `u32` varint from the front of `buf`, returning it and the rest.
pub fn read_u32(buf: &[u8]) -> Result<(u32, &[u8]), Error> {
    let mut value: u32 = 0;
    for (i, &byte) in buf.iter().enumerate().take(5) {
        let bits = (byte & 0x7f) as u32;
        if i == 4 && bits > 0x0f {
            return Err(Error::Overflow);
        }
        value |= bits << (7 * i);
        if byte & 0x80 == 0 {
            return Ok((value, &buf[i + 1..]));
        }
    }
    Err(if buf.len() < 5 {
        Error::Truncated
    } else {
        Error::Overflow
    })
}

pub fn read_i32(buf: &[u8]) -> Result<(i32, &[u8]), Error> {
    read_u32(buf).map(|(v, rest)| (unzigzag(v), rest))
}

/// Appends `value` as a varint.
#[cfg(feature = "std")]
pub fn write_u32(out: &mut std::vec::Vec<u8>, mut value: u32) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

#[cfg(feature = "std")]
pub fn write_i32(out: &mut std::vec::Vec<u8>, value: i32) {
    write_u32(out, zigzag(value));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zigzag_round_trip() {
        for v in [0, 1, -1, 2, -2, 1000, -1000, i32::MAX, i32::MIN] {
            assert_eq!(unzigzag(zigzag(v)), v);
        }
        assert_eq!(zigzag(-1), 1);
        assert_eq!(zigzag(1), 2);
    }

    #[test]
    fn decode_known_bytes() {
        assert_eq!(read_u32(&[0x00]), Ok((0, &[][..])));
        assert_eq!(read_u32(&[0xac, 0x02, 0xff]), Ok((300, &[0xff][..])));
        assert_eq!(
            read_u32(&[0xff, 0xff, 0xff, 0xff, 0x0f]),
            Ok((u32::MAX, &[][..]))
        );
        assert_eq!(read_u32(&[0x80]), Err(Error::Truncated));
        assert_eq!(
            read_u32(&[0xff, 0xff, 0xff, 0xff, 0x1f]),
            Err(Error::Overflow)
        );
    }

    #[cfg(feature = "std")]
    #[test]
    fn write_read_round_trip() {
        let values = [0i32, 1, -1, 63, -64, 64, 8191, -8192, i32::MAX, i32::MIN];
        let mut buf = std::vec::Vec::new();
        for v in values {
            write_i32(&mut buf, v);
        }
        let mut rest = &buf[..];
        for v in values {
            let (got, r) = read_i32(rest).unwrap();
            assert_eq!(got, v);
            rest = r;
        }
        assert!(rest.is_empty());
    }
}
