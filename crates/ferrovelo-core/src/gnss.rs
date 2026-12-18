//! NMEA 0183 parsing for the GNSS module (u-blox MIA-M10Q or Quectel L76K).
//!
//! Both modules emit NMEA by default, so this works with either. Only the
//! sentences a bike computer needs are parsed: RMC (position, speed, course,
//! date and time), GGA (fix quality, satellites, altitude) and GSA (2D/3D, DOP).
//! The talker ID is ignored, so `$GPRMC`, `$GNRMC` etc. all work.

use crate::geo::LatLon;

/// Longest valid NMEA sentence including `$` and `*hh`, per the standard.
pub const MAX_SENTENCE: usize = 82;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FixKind {
    #[default]
    None,
    Fix2d,
    Fix3d,
}

/// UTC date and time from the receiver.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct UtcTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub millis: u16,
}

/// The receiver's latest view of the world, assembled from several sentences.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Fix {
    pub kind: FixKind,
    pub position: Option<LatLon>,
    /// Speed over ground in m/s.
    pub speed_mps: Option<f32>,
    /// Course over ground in degrees from true north. Only meaningful while moving.
    pub course_deg: Option<f32>,
    /// Altitude above mean sea level in metres.
    pub altitude_m: Option<f32>,
    pub satellites: u8,
    pub hdop: Option<f32>,
    pub time: Option<UtcTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Missing `$`, `*` or bad hex in the checksum.
    Malformed,
    Checksum,
    /// A field that must be numeric was not.
    Field,
}

/// Which sentence updated the fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sentence {
    Rmc,
    Gga,
    Gsa,
    /// Valid but not one we use.
    Other,
}

impl Fix {
    /// Applies one sentence (without trailing CR/LF) to the fix.
    pub fn update(&mut self, sentence: &str) -> Result<Sentence, Error> {
        let body = verify(sentence)?;
        let mut fields = body.split(',');
        let kind = fields.next().ok_or(Error::Malformed)?;
        if kind.len() < 5 {
            return Ok(Sentence::Other);
        }
        let f: heapless_fields::Fields = heapless_fields::Fields::collect(fields);
        match &kind[kind.len() - 3..] {
            "RMC" => self.rmc(&f).map(|_| Sentence::Rmc),
            "GGA" => self.gga(&f).map(|_| Sentence::Gga),
            "GSA" => self.gsa(&f).map(|_| Sentence::Gsa),
            _ => Ok(Sentence::Other),
        }
    }

    // $xxRMC,hhmmss.ss,A,llll.ll,a,yyyyy.yy,a,x.x,x.x,ddmmyy,x.x,a,m*hh
    fn rmc(&mut self, f: &heapless_fields::Fields) -> Result<(), Error> {
        let valid = f.get(1) == "A";
        let mut time = parse_time(f.get(0))?;
        if let (Some(t), Some(date)) = (time.as_mut(), parse_date(f.get(8))?) {
            (t.day, t.month, t.year) = date;
        }
        self.time = time.filter(|t| t.year != 0).or(self.time);
        if !valid {
            self.kind = FixKind::None;
            self.position = None;
            self.speed_mps = None;
            self.course_deg = None;
            return Ok(());
        }
        self.position = parse_position(f.get(2), f.get(3), f.get(4), f.get(5))?;
        self.speed_mps = parse_f32(f.get(6))?.map(|knots| knots * 0.514_444);
        self.course_deg = parse_f32(f.get(7))?;
        if self.kind == FixKind::None {
            self.kind = FixKind::Fix2d; // GSA refines this
        }
        Ok(())
    }

    // $xxGGA,hhmmss.ss,llll.ll,a,yyyyy.yy,a,q,ss,y.y,x.x,M,x.x,M,x.x,xxxx*hh
    fn gga(&mut self, f: &heapless_fields::Fields) -> Result<(), Error> {
        let quality = parse_u32(f.get(5))?.unwrap_or(0);
        self.satellites = parse_u32(f.get(6))?.unwrap_or(0).min(255) as u8;
        self.hdop = parse_f32(f.get(7))?;
        if quality == 0 {
            self.kind = FixKind::None;
            return Ok(());
        }
        self.position = parse_position(f.get(1), f.get(2), f.get(3), f.get(4))?.or(self.position);
        self.altitude_m = parse_f32(f.get(8))?;
        Ok(())
    }

    // $xxGSA,a,x,xx,xx,...,pdop,hdop,vdop*hh
    fn gsa(&mut self, f: &heapless_fields::Fields) -> Result<(), Error> {
        self.kind = match f.get(1) {
            "2" => FixKind::Fix2d,
            "3" => FixKind::Fix3d,
            _ => FixKind::None,
        };
        if let Some(hdop) = parse_f32(f.get(15))? {
            self.hdop = Some(hdop);
        }
        Ok(())
    }
}

/// Checks `$...*hh` framing and the XOR checksum, returning the body.
pub fn verify(sentence: &str) -> Result<&str, Error> {
    let s = sentence.trim_end_matches(['\r', '\n']);
    let s = s.strip_prefix('$').ok_or(Error::Malformed)?;
    let (body, sum) = s.rsplit_once('*').ok_or(Error::Malformed)?;
    let expected = u8::from_str_radix(sum, 16).map_err(|_| Error::Malformed)?;
    let actual = body.bytes().fold(0u8, |acc, b| acc ^ b);
    if sum.len() != 2 {
        return Err(Error::Malformed);
    }
    if actual != expected {
        return Err(Error::Checksum);
    }
    Ok(body)
}

fn parse_f32(s: &str) -> Result<Option<f32>, Error> {
    if s.is_empty() {
        return Ok(None);
    }
    s.parse().map(Some).map_err(|_| Error::Field)
}

fn parse_u32(s: &str) -> Result<Option<u32>, Error> {
    if s.is_empty() {
        return Ok(None);
    }
    s.parse().map(Some).map_err(|_| Error::Field)
}

fn digits2(s: &str, at: usize) -> Result<u8, Error> {
    s.get(at..at + 2)
        .and_then(|d| d.parse().ok())
        .ok_or(Error::Field)
}

/// `hhmmss[.sss]`
fn parse_time(s: &str) -> Result<Option<UtcTime>, Error> {
    if s.is_empty() {
        return Ok(None);
    }
    let millis = match s.get(6..) {
        Some(frac) if frac.len() > 1 => {
            let frac = &frac[1..];
            let mut ms: u16 = 0;
            for (i, c) in frac.bytes().take(3).enumerate() {
                if !c.is_ascii_digit() {
                    return Err(Error::Field);
                }
                ms += (c - b'0') as u16 * [100, 10, 1][i];
            }
            ms
        }
        _ => 0,
    };
    Ok(Some(UtcTime {
        hour: digits2(s, 0)?,
        minute: digits2(s, 2)?,
        second: digits2(s, 4)?,
        millis,
        ..Default::default()
    }))
}

/// `ddmmyy` → (day, month, year)
fn parse_date(s: &str) -> Result<Option<(u8, u8, u16)>, Error> {
    if s.is_empty() {
        return Ok(None);
    }
    Ok(Some((
        digits2(s, 0)?,
        digits2(s, 2)?,
        2000 + digits2(s, 4)? as u16,
    )))
}

/// `ddmm.mmmm`,`N|S`,`dddmm.mmmm`,`E|W`. Parsed in integer arithmetic so no
/// precision is lost on the way to degrees × 10⁷.
fn parse_position(lat: &str, ns: &str, lon: &str, ew: &str) -> Result<Option<LatLon>, Error> {
    if lat.is_empty() || lon.is_empty() {
        return Ok(None);
    }
    let lat = parse_coord(lat, 2)? * if ns == "S" { -1 } else { 1 };
    let lon = parse_coord(lon, 3)? * if ew == "W" { -1 } else { 1 };
    Ok(Some(LatLon::from_e7(lat, lon)))
}

fn parse_coord(s: &str, degree_digits: usize) -> Result<i32, Error> {
    let degrees: i64 = s
        .get(..degree_digits)
        .and_then(|d| d.parse().ok())
        .ok_or(Error::Field)?;
    let minutes = s.get(degree_digits..).ok_or(Error::Field)?;
    let (whole, frac) = minutes.split_once('.').unwrap_or((minutes, ""));
    let whole: i64 = whole.parse().map_err(|_| Error::Field)?;
    // Minutes as fixed point with 7 decimals.
    let mut frac_e7: i64 = 0;
    let mut scale = 1_000_000;
    for c in frac.bytes().take(7) {
        if !c.is_ascii_digit() {
            return Err(Error::Field);
        }
        frac_e7 += (c - b'0') as i64 * scale;
        scale /= 10;
    }
    let minutes_e7 = whole * 10_000_000 + frac_e7;
    Ok((degrees * 10_000_000 + (minutes_e7 + 30) / 60) as i32)
}

/// Accumulates bytes from the UART into complete sentences.
pub struct LineBuffer {
    buf: [u8; MAX_SENTENCE + 2],
    len: usize,
    overflow: bool,
}

impl Default for LineBuffer {
    fn default() -> Self {
        Self {
            buf: [0; MAX_SENTENCE + 2],
            len: 0,
            overflow: false,
        }
    }
}

impl LineBuffer {
    /// Feeds one byte. Returns a complete sentence when one ends.
    pub fn push(&mut self, byte: u8) -> Option<&str> {
        match byte {
            b'$' => {
                self.buf[0] = b'$';
                self.len = 1;
                self.overflow = false;
                None
            }
            b'\n' | b'\r' => {
                let line = (!self.overflow && self.len > 1)
                    .then(|| core::str::from_utf8(&self.buf[..self.len]).ok());
                self.len = 0;
                line.flatten()
            }
            _ if self.len == 0 => None, // between sentences
            _ if self.len < self.buf.len() => {
                self.buf[self.len] = byte;
                self.len += 1;
                None
            }
            _ => {
                self.overflow = true;
                None
            }
        }
    }
}

/// Fixed-capacity field splitting without an allocator.
mod heapless_fields {
    const MAX_FIELDS: usize = 20;

    pub struct Fields<'a> {
        items: [&'a str; MAX_FIELDS],
        len: usize,
    }

    impl<'a> Fields<'a> {
        pub fn collect(iter: impl Iterator<Item = &'a str>) -> Self {
            let mut f = Fields {
                items: [""; MAX_FIELDS],
                len: 0,
            };
            for item in iter.take(MAX_FIELDS) {
                f.items[f.len] = item;
                f.len += 1;
            }
            f
        }

        /// The field at `i`, or empty when absent.
        pub fn get(&self, i: usize) -> &'a str {
            if i < self.len { self.items[i] } else { "" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Appends the correct checksum to `$body`.
    fn sentence(body: &str) -> heapless_string::S {
        let sum = body.bytes().fold(0u8, |a, b| a ^ b);
        heapless_string::S::from_fmt(format_args!("${body}*{sum:02X}"))
    }

    mod heapless_string {
        use core::fmt::Write;
        pub struct S(crate::ui::StrBuf<96>);
        impl S {
            pub fn from_fmt(args: core::fmt::Arguments) -> Self {
                let mut b = crate::ui::StrBuf::default();
                b.write_fmt(args).unwrap();
                S(b)
            }
            pub fn as_str(&self) -> &str {
                self.0.as_str()
            }
        }
    }

    #[test]
    fn checksum() {
        // Classic example from the NMEA documentation.
        let s = "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47";
        assert!(verify(s).is_ok());
        assert_eq!(verify("$GPGGA,123519*00"), Err(Error::Checksum));
        assert_eq!(verify("GPGGA,123519*47"), Err(Error::Malformed));
    }

    #[test]
    fn gga_position_altitude_satellites() {
        let mut fix = Fix::default();
        let s = "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47";
        assert_eq!(fix.update(s), Ok(Sentence::Gga));
        // 48°07.038' = 48.1173°, 11°31.000' = 11.516667°
        assert_eq!(
            fix.position,
            Some(LatLon::from_e7(481_173_000, 115_166_667))
        );
        assert_eq!(fix.altitude_m, Some(545.4));
        assert_eq!(fix.satellites, 8);
        assert_eq!(fix.hdop, Some(0.9));
    }

    #[test]
    fn rmc_speed_course_time_southwest() {
        let mut fix = Fix::default();
        let s = sentence("GNRMC,081836.25,A,3751.6500,S,14507.3600,W,10.0,360.0,130998,011.3,E,A");
        assert_eq!(fix.update(s.as_str()), Ok(Sentence::Rmc));
        let p = fix.position.unwrap();
        assert_eq!(p.lat_e7, -378_608_333);
        assert_eq!(p.lon_e7, -1_451_226_667);
        assert!((fix.speed_mps.unwrap() - 5.144_44).abs() < 1e-4);
        assert_eq!(fix.course_deg, Some(360.0));
        assert_eq!(
            fix.time,
            Some(UtcTime {
                year: 2098,
                month: 9,
                day: 13,
                hour: 8,
                minute: 18,
                second: 36,
                millis: 250
            })
        );
        assert_eq!(fix.kind, FixKind::Fix2d);
    }

    #[test]
    fn rmc_void_clears_motion() {
        let mut fix = Fix::default();
        fix.update(sentence("GNRMC,081836,A,4807.038,N,01131.000,E,5.0,90.0,180926,,,A").as_str())
            .unwrap();
        fix.update(sentence("GNRMC,081837,V,,,,,,,180926,,,N").as_str())
            .unwrap();
        assert_eq!(fix.kind, FixKind::None);
        assert_eq!(fix.position, None);
        assert_eq!(fix.speed_mps, None);
        assert_eq!(fix.time.unwrap().second, 37);
    }

    #[test]
    fn gsa_sets_3d() {
        let mut fix = Fix::default();
        let s = sentence("GNGSA,A,3,04,05,,09,12,,,24,,,,,2.5,1.3,2.1,1");
        assert_eq!(fix.update(s.as_str()), Ok(Sentence::Gsa));
        assert_eq!(fix.kind, FixKind::Fix3d);
        assert_eq!(fix.hdop, Some(1.3));
    }

    #[test]
    fn line_buffer_splits_and_resyncs() {
        let mut lb = LineBuffer::default();
        let mut got = 0;
        for &b in b"noise$GPGGA,1*00\r\n$GPRMC,2*00\r\n" {
            if let Some(line) = lb.push(b) {
                assert!(line.starts_with("$GP"));
                got += 1;
            }
        }
        assert_eq!(got, 2);
        // Overlong garbage is dropped, not split into a fake sentence.
        let mut lb = LineBuffer::default();
        lb.push(b'$');
        for _ in 0..200 {
            assert!(lb.push(b'A').is_none());
        }
        assert!(lb.push(b'\n').is_none());
    }
}
