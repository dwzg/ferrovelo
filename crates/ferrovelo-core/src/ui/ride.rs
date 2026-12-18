//! The ride pages, which BOOT steps through: data, map and group.
//!
//! Every page shares one grid (see `docs/ui-design.md`): the status row on
//! top, the page body, and a bottom band where the [`Drawer`] appears when
//! there is something to show and the page's lowest-priority fields sit
//! otherwise. Fields come from a ranked list: fields without a value (no
//! sensor) drop out and the next ones move up, so the layout is always
//! full and never hand-tuned.

use embedded_graphics::pixelcolor::Gray4;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle, Triangle};

use super::StrBuf;
use super::drawer::{self, ClimbView, Drawer};
use super::font::{self, Align, VAlign};
use super::kit::{self, DRAWER_TOP, MARGIN, STATUS_H, Status};
use crate::fmt_buf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GpsFix {
    #[default]
    None,
    Fix2d,
    Fix3d,
}

/// Everything the ride pages show.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RideData {
    /// Current speed in 0.1 km/h.
    pub speed_dkmh: u16,
    pub distance_m: u32,
    pub moving_time_s: u32,
    pub ascent_m: u32,
    /// Local wall-clock time as (hours, minutes).
    pub clock: (u8, u8),
    pub battery_pct: u8,
    pub gps: GpsFix,
    /// A ride is being recorded: shown in the status bar.
    pub recording: bool,
    pub paused: bool,
    /// Sensor values; `Some` while any sensor is connected.
    pub sensors: Option<crate::sensors::Readings>,
    /// The next turn, while following a route.
    pub nav: Option<super::nav::NavPanel>,
    /// The climb being ridden, if on one.
    pub climb: Option<ClimbView>,
    /// Other riders, during a group ride.
    pub group: Option<super::group::GroupView>,
    /// This rider's call to the group.
    pub calling: Option<super::group::Call>,
}

/// The pages, in the order BOOT steps through them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Data,
    Map,
    Group,
}

impl Page {
    /// The pages available: the group page only in a group ride.
    pub fn all(in_group: bool) -> &'static [Page] {
        if in_group {
            &[Page::Data, Page::Map, Page::Group]
        } else {
            &[Page::Data, Page::Map]
        }
    }

    /// The page after this one, wrapping around.
    pub fn next(self, in_group: bool) -> Page {
        let pages = Page::all(in_group);
        match pages.iter().position(|p| *p == self) {
            Some(i) => pages[(i + 1) % pages.len()],
            None => pages[0],
        }
    }
}

/// A value a data field can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Speed,
    AvgSpeed,
    Distance,
    MovingTime,
    Ascent,
    Clock,
    Power,
    HeartRate,
    Cadence,
    ToGo,
}

/// The data page's fields, most important first: the first is the hero.
pub const DATA_FIELDS: &[Field] = &[
    Field::Speed,
    Field::Power,
    Field::HeartRate,
    Field::Distance,
    Field::MovingTime,
    Field::Ascent,
    Field::Cadence,
    Field::AvgSpeed,
    Field::ToGo,
    Field::Clock,
];

/// The map page's fields: two above the map, two in the bottom band.
pub const MAP_FIELDS: &[Field] = &[
    Field::Speed,
    Field::ToGo,
    Field::Distance,
    Field::MovingTime,
    Field::Ascent,
];

type Shown = Option<(Field, StrBuf<12>)>;

impl Field {
    /// Label and unit.
    pub fn label(self) -> (&'static str, &'static str) {
        match self {
            Field::Speed => ("SPEED", "KM/H"),
            Field::AvgSpeed => ("AVERAGE", "KM/H"),
            Field::Distance => ("DISTANCE", "KM"),
            Field::MovingTime => ("RIDE TIME", "H:MM"),
            Field::Ascent => ("ASCENT", "M"),
            Field::Clock => ("TIME", ""),
            Field::Power => ("POWER", "W"),
            Field::HeartRate => ("HEART", "BPM"),
            Field::Cadence => ("CADENCE", "RPM"),
            Field::ToGo => ("TO GO", "KM"),
        }
    }

    /// The value as shown, or `None` when this ride has no such value (no
    /// sensor, no route): the field then gives its place to the next.
    pub fn value(self, d: &RideData) -> Option<StrBuf<12>> {
        let tenths = |v: u32| fmt_buf!(12, "{}.{}", v / 10, v % 10);
        let sensor = |v: Option<u16>| {
            d.sensors
                .map(|_| v.map_or_else(|| fmt_buf!(12, "--"), |v| fmt_buf!(12, "{}", v)))
        };
        let s = d.sensors.unwrap_or_default();
        Some(match self {
            Field::Speed => tenths(d.speed_dkmh as u32),
            Field::AvgSpeed => {
                let t = d.moving_time_s.max(1) as u64;
                tenths((d.distance_m as u64 * 36 / t) as u32)
            }
            Field::Distance => tenths(d.distance_m / 100),
            Field::MovingTime => {
                let m = d.moving_time_s / 60;
                fmt_buf!(12, "{}:{:02}", m / 60, m % 60)
            }
            Field::Ascent => fmt_buf!(12, "{}", d.ascent_m),
            Field::Clock => fmt_buf!(12, "{:02}:{:02}", d.clock.0, d.clock.1),
            Field::Power => return sensor(s.power_w),
            Field::HeartRate => return sensor(s.heart_rate_bpm.map(u16::from)),
            Field::Cadence => return sensor(s.cadence_rpm.map(u16::from)),
            Field::ToGo => {
                let m = d.nav?.remaining_m.max(0.0) as u32;
                if m >= 100_000 {
                    fmt_buf!(12, "{}", m / 1000)
                } else {
                    tenths(m / 100)
                }
            }
        })
    }
}

/// The first `N` fields of `list` that have a value.
fn ranked<const N: usize>(list: &[Field], d: &RideData) -> [Shown; N] {
    let mut vals = list.iter().filter_map(|f| f.value(d).map(|v| (*f, v)));
    core::array::from_fn(|_| vals.next())
}

/// The status row for a page.
pub fn status(data: &RideData, page: Page) -> Status {
    let pages = Page::all(data.group.is_some());
    Status {
        clock: data.clock,
        battery_pct: data.battery_pct,
        recording: data.recording,
        paused: data.paused,
        gps_fix: data.gps != GpsFix::None,
        riders: data.group.map(|g| g.riders().count() as u8),
        warning: None,
        page: (
            pages.iter().position(|p| *p == page).unwrap_or(0) as u8,
            pages.len() as u8,
        ),
    }
}

/// The bottom band, where the drawer and the last row of fields share
/// the space.
pub fn bottom_band(width: i32, height: i32) -> Rectangle {
    Rectangle::new(
        Point::new(0, DRAWER_TOP),
        Size::new(width as u32, (height - DRAWER_TOP).max(0) as u32),
    )
}

/// Draws a whole page. `draw_map` fills the map area on the map page (the
/// rider marker goes on top, at [`map_anchor`]); use [`placeholder_map`]
/// without map data.
pub fn draw<D, M>(target: &mut D, data: &RideData, page: Page, draw_map: M) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
    M: FnOnce(&mut D, Rectangle) -> Result<(), D::Error>,
{
    let size = target.bounding_box().size;
    let (w, h) = (size.width as i32, size.height as i32);
    target.clear(Gray4::WHITE)?;
    match page {
        Page::Data => draw_data(target, data, w)?,
        Page::Map => draw_map_page(target, data, w, draw_map)?,
        Page::Group => {
            let body = Rectangle::new(
                Point::new(0, STATUS_H),
                Size::new(w as u32, (DRAWER_TOP - STATUS_H) as u32),
            );
            match &data.group {
                Some(g) => super::group::draw_ladder(target, body, g)?,
                None => {
                    font::TEXT.draw(
                        target,
                        "Not in a group ride",
                        body.center(),
                        Align::Center,
                        VAlign::CapMiddle,
                        Gray4::BLACK,
                    )?;
                }
            }
        }
    }
    draw_band(target, data, page, w, h)?;
    if data.paused {
        draw_paused(target, w)?;
    } else {
        kit::side_marks(target)?;
    }
    draw_status_bar(target, data, page)
}

/// Where the paused panel starts: the data page's last row of fields
/// above the bottom band, which a pause covers.
pub const PAUSE_TOP: i32 = 546;
/// RESUME, the tab beside IO48 while paused.
pub const PAUSED_RESUME: Rectangle = kit::io48_tab(300);

/// The upper part of the paused panel: tabs beside both buttons. The
/// bottom band below shows SAVE & END (see `drawer`).
fn draw_paused<D>(target: &mut D, w: i32) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let area = Rectangle::new(
        Point::new(0, PAUSE_TOP),
        Size::new(w as u32, (DRAWER_TOP - PAUSE_TOP) as u32),
    );
    kit::fill(target, area, Gray4::WHITE)?;
    kit::hatch(
        target,
        Rectangle::new(area.top_left, Size::new(w as u32, 10)),
        2,
    )?;
    kit::side_tab(target, kit::BOOT_TAB, "NEXT PAGE", false)?;
    font::MEDIUM.draw(
        target,
        "PAUSED",
        Point::new(w - MARGIN, kit::BOOT_Y),
        Align::Right,
        VAlign::CapMiddle,
        Gray4::BLACK,
    )?;
    draw_resume(target, None)
}

/// The row beside IO48 on the paused panel: RESUME, or while IO48 is held
/// to save and end, a bar filling up to it (`hold`, from
/// [`Flow::hold`](crate::flow::Flow::hold)). Enough to redraw on its own.
pub fn draw_resume<D>(target: &mut D, hold: Option<u8>) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let w = target.bounding_box().size.width;
    let row = kit::io48_tab(w);
    kit::fill(target, row, Gray4::WHITE)?;
    match hold {
        None => kit::side_tab(target, PAUSED_RESUME, "RESUME", true),
        Some(step) => kit::hold_tab(
            target,
            kit::io48_tab(w - MARGIN as u32),
            "KEEP HOLDING TO SAVE",
            step,
            crate::flow::HOLD_STEPS,
        ),
    }
}

/// Draws only the status row, over what is there.
pub fn draw_status_bar<D>(target: &mut D, data: &RideData, page: Page) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let w = target.bounding_box().size.width as i32;
    kit::status_row(target, w, &status(data, page))
}

/// Draws only the bottom band: the drawer if there is one, else the page's
/// last row of fields. Enough for a call, a turn or a climb to appear or
/// go, and much faster than [`draw`].
pub fn draw_bottom<D>(target: &mut D, data: &RideData, page: Page) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let size = target.bounding_box().size;
    draw_band(target, data, page, size.width as i32, size.height as i32)
}

fn draw_band<D>(target: &mut D, data: &RideData, page: Page, w: i32, h: i32) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let band = bottom_band(w, h);
    if let Some(d) = Drawer::pick(data, page == Page::Map) {
        return drawer::draw(target, band, &d);
    }
    kit::fill(target, band, Gray4::WHITE)?;
    let [a, b] = match page {
        Page::Data => {
            let [.., a, b] = ranked::<7>(DATA_FIELDS, data);
            [a, b]
        }
        Page::Map => {
            let [_, _, a, b] = ranked::<4>(MAP_FIELDS, data);
            [a, b]
        }
        Page::Group => {
            let [_, a, b] = ranked::<3>(DATA_FIELDS, data);
            [a, b]
        }
    };
    row(target, band, &[a, b])
}

/// A row of up to two fields; a lone field takes the whole row.
fn row<D>(target: &mut D, area: Rectangle, fields: &[Shown; 2]) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let n = fields.iter().flatten().count() as i32;
    kit::grid_rules(target, area, n.max(1))?;
    let cw = area.size.width as i32 / n.max(1);
    for (i, (f, v)) in fields.iter().flatten().enumerate() {
        let cell = Rectangle::new(
            area.top_left + Point::new(i as i32 * cw, 0),
            Size::new(cw as u32, area.size.height),
        );
        let (name, unit) = f.label();
        kit::field(
            target,
            cell,
            name,
            unit,
            v.as_str(),
            &[&font::BIG, &font::MEDIUM],
            false,
        )?;
    }
    Ok(())
}

/// Data page: the hero value across the top, then rows of two fields.
fn draw_data<D>(target: &mut D, data: &RideData, w: i32) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let [hero_f, a, b, c, d, ..] = ranked::<7>(DATA_FIELDS, data);
    let hero_h = 292;
    if let Some((f, v)) = &hero_f {
        let area = Rectangle::new(Point::new(0, STATUS_H), Size::new(w as u32, hero_h as u32));
        hero(target, area, *f, v.as_str())?;
    }
    let row_h = (DRAWER_TOP - STATUS_H - hero_h) / 2;
    for (r, pair) in [[a, b], [c, d]].iter().enumerate() {
        let area = Rectangle::new(
            Point::new(0, STATUS_H + hero_h + r as i32 * row_h),
            Size::new(w as u32, row_h as u32),
        );
        row(target, area, pair)?;
    }
    Ok(())
}

/// The hero: whole units in the biggest digits, the decimal smaller beside
/// them, so the number that matters most is readable in one glance.
fn hero<D>(target: &mut D, area: Rectangle, field: Field, value: &str) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (x, y) = (area.top_left.x, area.top_left.y);
    let (w, h) = (area.size.width as i32, area.size.height as i32);
    let (name, unit) = field.label();
    let pad = MARGIN - 4;
    kit::label(
        target,
        name,
        Point::new(x + pad, y + pad),
        Align::Left,
        Gray4::BLACK,
    )?;
    kit::label(
        target,
        unit,
        Point::new(x + w - pad, y + pad),
        Align::Right,
        Gray4::BLACK,
    )?;
    let (whole, frac) = match value.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (value, None),
    };
    let frac_text = frac.map(|f| fmt_buf!(6, ".{}", f));
    let frac_w = frac_text
        .as_ref()
        .map_or(0, |f| font::BIG.width(f.as_str(), 0));
    let big = if font::HERO.width(whole, 0) + frac_w <= w - 2 * pad {
        &font::HERO
    } else {
        &font::BIG
    };
    let label_h = pad + font::LABEL.cap;
    let baseline = y + label_h + (h - label_h + big.cap) / 2;
    // Whole units right-aligned at a fixed point, so their digits stay put.
    let right = x + (w - frac_w) / 2 + big.width("88", 0) / 2;
    big.draw(
        target,
        whole,
        Point::new(right, baseline),
        Align::Right,
        VAlign::Baseline,
        Gray4::BLACK,
    )?;
    if let Some(f) = frac_text {
        font::BIG.draw(
            target,
            f.as_str(),
            Point::new(right + 6, baseline),
            Align::Left,
            VAlign::Baseline,
            Gray4::BLACK,
        )?;
    }
    Ok(())
}

/// Map page: two fields above the map, the drawer (the next turn when
/// following a route) below it.
fn draw_map_page<D, M>(target: &mut D, data: &RideData, w: i32, draw_map: M) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
    M: FnOnce(&mut D, Rectangle) -> Result<(), D::Error>,
{
    let top_h = 152;
    let map = Rectangle::new(
        Point::new(0, STATUS_H + top_h),
        Size::new(w as u32, (DRAWER_TOP - STATUS_H - top_h) as u32),
    );
    draw_map(target, map)?;
    if let Some(group) = &data.group {
        super::group::draw(target, &map, map_anchor(&map), group)?;
    }
    draw_rider(target, map_anchor(&map))?;
    let [a, b] = ranked::<2>(MAP_FIELDS, data);
    let band = Rectangle::new(Point::new(0, STATUS_H), Size::new(w as u32, top_h as u32));
    kit::fill(target, band, Gray4::WHITE)?;
    row(target, band, &[a, b])?;
    kit::hline(target, 0, w, STATUS_H + top_h, kit::RULE)
}

/// Where the rider sits in the map area: centred, two thirds down, so more
/// of the road ahead is visible.
pub fn map_anchor(map: &Rectangle) -> Point {
    map.top_left + Point::new(map.size.width as i32 / 2, map.size.height as i32 * 2 / 3)
}

/// A plain gray map area, for when there is no map data.
pub fn placeholder_map<D>(target: &mut D, map: Rectangle) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    map.into_styled(PrimitiveStyle::with_fill(Gray4::new(13)))
        .draw(target)
}

/// Heading-up arrow: black with a white rim so it reads on any map.
fn draw_rider<D>(target: &mut D, at: Point) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let arrow = |scale: i32| {
        Triangle::new(
            at + Point::new(0, -16 * scale / 8),
            at + Point::new(-11 * scale / 8, 12 * scale / 8),
            at + Point::new(11 * scale / 8, 12 * scale / 8),
        )
    };
    arrow(13)
        .into_styled(PrimitiveStyle::with_fill(Gray4::WHITE))
        .draw(target)?;
    arrow(10)
        .into_styled(PrimitiveStyle::with_fill(Gray4::BLACK))
        .draw(target)
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::framebuffer::{BUFFER_LEN, Framebuffer, Rotation};
    use crate::sensors::Readings;
    use crate::ui::group::Call;
    use std::vec;

    fn full(data: &RideData, page: Page) -> std::vec::Vec<u8> {
        let mut buf = vec![0u8; BUFFER_LEN];
        draw(
            &mut Framebuffer::new(&mut buf, Rotation::Portrait),
            data,
            page,
            placeholder_map,
        )
        .unwrap();
        buf
    }

    #[test]
    fn bottom_band_alone_matches_a_full_redraw() {
        let plain = RideData {
            speed_dkmh: 274,
            battery_pct: 83,
            recording: true,
            ..Default::default()
        };
        for page in [Page::Data, Page::Map] {
            for (from, to) in [
                (None, Some(Call::Wait)),
                (Some(Call::Wait), Some(Call::Sos)),
                (Some(Call::Sos), None),
            ] {
                let before = RideData {
                    calling: from,
                    ..plain
                };
                let after = RideData {
                    calling: to,
                    ..plain
                };
                let mut quick = full(&before, page);
                draw_bottom(
                    &mut Framebuffer::new(&mut quick, Rotation::Portrait),
                    &after,
                    page,
                )
                .unwrap();
                let want = full(&after, page);
                let diff = quick.iter().zip(&want).position(|(a, b)| a != b);
                // Native rows are 480 bytes; portrait y = native x.
                assert!(
                    diff.is_none(),
                    "{page:?}: {from:?} -> {to:?}, first byte {diff:?} (portrait y {:?})",
                    diff.map(|d| (d % 480) * 2)
                );
            }
        }
    }

    #[test]
    fn fields_without_values_give_way() {
        let no_sensors = RideData::default();
        let f = ranked::<3>(DATA_FIELDS, &no_sensors).map(|f| f.map(|f| f.0));
        assert_eq!(
            f,
            [
                Some(Field::Speed),
                Some(Field::Distance),
                Some(Field::MovingTime)
            ]
        );
        let with = RideData {
            sensors: Some(Readings {
                power_w: Some(210),
                ..Default::default()
            }),
            ..Default::default()
        };
        let f = ranked::<3>(DATA_FIELDS, &with);
        assert_eq!(f[1].as_ref().unwrap().1.as_str(), "210");
        assert_eq!(f[2].as_ref().unwrap().1.as_str(), "--");
    }

    #[test]
    fn pages_cycle() {
        assert_eq!(Page::Data.next(false), Page::Map);
        assert_eq!(Page::Map.next(false), Page::Data);
        assert_eq!(Page::Map.next(true), Page::Group);
        assert_eq!(Page::Group.next(false), Page::Data);
    }
}
