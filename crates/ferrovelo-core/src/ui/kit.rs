//! Building blocks shared by the screens: the grid, the status row, data
//! fields, hatch patterns and button hints.
//!
//! The visual rules (see `docs/ui-design.md`): black on white, one
//! typeface, 1-bit for anything that changes while riding, gray only in
//! the map. Layout never moves: every element has a fixed box.

use embedded_graphics::pixelcolor::Gray4;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Circle, Line, PrimitiveStyle, Rectangle};

use super::font::{self, Align, Font, VAlign};
use crate::fmt_buf;

pub const MARGIN: i32 = 20;
pub const STATUS_H: i32 = 48;
/// Top of the bottom band shared by the last row of fields and the drawer.
pub const DRAWER_TOP: i32 = 752;
/// Width of rules between fields.
pub const RULE: u32 = 2;
/// Extra space between label letters.
pub const TRACKING: i32 = 2;

pub fn fill<D>(target: &mut D, area: Rectangle, color: Gray4) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    target.fill_solid(&area, color)
}

pub fn hline<D>(target: &mut D, x0: i32, x1: i32, y: i32, width: u32) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    fill(
        target,
        Rectangle::new(
            Point::new(x0, y - width as i32 / 2),
            Size::new((x1 - x0).max(0) as u32, width),
        ),
        Gray4::BLACK,
    )
}

pub fn vline<D>(target: &mut D, x: i32, y0: i32, y1: i32, width: u32) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    fill(
        target,
        Rectangle::new(
            Point::new(x - width as i32 / 2, y0),
            Size::new(width, (y1 - y0).max(0) as u32),
        ),
        Gray4::BLACK,
    )
}

/// A rectangle outline drawn inside `area`.
pub fn frame<D>(target: &mut D, area: Rectangle, width: u32, color: Gray4) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (x, y) = (area.top_left.x, area.top_left.y);
    let (w, h) = (area.size.width, area.size.height);
    let (r, b) = (x + w as i32 - width as i32, y + h as i32 - width as i32);
    fill(
        target,
        Rectangle::new(Point::new(x, y), Size::new(w, width)),
        color,
    )?;
    fill(
        target,
        Rectangle::new(Point::new(x, b), Size::new(w, width)),
        color,
    )?;
    fill(
        target,
        Rectangle::new(Point::new(x, y), Size::new(width, h)),
        color,
    )?;
    fill(
        target,
        Rectangle::new(Point::new(r, y), Size::new(width, h)),
        color,
    )
}

/// An uppercase label, tracked out.
pub fn label<D>(
    target: &mut D,
    text: &str,
    at: Point,
    align: Align,
    color: Gray4,
) -> Result<Rectangle, D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    font::LABEL.draw_tracked(target, text, at, align, VAlign::CapTop, color, TRACKING)
}

/// Five steps of ink density, from white (0) to black (4), as 1-bit
/// patterns: they survive partial updates and read without colour.
/// Used for gradient bins.
pub fn hatch<D>(target: &mut D, area: Rectangle, level: u8) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let level = level.min(4);
    if level == 4 {
        return fill(target, area, Gray4::BLACK);
    }
    fill(target, area, Gray4::WHITE)?;
    if level == 0 {
        return Ok(());
    }
    // Diagonal lines: spacing and width per level.
    let (step, width) = match level {
        1 => (12, 2),
        2 => (8, 3),
        _ => (6, 4),
    };
    let (x0, y0) = (area.top_left.x, area.top_left.y);
    let points = area
        .points()
        .filter(|p| ((p.x - x0) + (p.y - y0)).rem_euclid(step) < width);
    target.draw_iter(points.map(|p| Pixel(p, Gray4::BLACK)))
}

/// White diagonal stripes over an area: marks values that are no longer
/// current. E-paper keeps showing the last image, so old data must look old.
pub fn fade<D>(target: &mut D, area: Rectangle) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (x0, y0) = (area.top_left.x, area.top_left.y);
    let points = area
        .points()
        .filter(|p| ((p.x - x0) - (p.y - y0)).rem_euclid(10) < 4);
    target.draw_iter(points.map(|p| Pixel(p, Gray4::WHITE)))
}

/// The two buttons the UI uses, named as printed on the board. (PWR and
/// RST on the other side are the board's own.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    /// BOOT: pages, start/stop, acknowledge.
    Boot,
    /// IO48, next to BOOT: start, pause, end.
    Io48,
    /// The touch screen: calls to the group.
    Touch,
}

/// A field for screens read standing still, in less height than
/// [`field`]: name and unit on top, the value below in [`font::MEDIUM`].
/// Needs about 120 px.
pub fn compact_field<D>(
    target: &mut D,
    area: Rectangle,
    name: &str,
    unit: &str,
    value: &str,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (x, y) = (area.top_left.x, area.top_left.y);
    let (w, h) = (area.size.width as i32, area.size.height as i32);
    let pad = 12;
    let r = label(
        target,
        name,
        Point::new(x + pad + 4, y + pad),
        Align::Left,
        Gray4::BLACK,
    )?;
    // The unit only if it fits beside the name.
    let room = w - 2 * (pad + 4) - r.size.width as i32 - 12;
    if font::LABEL.width(unit, TRACKING) <= room {
        label(
            target,
            unit,
            Point::new(x + w - pad - 4, y + pad),
            Align::Right,
            Gray4::BLACK,
        )?;
    }
    font::MEDIUM.draw(
        target,
        value,
        Point::new(x + w - pad - 4, y + h - pad),
        Align::Right,
        VAlign::Baseline,
        Gray4::BLACK,
    )?;
    Ok(())
}

/// One line of a list: "DISTANCE KM" on the left, the value on the right.
pub fn list_row<D>(
    target: &mut D,
    area: Rectangle,
    name: &str,
    unit: &str,
    value: &str,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let y = area.center().y;
    let r = label(
        target,
        name,
        Point::new(area.top_left.x + MARGIN, y - font::LABEL.cap / 2),
        Align::Left,
        Gray4::BLACK,
    )?;
    label(
        target,
        unit,
        Point::new(
            r.top_left.x + r.size.width as i32 + 10,
            y - font::LABEL.cap / 2,
        ),
        Align::Left,
        Gray4::BLACK,
    )?;
    font::MEDIUM.draw(
        target,
        value,
        Point::new(area.top_left.x + area.size.width as i32 - MARGIN, y),
        Align::Right,
        VAlign::CapMiddle,
        Gray4::BLACK,
    )?;
    Ok(())
}

/// Where BOOT sits beside the screen, on the left edge (portrait y).
pub const BOOT_Y: i32 = 585;
/// Where IO48 sits, below BOOT.
pub const IO48_Y: i32 = 698;

/// The tab beside BOOT: small, as BOOT never starts or ends anything.
pub const BOOT_TAB: Rectangle = Rectangle::new(Point::new(0, BOOT_Y - 26), Size::new(240, 52));

/// The tab beside IO48, `width` wide: big, as it starts and stops rides.
pub const fn io48_tab(width: u32) -> Rectangle {
    Rectangle::new(Point::new(0, IO48_Y - 48), Size::new(width, 96))
}

/// The tab for `button` on the left edge, beside the button itself, saying
/// what it does now. On the screens where touch works, touching the tab
/// does the same as pressing the button. `primary` is the black one.
pub fn side_tab<D>(
    target: &mut D,
    area: Rectangle,
    label: &str,
    primary: bool,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (fg, bg) = if primary {
        (Gray4::WHITE, Gray4::BLACK)
    } else {
        (Gray4::BLACK, Gray4::WHITE)
    };
    fill(target, area, bg)?;
    if !primary {
        frame(target, area, 4, Gray4::BLACK)?;
    }
    // A notch at the edge, pointing at the button.
    let (x, y) = (area.top_left.x, area.center().y);
    fill(
        target,
        Rectangle::new(Point::new(x, y - 14), Size::new(10, 28)),
        fg,
    )?;
    let w = area.size.width as i32 - 24 - 12;
    let fonts: &[&font::Font] = if area.size.height >= 90 {
        &[&font::MEDIUM, &font::TEXT, &font::LABEL]
    } else {
        &[&font::TEXT, &font::LABEL]
    };
    let f = font::fit(fonts, label, w);
    f.draw(
        target,
        label,
        Point::new(x + 12 + w / 2 + 12, y),
        Align::Center,
        VAlign::CapMiddle,
        fg,
    )?;
    Ok(())
}

/// A tab beside a held button: `label` above a bar filled `done` of `of`
/// steps, growing away from the button. It says to keep holding, and
/// when the bar is full the hold acts.
pub fn hold_tab<D>(
    target: &mut D,
    area: Rectangle,
    label: &str,
    done: u8,
    of: u8,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    fill(target, area, Gray4::WHITE)?;
    frame(target, area, 4, Gray4::BLACK)?;
    let (x, y) = (area.top_left.x, area.top_left.y);
    let (w, h) = (area.size.width as i32, area.size.height as i32);
    fill(
        target,
        Rectangle::new(Point::new(x, y + h / 2 - 14), Size::new(10, 28)),
        Gray4::BLACK,
    )?;
    let inner = w - 24 - 24;
    font::fit(&[&font::TEXT, &font::LABEL], label, inner).draw(
        target,
        label,
        Point::new(x + 24 + inner / 2, y + 30),
        Align::Center,
        VAlign::CapMiddle,
        Gray4::BLACK,
    )?;
    let bar = Rectangle::new(Point::new(x + 24, y + 54), Size::new(inner as u32, 26));
    frame(target, bar, 3, Gray4::BLACK)?;
    let filled = inner * i32::from(done.min(of)) / i32::from(of.max(1));
    fill(
        target,
        Rectangle::new(bar.top_left, Size::new(filled as u32, bar.size.height)),
        Gray4::BLACK,
    )
}

/// A chevron pointing right, its tip at `tip`, `size` px tall each way:
/// "touch to open".
pub fn chevron<D>(target: &mut D, tip: Point, size: i32) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let style = PrimitiveStyle::with_stroke(Gray4::BLACK, 5);
    for dy in [-size, size] {
        Line::new(Point::new(tip.x - size, tip.y + dy), tip)
            .into_styled(style)
            .draw(target)?;
    }
    Ok(())
}

/// Slim marks on the left edge beside BOOT and IO48, on the ride pages
/// while riding: they show where the buttons are and cover nothing.
pub fn side_marks<D>(target: &mut D) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    for (y, h) in [(BOOT_Y, 52), (IO48_Y, 96)] {
        fill(
            target,
            Rectangle::new(Point::new(0, y - h / 2), Size::new(8, h as u32)),
            Gray4::BLACK,
        )?;
    }
    Ok(())
}

/// A button on the touch screen: its label and, under it, the physical
/// key that does the same, so both ways are learned together. `primary`
/// is the black one.
pub fn touch_button<D>(
    target: &mut D,
    area: Rectangle,
    label: &str,
    key: Option<(Button, &str)>,
    primary: bool,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (fg, bg) = if primary {
        (Gray4::WHITE, Gray4::BLACK)
    } else {
        (Gray4::BLACK, Gray4::WHITE)
    };
    fill(target, area, bg)?;
    if !primary {
        frame(target, area, 4, Gray4::BLACK)?;
    }
    let (w, h) = (area.size.width as i32, area.size.height as i32);
    let cx = area.top_left.x + w / 2;
    let fonts: &[&font::Font] = if h >= 140 {
        &[&font::MEDIUM, &font::TEXT, &font::LABEL]
    } else {
        &[&font::TEXT, &font::LABEL]
    };
    let f = font::fit(fonts, label, w - 24);
    let mid = area.top_left.y + if key.is_some() { h / 3 } else { h / 2 };
    f.draw(
        target,
        label,
        Point::new(cx, mid),
        Align::Center,
        VAlign::CapMiddle,
        fg,
    )?;
    if let Some((button, what)) = key {
        button_hint(
            target,
            button,
            what,
            Point::new(cx, mid + f.cap / 2 + 16),
            Align::Center,
            primary,
        )?;
    }
    Ok(())
}

/// A small inverted key cap, "BOOT", followed by what it does: "hold to start".
pub fn button_hint<D>(
    target: &mut D,
    button: Button,
    action: &str,
    at: Point,
    align: Align,
    inverted: bool,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (fg, bg) = if inverted {
        (Gray4::WHITE, Gray4::BLACK)
    } else {
        (Gray4::BLACK, Gray4::WHITE)
    };
    let key = match button {
        Button::Boot => "BOOT",
        Button::Io48 => "IO48",
        Button::Touch => "TOUCH",
    };
    let f = &font::LABEL;
    let pad = 8;
    let key_w = f.width(key, TRACKING) + 2 * pad;
    let gap = 12;
    let total = key_w + gap + f.width(action, 0);
    let x = match align {
        Align::Left => at.x,
        Align::Center => at.x - total / 2,
        Align::Right => at.x - total,
    };
    let cap = Rectangle::new(
        Point::new(x, at.y - pad),
        Size::new(key_w as u32, (f.cap + 2 * pad) as u32),
    );
    fill(target, cap, fg)?;
    f.draw_tracked(
        target,
        key,
        Point::new(x + pad, at.y),
        Align::Left,
        VAlign::CapTop,
        bg,
        TRACKING,
    )?;
    f.draw(
        target,
        action,
        Point::new(x + key_w + gap, at.y),
        Align::Left,
        VAlign::CapTop,
        fg,
    )?;
    Ok(())
}

/// What the status row shows. Following the "dark cockpit" rule it shows
/// little when all is well: the clock, the page, recording and battery;
/// problems (no GPS fix, a lost sensor) appear as inverted tags.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Status {
    pub clock: (u8, u8),
    pub battery_pct: u8,
    pub recording: bool,
    pub paused: bool,
    pub gps_fix: bool,
    /// Riders heard in the group ride, if in one.
    pub riders: Option<u8>,
    /// A tag for a problem, shown inverted: "NO GPS", "HR LOST".
    pub warning: Option<&'static str>,
    /// (current page, page count) for the page dots.
    pub page: (u8, u8),
}

/// Draws the status row across the top, over whatever is there.
pub fn status_row<D>(target: &mut D, width: i32, s: &Status) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    fill(
        target,
        Rectangle::new(Point::zero(), Size::new(width as u32, STATUS_H as u32)),
        Gray4::WHITE,
    )?;
    let f = &font::LABEL;
    let mid = STATUS_H / 2 - 2;
    let clock = fmt_buf!(8, "{:02}:{:02}", s.clock.0, s.clock.1);
    f.draw(
        target,
        clock.as_str(),
        Point::new(MARGIN, mid),
        Align::Left,
        VAlign::CapMiddle,
        Gray4::BLACK,
    )?;

    // Page dots, centred: the current one filled.
    let (page, pages) = s.page;
    if pages > 1 {
        let pitch = 22;
        let x0 = width / 2 - (pages as i32 - 1) * pitch / 2;
        for i in 0..pages as i32 {
            let c = Point::new(x0 + i * pitch, mid);
            let dot = Circle::with_center(c, 12);
            if i == page as i32 {
                dot.into_styled(PrimitiveStyle::with_fill(Gray4::BLACK))
                    .draw(target)?;
            } else {
                dot.into_styled(PrimitiveStyle::with_stroke(Gray4::BLACK, 2))
                    .draw(target)?;
            }
        }
    }

    // From the right: battery, then recording, riders, warning.
    let mut x = width - MARGIN;
    let body = Rectangle::new(Point::new(x - 40, mid - 10), Size::new(36, 20));
    frame(target, body, 3, Gray4::BLACK)?;
    fill(
        target,
        Rectangle::new(Point::new(x - 4, mid - 5), Size::new(4, 10)),
        Gray4::BLACK,
    )?;
    let level = (30 * s.battery_pct.min(100) as u32 / 100).max(1);
    fill(
        target,
        Rectangle::new(Point::new(x - 37, mid - 7), Size::new(level, 14)),
        Gray4::BLACK,
    )?;
    x -= 48;
    let pct = fmt_buf!(8, "{}%", s.battery_pct);
    let r = f.draw(
        target,
        pct.as_str(),
        Point::new(x, mid),
        Align::Right,
        VAlign::CapMiddle,
        Gray4::BLACK,
    )?;
    x = r.top_left.x - 18;

    if s.recording {
        if s.paused {
            // Two bars: paused.
            for dx in [-14, -6] {
                fill(
                    target,
                    Rectangle::new(Point::new(x + dx, mid - 9), Size::new(5, 18)),
                    Gray4::BLACK,
                )?;
            }
        } else {
            Circle::with_center(Point::new(x - 8, mid), 16)
                .into_styled(PrimitiveStyle::with_fill(Gray4::BLACK))
                .draw(target)?;
        }
        x -= 30;
    }
    if let Some(n) = s.riders {
        // Three small heads: the group.
        let n = fmt_buf!(4, "{}", n);
        let r = f.draw(
            target,
            n.as_str(),
            Point::new(x, mid),
            Align::Right,
            VAlign::CapMiddle,
            Gray4::BLACK,
        )?;
        let gx = r.top_left.x - 8;
        for (dx, dy) in [(-22, 2), (-8, 2), (-15, -6)] {
            Circle::with_center(Point::new(gx + dx, mid + dy), 10)
                .into_styled(PrimitiveStyle::with_fill(Gray4::BLACK))
                .draw(target)?;
            Circle::with_center(Point::new(gx + dx, mid + dy), 10)
                .into_styled(PrimitiveStyle::with_stroke(Gray4::WHITE, 2))
                .draw(target)?;
        }
        x = gx - 40;
    }
    let warning = s.warning.or((!s.gps_fix).then_some("NO GPS"));
    if let Some(w) = warning {
        let tw = f.width(w, TRACKING);
        let tag = Rectangle::new(
            Point::new(x - tw - 16, mid - f.cap / 2 - 7),
            Size::new((tw + 16) as u32, (f.cap + 14) as u32),
        );
        fill(target, tag, Gray4::BLACK)?;
        f.draw_tracked(
            target,
            w,
            Point::new(x - 8, mid),
            Align::Right,
            VAlign::CapMiddle,
            Gray4::WHITE,
            TRACKING,
        )?;
    }
    hline(target, 0, width, STATUS_H - 1, RULE)
}

/// One data field: label at the top left, unit at the top right, the value
/// right-aligned at the bottom so its digits never move. The value gets
/// the largest of `fonts` it fits in.
#[allow(clippy::too_many_arguments)]
pub fn field<D>(
    target: &mut D,
    area: Rectangle,
    name: &str,
    unit: &str,
    value: &str,
    fonts: &[&Font],
    stale: bool,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (x, y) = (area.top_left.x, area.top_left.y);
    let (w, h) = (area.size.width as i32, area.size.height as i32);
    let pad = MARGIN - 4;
    let r = label(
        target,
        name,
        Point::new(x + pad, y + pad),
        Align::Left,
        Gray4::BLACK,
    )?;
    // The unit only where it fits beside the label.
    let room = w - 2 * pad - r.size.width as i32 - 12;
    if font::LABEL.width(unit, TRACKING) <= room {
        label(
            target,
            unit,
            Point::new(x + w - pad, y + pad),
            Align::Right,
            Gray4::BLACK,
        )?;
    }
    let room_h = h - pad * 3 - font::LABEL.cap;
    let candidates = fonts.iter().copied().filter(|f| f.cap <= room_h);
    let mut best = fonts.last().copied().unwrap_or(&font::MEDIUM);
    for f in candidates {
        if f.width(value, 0) <= w - 2 * pad {
            best = f;
            break;
        }
    }
    // Centre the digits in the space below the label.
    let top = y + pad + font::LABEL.cap;
    let baseline = top + (h - (top - y) + best.cap) / 2;
    let drawn = best.draw(
        target,
        value,
        Point::new(x + w - pad, baseline),
        Align::Right,
        VAlign::Baseline,
        Gray4::BLACK,
    )?;
    if stale {
        fade(target, drawn)?;
    }
    Ok(())
}

/// A field's area with rules: the grid draws its rules once, fields fill
/// inside them.
pub fn grid_rules<D>(target: &mut D, area: Rectangle, columns: i32) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (x, y) = (area.top_left.x, area.top_left.y);
    let (w, h) = (area.size.width as i32, area.size.height as i32);
    // Inside the area, so redrawing one area never touches its neighbour.
    fill(
        target,
        Rectangle::new(area.top_left, Size::new(w as u32, RULE)),
        Gray4::BLACK,
    )?;
    for c in 1..columns {
        vline(target, x + w * c / columns, y, y + h, RULE)?;
    }
    Ok(())
}

/// A straight line of a given width between two points.
pub fn stroke<D>(
    target: &mut D,
    a: Point,
    b: Point,
    width: u32,
    color: Gray4,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    Line::new(a, b)
        .into_styled(PrimitiveStyle::with_stroke(color, width))
        .draw(target)
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::framebuffer::{BUFFER_LEN, Framebuffer, Rotation};
    use std::vec;

    #[test]
    fn hatch_levels_get_darker() {
        let mut buf = vec![0u8; BUFFER_LEN];
        let mut fb = Framebuffer::new(&mut buf, Rotation::Portrait);
        let area = Rectangle::new(Point::zero(), Size::new(60, 60));
        let mut last = 0;
        for level in 0..=4 {
            hatch(&mut fb, area, level).unwrap();
            let black = area
                .points()
                .filter(|p| fb.pixel(*p) == Some(Gray4::BLACK))
                .count();
            assert!(level == 0 || black > last, "level {level}: {black}");
            last = black;
        }
        assert_eq!(last, 3600);
    }
}
