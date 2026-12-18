//! A small, forgiving GPX reader.
//!
//! It only extracts what route following needs: the first `<name>`, and the
//! points of all `<trkpt>` (preferred) or `<rtept>` elements with their
//! `lat`/`lon` attributes and optional `<ele>`. It works on the raw bytes
//! without building a document tree, so a 10 MB GPX file costs no more
//! memory than its points.

use alloc::string::String;
use alloc::vec::Vec;

use ferrovelo_core::geo::LatLon;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpxPoint {
    pub pos: LatLon,
    pub ele_m: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gpx {
    pub name: Option<String>,
    pub points: Vec<GpxPoint>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No track or route points in the file.
    NoPoints,
    /// A point without valid `lat`/`lon`.
    BadPoint { offset: usize },
}

pub fn parse(xml: &[u8]) -> Result<Gpx, Error> {
    let name = find_name(xml);
    let mut points = points_of(xml, b"trkpt")?;
    if points.is_empty() {
        points = points_of(xml, b"rtept")?;
    }
    if points.is_empty() {
        return Err(Error::NoPoints);
    }
    Ok(Gpx { name, points })
}

fn points_of(xml: &[u8], tag: &[u8]) -> Result<Vec<GpxPoint>, Error> {
    let mut points = Vec::new();
    let mut at = 0;
    while let Some(start) = find_tag(xml, at, tag) {
        let open_end = find(xml, start, b">").ok_or(Error::BadPoint { offset: start })?;
        let attrs = &xml[start..open_end];
        let lat = attr(attrs, b"lat").ok_or(Error::BadPoint { offset: start })?;
        let lon = attr(attrs, b"lon").ok_or(Error::BadPoint { offset: start })?;
        let self_closing = xml[open_end - 1] == b'/';
        let (body_end, next) = if self_closing {
            (open_end, open_end + 1)
        } else {
            let close = find_close(xml, open_end, tag).unwrap_or(xml.len());
            (close, close)
        };
        let ele_m = element_text(&xml[open_end..body_end], b"ele")
            .and_then(parse_f64)
            .map(|e| e as f32);
        points.push(GpxPoint {
            pos: LatLon::from_degrees(lat, lon),
            ele_m,
        });
        at = next;
    }
    Ok(points)
}

fn find_name(xml: &[u8]) -> Option<String> {
    let text = element_text(xml, b"name")?;
    let s = core::str::from_utf8(text).ok()?.trim();
    let s = s
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
        .unwrap_or(s);
    (!s.is_empty()).then(|| unescape(s))
}

/// Position of `<tag` (followed by whitespace, `>` or `/`), with or without a namespace prefix.
fn find_tag(xml: &[u8], from: usize, tag: &[u8]) -> Option<usize> {
    let mut i = from;
    while let Some(lt) = find(xml, i, b"<") {
        let name_start = lt + 1;
        let mut name_end = name_start;
        while name_end < xml.len()
            && !matches!(xml[name_end], b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/')
        {
            name_end += 1;
        }
        let name = &xml[name_start..name_end];
        let local = name.rsplit(|&b| b == b':').next().unwrap_or(name);
        if local == tag {
            return Some(lt);
        }
        i = name_end.max(lt + 1);
    }
    None
}

fn find_close(xml: &[u8], from: usize, tag: &[u8]) -> Option<usize> {
    let mut i = from;
    while let Some(lt) = find(xml, i, b"</") {
        let name_start = lt + 2;
        let name_end = find(xml, name_start, b">")?;
        let name = &xml[name_start..name_end];
        let local = name.rsplit(|&b| b == b':').next().unwrap_or(name);
        if local.trim_ascii() == tag {
            return Some(lt);
        }
        i = name_end;
    }
    None
}

fn element_text<'a>(xml: &'a [u8], tag: &[u8]) -> Option<&'a [u8]> {
    let start = find_tag(xml, 0, tag)?;
    let open_end = find(xml, start, b">")? + 1;
    let close = find_close(xml, open_end, tag)?;
    Some(xml[open_end..close].trim_ascii())
}

fn attr(attrs: &[u8], name: &[u8]) -> Option<f64> {
    let mut i = 0;
    while let Some(pos) = find(attrs, i, name) {
        let before_ok = pos > 0 && attrs[pos - 1].is_ascii_whitespace();
        let mut j = pos + name.len();
        while j < attrs.len() && attrs[j].is_ascii_whitespace() {
            j += 1;
        }
        if before_ok && attrs.get(j) == Some(&b'=') {
            j += 1;
            while j < attrs.len() && attrs[j].is_ascii_whitespace() {
                j += 1;
            }
            let quote = *attrs.get(j)?;
            if quote == b'"' || quote == b'\'' {
                let end = find(attrs, j + 1, &[quote])?;
                return parse_f64(&attrs[j + 1..end]);
            }
        }
        i = pos + name.len();
    }
    None
}

fn find(hay: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if from >= hay.len() || needle.is_empty() {
        return None;
    }
    hay[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

fn parse_f64(s: &[u8]) -> Option<f64> {
    core::str::from_utf8(s).ok()?.trim().parse().ok()
}

fn unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRACK: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<gpx version="1.1" creator="test" xmlns="http://www.topografix.com/GPX/1/1">
  <metadata><name>Rhein &amp; Berge</name></metadata>
  <trk><name>ignored second name</name><trkseg>
    <trkpt lat="47.1410" lon="9.5209"><ele>455.2</ele><time>2026-07-01T08:00:00Z</time></trkpt>
    <trkpt lon='9.5300' lat='47.1450'/>
    <trkpt
       lat="47.1500"
       lon="9.5400"><ele> 470 </ele></trkpt>
  </trkseg></trk>
</gpx>"#;

    #[test]
    fn parses_track_points_elevation_and_name() {
        let gpx = parse(TRACK.as_bytes()).unwrap();
        assert_eq!(gpx.name.as_deref(), Some("Rhein & Berge"));
        assert_eq!(gpx.points.len(), 3);
        assert_eq!(gpx.points[0].pos, LatLon::from_degrees(47.141, 9.5209));
        assert_eq!(gpx.points[0].ele_m, Some(455.2));
        assert_eq!(gpx.points[1].pos, LatLon::from_degrees(47.145, 9.53));
        assert_eq!(gpx.points[1].ele_m, None);
        assert_eq!(gpx.points[2].ele_m, Some(470.0));
    }

    #[test]
    fn falls_back_to_route_points_with_prefix() {
        let xml = r#"<gpx:gpx><gpx:rte><gpx:rtept lat="1.5" lon="-2.25"/><gpx:rtept lat="1.6" lon="-2.2"></gpx:rtept></gpx:rte></gpx:gpx>"#;
        let gpx = parse(xml.as_bytes()).unwrap();
        assert_eq!(gpx.points.len(), 2);
        assert_eq!(gpx.points[0].pos, LatLon::from_degrees(1.5, -2.25));
    }

    #[test]
    fn errors() {
        assert_eq!(parse(b"<gpx></gpx>"), Err(Error::NoPoints));
        assert!(matches!(
            parse(br#"<gpx><trkpt lat="x" lon="1"/></gpx>"#),
            Err(Error::BadPoint { .. })
        ));
        // `latitude=` must not be mistaken for `lat=`.
        assert!(matches!(
            parse(br#"<gpx><trkpt latitude="1" lon="1"/></gpx>"#),
            Err(Error::BadPoint { .. })
        ));
    }
}

#[cfg(test)]
mod recorded {
    extern crate std;

    use super::*;
    use ferrovelo_core::gnss::UtcTime;
    use ferrovelo_core::record::{Sample, gpx};
    use ferrovelo_core::sensors::Readings;

    /// A ride log written in batches, footer rewritten after each, parses
    /// back to the same points: what the firmware leaves on the card.
    #[test]
    fn recorded_log_parses_back_after_every_flush() {
        let mut file = String::new();
        let t = |s: u8| UtcTime {
            year: 2026,
            month: 12,
            day: 18,
            hour: 10,
            minute: 0,
            second: s,
            millis: 0,
        };
        gpx::header(&mut file, &t(0)).unwrap();
        file.push_str(gpx::FOOTER);
        let mut written = Vec::new();
        for batch in 0..3u8 {
            file.truncate(file.len() - gpx::FOOTER.len());
            for i in 0..5u8 {
                let n = batch * 5 + i;
                let s = Sample {
                    pos: LatLon {
                        lat_e7: 471_400_000 + n as i32 * 450,
                        lon_e7: 95_200_000 - n as i32 * 13,
                    },
                    time: t(n),
                    speed_mps: 5.0,
                    altitude_m: Some(450.0 + n as f32 * 0.5),
                };
                // Every other point with sensor values: extensions must not
                // disturb the parse.
                let sensors = Readings {
                    heart_rate_bpm: (n % 2 == 0).then_some(140),
                    power_w: (n % 2 == 0).then_some(250),
                    ..Default::default()
                };
                gpx::point(&mut file, &s, &sensors).unwrap();
                written.push(s);
            }
            file.push_str(gpx::FOOTER);
            let parsed = parse(file.as_bytes()).unwrap();
            assert_eq!(parsed.name.as_deref(), Some("Ride 2026-12-18"));
            assert_eq!(parsed.points.len(), written.len());
            for (p, s) in parsed.points.iter().zip(&written) {
                assert_eq!(p.pos, s.pos);
                assert!((p.ele_m.unwrap() - s.altitude_m.unwrap()).abs() < 0.06);
            }
        }
    }
}
