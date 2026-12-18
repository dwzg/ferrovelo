//! The screen left on the panel while the board sleeps: e-paper keeps it
//! without power, so it says what the board is doing and shows the last
//! ride.

use embedded_graphics::mono_font::{MonoTextStyle, ascii::FONT_10X20};
use embedded_graphics::pixelcolor::Gray4;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Line, PrimitiveStyle};
use embedded_graphics::text::{Alignment, Baseline, Text, TextStyleBuilder};

use super::segment::{self, SegmentStyle};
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
    pub ride: Option<RideSummary>,
}

const MARGIN: i32 = 24;

pub fn draw<D>(target: &mut D, screen: &SleepScreen) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let size = target.bounding_box().size;
    let (w, h) = (size.width as i32, size.height as i32);
    target.clear(Gray4::WHITE)?;
    let label = MonoTextStyle::new(&FONT_10X20, Gray4::BLACK);
    let centred = TextStyleBuilder::new()
        .alignment(Alignment::Center)
        .baseline(Baseline::Top)
        .build();
    let left = TextStyleBuilder::new().baseline(Baseline::Top).build();
    let rule = PrimitiveStyle::with_stroke(Gray4::BLACK, 3);

    let mut y = h / 6;
    Text::with_text_style("F E R R O V E L O", Point::new(w / 2, y), label, centred)
        .draw(target)?;
    y += 20 + MARGIN / 2;
    Line::new(Point::new(w / 4, y), Point::new(w * 3 / 4, y))
        .into_styled(rule)
        .draw(target)?;
    y += MARGIN;
    Text::with_text_style("Sleeping.", Point::new(w / 2, y), label, centred).draw(target)?;
    y += 28;
    Text::with_text_style(
        "Press BOOT to wake up.",
        Point::new(w / 2, y),
        label,
        centred,
    )
    .draw(target)?;

    if let Some(ride) = screen.ride {
        y = h * 2 / 5;
        Text::with_text_style("Last ride", Point::new(MARGIN, y), label, left).draw(target)?;
        y += 20 + MARGIN / 2;
        Line::new(Point::new(MARGIN, y), Point::new(w - MARGIN, y))
            .into_styled(PrimitiveStyle::with_stroke(Gray4::BLACK, 2))
            .draw(target)?;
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
            (km.as_str(), "km"),
            (time.as_str(), "h:mm"),
            (ascent.as_str(), "m up"),
        ];
        let row_h = ((h - y - MARGIN * 3) / rows.len() as i32).max(24);
        let mut style = SegmentStyle::with_height((row_h - MARGIN) as u32, Gray4::BLACK);
        while style.height > 16 && style.text_width("8888.8") as i32 > w - 4 * MARGIN - 50 {
            style = SegmentStyle::with_height(style.height * 9 / 10, Gray4::BLACK);
        }
        for (value, unit) in rows {
            let top = y + MARGIN;
            let vw = style.text_width(value) as i32;
            segment::draw(
                target,
                value,
                Point::new(w - 2 * MARGIN - 50 - vw, top),
                &style,
            )?;
            Text::with_text_style(
                unit,
                Point::new(w - MARGIN - 50, top + style.height as i32 - 20),
                label,
                left,
            )
            .draw(target)?;
            y += row_h;
        }
    }

    let battery = fmt_buf!(16, "Battery {}%", screen.battery_pct);
    Text::with_text_style(
        battery.as_str(),
        Point::new(w / 2, h - MARGIN - 20),
        label,
        centred,
    )
    .draw(target)?;
    Ok(())
}
