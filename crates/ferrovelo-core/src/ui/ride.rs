//! The main ride screen: status bar, map viewport and ride values.

use embedded_graphics::mono_font::{MonoTextStyle, ascii::FONT_10X20};
use embedded_graphics::pixelcolor::Gray4;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Circle, Line, PrimitiveStyle, Rectangle, Triangle};
use embedded_graphics::text::{Alignment, Baseline, Text, TextStyleBuilder};

use super::segment::{self, SegmentStyle};
use crate::fmt_buf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GpsFix {
    #[default]
    None,
    Fix2d,
    Fix3d,
}

/// Everything the ride screen shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RideData {
    /// Current speed in 0.1 km/h.
    pub speed_dkmh: u16,
    pub distance_m: u32,
    pub moving_time_s: u32,
    /// Local wall-clock time as (hours, minutes).
    pub clock: (u8, u8),
    pub battery_pct: u8,
    pub gps: GpsFix,
    /// A ride is being recorded: shown in the status bar.
    pub recording: bool,
    /// Sensor values; `Some` while any sensor is connected, which adds a row
    /// for power, cadence and heart rate.
    pub sensors: Option<crate::sensors::Readings>,
    /// Shown across the top of the map while following a route.
    pub nav: Option<super::nav::NavPanel>,
    /// Other riders, during a group ride.
    pub group: Option<super::group::GroupView>,
    /// This rider's call to the group: replaces the status bar.
    pub calling: Option<super::group::Call>,
}

const STATUS_H: i32 = 44;
const MARGIN: i32 = 16;

/// Draws the ride screen. Laid out for portrait (540×960) but adapts its width.
///
/// `draw_map` fills the map area (given as a rectangle); the rider marker is
/// drawn on top of it at [`map_anchor`]. Use [`placeholder_map`] without map data.
pub fn draw<D, M>(target: &mut D, data: &RideData, draw_map: M) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
    M: FnOnce(&mut D, Rectangle) -> Result<(), D::Error>,
{
    let size = target.bounding_box().size;
    let (w, h) = (size.width as i32, size.height as i32);
    target.clear(Gray4::WHITE)?;

    let thick = PrimitiveStyle::with_stroke(Gray4::BLACK, 3);

    draw_status_bar(target, data)?;

    // Portrait: map on top, values below. Landscape: map left, values right.
    let content_top = STATUS_H + 2;
    let portrait = h > w;
    let map_side = if portrait { w } else { h - content_top };
    let map = Rectangle::new(
        Point::new(0, content_top),
        Size::new(map_side as u32, map_side as u32),
    );
    let data_area = if portrait {
        Rectangle::new(
            Point::new(0, content_top + map_side + 2),
            Size::new(w as u32, (h - content_top - map_side - 2).max(0) as u32),
        )
    } else {
        Rectangle::new(
            Point::new(map_side + 2, content_top),
            Size::new((w - map_side - 2).max(0) as u32, (h - content_top) as u32),
        )
    };

    draw_map(target, map)?;
    if let Some(group) = &data.group {
        let mut free = map;
        if data.nav.is_some() {
            free.top_left.y += super::nav::PANEL_H as i32;
            free.size.height = free.size.height.saturating_sub(super::nav::PANEL_H);
        }
        super::group::draw(target, &free, map_anchor(&map), group)?;
    }
    draw_rider(target, map_anchor(&map))?;
    if let Some(nav) = &data.nav {
        super::nav::draw(target, &map, nav)?;
    }
    let divider = if portrait {
        Line::new(
            Point::new(0, content_top + map_side),
            Point::new(w, content_top + map_side),
        )
    } else {
        Line::new(Point::new(map_side, content_top), Point::new(map_side, h))
    };
    divider.into_styled(thick).draw(target)?;
    draw_values(target, &data_area, data)
}

/// Draws only the status bar (or the rider's call in its place) over what
/// is there: enough when nothing else changed, and much faster than
/// [`draw`] with its map.
pub fn draw_status_bar<D>(target: &mut D, data: &RideData) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let w = target.bounding_box().size.width as i32;
    Rectangle::new(Point::zero(), Size::new(w as u32, STATUS_H as u32))
        .into_styled(PrimitiveStyle::with_fill(Gray4::WHITE))
        .draw(target)?;
    match data.calling {
        Some(call) => draw_call(target, w, call)?,
        None => draw_status(target, w, data)?,
    }
    Line::new(Point::new(0, STATUS_H), Point::new(w, STATUS_H))
        .into_styled(PrimitiveStyle::with_stroke(Gray4::BLACK, 3))
        .draw(target)
}

fn draw_status<D>(target: &mut D, w: i32, data: &RideData) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let label = MonoTextStyle::new(&FONT_10X20, Gray4::BLACK);
    let middle = TextStyleBuilder::new().baseline(Baseline::Middle);
    let y = STATUS_H / 2;
    let clock = fmt_buf!(8, "{:02}:{:02}", data.clock.0, data.clock.1);
    Text::with_text_style(clock.as_str(), Point::new(MARGIN, y), label, middle.build())
        .draw(target)?;
    let gps = match data.gps {
        GpsFix::None => "GPS --",
        GpsFix::Fix2d => "GPS 2D",
        GpsFix::Fix3d => "GPS 3D",
    };
    let centred = middle.alignment(Alignment::Center).build();
    Text::with_text_style(gps, Point::new(w / 2, y), label, centred).draw(target)?;
    if data.recording {
        let x = w * 3 / 4 - 24;
        Circle::new(Point::new(x, y - 6), 12)
            .into_styled(PrimitiveStyle::with_fill(Gray4::BLACK))
            .draw(target)?;
        let left = middle.alignment(Alignment::Left).build();
        Text::with_text_style("REC", Point::new(x + 18, y), label, left).draw(target)?;
    }
    let battery = fmt_buf!(8, "{}%", data.battery_pct);
    let right = middle.alignment(Alignment::Right).build();
    Text::with_text_style(battery.as_str(), Point::new(w - MARGIN, y), label, right)
        .draw(target)?;
    Ok(())
}

fn draw_call<D>(target: &mut D, w: i32, call: super::group::Call) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    use super::group::Call;
    // Black and white only: partial updates move pixels between those
    // cleanly, while gray levels reached from black or white drift.
    let text = match call {
        Call::Sos => "SOS SENT - hold button 3 s to end",
        Call::Wait => "ASKED TO WAIT - press to take back",
    };
    let bar = Rectangle::new(Point::zero(), Size::new(w as u32, STATUS_H as u32));
    bar.into_styled(PrimitiveStyle::with_fill(Gray4::BLACK))
        .draw(target)?;
    let fg = match call {
        Call::Sos => Gray4::WHITE,
        Call::Wait => {
            // A white bar in a thick black frame.
            bar.offset(-6)
                .into_styled(PrimitiveStyle::with_fill(Gray4::WHITE))
                .draw(target)?;
            Gray4::BLACK
        }
    };
    let centred = TextStyleBuilder::new()
        .alignment(Alignment::Center)
        .baseline(Baseline::Middle)
        .build();
    Text::with_text_style(
        text,
        Point::new(w / 2, STATUS_H / 2),
        MonoTextStyle::new(&FONT_10X20, fg),
        centred,
    )
    .draw(target)?;
    Ok(())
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
    arrow(11)
        .into_styled(PrimitiveStyle::with_fill(Gray4::WHITE))
        .draw(target)?;
    arrow(8)
        .into_styled(PrimitiveStyle::with_fill(Gray4::BLACK))
        .draw(target)
}

/// Speed as the largest value, then distance and moving time side by side,
/// then power, cadence and heart rate if sensors are connected.
fn draw_values<D>(target: &mut D, area: &Rectangle, data: &RideData) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let label = MonoTextStyle::new(&FONT_10X20, Gray4::BLACK);
    let top_left = TextStyleBuilder::new().baseline(Baseline::Top).build();
    let (x0, top) = (area.top_left.x, area.top_left.y);
    let (w, h) = (area.size.width as i32, area.size.height as i32);
    if w < 4 * MARGIN || h < 4 * MARGIN {
        return Ok(());
    }

    // Keep the speed clear of its "km/h" label (4 glyphs of FONT_10X20).
    let label_w = MARGIN + 4 * 10;
    let speed_share = if data.sensors.is_some() { 32 } else { 45 };
    // The digit height is limited by both the area height and the width of "88.8".
    let speed = fmt_buf!(8, "{}.{}", data.speed_dkmh / 10, data.speed_dkmh % 10);
    let mut speed_style = SegmentStyle::with_height((h * speed_share / 100) as u32, Gray4::BLACK);
    while speed_style.height > 20
        && speed_style.text_width("88.8") as i32 > w - label_w - 3 * MARGIN
    {
        speed_style = SegmentStyle::with_height(speed_style.height * 9 / 10, Gray4::BLACK);
    }
    let speed_w = speed_style.text_width(speed.as_str()) as i32;
    let speed_top = top + MARGIN;
    segment::draw(
        target,
        speed.as_str(),
        Point::new(x0 + label_w + (w - label_w - speed_w) / 2, speed_top),
        &speed_style,
    )?;
    Text::with_text_style("km/h", Point::new(x0 + MARGIN, speed_top), label, top_left)
        .draw(target)?;

    let km = data.distance_m / 1000;
    let dist = fmt_buf!(12, "{}.{}", km, (data.distance_m % 1000) / 100);
    let mins = data.moving_time_s / 60;
    let time = fmt_buf!(12, "{}:{:02}", mins / 60, mins % 60);

    let fields_top = speed_top + speed_style.height as i32 + MARGIN;
    let bottom = top + h;
    let Some(sensors) = data.sensors else {
        let row = Rectangle::new(
            Point::new(x0, fields_top),
            Size::new(w as u32, (bottom - fields_top).max(0) as u32),
        );
        return draw_fields(
            target,
            &row,
            &[(dist.as_str(), "km"), (time.as_str(), "h:mm")],
            "888.8",
        );
    };
    let row_h = (bottom - fields_top) / 2;
    let rows = [0, 1].map(|i| {
        Rectangle::new(
            Point::new(x0, fields_top + i * row_h),
            Size::new(w as u32, row_h.max(0) as u32),
        )
    });
    draw_fields(
        target,
        &rows[0],
        &[(dist.as_str(), "km"), (time.as_str(), "h:mm")],
        "888.8",
    )?;
    let value = |v: Option<u16>| match v {
        Some(v) => fmt_buf!(8, "{}", v),
        None => fmt_buf!(8, "--"),
    };
    let power = value(sensors.power_w);
    let cadence = value(sensors.cadence_rpm.map(u16::from));
    let heart = value(sensors.heart_rate_bpm.map(u16::from));
    draw_fields(
        target,
        &rows[1],
        &[
            (power.as_str(), "W"),
            (cadence.as_str(), "rpm"),
            (heart.as_str(), "bpm"),
        ],
        "888",
    )
}

/// One row of equal fields, each a unit label above a value, with a rule
/// above the row and between the fields. All values get the digit height at
/// which `widest` fits a field.
fn draw_fields<D>(
    target: &mut D,
    row: &Rectangle,
    fields: &[(&str, &str)],
    widest: &str,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let label = MonoTextStyle::new(&FONT_10X20, Gray4::BLACK);
    let top_left = TextStyleBuilder::new().baseline(Baseline::Top).build();
    let thin = PrimitiveStyle::with_stroke(Gray4::BLACK, 2);
    let (x0, top) = (row.top_left.x, row.top_left.y);
    let (w, h) = (row.size.width as i32, row.size.height as i32);
    let n = fields.len().max(1) as i32;
    let field_w = w / n;
    Line::new(Point::new(x0, top), Point::new(x0 + w, top))
        .into_styled(thin)
        .draw(target)?;

    let value_top = top + 2 * MARGIN + 20;
    let mut style =
        SegmentStyle::with_height((h - (value_top - top) - MARGIN).max(0) as u32, Gray4::BLACK);
    while style.height > 12 && style.text_width(widest) as i32 > field_w - 2 * MARGIN {
        style = SegmentStyle::with_height(style.height * 9 / 10, Gray4::BLACK);
    }
    for (i, (value, unit)) in fields.iter().enumerate() {
        let fx = x0 + i as i32 * field_w;
        if i > 0 {
            Line::new(Point::new(fx, top), Point::new(fx, top + h))
                .into_styled(thin)
                .draw(target)?;
        }
        Text::with_text_style(unit, Point::new(fx + MARGIN, top + MARGIN), label, top_left)
            .draw(target)?;
        let vw = style.text_width(value) as i32;
        segment::draw(
            target,
            value,
            Point::new(fx + (field_w - vw) / 2, value_top),
            &style,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::framebuffer::{BUFFER_LEN, Framebuffer, Rotation};
    use crate::ui::group::Call;
    use std::vec;

    fn full(data: &RideData) -> std::vec::Vec<u8> {
        let mut buf = vec![0u8; BUFFER_LEN];
        draw(
            &mut Framebuffer::new(&mut buf, Rotation::Portrait),
            data,
            placeholder_map,
        )
        .unwrap();
        buf
    }

    #[test]
    fn status_bar_alone_matches_a_full_redraw() {
        let plain = RideData {
            speed_dkmh: 274,
            battery_pct: 83,
            recording: true,
            ..Default::default()
        };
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
            let mut quick = full(&before);
            draw_status_bar(
                &mut Framebuffer::new(&mut quick, Rotation::Portrait),
                &after,
            )
            .unwrap();
            assert!(quick == full(&after), "{from:?} -> {to:?}");
        }
    }
}
