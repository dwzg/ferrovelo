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

/// Bars of the lighten calibration: two rows of 16, in landscape.
fn lighten_bar(row: i32, i: i32) -> Rectangle {
    let w = (960 - 40) / 16;
    Rectangle::new(
        Point::new(20 + i * w, 70 + row * 240),
        Size::new(w as u32 - 4, 170),
    )
}

/// Measures how far a lighten pulse moves a pixel, compared with a darken
/// pulse. Shown with [`crate::epd::Waveform::CALIBRATION`] in two steps:
///
/// 1. `lightened == false`, full update: top row bar `D n` is white
///    darkened by n pulses; the bottom row is black (15 pulses).
/// 2. `lightened == true`, partial update: bottom bar `L n` lightens by n
///    pulses from that black.
///
/// A bottom bar that matches top bar `D m` says n lighten pulses undo
/// 15 − m darken pulses.
pub fn draw_lighten_calibration<D>(target: &mut D, lightened: bool) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    target.clear(Gray4::WHITE)?;
    let text = MonoTextStyle::new(&FONT_10X20, Gray4::BLACK);
    let centred = TextStyleBuilder::new()
        .alignment(Alignment::Center)
        .baseline(Baseline::Bottom)
        .build();
    Text::with_text_style(
        "top: D n = n darken pulses from white   bottom: L n = n lighten pulses from black",
        Point::new(480, 30),
        text,
        centred,
    )
    .draw(target)?;
    for i in 0..16 {
        // With the calibration waveform level l gets 15 - l pulses.
        let darken = i as u8;
        let top = lighten_bar(0, i);
        top.into_styled(PrimitiveStyle::with_fill(Gray4::new(15 - darken)))
            .draw(target)?;
        let label = fmt_buf!(8, "D{}", darken);
        Text::with_text_style(
            label.as_str(),
            top.top_left + Point::new(28, -4),
            text,
            centred,
        )
        .draw(target)?;

        let bottom = lighten_bar(1, i);
        // Black is 15 pulses; level n is reached from it by n lighten pulses.
        let level = if lightened { i as u8 } else { 0 };
        bottom
            .into_styled(PrimitiveStyle::with_fill(Gray4::new(level)))
            .draw(target)?;
        let label = fmt_buf!(8, "L{}", i);
        Text::with_text_style(
            label.as_str(),
            bottom.top_left + Point::new(28, -4),
            text,
            centred,
        )
        .draw(target)?;
    }
    Ok(())
}

/// Checks partial lightening with the normal waveform: the top row shows
/// the 16 levels from a full update; the bottom row is black after the full
/// update (`lightened == false`) and the same levels after a partial one
/// (`lightened == true`). The rows should match.
pub fn draw_lighten_check<D>(target: &mut D, lightened: bool) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    target.clear(Gray4::WHITE)?;
    let text = MonoTextStyle::new(&FONT_10X20, Gray4::BLACK);
    let centred = TextStyleBuilder::new()
        .alignment(Alignment::Center)
        .baseline(Baseline::Bottom)
        .build();
    Text::with_text_style(
        "top: full update   bottom: black, then partial update (should match)",
        Point::new(480, 30),
        text,
        centred,
    )
    .draw(target)?;
    for i in 0..16 {
        let level = 15 - i as u8;
        let label = fmt_buf!(8, "{}", level);
        for row in 0..2 {
            let bar = lighten_bar(row, i);
            let fill = if row == 1 && !lightened { 0 } else { level };
            bar.into_styled(PrimitiveStyle::with_fill(Gray4::new(fill)))
                .draw(target)?;
            Text::with_text_style(
                label.as_str(),
                bar.top_left + Point::new(28, -4),
                text,
                centred,
            )
            .draw(target)?;
        }
    }
    Ok(())
}

/// Rulers along all four edges, in portrait pixels, to find where the
/// buttons sit beside the screen; touches are marked with [`draw_touch`].
pub fn draw_ruler<D>(target: &mut D) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    use super::font::{self, Align, VAlign};
    use super::kit;
    let area = target.bounding_box();
    let (w, h) = (area.size.width as i32, area.size.height as i32);
    target.clear(Gray4::WHITE)?;
    let black = Gray4::BLACK;
    let tick = |t: i32| match t % 100 {
        0 => 40,
        50 => 22,
        _ => 10,
    };
    for y in (0..h).step_by(10) {
        let l = tick(y);
        kit::fill(
            target,
            Rectangle::new(Point::new(0, y), Size::new(l as u32, 2)),
            black,
        )?;
        kit::fill(
            target,
            Rectangle::new(Point::new(w - l, y), Size::new(l as u32, 2)),
            black,
        )?;
        if y % 100 == 0 && y > 0 && y < h - 100 {
            let n = fmt_buf!(6, "{}", y);
            kit::label(
                target,
                n.as_str(),
                Point::new(46, y - 13),
                Align::Left,
                black,
            )?;
            kit::label(
                target,
                n.as_str(),
                Point::new(w - 46, y - 13),
                Align::Right,
                black,
            )?;
        }
    }
    for x in (0..w).step_by(10) {
        let l = tick(x);
        kit::fill(
            target,
            Rectangle::new(Point::new(x, 0), Size::new(2, l as u32)),
            black,
        )?;
        kit::fill(
            target,
            Rectangle::new(Point::new(x, h - l), Size::new(2, l as u32)),
            black,
        )?;
        if x % 100 == 0 && x > 100 && x < w - 100 {
            let n = fmt_buf!(6, "{}", x);
            kit::label(target, n.as_str(), Point::new(x, 50), Align::Center, black)?;
            kit::label(
                target,
                n.as_str(),
                Point::new(x, h - 76),
                Align::Center,
                black,
            )?;
        }
    }
    let c = w / 2;
    for (i, line) in [
        "WHERE ARE",
        "BOOT AND IO48?",
        "READ THE NUMBER",
        "BESIDE EACH ONE",
        "",
        "TAP ANYWHERE:",
        "A CROSS SHOULD",
        "SHOW UNDER",
        "YOUR FINGER",
    ]
    .iter()
    .enumerate()
    {
        font::LABEL.draw(
            target,
            line,
            Point::new(c, 330 + i as i32 * 40),
            Align::Center,
            VAlign::Baseline,
            black,
        )?;
    }
    Ok(())
}

/// A cross where the screen was touched, with its coordinates.
pub fn draw_touch<D>(target: &mut D, at: Point) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    use super::font::Align;
    use super::kit;
    let black = Gray4::BLACK;
    kit::fill(target, Rectangle::with_center(at, Size::new(60, 4)), black)?;
    kit::fill(target, Rectangle::with_center(at, Size::new(4, 60)), black)?;
    let n = fmt_buf!(12, "{},{}", at.x, at.y);
    let w = target.bounding_box().size.width as i32;
    let align = if at.x > w / 2 {
        Align::Right
    } else {
        Align::Left
    };
    let dx = if at.x > w / 2 { -10 } else { 10 };
    kit::label(target, n.as_str(), at + Point::new(dx, 10), align, black)?;
    Ok(())
}
