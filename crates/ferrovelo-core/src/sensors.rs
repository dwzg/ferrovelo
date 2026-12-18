//! Bluetooth LE sensors: heart rate, cycling power, speed and cadence.
//!
//! Decodes the measurements of the standard GATT sensor profiles and turns
//! them into the values the ride screen shows. Everything here is plain
//! data in, data out; the radio side lives in the firmware.

/// What a sensor measures, by the GATT service it offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Cycling Power service: power, and usually cadence too.
    Power,
    /// Cycling Speed and Cadence service.
    SpeedCadence,
    /// Heart Rate service.
    HeartRate,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Power, Kind::SpeedCadence, Kind::HeartRate];

    /// The 16-bit UUID of the GATT service.
    pub const fn service(self) -> u16 {
        match self {
            Kind::Power => 0x1818,
            Kind::SpeedCadence => 0x1816,
            Kind::HeartRate => 0x180d,
        }
    }

    /// The 16-bit UUID of the characteristic that notifies measurements.
    pub const fn measurement(self) -> u16 {
        match self {
            Kind::Power => 0x2a63,
            Kind::SpeedCadence => 0x2a5b,
            Kind::HeartRate => 0x2a37,
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    fn from_service(uuid: u16) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.service() == uuid)
    }
}

/// Advertising data: which sensor services it lists, and the device name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Advert<'a> {
    /// Indexed by [`Kind::index`].
    pub kinds: [bool; 3],
    pub name: Option<&'a str>,
}

impl Advert<'_> {
    pub fn offers(&self, kind: Kind) -> bool {
        self.kinds[kind.index()]
    }
}

/// Reads the AD structures of an advertisement or scan response.
/// Malformed data ends the parse; what was read until then is kept.
pub fn parse_advert(mut data: &[u8]) -> Advert<'_> {
    const UUID16_INCOMPLETE: u8 = 0x02;
    const UUID16_COMPLETE: u8 = 0x03;
    const NAME_SHORT: u8 = 0x08;
    const NAME_COMPLETE: u8 = 0x09;
    let mut advert = Advert::default();
    while let [len, rest @ ..] = data {
        let len = *len as usize;
        if len == 0 || len > rest.len() {
            break;
        }
        let (field, next) = rest.split_at(len);
        data = next;
        let (kind, value) = (field[0], &field[1..]);
        match kind {
            UUID16_INCOMPLETE | UUID16_COMPLETE => {
                for uuid in value.as_chunks::<2>().0 {
                    if let Some(k) = Kind::from_service(u16::from_le_bytes(*uuid)) {
                        advert.kinds[k.index()] = true;
                    }
                }
            }
            NAME_SHORT | NAME_COMPLETE => {
                if let Ok(name) = core::str::from_utf8(value) {
                    advert.name = Some(name);
                }
            }
            _ => {}
        }
    }
    advert
}

/// A cumulative revolution count with the time of its last revolution, as
/// speed, cadence and power sensors report them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Revolutions {
    pub count: u32,
    /// Time of the last counted revolution, in ticks of `1 / ticks_per_s`.
    pub event_time: u16,
    pub ticks_per_s: u16,
}

/// One decoded measurement notification.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Measurement {
    pub heart_rate_bpm: Option<u16>,
    pub power_w: Option<i16>,
    pub crank: Option<Revolutions>,
    pub wheel: Option<Revolutions>,
}

/// Decodes a measurement notification of `kind`; `None` if it is too short.
pub fn parse_measurement(kind: Kind, data: &[u8]) -> Option<Measurement> {
    let mut r = Reader(data);
    let mut m = Measurement::default();
    match kind {
        Kind::HeartRate => {
            let flags = r.u8()?;
            m.heart_rate_bpm = Some(if flags & 1 != 0 {
                r.u16()?
            } else {
                r.u8()? as u16
            });
        }
        Kind::SpeedCadence => {
            let flags = r.u8()?;
            if flags & 1 != 0 {
                m.wheel = Some(r.revolutions(r_u32, 1024)?);
            }
            if flags & 2 != 0 {
                m.crank = Some(r.revolutions(r_u16, 1024)?);
            }
        }
        Kind::Power => {
            let flags = r.u16()?;
            m.power_w = Some(r.u16()? as i16);
            // Optional fields, in this order, present when their flag is set.
            if flags & (1 << 0) != 0 {
                r.skip(1)?; // pedal power balance
            }
            if flags & (1 << 2) != 0 {
                r.skip(2)?; // accumulated torque
            }
            if flags & (1 << 4) != 0 {
                m.wheel = Some(r.revolutions(r_u32, 2048)?);
            }
            if flags & (1 << 5) != 0 {
                m.crank = Some(r.revolutions(r_u16, 1024)?);
            }
        }
    }
    Some(m)
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*head)
    }
    fn skip(&mut self, n: usize) -> Option<()> {
        self.0 = self.0.get(n..)?;
        Some(())
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take::<1>()?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take()?))
    }
    fn revolutions(
        &mut self,
        count: fn(&mut Self) -> Option<u32>,
        ticks_per_s: u16,
    ) -> Option<Revolutions> {
        Some(Revolutions {
            count: count(self)?,
            event_time: self.u16()?,
            ticks_per_s,
        })
    }
}

fn r_u16(r: &mut Reader) -> Option<u32> {
    r.u16().map(u32::from)
}

fn r_u32(r: &mut Reader) -> Option<u32> {
    Some(u32::from_le_bytes(r.take()?))
}

/// Turns successive revolution counts into revolutions per minute.
#[derive(Clone, Copy, Debug, Default)]
pub struct RateMeter {
    last: Option<Revolutions>,
    /// Measurements since the count last moved.
    unchanged: u8,
    rpm: Option<f32>,
}

impl RateMeter {
    /// Measurements without a new revolution before the rate drops to 0:
    /// sensors notify about once a second, and at 40 rpm a crank takes 1.5 s.
    pub const STALE: u8 = 3;

    pub fn update(&mut self, rev: Revolutions, counter_bits: u32) -> Option<f32> {
        let mask = if counter_bits >= 32 {
            u32::MAX
        } else {
            (1 << counter_bits) - 1
        };
        if let Some(last) = self.last {
            let revs = rev.count.wrapping_sub(last.count) & mask;
            let ticks = rev.event_time.wrapping_sub(last.event_time);
            if revs == 0 {
                self.unchanged = self.unchanged.saturating_add(1);
                if self.unchanged >= Self::STALE {
                    self.rpm = Some(0.0);
                }
                // Keep the old reference: the next revolution is timed from it.
                return self.rpm;
            }
            self.unchanged = 0;
            if ticks != 0 {
                self.rpm = Some(revs as f32 * 60.0 * rev.ticks_per_s as f32 / ticks as f32);
            }
        }
        self.last = Some(rev);
        self.rpm
    }
}

/// Seconds a sensor value is shown after its last notification.
pub const FRESH_S: u32 = 5;
/// Power is shown as the average over this many seconds.
pub const POWER_AVERAGE_S: u32 = 3;
/// Wheel circumference (mm) for speed sensors: a 700×28C tyre.
pub const WHEEL_MM: f32 = 2136.0;

/// What the ride screen shows from sensors; `None` when there is no fresh value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Readings {
    pub heart_rate_bpm: Option<u8>,
    pub power_w: Option<u16>,
    pub cadence_rpm: Option<u8>,
    pub speed_mps: Option<f32>,
}

/// The latest values of all connected sensors.
#[derive(Clone, Debug, Default)]
pub struct Sensors {
    heart_rate: Option<(u32, u16)>,
    power: [Option<(u32, u16)>; 8],
    power_at: usize,
    power_seen: Option<u32>,
    crank: RateMeter,
    crank_at: Option<u32>,
    wheel: RateMeter,
    wheel_at: Option<u32>,
}

impl Sensors {
    pub const fn new() -> Self {
        const METER: RateMeter = RateMeter {
            last: None,
            unchanged: 0,
            rpm: None,
        };
        Self {
            heart_rate: None,
            power: [None; 8],
            power_at: 0,
            power_seen: None,
            crank: METER,
            crank_at: None,
            wheel: METER,
            wheel_at: None,
        }
    }

    /// Takes a measurement received at `now_ms` (a monotonic clock).
    pub fn update(&mut self, m: &Measurement, now_ms: u32) {
        if let Some(bpm) = m.heart_rate_bpm {
            self.heart_rate = Some((now_ms, bpm));
        }
        if let Some(w) = m.power_w {
            self.power[self.power_at] = Some((now_ms, w.max(0) as u16));
            self.power_at = (self.power_at + 1) % self.power.len();
            self.power_seen = Some(now_ms);
        }
        if let Some(c) = m.crank {
            self.crank.update(c, 16);
            self.crank_at = Some(now_ms);
        }
        if let Some(w) = m.wheel {
            self.wheel.update(w, 32);
            self.wheel_at = Some(now_ms);
        }
    }

    pub fn readings(&self, now_ms: u32) -> Readings {
        let fresh = |at: Option<u32>| at.is_some_and(|t| now_ms.wrapping_sub(t) < FRESH_S * 1000);
        let power = fresh(self.power_seen).then(|| {
            let (sum, n) = self
                .power
                .iter()
                .flatten()
                .filter(|(t, _)| now_ms.wrapping_sub(*t) < POWER_AVERAGE_S * 1000)
                .fold((0u32, 0u32), |(s, n), (_, w)| (s + *w as u32, n + 1));
            (sum / n.max(1)) as u16
        });
        Readings {
            heart_rate_bpm: self
                .heart_rate
                .filter(|(t, _)| fresh(Some(*t)))
                .map(|(_, bpm)| bpm.min(255) as u8),
            power_w: power,
            cadence_rpm: fresh(self.crank_at)
                .then_some(self.crank.rpm)
                .flatten()
                .map(|rpm| (rpm + 0.5).min(255.0) as u8),
            speed_mps: fresh(self.wheel_at)
                .then_some(self.wheel.rpm)
                .flatten()
                .map(|rpm| rpm / 60.0 * WHEEL_MM / 1000.0),
        }
    }
}

/// A sensor's Bluetooth device address: the six bytes as sent over the
/// air (least significant first), and whether it is a random address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceAddress {
    pub bytes: [u8; 6],
    pub random: bool,
}

/// The sensors the rider uses, one per kind, kept on the card so the board
/// reconnects to them, and only them, after a restart.
///
/// The file is text, one sensor per line, e.g. `power random C0:3C:59:23:1C:5B`
/// (address written most significant byte first, as phones show it).
/// Lines starting with `#` and lines that do not parse are ignored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Paired(pub [Option<DeviceAddress>; 3]);

impl Paired {
    fn name(kind: Kind) -> &'static str {
        match kind {
            Kind::Power => "power",
            Kind::SpeedCadence => "speed_cadence",
            Kind::HeartRate => "heart_rate",
        }
    }

    pub fn parse(text: &str) -> Paired {
        let mut paired = Paired::default();
        for line in text.lines().map(str::trim) {
            if line.starts_with('#') {
                continue;
            }
            let mut words = line.split_whitespace();
            let (Some(kind), Some(kind_word), Some(addr), None) =
                (words.next(), words.next(), words.next(), words.next())
            else {
                continue;
            };
            let Some(kind) = Kind::ALL.into_iter().find(|k| Self::name(*k) == kind) else {
                continue;
            };
            let random = match kind_word {
                "random" => true,
                "public" => false,
                _ => continue,
            };
            let mut bytes = [0u8; 6];
            let mut parts = addr.split(':');
            let ok = (0..6).rev().all(|i| {
                parts
                    .next()
                    .filter(|p| p.len() == 2)
                    .and_then(|p| u8::from_str_radix(p, 16).ok())
                    .map(|b| bytes[i] = b)
                    .is_some()
            }) && parts.next().is_none();
            if ok {
                paired.0[kind.index()] = Some(DeviceAddress { bytes, random });
            }
        }
        paired
    }

    pub fn write(&self, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        out.write_str("# Ferrovelo sensors: delete a line (or the file) to pair another.\n")?;
        for kind in Kind::ALL {
            if let Some(a) = self.0[kind.index()] {
                let b = a.bytes;
                writeln!(
                    out,
                    "{} {} {:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                    Self::name(kind),
                    if a.random { "random" } else { "public" },
                    b[5],
                    b[4],
                    b[3],
                    b[2],
                    b[1],
                    b[0]
                )?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_sensors_round_trip_as_text() {
        extern crate std;
        let mut paired = Paired::default();
        paired.0[Kind::Power.index()] = Some(DeviceAddress {
            bytes: [0x5b, 0x1c, 0x23, 0x59, 0x3c, 0xc0],
            random: true,
        });
        paired.0[Kind::HeartRate.index()] = Some(DeviceAddress {
            bytes: [1, 2, 3, 4, 5, 6],
            random: false,
        });
        let mut text = std::string::String::new();
        paired.write(&mut text).unwrap();
        assert!(text.contains("power random C0:3C:59:23:1C:5B\n"));
        assert!(text.contains("heart_rate public 06:05:04:03:02:01\n"));
        assert_eq!(Paired::parse(&text), paired);
    }

    #[test]
    fn bad_sensor_lines_are_ignored() {
        let text = "power random C0:3C:59:23:1C\n\
                    cadence random C0:3C:59:23:1C:5B\n\
                    heart_rate other 00:00:00:00:00:01\n\
                    speed_cadence public 0G:00:00:00:00:01\n\
                    \r\n  speed_cadence  public  AA:BB:CC:DD:EE:FF  \r\n";
        let p = Paired::parse(text);
        assert_eq!(p.0[Kind::Power.index()], None);
        assert_eq!(p.0[Kind::HeartRate.index()], None);
        assert_eq!(
            p.0[Kind::SpeedCadence.index()].unwrap().bytes,
            [0xff, 0xee, 0xdd, 0xcc, 0xbb, 0xaa]
        );
    }

    #[test]
    fn advert_lists_sensor_services_and_name() {
        let data = [
            0x02, 0x01, 0x06, // flags
            0x05, 0x03, 0x0d, 0x18, 0x0f, 0x18, // HR, battery
            0x05, 0x09, b'H', b'R', b'M', b'1', // name
        ];
        let a = parse_advert(&data);
        assert!(a.offers(Kind::HeartRate));
        assert!(!a.offers(Kind::Power));
        assert_eq!(a.name, Some("HRM1"));
    }

    #[test]
    fn truncated_advert_keeps_what_was_read() {
        let data = [0x03, 0x02, 0x18, 0x18, 0x09, 0x09, b'x'];
        let a = parse_advert(&data);
        assert!(a.offers(Kind::Power));
        assert_eq!(a.name, None);
    }

    #[test]
    fn heart_rate_in_both_widths() {
        let m = parse_measurement(Kind::HeartRate, &[0x00, 142]).unwrap();
        assert_eq!(m.heart_rate_bpm, Some(142));
        let m = parse_measurement(Kind::HeartRate, &[0x01, 0x2c, 0x01]).unwrap();
        assert_eq!(m.heart_rate_bpm, Some(300));
        assert_eq!(parse_measurement(Kind::HeartRate, &[0x01, 0x2c]), None);
    }

    #[test]
    fn power_with_balance_and_crank_data() {
        // Flags: balance (bit 0) and crank data (bit 5).
        let data = [0x21, 0x00, 0xfa, 0x00, 50, 0x34, 0x12, 0x00, 0x04];
        let m = parse_measurement(Kind::Power, &data).unwrap();
        assert_eq!(m.power_w, Some(250));
        assert_eq!(
            m.crank,
            Some(Revolutions {
                count: 0x1234,
                event_time: 0x0400,
                ticks_per_s: 1024
            })
        );
        assert_eq!(m.wheel, None);
    }

    #[test]
    fn power_wheel_data_comes_before_crank_data() {
        // Flags: accumulated torque (bit 2), wheel (bit 4), crank (bit 5).
        let data = [
            0x34, 0x00, 0x64, 0x00, // 100 W
            0xaa, 0xbb, // torque
            0x10, 0x00, 0x00, 0x00, 0x00, 0x08, // wheel 16 revs at 1 s (2048 ticks)
            0x05, 0x00, 0x00, 0x04, // crank 5 revs at 1 s
        ];
        let m = parse_measurement(Kind::Power, &data).unwrap();
        assert_eq!(m.wheel.unwrap().count, 16);
        assert_eq!(m.wheel.unwrap().ticks_per_s, 2048);
        assert_eq!(m.crank.unwrap().count, 5);
    }

    #[test]
    fn speed_and_cadence_sensor() {
        let data = [0x03, 100, 0, 0, 0, 0x00, 0x08, 7, 0, 0x00, 0x0c];
        let m = parse_measurement(Kind::SpeedCadence, &data).unwrap();
        assert_eq!(m.wheel.unwrap().count, 100);
        assert_eq!(m.crank.unwrap().count, 7);
        // Cadence-only sensor.
        let m = parse_measurement(Kind::SpeedCadence, &[0x02, 7, 0, 0x00, 0x0c]).unwrap();
        assert_eq!(m.wheel, None);
        assert_eq!(m.crank.unwrap().event_time, 0x0c00);
    }

    fn rev(count: u32, event_time: u16) -> Revolutions {
        Revolutions {
            count,
            event_time,
            ticks_per_s: 1024,
        }
    }

    #[test]
    fn rate_from_counts_with_wraparound() {
        let mut m = RateMeter::default();
        assert_eq!(m.update(rev(65534, 65000), 16), None);
        // 3 revolutions in 2 s, both counters wrapping: 90 rpm.
        let rpm = m.update(rev(1, 65000u16.wrapping_add(2048)), 16).unwrap();
        assert!((rpm - 90.0).abs() < 0.01, "{rpm}");
    }

    #[test]
    fn rate_drops_to_zero_when_the_count_stops() {
        let mut m = RateMeter::default();
        m.update(rev(10, 0), 16);
        m.update(rev(11, 1024), 16);
        assert_eq!(m.update(rev(11, 1024), 16), Some(60.0));
        assert_eq!(m.update(rev(11, 1024), 16), Some(60.0));
        assert_eq!(m.update(rev(11, 1024), 16), Some(0.0));
        // Pedalling again is timed from the last revolution.
        let rpm = m.update(rev(12, 1024 + 512), 16).unwrap();
        assert!((rpm - 120.0).abs() < 0.01);
    }

    #[test]
    fn readings_average_power_and_expire() {
        let mut s = Sensors::new();
        let power = |w| Measurement {
            power_w: Some(w),
            ..Default::default()
        };
        s.update(&power(100), 0);
        assert_eq!(s.readings(500).power_w, Some(100));
        s.update(&power(200), 1000);
        s.update(&power(300), 2000);
        s.update(&power(400), 3000);
        // At 3.5 s the samples from 1, 2 and 3 s count.
        assert_eq!(s.readings(3500).power_w, Some(300));
        assert_eq!(s.readings(3000 + FRESH_S * 1000).power_w, None);
        assert_eq!(s.readings(3500).heart_rate_bpm, None);
    }

    #[test]
    fn readings_cadence_and_wheel_speed() {
        let mut s = Sensors::new();
        let both = |wheel, crank, t| Measurement {
            wheel: Some(rev(wheel, t)),
            crank: Some(rev(crank, t)),
            ..Default::default()
        };
        s.update(&both(0, 0, 0), 0);
        s.update(&both(5, 2, 2048), 2000);
        let r = s.readings(2000);
        assert_eq!(r.cadence_rpm, Some(60));
        // 2.5 wheel revolutions a second.
        let expected = 2.5 * WHEEL_MM / 1000.0;
        assert!((r.speed_mps.unwrap() - expected).abs() < 0.01);
    }
}
