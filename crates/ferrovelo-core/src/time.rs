//! Calendar helpers: UTC from the GNSS to local wall-clock time.

use crate::gnss::UtcTime;

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's algorithm).
pub const fn days_from_civil(year: i32, month: u8, day: u8) -> i32 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month as i32;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day as i32 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Day of week, 0 = Sunday.
pub const fn weekday(days_since_epoch: i32) -> u8 {
    (days_since_epoch + 4).rem_euclid(7) as u8 // 1970-01-01 was a Thursday
}

/// Seconds since the Unix epoch.
pub const fn unix_seconds(t: &UtcTime) -> i64 {
    days_from_civil(t.year as i32, t.month, t.day) as i64 * 86_400
        + t.hour as i64 * 3600
        + t.minute as i64 * 60
        + t.second as i64
}

/// Day of month of the last Sunday in `month`.
const fn last_sunday(year: i32, month: u8, days_in_month: u8) -> u8 {
    let last = days_from_civil(year, month, days_in_month);
    days_in_month - weekday(last)
}

/// Time zone rule: a standard offset plus optional EU daylight saving time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Zone {
    pub standard_offset_min: i16,
    /// EU rule: +1 h from the last Sunday of March 01:00 UTC to the last
    /// Sunday of October 01:00 UTC.
    pub eu_dst: bool,
}

impl Zone {
    pub const UTC: Zone = Zone {
        standard_offset_min: 0,
        eu_dst: false,
    };
    /// Central European Time (most of the EU).
    pub const CET: Zone = Zone {
        standard_offset_min: 60,
        eu_dst: true,
    };

    /// Offset from UTC in minutes at the instant `t`.
    pub fn offset_min(&self, t: &UtcTime) -> i16 {
        if !self.eu_dst {
            return self.standard_offset_min;
        }
        let year = t.year as i32;
        let start = days_from_civil(year, 3, last_sunday(year, 3, 31)) as i64 * 86_400 + 3600;
        let end = days_from_civil(year, 10, last_sunday(year, 10, 31)) as i64 * 86_400 + 3600;
        let now = unix_seconds(t);
        self.standard_offset_min + if (start..end).contains(&now) { 60 } else { 0 }
    }

    /// Local (hour, minute) at the instant `t`.
    pub fn local_hm(&self, t: &UtcTime) -> (u8, u8) {
        let minutes =
            (t.hour as i32 * 60 + t.minute as i32 + self.offset_min(t) as i32).rem_euclid(24 * 60);
        ((minutes / 60) as u8, (minutes % 60) as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(year: u16, month: u8, day: u8, hour: u8, minute: u8) -> UtcTime {
        UtcTime {
            year,
            month,
            day,
            hour,
            minute,
            ..Default::default()
        }
    }

    #[test]
    fn civil_days() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(weekday(days_from_civil(2026, 12, 18)), 5); // a Friday
    }

    #[test]
    fn eu_dst_boundaries_2026() {
        // 2026: DST from Sunday 29 March 01:00 UTC to Sunday 25 October 01:00 UTC.
        let z = Zone::CET;
        assert_eq!(z.offset_min(&utc(2026, 3, 29, 0, 59)), 60);
        assert_eq!(z.offset_min(&utc(2026, 3, 29, 1, 0)), 120);
        assert_eq!(z.offset_min(&utc(2026, 10, 25, 0, 59)), 120);
        assert_eq!(z.offset_min(&utc(2026, 10, 25, 1, 0)), 60);
    }

    #[test]
    fn local_time_wraps_midnight() {
        assert_eq!(Zone::CET.local_hm(&utc(2026, 7, 1, 23, 30)), (1, 30));
        assert_eq!(Zone::CET.local_hm(&utc(2026, 12, 18, 8, 5)), (9, 5));
        assert_eq!(Zone::UTC.local_hm(&utc(2026, 12, 18, 8, 5)), (8, 5));
    }
}
