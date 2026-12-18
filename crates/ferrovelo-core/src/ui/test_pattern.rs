//! Panel bring-up pattern. Draw it in [`Rotation::Landscape`] (native panel
//! coordinates) to check, on the real panel:
//!
//! * the 1 px border is complete, so the first and last rows and columns are driven
//!   (gate lead-in and row count);
//! * the "x0 y0" label is at the top left and reads correctly (bit order
//!   within bus bytes and scan direction);
//! * the 16 bars step evenly from black to white (waveform pulse counts).
//!
//! [`Rotation::Landscape`]: crate::framebuffer::Rotation::Landscape

use embedded_graphics::mono_font::{MonoTextStyle, ascii::FONT_10X20};
use embedded_graphics::pixelcolor::{Gray4, GrayColor};
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
use embedded_graphics::text::{Alignment, Baseline, Text, TextStyleBuilder};

use crate::fmt_buf;

pub fn draw<D>(target: &mut D) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    draw_labelled(target, &core::array::from_fn(|i| i as u8))
}

/// The pattern with each gray bar (black to white) labelled by `labels`,
/// such as the pulse counts of a calibration waveform.
pub fn draw_labelled<D>(target: &mut D, labels: &[u8; 16]) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    target.clear(Gray4::WHITE)?;
    let area = target.bounding_box();
    let (w, h) = (area.size.width as i32, area.size.height as i32);
    let text = MonoTextStyle::new(&FONT_10X20, Gray4::BLACK);
    let top = TextStyleBuilder::new().baseline(Baseline::Top);
    let bottom = TextStyleBuilder::new().baseline(Baseline::Bottom);

    area.into_styled(PrimitiveStyle::with_stroke(Gray4::BLACK, 1))
        .draw(target)?;

    Text::with_text_style("x0 y0", Point::new(4, 4), text, top.build()).draw(target)?;
    let tr = fmt_buf!(16, "x{} y0", w - 1);
    Text::with_text_style(
        tr.as_str(),
        Point::new(w - 5, 4),
        text,
        top.alignment(Alignment::Right).build(),
    )
    .draw(target)?;
    let bl = fmt_buf!(16, "x0 y{}", h - 1);
    Text::with_text_style(bl.as_str(), Point::new(4, h - 4), text, bottom.build()).draw(target)?;
    let br = fmt_buf!(16, "x{} y{}", w - 1, h - 1);
    Text::with_text_style(
        br.as_str(),
        Point::new(w - 5, h - 4),
        text,
        bottom.alignment(Alignment::Right).build(),
    )
    .draw(target)?;

    // 16 gray bars, black to white, in the middle band.
    let (bar_top, bar_h) = (h / 4, h / 2);
    let bar_w = (w - 2 * 20) / 16;
    for level in 0..16u8 {
        let x = 20 + level as i32 * bar_w;
        Rectangle::new(
            Point::new(x, bar_top),
            Size::new(bar_w as u32, bar_h as u32),
        )
        .into_styled(PrimitiveStyle::with_fill(Gray4::new(level)))
        .draw(target)?;
        // Black on a white patch: readable on every bar, however dark.
        let label = fmt_buf!(4, "{}", labels[level as usize]);
        let at = Point::new(x + bar_w / 2, bar_top + bar_h - 6);
        Rectangle::with_center(at - Point::new(0, 10), Size::new(28, 22))
            .into_styled(PrimitiveStyle::with_fill(Gray4::WHITE))
            .draw(target)?;
        Text::with_text_style(
            label.as_str(),
            at,
            text,
            bottom.alignment(Alignment::Center).build(),
        )
        .draw(target)?;
    }

    Rectangle::new(
        Point::new(19, bar_top - 1),
        Size::new(16 * bar_w as u32 + 2, bar_h as u32 + 2),
    )
    .into_styled(PrimitiveStyle::with_stroke(Gray4::BLACK, 1))
    .draw(target)?;

    // Fine lines to judge sharpness: 1 px black / 1 px white alternating.
    let stripes_top = bar_top + bar_h + 16;
    for i in 0..20 {
        let x = 20 + 2 * i;
        Rectangle::new(Point::new(x, stripes_top), Size::new(1, 40))
            .into_styled(PrimitiveStyle::with_fill(Gray4::BLACK))
            .draw(target)?;
    }
    Text::with_text_style(
        "Ferrovelo panel test",
        Point::new(w / 2, bar_top - 16),
        text,
        bottom.alignment(Alignment::Center).build(),
    )
    .draw(target)?;
    Ok(())
}
