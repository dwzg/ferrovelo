//! FIT activity files, the format of Garmin devices, read by Strava,
//! Garmin Connect, intervals.icu and most training sites.
//!
//! A FIT file is a 14-byte header (with the size of the data), the data
//! (definition and data messages), and a CRC over everything before it.
//! A ride is written as it happens, so [`Activity`] builds the file in three
//! parts that let it stay complete on the card after every write, like the
//! GPX log:
//!
//! - the **body**, appended as it grows: the file id, a timer start event
//!   and one record per track point ([`Activity::begin`], [`Activity::record`]);
//! - the **trailer**, rewritten after the body each time: timer stop, lap,
//!   session and activity summaries, and the file CRC;
//! - the **header**, rewritten at the start of the file each time, since
//!   the data size changes ([`Activity::finish`] gives both).
//!
//! The CRC over the whole file is kept without rereading the body: the
//! body's CRC is tracked as it is written, and combined with the new header
//! by the CRC's linearity.

use crate::geo::LatLon;
use crate::gnss::UtcTime;
use crate::record::{RideStats, Sample};
use crate::sensors::Readings;
use crate::time::unix_seconds;

pub const HEADER_LEN: usize = 14;
/// FIT protocol 2.0, profile 21.40.
const PROTOCOL_VERSION: u8 = 0x20;
const PROFILE_VERSION: u16 = 2140;
/// The FIT epoch, 1989-12-31 00:00 UTC, in Unix seconds.
const FIT_EPOCH: i64 = 631_065_600;

/// Most bytes [`Activity::finish`] puts in a trailer.
pub const MAX_TRAILER: usize = 320;

/// The FIT CRC: CRC-16 with the reflected polynomial 0xA001, starting at 0.
pub fn crc16(mut crc: u16, bytes: &[u8]) -> u16 {
    for &b in bytes {
        crc ^= b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xa001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

/// A linear map on 16-bit CRC states, as the images of the 16 unit vectors.
#[derive(Clone, Copy)]
struct Gf2Matrix([u16; 16]);

impl Gf2Matrix {
    fn apply(&self, v: u16) -> u16 {
        (0..16)
            .filter(|i| v & (1 << i) != 0)
            .fold(0, |acc, i| acc ^ self.0[i])
    }
    fn then(&self, next: &Gf2Matrix) -> Gf2Matrix {
        Gf2Matrix(self.0.map(|col| next.apply(col)))
    }
}

/// `crc16(crc, &[0; n])`, in O(log n): the CRC state after `n` zero bytes.
/// With it, `crc16(c, a ++ b) == zeros(crc16(c, a), b.len()) ^ crc16(0, b)`.
fn crc_after_zeros(crc: u16, mut n: u32) -> u16 {
    let mut step = Gf2Matrix(core::array::from_fn(|i| crc16(1 << i, &[0])));
    let mut v = crc;
    while n > 0 {
        if n & 1 != 0 {
            v = step.apply(v);
        }
        step = step.then(&step);
        n >>= 1;
    }
    v
}

/// FIT base types.
mod base {
    pub const ENUM: u8 = 0x00;
    pub const UINT8: u8 = 0x02;
    pub const UINT16: u8 = 0x84;
    pub const SINT32: u8 = 0x85;
    pub const UINT32: u8 = 0x86;
    pub const UINT32Z: u8 = 0x8c;
}

/// Global message numbers.
mod msg {
    pub const FILE_ID: u16 = 0;
    pub const SESSION: u16 = 18;
    pub const LAP: u16 = 19;
    pub const RECORD: u16 = 20;
    pub const EVENT: u16 = 21;
    pub const ACTIVITY: u16 = 34;
}

/// Local message types: which definition a data message uses.
mod local {
    pub const FILE_ID: u8 = 0;
    pub const EVENT: u8 = 1;
    pub const RECORD: u8 = 2;
    pub const LAP: u8 = 3;
    pub const SESSION: u8 = 4;
    pub const ACTIVITY: u8 = 5;
}

const TIMESTAMP: u8 = 253;
const MESSAGE_INDEX: u8 = 254;

/// Enum values.
const FILE_ACTIVITY: u8 = 4;
const MANUFACTURER_DEVELOPMENT: u16 = 255;
const SPORT_CYCLING: u8 = 2;
const EVENT_TIMER: u8 = 0;
const EVENT_SESSION: u8 = 8;
const EVENT_LAP: u8 = 9;
const EVENT_ACTIVITY: u8 = 26;
const EVENT_TYPE_START: u8 = 0;
const EVENT_TYPE_STOP: u8 = 1;
const EVENT_TYPE_STOP_ALL: u8 = 4;
const ACTIVITY_MANUAL: u8 = 0;

/// "No value" for each base type.
const NONE_U8: u8 = 0xff;
const NONE_U16: u16 = 0xffff;

/// Field definitions: (number, base type); sizes follow from the type.
type Fields = &'static [(u8, u8)];

const FILE_ID_FIELDS: Fields = &[
    (0, base::ENUM),    // type
    (1, base::UINT16),  // manufacturer
    (2, base::UINT16),  // product
    (3, base::UINT32Z), // serial number
    (4, base::UINT32),  // time created
];
const EVENT_FIELDS: Fields = &[
    (TIMESTAMP, base::UINT32),
    (0, base::ENUM),  // event
    (1, base::ENUM),  // event type
    (4, base::UINT8), // event group
];
const RECORD_FIELDS: Fields = &[
    (TIMESTAMP, base::UINT32),
    (0, base::SINT32), // latitude, semicircles
    (1, base::SINT32), // longitude
    (2, base::UINT16), // altitude, (m + 500) × 5
    (5, base::UINT32), // distance, cm
    (6, base::UINT16), // speed, mm/s
    (3, base::UINT8),  // heart rate, bpm
    (4, base::UINT8),  // cadence, rpm
    (7, base::UINT16), // power, W
];
const LAP_FIELDS: Fields = &[
    (TIMESTAMP, base::UINT32),
    (0, base::ENUM),    // event
    (1, base::ENUM),    // event type
    (2, base::UINT32),  // start time
    (3, base::SINT32),  // start latitude
    (4, base::SINT32),  // start longitude
    (5, base::SINT32),  // end latitude
    (6, base::SINT32),  // end longitude
    (7, base::UINT32),  // total elapsed time, ms
    (8, base::UINT32),  // total timer time, ms
    (9, base::UINT32),  // total distance, cm
    (13, base::UINT16), // average speed, mm/s
    (14, base::UINT16), // max speed
    (15, base::UINT8),  // average heart rate
    (16, base::UINT8),  // max heart rate
    (17, base::UINT8),  // average cadence
    (18, base::UINT8),  // max cadence
    (19, base::UINT16), // average power
    (20, base::UINT16), // max power
    (21, base::UINT16), // total ascent, m
    (25, base::ENUM),   // sport
    (MESSAGE_INDEX, base::UINT16),
];
const SESSION_FIELDS: Fields = &[
    (TIMESTAMP, base::UINT32),
    (0, base::ENUM),    // event
    (1, base::ENUM),    // event type
    (2, base::UINT32),  // start time
    (3, base::SINT32),  // start latitude
    (4, base::SINT32),  // start longitude
    (5, base::ENUM),    // sport
    (7, base::UINT32),  // total elapsed time, ms
    (8, base::UINT32),  // total timer time, ms
    (9, base::UINT32),  // total distance, cm
    (14, base::UINT16), // average speed, mm/s
    (15, base::UINT16), // max speed
    (16, base::UINT8),  // average heart rate
    (17, base::UINT8),  // max heart rate
    (18, base::UINT8),  // average cadence
    (19, base::UINT8),  // max cadence
    (20, base::UINT16), // average power
    (21, base::UINT16), // max power
    (22, base::UINT16), // total ascent, m
    (25, base::UINT16), // first lap index
    (26, base::UINT16), // number of laps
    (MESSAGE_INDEX, base::UINT16),
];
const ACTIVITY_FIELDS: Fields = &[
    (TIMESTAMP, base::UINT32),
    (0, base::UINT32), // total timer time, ms
    (1, base::UINT16), // number of sessions
    (2, base::ENUM),   // type
    (3, base::ENUM),   // event
    (4, base::ENUM),   // event type
];

fn size(base_type: u8) -> u8 {
    match base_type {
        base::ENUM | base::UINT8 => 1,
        base::UINT16 => 2,
        _ => 4,
    }
}

/// Writes bytes and keeps their count and CRC.
struct Writer<'a, F: FnMut(&[u8])> {
    out: &'a mut F,
    len: u32,
    crc: u16,
}

impl<F: FnMut(&[u8])> Writer<'_, F> {
    fn put(&mut self, bytes: &[u8]) {
        self.crc = crc16(self.crc, bytes);
        self.len += bytes.len() as u32;
        (self.out)(bytes);
    }

    fn define(&mut self, local: u8, global: u16, fields: Fields) {
        // Header: definition message; then reserved, little-endian.
        self.put(&[0x40 | local, 0, 0]);
        self.put(&global.to_le_bytes());
        self.put(&[fields.len() as u8]);
        for &(number, base_type) in fields {
            self.put(&[number, size(base_type), base_type]);
        }
    }

    /// A data message; `values` must match the definition's fields in order
    /// and size.
    fn data(&mut self, local: u8, values: &[Value]) {
        self.put(&[local]);
        for v in values {
            match *v {
                Value::U8(x) => self.put(&[x]),
                Value::U16(x) => self.put(&x.to_le_bytes()),
                Value::U32(x) => self.put(&x.to_le_bytes()),
                Value::I32(x) => self.put(&x.to_le_bytes()),
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Value {
    U8(u8),
    U16(u16),
    U32(u32),
    I32(i32),
}

use Value::{I32, U8, U16, U32};

/// FIT time: seconds since the FIT epoch.
fn fit_time(t: &UtcTime) -> u32 {
    (unix_seconds(t) - FIT_EPOCH) as u32
}

/// Degrees × 1e7 to semicircles (2³¹ per 180°), rounded.
fn semicircles(e7: i32) -> i32 {
    let num = e7 as i64 * (1 << 31);
    let den = 1_800_000_000i64;
    ((num + num.signum() * den / 2) / den) as i32
}

/// Running averages and maxima of one sensor value over the track points.
#[derive(Clone, Copy, Debug, Default)]
struct Summary {
    sum: u32,
    count: u32,
    max: u16,
}

impl Summary {
    fn add(&mut self, v: Option<u16>) {
        if let Some(v) = v {
            self.sum += v as u32;
            self.count += 1;
            self.max = self.max.max(v);
        }
    }
    fn average(&self) -> Option<u16> {
        (self.count > 0).then(|| ((self.sum + self.count / 2) / self.count) as u16)
    }
    fn u8s(&self) -> [Value; 2] {
        [
            U8(self.average().map_or(NONE_U8, |v| v.min(254) as u8)),
            U8(if self.count > 0 {
                self.max.min(254) as u8
            } else {
                NONE_U8
            }),
        ]
    }
    fn u16s(&self) -> [Value; 2] {
        [
            U16(self.average().unwrap_or(NONE_U16)),
            U16(if self.count > 0 { self.max } else { NONE_U16 }),
        ]
    }
}

/// A ride being written as a FIT activity file.
#[derive(Clone, Debug)]
pub struct Activity {
    /// Body bytes written so far, and their CRC (from 0).
    len: u32,
    crc: u16,
    start: Option<(u32, LatLon)>,
    last: Option<(u32, LatLon)>,
    heart_rate: Summary,
    cadence: Summary,
    power: Summary,
}

impl Default for Activity {
    fn default() -> Self {
        Self::new()
    }
}

impl Activity {
    pub const fn new() -> Self {
        const NONE: Summary = Summary {
            sum: 0,
            count: 0,
            max: 0,
        };
        Self {
            len: 0,
            crc: 0,
            start: None,
            last: None,
            heart_rate: NONE,
            cadence: NONE,
            power: NONE,
        }
    }

    fn writer<'a, F: FnMut(&[u8])>(&self, out: &'a mut F) -> Writer<'a, F> {
        Writer {
            out,
            len: self.len,
            crc: self.crc,
        }
    }

    fn keep<F: FnMut(&[u8])>(&mut self, w: Writer<'_, F>) {
        self.len = w.len;
        self.crc = w.crc;
    }

    /// The start of the body: file id, the definitions and a timer start.
    /// Write it after [`HEADER_LEN`] bytes kept for the header.
    pub fn begin(&mut self, out: &mut impl FnMut(&[u8]), start: &Sample) {
        let t = fit_time(&start.time);
        let mut w = self.writer(out);
        w.define(local::FILE_ID, msg::FILE_ID, FILE_ID_FIELDS);
        w.data(
            local::FILE_ID,
            &[
                U8(FILE_ACTIVITY),
                U16(MANUFACTURER_DEVELOPMENT),
                U16(0),
                U32(1),
                U32(t),
            ],
        );
        w.define(local::EVENT, msg::EVENT, EVENT_FIELDS);
        w.data(
            local::EVENT,
            &[U32(t), U8(EVENT_TIMER), U8(EVENT_TYPE_START), U8(0)],
        );
        w.define(local::RECORD, msg::RECORD, RECORD_FIELDS);
        self.keep(w);
        self.start = Some((t, start.pos));
    }

    /// One track point. `distance_m` is the ride's distance so far.
    pub fn record(
        &mut self,
        out: &mut impl FnMut(&[u8]),
        s: &Sample,
        distance_m: f64,
        sensors: &Readings,
    ) {
        let t = fit_time(&s.time);
        let altitude = s.altitude_m.map_or(NONE_U16, |a| {
            libm::roundf((a + 500.0) * 5.0).clamp(0.0, 65534.0) as u16
        });
        let mut w = self.writer(out);
        w.data(
            local::RECORD,
            &[
                U32(t),
                I32(semicircles(s.pos.lat_e7)),
                I32(semicircles(s.pos.lon_e7)),
                U16(altitude),
                U32(libm::round(distance_m * 100.0) as u32),
                U16(libm::roundf(s.speed_mps.max(0.0) * 1000.0).min(65534.0) as u16),
                U8(sensors.heart_rate_bpm.map_or(NONE_U8, |v| v.min(254))),
                U8(sensors.cadence_rpm.map_or(NONE_U8, |v| v.min(254))),
                U16(sensors.power_w.map_or(NONE_U16, |v| v.min(65534))),
            ],
        );
        self.keep(w);
        self.heart_rate.add(sensors.heart_rate_bpm.map(u16::from));
        self.cadence.add(sensors.cadence_rpm.map(u16::from));
        self.power.add(sensors.power_w);
        self.last = Some((t, s.pos));
    }

    /// The header and trailer that make the body so far a complete file.
    /// Write the header at the start of the file and the trailer after the
    /// body, over the previous trailer.
    pub fn finish(&self, stats: &RideStats, trailer: &mut impl FnMut(&[u8])) -> [u8; HEADER_LEN] {
        let (start_t, start_pos) = self.start.unwrap_or((0, LatLon::default()));
        let (end_t, end_pos) = self.last.unwrap_or((start_t, start_pos));
        let ms = |s: u32| U32(s.saturating_mul(1000));
        let mm_s = |v: f32| U16(libm::roundf(v.max(0.0) * 1000.0).min(65534.0) as u16);
        let elapsed = end_t.saturating_sub(start_t);
        let distance = U32(libm::round(stats.distance_m * 100.0) as u32);
        let ascent = U16(libm::roundf(stats.ascent_m).clamp(0.0, 65534.0) as u16);
        let [hr_avg, hr_max] = self.heart_rate.u8s();
        let [cad_avg, cad_max] = self.cadence.u8s();
        let [pw_avg, pw_max] = self.power.u16s();

        let mut w = self.writer(trailer);
        w.data(
            local::EVENT,
            &[U32(end_t), U8(EVENT_TIMER), U8(EVENT_TYPE_STOP_ALL), U8(0)],
        );
        w.define(local::LAP, msg::LAP, LAP_FIELDS);
        w.data(
            local::LAP,
            &[
                U32(end_t),
                U8(EVENT_LAP),
                U8(EVENT_TYPE_STOP),
                U32(start_t),
                I32(semicircles(start_pos.lat_e7)),
                I32(semicircles(start_pos.lon_e7)),
                I32(semicircles(end_pos.lat_e7)),
                I32(semicircles(end_pos.lon_e7)),
                ms(elapsed),
                ms(stats.moving_s),
                distance,
                mm_s(stats.average_mps()),
                mm_s(stats.max_speed_mps),
                hr_avg,
                hr_max,
                cad_avg,
                cad_max,
                pw_avg,
                pw_max,
                ascent,
                U8(SPORT_CYCLING),
                U16(0),
            ],
        );
        w.define(local::SESSION, msg::SESSION, SESSION_FIELDS);
        w.data(
            local::SESSION,
            &[
                U32(end_t),
                U8(EVENT_SESSION),
                U8(EVENT_TYPE_STOP),
                U32(start_t),
                I32(semicircles(start_pos.lat_e7)),
                I32(semicircles(start_pos.lon_e7)),
                U8(SPORT_CYCLING),
                ms(elapsed),
                ms(stats.moving_s),
                distance,
                mm_s(stats.average_mps()),
                mm_s(stats.max_speed_mps),
                hr_avg,
                hr_max,
                cad_avg,
                cad_max,
                pw_avg,
                pw_max,
                ascent,
                U16(0),
                U16(1),
                U16(0),
            ],
        );
        w.define(local::ACTIVITY, msg::ACTIVITY, ACTIVITY_FIELDS);
        w.data(
            local::ACTIVITY,
            &[
                U32(end_t),
                ms(stats.moving_s),
                U16(1),
                U8(ACTIVITY_MANUAL),
                U8(EVENT_ACTIVITY),
                U8(EVENT_TYPE_STOP),
            ],
        );
        let data_len = w.len;
        let data_crc = w.crc;

        let mut header = [0u8; HEADER_LEN];
        header[0] = HEADER_LEN as u8;
        header[1] = PROTOCOL_VERSION;
        header[2..4].copy_from_slice(&PROFILE_VERSION.to_le_bytes());
        header[4..8].copy_from_slice(&data_len.to_le_bytes());
        header[8..12].copy_from_slice(b".FIT");
        let header_crc = crc16(0, &header[..12]);
        header[12..14].copy_from_slice(&header_crc.to_le_bytes());
        // CRC of header ++ data, from the CRC of each.
        let file_crc = crc_after_zeros(crc16(0, &header), data_len) ^ data_crc;
        (w.out)(&file_crc.to_le_bytes());
        header
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use std::vec::Vec;

    #[test]
    fn crc_matches_the_reference_check_value() {
        // CRC-16/ARC of "123456789".
        assert_eq!(crc16(0, b"123456789"), 0xbb3d);
    }

    #[test]
    fn crc_combines_without_rereading() {
        let a = b"header bytes";
        let b: Vec<u8> = (0..1000u32).map(|i| (i * 7 + 3) as u8).collect();
        let whole = crc16(crc16(0, a), &b);
        let combined = crc_after_zeros(crc16(0, a), b.len() as u32) ^ crc16(0, &b);
        assert_eq!(whole, combined);
        assert_eq!(crc_after_zeros(0x1234, 0), 0x1234);
    }

    #[test]
    fn semicircles_round_trip() {
        assert_eq!(semicircles(0), 0);
        assert_eq!(semicircles(900_000_000), 1 << 30);
        assert_eq!(semicircles(-900_000_000), -(1 << 30));
    }

    fn time(second: u32) -> UtcTime {
        UtcTime {
            year: 2026,
            month: 12,
            day: 18,
            hour: 10,
            minute: (second / 60) as u8,
            second: (second % 60) as u8,
            millis: 0,
        }
    }

    fn sample(second: u32) -> Sample {
        Sample {
            pos: LatLon {
                lat_e7: 471_400_000 + second as i32 * 400,
                lon_e7: 95_200_000,
            },
            time: time(second),
            speed_mps: 5.0,
            altitude_m: Some(455.0),
        }
    }

    /// A ride written the way the firmware does: body appended in batches,
    /// header and trailer rewritten after each.
    pub(crate) fn ride(points: u32, sensors: Readings) -> Vec<u8> {
        let mut a = Activity::new();
        let mut file = Vec::from([0u8; HEADER_LEN]);
        let mut trailer_len = 0;
        let mut stats = RideStats::default();
        for batch in 0..3 {
            file.truncate(file.len() - trailer_len);
            if batch == 0 {
                a.begin(&mut |b| file.extend_from_slice(b), &sample(0));
            }
            for i in 0..points {
                let s = batch * points + i;
                stats.distance_m = s as f64 * 4.45;
                stats.moving_s = s;
                stats.elapsed_s = s;
                a.record(
                    &mut |b| file.extend_from_slice(b),
                    &sample(s),
                    stats.distance_m,
                    &sensors,
                );
            }
            let before = file.len();
            let header = a.finish(&stats, &mut |b| file.extend_from_slice(b));
            trailer_len = file.len() - before;
            assert!(trailer_len <= MAX_TRAILER, "{trailer_len}");
            file[..HEADER_LEN].copy_from_slice(&header);
            check(&file);
        }
        file
    }

    /// The structural checks a FIT reader makes.
    fn check(file: &[u8]) {
        assert_eq!(file[0] as usize, HEADER_LEN);
        assert_eq!(&file[8..12], b".FIT");
        let data_len = u32::from_le_bytes(file[4..8].try_into().unwrap()) as usize;
        assert_eq!(file.len(), HEADER_LEN + data_len + 2);
        assert_eq!(
            crc16(0, &file[..12]),
            u16::from_le_bytes([file[12], file[13]])
        );
        // A CRC over a file that ends in its own CRC is 0.
        assert_eq!(crc16(0, file), 0);
        // Walk the messages: every data message has a definition before it
        // and the sizes add up.
        let mut sizes: [Option<usize>; 16] = [None; 16];
        let mut at = HEADER_LEN;
        let end = HEADER_LEN + data_len;
        while at < end {
            let header = file[at];
            let local = (header & 0x0f) as usize;
            if header & 0x40 != 0 {
                let n = file[at + 5] as usize;
                let fields = &file[at + 6..at + 6 + 3 * n];
                sizes[local] = Some(fields.chunks(3).map(|f| f[1] as usize).sum());
                at += 6 + 3 * n;
            } else {
                at += 1 + sizes[local].expect("data message without a definition");
            }
        }
        assert_eq!(at, end);
    }

    #[test]
    fn rides_stay_valid_files_after_every_write() {
        ride(10, Readings::default());
        let with_sensors = ride(
            7,
            Readings {
                heart_rate_bpm: Some(140),
                power_w: Some(230),
                cadence_rpm: Some(88),
                speed_mps: None,
            },
        );
        // For checking with other FIT readers.
        if let Ok(path) = std::env::var("FERROVELO_FIT_OUT") {
            std::fs::write(path, with_sensors).unwrap();
        }
    }
}
