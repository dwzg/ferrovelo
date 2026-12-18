//! Geographic primitives.
//!
//! Coordinates use the OSM convention of degrees × 10⁷ in an `i32`
//! (≈1.1 cm resolution), which avoids floating point in storage and keeps
//! map data and GPS fixes in the same representation.

/// Mean Earth radius in metres (IUGG).
pub const EARTH_RADIUS_M: f32 = 6_371_008.8;

const E7: f64 = 10_000_000.0;

/// A WGS84 position in degrees × 10⁷.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct LatLon {
    pub lat_e7: i32,
    pub lon_e7: i32,
}

impl LatLon {
    pub const fn from_e7(lat_e7: i32, lon_e7: i32) -> Self {
        Self { lat_e7, lon_e7 }
    }

    pub fn from_degrees(lat: f64, lon: f64) -> Self {
        Self {
            lat_e7: libm::round(lat * E7) as i32,
            lon_e7: libm::round(lon * E7) as i32,
        }
    }

    pub fn lat(self) -> f64 {
        self.lat_e7 as f64 / E7
    }

    pub fn lon(self) -> f64 {
        self.lon_e7 as f64 / E7
    }

    /// Great-circle distance in metres (haversine).
    pub fn distance_m(self, other: LatLon) -> f32 {
        let (lat1, lat2) = (self.lat().to_radians(), other.lat().to_radians());
        let dlat = lat2 - lat1;
        let dlon = (other.lon() - self.lon()).to_radians();
        let (s_lat, s_lon) = (libm::sin(dlat / 2.0), libm::sin(dlon / 2.0));
        let a = s_lat * s_lat + libm::cos(lat1) * libm::cos(lat2) * s_lon * s_lon;
        (2.0 * EARTH_RADIUS_M as f64 * libm::asin(libm::sqrt(a))) as f32
    }

    /// Where `other` lies from here, in metres (east, north). A flat
    /// approximation: good to well under 1 % within tens of kilometres.
    pub fn offset_m(self, other: LatLon) -> (f32, f32) {
        let m_per_deg = (EARTH_RADIUS_M as f64).to_radians();
        let mid_lat = ((self.lat() + other.lat()) / 2.0).to_radians();
        let mut dlon = other.lon() - self.lon();
        if dlon > 180.0 {
            dlon -= 360.0;
        } else if dlon < -180.0 {
            dlon += 360.0;
        }
        (
            (dlon * m_per_deg * libm::cos(mid_lat)) as f32,
            ((other.lat() - self.lat()) * m_per_deg) as f32,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_agree_with_distance() {
        let a = LatLon::from_degrees(47.14, 9.52);
        let b = LatLon::from_degrees(47.15, 9.54);
        let (e, n) = a.offset_m(b);
        assert!(e > 1400.0 && n > 1100.0, "{e} {n}");
        let flat = libm::sqrtf(e * e + n * n);
        assert!((flat - a.distance_m(b)).abs() < 2.0, "{flat}");
    }

    #[test]
    fn e7_round_trip() {
        let p = LatLon::from_degrees(48.137_154, 11.576_124);
        assert_eq!(p, LatLon::from_e7(481_371_540, 115_761_240));
        assert!((p.lat() - 48.137_154).abs() < 1e-7);
    }

    #[test]
    fn munich_to_berlin() {
        let munich = LatLon::from_degrees(48.137_154, 11.576_124);
        let berlin = LatLon::from_degrees(52.520_008, 13.404_954);
        let d = munich.distance_m(berlin);
        // Reference: ~504.4 km great-circle distance.
        assert!((d - 504_400.0).abs() < 1_000.0, "{d}");
    }

    #[test]
    fn zero_distance() {
        let p = LatLon::from_degrees(-33.9, 151.2);
        assert_eq!(p.distance_m(p), 0.0);
    }
}
