//! Ride recording: statistics, when to log a point, and the GPX format.
//!
//! [`Recorder`] is fed every GNSS fix. It starts a ride the first time the
//! bike moves, keeps the ride statistics, and says which fixes belong in
//! the track log. Writing the log is up to the caller: [`gpx`] formats the
//! header, points and footer, so the file can be kept valid at all times by
//! rewriting the footer after each batch of points.

use core::fmt::{self, Write};

use crate::geo::LatLon;
use crate::gnss::{Fix, FixKind, UtcTime};
use crate::time::unix_seconds;

/// At or above this speed (m/s) the bike counts as moving: distance and
/// moving time accumulate. 1 m/s is 3.6 km/h, slower than any riding.
pub const MOVING_MPS: f32 = 1.0;
/// The ride starts at the first fix this fast (5.4 km/h), so a computer
/// lying on a desk never starts one.
pub const START_MPS: f32 = 1.5;
/// While stopped, one point every this many seconds keeps the elapsed
/// time in the track without filling it with jitter.
pub const STOPPED_INTERVAL_S: i64 = 30;
/// Climbs smaller than this (m) are GNSS altitude noise.
pub const ASCENT_HYSTERESIS_M: f32 = 4.0;
/// Fixes with a worse horizontal dilution of precision are ignored.
pub const MAX_HDOP: f32 = 5.0;
/// Speeds above this (m/s, 108 km/h) are glitches, not riding.
const MAX_PLAUSIBLE_MPS: f32 = 30.0;
/// A gap longer than this (s) between fixes does not count as riding time.
const MAX_STEP_S: i64 = 10;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RideStats {
    pub distance_m: f64,
    pub moving_s: u32,
    pub elapsed_s: u32,
    pub max_speed_mps: f32,
    pub ascent_m: f32,
}

impl RideStats {
    /// Average speed while moving, in m/s.
    pub fn average_mps(&self) -> f32 {
        if self.moving_s == 0 {
            0.0
        } else {
            (self.distance_m / self.moving_s as f64) as f32
        }
    }
}

/// What the caller should do with a fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Log {
    /// Nothing to write.
    Skip,
    /// The ride starts with this fix: open a new log, write the header,
    /// then this point.
    Start,
    /// Append this fix as a point.
    Point,
}

/// A fix fit for recording: position, time and acceptable precision.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub pos: LatLon,
    pub time: UtcTime,
    pub speed_mps: f32,
    pub altitude_m: Option<f32>,
}

impl Sample {
    pub fn from_fix(fix: &Fix) -> Option<Sample> {
        if fix.kind == FixKind::None || fix.hdop.is_some_and(|h| h > MAX_HDOP) {
            return None;
        }
        Some(Sample {
            pos: fix.position?,
            time: fix.time?,
            speed_mps: fix.speed_mps.unwrap_or(0.0),
            altitude_m: if fix.kind == FixKind::Fix3d {
                fix.altitude_m
            } else {
                None
            },
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Recorder {
    stats: RideStats,
    /// Unix time of the ride's first point; `None` before the ride starts.
    started: Option<i64>,
    last_time: Option<i64>,
    last_pos: Option<LatLon>,
    last_logged: Option<i64>,
    altitude_ref: Option<f32>,
    /// Start with the next fix, moving or not.
    armed: bool,
}

impl Recorder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stats(&self) -> &RideStats {
        &self.stats
    }

    /// Start the ride with the next fix instead of waiting to ride off.
    pub fn arm(&mut self) {
        self.armed = true;
    }

    /// Whether a ride is being recorded.
    pub fn recording(&self) -> bool {
        self.started.is_some()
    }

    /// Takes the next fix. Fixes must come in time order; repeats of the
    /// same second are skipped.
    pub fn update(&mut self, s: &Sample) -> Log {
        let now = unix_seconds(&s.time);
        if self.last_time.is_some_and(|t| now <= t) {
            return Log::Skip;
        }
        let speed = if s.speed_mps <= MAX_PLAUSIBLE_MPS {
            s.speed_mps
        } else {
            0.0
        };
        let Some(start) = self.started else {
            if speed < START_MPS && !self.armed {
                return Log::Skip;
            }
            self.started = Some(now);
            self.last_time = Some(now);
            self.last_pos = Some(s.pos);
            self.last_logged = Some(now);
            self.altitude_ref = s.altitude_m;
            self.stats.max_speed_mps = speed;
            return Log::Start;
        };

        let step = now - self.last_time.unwrap_or(now);
        let moving = speed >= MOVING_MPS;
        if moving && step <= MAX_STEP_S {
            self.stats.moving_s += step as u32;
            if let Some(last) = self.last_pos {
                self.stats.distance_m += last.distance_m(s.pos) as f64;
            }
        }
        // Always move the reference on, so that jitter while stopped never
        // adds up into distance.
        self.last_pos = Some(s.pos);
        self.last_time = Some(now);
        self.stats.elapsed_s = (now - start) as u32;
        self.stats.max_speed_mps = self.stats.max_speed_mps.max(speed);
        if let Some(alt) = s.altitude_m {
            match self.altitude_ref {
                Some(r) if alt > r + ASCENT_HYSTERESIS_M => {
                    self.stats.ascent_m += alt - r;
                    self.altitude_ref = Some(alt);
                }
                Some(r) if alt < r - ASCENT_HYSTERESIS_M => self.altitude_ref = Some(alt),
                Some(_) => {}
                None => self.altitude_ref = Some(alt),
            }
        }

        let due = moving
            || self
                .last_logged
                .is_none_or(|t| now - t >= STOPPED_INTERVAL_S);
        if due {
            self.last_logged = Some(now);
            Log::Point
        } else {
            Log::Skip
        }
    }
}

/// 8.3 file stem for the `n`th ride on the day of `t`: `YYMMDDnn`.
pub fn file_stem(t: &UtcTime, n: u8) -> crate::ui::StrBuf<8> {
    let mut s = crate::ui::StrBuf::default();
    let _ = write!(
        s,
        "{:02}{:02}{:02}{:02}",
        t.year % 100,
        t.month,
        t.day,
        n % 100
    );
    s
}

/// GPX 1.1 output.
pub mod gpx {
    use super::*;
    use crate::sensors::Readings;

    /// Closes the document. Write it after every batch of points, and seek
    /// back over it ([`FOOTER.len()`](str::len)) before the next batch.
    pub const FOOTER: &str = "</trkseg></trk></gpx>\n";

    pub fn header(out: &mut impl Write, start: &UtcTime) -> fmt::Result {
        out.write_str(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <gpx version=\"1.1\" creator=\"Ferrovelo\" \
             xmlns=\"http://www.topografix.com/GPX/1/1\" \
             xmlns:gpxtpx=\"http://www.garmin.com/xmlschemas/TrackPointExtension/v1\">\n\
             <metadata><time>",
        )?;
        time(out, start)?;
        write!(
            out,
            "</time></metadata>\n<trk><name>Ride {}-{:02}-{:02}</name><type>cycling</type><trkseg>\n",
            start.year, start.month, start.day
        )
    }

    /// A track point, with the sensor values in the extensions that
    /// training sites read: Garmin's track point extension for heart rate
    /// and cadence, and a plain `power` element.
    pub fn point(out: &mut impl Write, s: &Sample, sensors: &Readings) -> fmt::Result {
        out.write_str("<trkpt lat=\"")?;
        degrees(out, s.pos.lat_e7)?;
        out.write_str("\" lon=\"")?;
        degrees(out, s.pos.lon_e7)?;
        out.write_str("\">")?;
        if let Some(ele) = s.altitude_m {
            // Tenths of a metre, rounded, without float formatting.
            let dm = libm::roundf(ele * 10.0) as i32;
            let sign = if dm < 0 { "-" } else { "" };
            let dm = dm.unsigned_abs();
            write!(out, "<ele>{sign}{}.{}</ele>", dm / 10, dm % 10)?;
        }
        out.write_str("<time>")?;
        time(out, &s.time)?;
        out.write_str("</time>")?;
        let Readings {
            heart_rate_bpm: hr,
            cadence_rpm: cad,
            power_w: power,
            ..
        } = *sensors;
        if hr.is_some() || cad.is_some() || power.is_some() {
            out.write_str("<extensions>")?;
            if let Some(w) = power {
                write!(out, "<power>{w}</power>")?;
            }
            if hr.is_some() || cad.is_some() {
                out.write_str("<gpxtpx:TrackPointExtension>")?;
                if let Some(bpm) = hr {
                    write!(out, "<gpxtpx:hr>{bpm}</gpxtpx:hr>")?;
                }
                if let Some(rpm) = cad {
                    write!(out, "<gpxtpx:cad>{rpm}</gpxtpx:cad>")?;
                }
                out.write_str("</gpxtpx:TrackPointExtension>")?;
            }
            out.write_str("</extensions>")?;
        }
        out.write_str("</trkpt>\n")
    }

    /// Exact decimal degrees from a 1e-7 degree integer.
    fn degrees(out: &mut impl Write, e7: i32) -> fmt::Result {
        let sign = if e7 < 0 { "-" } else { "" };
        let v = e7.unsigned_abs();
        write!(out, "{sign}{}.{:07}", v / 10_000_000, v % 10_000_000)
    }

    fn time(out: &mut impl Write, t: &UtcTime) -> fmt::Result {
        write!(
            out,
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        )
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use std::string::String;

    fn t(h: u8, m: u8, s: u8) -> UtcTime {
        UtcTime {
            year: 2026,
            month: 12,
            day: 18,
            hour: h,
            minute: m,
            second: s,
            millis: 0,
        }
    }

    fn sample(secs: u32, lat_e7: i32, speed: f32, alt: Option<f32>) -> Sample {
        Sample {
            pos: LatLon {
                lat_e7,
                lon_e7: 95_200_000,
            },
            time: t(10, (secs / 60) as u8, (secs % 60) as u8),
            speed_mps: speed,
            altitude_m: alt,
        }
    }

    /// 1e-7 degrees of latitude in metres, about 0.0111.
    const M_PER_E7: f64 = 0.011_119_5;

    #[test]
    fn waits_for_movement_then_starts() {
        let mut r = Recorder::new();
        assert_eq!(r.update(&sample(0, 471_400_000, 0.3, None)), Log::Skip);
        assert_eq!(r.update(&sample(1, 471_400_000, 1.2, None)), Log::Skip);
        assert!(!r.recording());
        assert_eq!(r.update(&sample(2, 471_400_000, 4.0, None)), Log::Start);
        assert!(r.recording());
        assert_eq!(r.update(&sample(3, 471_403_600, 4.0, None)), Log::Point);
    }

    #[test]
    fn distance_and_moving_time_while_riding() {
        let mut r = Recorder::new();
        // 60 s at 5 m/s due north: 450 e7 steps ≈ 5.0 m per second.
        for s in 0..=60 {
            r.update(&sample(s, 471_400_000 + 450 * s as i32, 5.0, None));
        }
        let st = r.stats();
        assert_eq!(st.moving_s, 60);
        assert_eq!(st.elapsed_s, 60);
        let expected = 60.0 * 450.0 * M_PER_E7;
        assert!((st.distance_m - expected).abs() < 1.0, "{}", st.distance_m);
        assert!((st.average_mps() - 5.0).abs() < 0.05);
    }

    #[test]
    fn jitter_while_stopped_adds_nothing_and_logs_sparsely() {
        let mut r = Recorder::new();
        r.update(&sample(0, 471_400_000, 5.0, None));
        let mut points = 0;
        for s in 1..=120 {
            // ±3 m of position noise at walking-speed noise below MOVING_MPS.
            let jitter = if s % 2 == 0 { 270 } else { -270 };
            if r.update(&sample(s, 471_400_000 + jitter, 0.4, None)) == Log::Point {
                points += 1;
            }
        }
        assert_eq!(r.stats().distance_m, 0.0);
        assert_eq!(r.stats().moving_s, 0);
        assert_eq!(r.stats().elapsed_s, 120);
        assert_eq!(points, 120 / STOPPED_INTERVAL_S as usize);
    }

    #[test]
    fn ascent_ignores_noise_but_counts_climbs() {
        let mut r = Recorder::new();
        r.update(&sample(0, 471_400_000, 5.0, Some(450.0)));
        // ±2 m noise around 450 m: no ascent.
        for s in 1..20 {
            let alt = 450.0 + if s % 2 == 0 { 2.0 } else { -2.0 };
            r.update(&sample(s, 471_400_000 + 450 * s as i32, 5.0, Some(alt)));
        }
        assert_eq!(r.stats().ascent_m, 0.0);
        // Then a steady climb of 30 m.
        for s in 20..50 {
            let alt = 450.0 + (s - 20) as f32;
            r.update(&sample(s, 471_400_000 + 450 * s as i32, 5.0, Some(alt)));
        }
        let a = r.stats().ascent_m;
        assert!((25.0..=31.0).contains(&a), "{a}");
    }

    #[test]
    fn glitches_and_gaps_are_not_riding() {
        let mut r = Recorder::new();
        r.update(&sample(0, 471_400_000, 5.0, None));
        r.update(&sample(1, 471_400_450, 90.0, None));
        assert_eq!(r.stats().max_speed_mps, 5.0);
        assert_eq!(r.stats().moving_s, 0, "a glitch counts as stopped");
        // A 5 minute gap (tunnel): elapsed time grows, moving time does not.
        r.update(&sample(301, 471_500_000, 5.0, None));
        assert_eq!(r.stats().moving_s, 0);
        assert_eq!(r.stats().elapsed_s, 301);
        // Same second again: skipped.
        assert_eq!(r.update(&sample(301, 471_500_000, 5.0, None)), Log::Skip);
    }

    #[test]
    fn sample_needs_a_usable_fix() {
        let good = Fix {
            kind: FixKind::Fix3d,
            position: Some(LatLon {
                lat_e7: 1,
                lon_e7: 2,
            }),
            speed_mps: Some(3.0),
            altitude_m: Some(400.0),
            hdop: Some(1.2),
            time: Some(t(10, 0, 0)),
            ..Default::default()
        };
        assert!(Sample::from_fix(&good).is_some());
        assert!(
            Sample::from_fix(&Fix {
                kind: FixKind::None,
                ..good
            })
            .is_none()
        );
        assert!(
            Sample::from_fix(&Fix {
                hdop: Some(9.0),
                ..good
            })
            .is_none()
        );
        assert!(Sample::from_fix(&Fix { time: None, ..good }).is_none());
        let flat = Sample::from_fix(&Fix {
            kind: FixKind::Fix2d,
            ..good
        })
        .unwrap();
        assert_eq!(flat.altitude_m, None, "2D fixes have no altitude");
    }

    #[test]
    fn gpx_output_is_exact() {
        use crate::sensors::Readings;
        let mut out = String::new();
        gpx::header(&mut out, &t(9, 5, 0)).unwrap();
        let s = Sample {
            pos: LatLon {
                lat_e7: 471_410_123,
                lon_e7: -5_210_007,
            },
            time: t(9, 5, 7),
            speed_mps: 4.0,
            altitude_m: Some(-1.26),
        };
        gpx::point(&mut out, &s, &Readings::default()).unwrap();
        let sensors = Readings {
            heart_rate_bpm: Some(141),
            power_w: Some(230),
            cadence_rpm: Some(87),
            speed_mps: None,
        };
        gpx::point(&mut out, &s, &sensors).unwrap();
        out.push_str(gpx::FOOTER);
        assert!(out.starts_with("<?xml"));
        assert!(out.contains("<time>2026-12-18T09:05:00Z</time></metadata>"));
        assert!(out.contains("<name>Ride 2026-12-18</name>"));
        assert!(out.contains(
            "<trkpt lat=\"47.1410123\" lon=\"-0.5210007\"><ele>-1.3</ele>\
             <time>2026-12-18T09:05:07Z</time></trkpt>"
        ));
        assert!(out.contains(
            "<time>2026-12-18T09:05:07Z</time><extensions><power>230</power>\
             <gpxtpx:TrackPointExtension><gpxtpx:hr>141</gpxtpx:hr><gpxtpx:cad>87</gpxtpx:cad>\
             </gpxtpx:TrackPointExtension></extensions></trkpt>"
        ));
        assert!(out.ends_with("</trkseg></trk></gpx>\n"));
    }

    #[test]
    fn file_stems_are_8_3() {
        assert_eq!(file_stem(&t(9, 0, 0), 1).as_str(), "26121801");
        assert_eq!(file_stem(&t(9, 0, 0), 42).as_str(), "26121842");
    }
}
