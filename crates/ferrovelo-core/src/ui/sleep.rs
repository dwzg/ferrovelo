//! The screen left on the panel while the board sleeps: e-paper keeps it
//! without power, so it says what the board is doing, since when (a frozen
//! screen must never pass for a live one), and shows the last ride.

use embedded_graphics::pixelcolor::Gray4;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;

use super::font::{self, Align, VAlign};
use super::kit::{self, Button, MARGIN};
use crate::fmt_buf;

/// The ride recorded before going to sleep.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RideSummary {
    pub distance_m: u32,
    pub moving_time_s: u32,
    pub ascent_m: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SleepScreen {
    pub battery_pct: u8,
    /// Local time the board went to sleep, if known.
    pub since: Option<(u8, u8)>,
    pub ride: Option<RideSummary>,
}

pub fn draw<D>(target: &mut D, screen: &SleepScreen) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let size = target.bounding_box().size;
    let (w, h) = (size.width as i32, size.height as i32);
    target.clear(Gray4::WHITE)?;
    let black = Gray4::BLACK;

    // A black band on top says at once that this is not a live screen.
    let band_h = 200;
    kit::fill(
        target,
        Rectangle::new(Point::zero(), Size::new(w as u32, band_h as u32)),
        black,
    )?;
    kit::label(
        target,
        "FERROVELO",
        Point::new(MARGIN, MARGIN + 8),
        Align::Left,
        Gray4::WHITE,
    )?;
    let battery = fmt_buf!(8, "{}%", screen.battery_pct);
    kit::label(
        target,
        battery.as_str(),
        Point::new(w - MARGIN, MARGIN + 8),
        Align::Right,
        Gray4::WHITE,
    )?;
    font::MEDIUM.draw(
        target,
        "Asleep",
        Point::new(MARGIN, 140),
        Align::Left,
        VAlign::Baseline,
        Gray4::WHITE,
    )?;
    if let Some((hh, mm)) = screen.since {
        let since = fmt_buf!(24, "since {:02}:{:02}", hh, mm);
        font::TEXT.draw(
            target,
            since.as_str(),
            Point::new(w - MARGIN, 140),
            Align::Right,
            VAlign::Baseline,
            Gray4::WHITE,
        )?;
    }

    if let Some(ride) = screen.ride {
        let mut y = band_h + 50;
        kit::label(
            target,
            "LAST RIDE",
            Point::new(MARGIN, y),
            Align::Left,
            black,
        )?;
        y += font::LABEL.cap + 24;
        let km = fmt_buf!(
            12,
            "{}.{}",
            ride.distance_m / 1000,
            ride.distance_m % 1000 / 100
        );
        let mins = ride.moving_time_s / 60;
        let time = fmt_buf!(12, "{}:{:02}", mins / 60, mins % 60);
        let ascent = fmt_buf!(12, "{}", ride.ascent_m);
        let rows = [
            ("DISTANCE", "KM", km.as_str()),
            ("RIDE TIME", "H:MM", time.as_str()),
            ("ASCENT", "M", ascent.as_str()),
        ];
        let row_h = 150;
        for (name, unit, value) in rows {
            let cell = Rectangle::new(Point::new(0, y), Size::new(w as u32, row_h as u32));
            kit::hline(target, 0, w, y, kit::RULE)?;
            kit::field(
                target,
                cell,
                name,
                unit,
                value,
                &[&font::BIG, &font::MEDIUM],
                false,
            )?;
            y += row_h;
        }
        kit::hline(target, 0, w, y, kit::RULE)?;
    }

    kit::button_hint(
        target,
        Button::Main,
        "press to wake",
        Point::new(w / 2, h - 70),
        Align::Center,
        false,
    )
}
