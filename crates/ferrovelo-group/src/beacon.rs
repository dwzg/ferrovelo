//! The beacon: one rider's state, as sent once per frame.
//!
//! ```text
//! header, in the clear, authenticated (10 bytes):
//!   0     version (high nibble), kind (low nibble)
//!   1–2   group tag
//!   3     slot
//!   4–7   frame number (GNSS time / FRAME_MS)
//!   8–9   rider id
//! payload, encrypted (16 bytes):
//!   0–2   latitude, 24 bits (180° / 2²⁴, ~1.2 m)
//!   3–5   longitude, 24 bits (360° / 2²⁴, ~2.4 m at the equator)
//!   6     speed, 0.2 m/s
//!   7     heading, 360° / 256
//!   8     flags
//!   9     battery, %
//!   10–12 slots heard in the last frame, a bit each
//!   13–15 name, three ASCII letters
//! tag (8 bytes)
//! ```
//!
//! The nonce is the header itself, padded: a rider sends one beacon per
//! frame, so (rider, slot, frame) never repeats under a key.

use ferrovelo_core::geo::LatLon;

use crate::crypto::{GroupKey, NONCE_LEN, TAG_LEN};

pub const VERSION: u8 = 1;
const KIND_POSITION: u8 = 1;
pub const HEADER_LEN: usize = 10;
pub const PAYLOAD_LEN: usize = 16;
pub const LEN: usize = HEADER_LEN + PAYLOAD_LEN + TAG_LEN;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags(pub u8);

impl Flags {
    /// The rider needs help.
    pub const SOS: u8 = 1 << 0;
    /// "Wait for me": the rider asks the group to regroup.
    pub const WAIT: u8 = 1 << 1;
    /// The position is from a current fix.
    pub const FIX: u8 = 1 << 2;

    pub fn has(self, flag: u8) -> bool {
        self.0 & flag != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Beacon {
    pub rider: u16,
    pub slot: u8,
    pub frame: u32,
    /// `None` without a fix.
    pub position: Option<LatLon>,
    /// Speed in 0.2 m/s steps.
    pub speed: u8,
    /// Heading in 360°/256 steps.
    pub heading: u8,
    pub flags: Flags,
    pub battery_pct: u8,
    /// Bit `n`: slot `n` was heard in the last frame.
    pub heard: u32,
    pub name: [u8; 3],
}

impl Beacon {
    pub fn speed_mps(&self) -> f32 {
        self.speed as f32 * 0.2
    }
    pub fn heading_deg(&self) -> f32 {
        self.heading as f32 * (360.0 / 256.0)
    }

    pub fn encode(&self, key: &GroupKey) -> [u8; LEN] {
        let mut out = [0u8; LEN];
        out[0] = VERSION << 4 | KIND_POSITION;
        out[1..3].copy_from_slice(&key.tag.to_be_bytes());
        out[3] = self.slot;
        out[4..8].copy_from_slice(&self.frame.to_be_bytes());
        out[8..10].copy_from_slice(&self.rider.to_be_bytes());

        let p = &mut out[HEADER_LEN..HEADER_LEN + PAYLOAD_LEN];
        let mut flags = self.flags.0 & !Flags::FIX;
        if let Some(pos) = self.position {
            flags |= Flags::FIX;
            p[0..3].copy_from_slice(&lat24(pos.lat_e7).to_be_bytes()[1..]);
            p[3..6].copy_from_slice(&lon24(pos.lon_e7).to_be_bytes()[1..]);
        }
        p[6] = self.speed;
        p[7] = self.heading;
        p[8] = flags;
        p[9] = self.battery_pct;
        p[10..13].copy_from_slice(&self.heard.to_be_bytes()[1..]);
        p[13..16].copy_from_slice(&self.name);

        let (header, rest) = out.split_at_mut(HEADER_LEN);
        let (payload, tag) = rest.split_at_mut(PAYLOAD_LEN);
        tag.copy_from_slice(&key.seal(&nonce(header), header, payload));
        out
    }

    /// Decodes a packet of this group; `None` for anything else (another
    /// group, another version, damaged or forged).
    pub fn decode(packet: &[u8], key: &GroupKey) -> Option<Beacon> {
        if packet.len() != LEN
            || packet[0] != VERSION << 4 | KIND_POSITION
            || packet[1..3] != key.tag.to_be_bytes()
        {
            return None;
        }
        let mut buf = [0u8; LEN];
        buf.copy_from_slice(packet);
        let (header, rest) = buf.split_at_mut(HEADER_LEN);
        let (payload, tag) = rest.split_at_mut(PAYLOAD_LEN);
        let tag: [u8; TAG_LEN] = (&*tag).try_into().ok()?;
        if !key.open(&nonce(header), header, payload, &tag) {
            return None;
        }
        let p = payload;
        let flags = Flags(p[8]);
        let u24 = |b: &[u8]| u32::from_be_bytes([0, b[0], b[1], b[2]]);
        Some(Beacon {
            rider: u16::from_be_bytes([header[8], header[9]]),
            slot: header[3],
            frame: u32::from_be_bytes(header[4..8].try_into().ok()?),
            position: flags.has(Flags::FIX).then(|| LatLon {
                lat_e7: lat_e7(u24(&p[0..3])),
                lon_e7: lon_e7(u24(&p[3..6])),
            }),
            speed: p[6],
            heading: p[7],
            flags,
            battery_pct: p[9],
            heard: u24(&p[10..13]),
            name: [p[13], p[14], p[15]],
        })
    }
}

fn nonce(header: &[u8]) -> [u8; NONCE_LEN] {
    let mut n = [0u8; NONCE_LEN];
    n[..HEADER_LEN].copy_from_slice(header);
    n
}

/// Latitude in 180°/2²⁴ steps, as a 24-bit two's complement number.
fn lat24(e7: i32) -> u32 {
    let q = div_round(e7 as i64 * (1 << 24), 1_800_000_000).clamp(-(1 << 23), (1 << 23) - 1);
    (q as u32) & 0xff_ffff
}

fn lat_e7(q: u32) -> i32 {
    let q = ((q << 8) as i32 >> 8) as i64;
    div_round(q * 1_800_000_000, 1 << 24) as i32
}

/// Longitude in 360°/2²⁴ steps; 180° wraps to −180°.
fn lon24(e7: i32) -> u32 {
    (div_round(e7 as i64 * (1 << 24), 3_600_000_000) as u32) & 0xff_ffff
}

fn lon_e7(q: u32) -> i32 {
    let q = ((q << 8) as i32 >> 8) as i64;
    div_round(q * 3_600_000_000, 1 << 24) as i32
}

fn div_round(n: i64, d: i64) -> i64 {
    (n + n.signum() * d / 2) / d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beacon() -> Beacon {
        Beacon {
            rider: 0xbeef,
            slot: 7,
            frame: 178_000_000,
            position: Some(LatLon {
                lat_e7: 471_410_123,
                lon_e7: 95_210_007,
            }),
            speed: 38,
            heading: 200,
            flags: Flags(Flags::WAIT),
            battery_pct: 64,
            heard: 0b1010_0000_0000_0001_0001,
            name: *b"DEN",
        }
    }

    #[test]
    fn round_trip() {
        let key = GroupKey::from_passphrase("sunday coffee ride");
        let packet = beacon().encode(&key);
        assert_eq!(packet.len(), 34);
        let back = Beacon::decode(&packet, &key).unwrap();
        let mut expected = beacon();
        expected.flags.0 |= Flags::FIX;
        // Positions come back to within the 24-bit steps.
        let (a, b) = (back.position.unwrap(), expected.position.unwrap());
        assert!((a.lat_e7 - b.lat_e7).abs() <= 54, "{a:?} {b:?}");
        assert!((a.lon_e7 - b.lon_e7).abs() <= 108, "{a:?} {b:?}");
        expected.position = back.position;
        assert_eq!(back, expected);
    }

    #[test]
    fn other_groups_and_damage_are_rejected() {
        let key = GroupKey::from_passphrase("sunday coffee ride");
        let packet = beacon().encode(&key);
        assert!(Beacon::decode(&packet, &GroupKey::from_passphrase("x")).is_none());
        for i in 0..LEN {
            let mut p = packet;
            p[i] ^= 0x10;
            assert!(Beacon::decode(&p, &key).is_none(), "byte {i}");
        }
        assert!(Beacon::decode(&packet[..LEN - 1], &key).is_none());
    }

    #[test]
    fn no_fix_no_position() {
        let key = GroupKey::from_passphrase("k");
        let b = Beacon {
            position: None,
            ..beacon()
        };
        assert_eq!(
            Beacon::decode(&b.encode(&key), &key).unwrap().position,
            None
        );
    }

    #[test]
    fn coordinates_at_the_extremes() {
        for (lat, lon) in [
            (0, 0),
            (899_999_999, 1_799_999_999),
            (-900_000_000, -1_800_000_000),
            (-337_000_000, 1_512_000_000),
        ] {
            let back_lat = lat_e7(lat24(lat));
            let back_lon = lon_e7(lon24(lon));
            assert!(
                (back_lat - lat).abs() <= 54 || lat == 899_999_999,
                "{lat} {back_lat}"
            );
            let dlon = (back_lon as i64 - lon as i64).rem_euclid(3_600_000_000);
            assert!(
                dlon <= 108 || dlon >= 3_600_000_000 - 108,
                "{lon} {back_lon}"
            );
        }
    }
}
