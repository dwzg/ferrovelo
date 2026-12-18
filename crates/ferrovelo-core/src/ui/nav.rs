//! Navigation panel: the next turn, distance to it, and distance left.
//! Drawn across the top of the map.

use embedded_graphics::mono_font::{MonoTextStyle, ascii::FONT_10X20};
use embedded_graphics::pixelcolor::Gray4;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Line, PrimitiveStyle, Rectangle, Triangle};
use embedded_graphics::text::{Alignment, Baseline, Text, TextStyleBuilder};

use super::segment::{self, SegmentStyle};
use crate::fmt_buf;

/// What the arrow shows. Mirrors the navigation crate's turn kinds, plus
/// states that have no turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnIcon {
    Straight,
    SlightLeft,
    Left,
    SharpLeft,
    SlightRight,
    Right,
    SharpRight,
    UTurn,
    Finish,
}

impl TurnIcon {
    /// Exit direction in degrees, clockwise from straight ahead.
    fn angle(self) -> Option<f32> {
        Some(match self {
            TurnIcon::Straight => 0.0,
            TurnIcon::SlightLeft => -45.0,
            TurnIcon::Left => -90.0,
            TurnIcon::SharpLeft => -135.0,
            TurnIcon::SlightRight => 45.0,
            TurnIcon::Right => 90.0,
            TurnIcon::SharpRight => 135.0,
            TurnIcon::UTurn | TurnIcon::Finish => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavPanel {
    pub icon: TurnIcon,
    /// Distance to the turn (or to the route when off route).
    pub distance_m: f32,
    pub remaining_m: f32,
    pub off_route: bool,
}

pub const PANEL_H: u32 = 96;

/// Draws the panel along the top edge of `area`.
pub fn draw<D>(target: &mut D, area: &Rectangle, nav: &NavPanel) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let panel = Rectangle::new(area.top_left, Size::new(area.size.width, PANEL_H));
    let invert = nav.off_route;
    let (bg, fg) = if invert {
        (Gray4::BLACK, Gray4::WHITE)
    } else {
        (Gray4::WHITE, Gray4::BLACK)
    };
    panel
        .into_styled(PrimitiveStyle::with_fill(bg))
        .draw(target)?;
    let bottom = panel.top_left.y + PANEL_H as i32;
    Line::new(
        Point::new(panel.top_left.x, bottom),
        Point::new(panel.top_left.x + panel.size.width as i32, bottom),
    )
    .into_styled(PrimitiveStyle::with_stroke(Gray4::BLACK, 3))
    .draw(target)?;

    let x0 = panel.top_left.x;
    let y0 = panel.top_left.y;
    let label = MonoTextStyle::new(&FONT_10X20, fg);

    // Icon box.
    let icon_c = Point::new(x0 + PANEL_H as i32 / 2 + 4, y0 + PANEL_H as i32 / 2);
    if invert {
        draw_warning(target, icon_c, PANEL_H as i32 - 24, fg)?;
    } else {
        draw_icon(target, icon_c, PANEL_H as i32 - 24, nav.icon, fg)?;
    }

    // Distance to the turn, big.
    let (value, unit) = distance_parts(nav.distance_m);
    let style = SegmentStyle::with_height(56, fg);
    let vx = x0 + PANEL_H as i32 + 12;
    let vy = y0 + (PANEL_H as i32 - 56) / 2;
    let w = segment::draw(target, value.as_str(), Point::new(vx, vy), &style)?;
    let bottom_text = TextStyleBuilder::new().baseline(Baseline::Bottom).build();
    Text::with_text_style(
        unit,
        Point::new(vx + w as i32 + 8, vy + 56),
        label,
        bottom_text,
    )
    .draw(target)?;

    // Remaining distance, right-aligned.
    let right = TextStyleBuilder::new()
        .alignment(Alignment::Right)
        .baseline(Baseline::Top)
        .build();
    let rx = x0 + panel.size.width as i32 - 12;
    let caption = if invert { "OFF ROUTE" } else { "to go" };
    Text::with_text_style(caption, Point::new(rx, y0 + 16), label, right).draw(target)?;
    let (rv, ru) = distance_parts(nav.remaining_m);
    let remaining = fmt_buf!(16, "{} {}", rv.as_str(), ru);
    Text::with_text_style(remaining.as_str(), Point::new(rx, y0 + 52), label, right)
        .draw(target)?;
    Ok(())
}

/// "350" "m", "1.2" "km", "12" "km".
fn distance_parts(m: f32) -> (crate::ui::StrBuf<8>, &'static str) {
    let m = if m.is_finite() { m.max(0.0) } else { 0.0 };
    if m < 1000.0 {
        // Round to 10 m: GNSS is not more precise than that anyway.
        (fmt_buf!(8, "{}", ((m + 5.0) / 10.0) as u32 * 10), "m")
    } else if m < 10_000.0 {
        let tenths = ((m + 50.0) / 100.0) as u32;
        (fmt_buf!(8, "{}.{}", tenths / 10, tenths % 10), "km")
    } else {
        (fmt_buf!(8, "{}", ((m + 500.0) / 1000.0) as u32), "km")
    }
}

/// A warning sign: an outlined triangle with an exclamation mark.
fn draw_warning<D>(target: &mut D, c: Point, size: i32, color: Gray4) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let h = size / 2;
    let w = (size as f32 * 0.58) as i32;
    Triangle::new(
        c + Point::new(0, -h),
        c + Point::new(w, h),
        c + Point::new(-w, h),
    )
    .into_styled(PrimitiveStyle::with_stroke(color, 5))
    .draw(target)?;
    let bar = PrimitiveStyle::with_stroke(color, 6);
    Line::new(c + Point::new(0, -h / 3), c + Point::new(0, h / 3))
        .into_styled(bar)
        .draw(target)?;
    Rectangle::with_center(c + Point::new(0, h * 2 / 3), Size::new(7, 7))
        .into_styled(PrimitiveStyle::with_fill(color))
        .draw(target)
}

/// A turn arrow: a stem from the bottom to the centre, then a shaft out at
/// the turn angle, ending in an arrow head.
fn draw_icon<D>(
    target: &mut D,
    c: Point,
    size: i32,
    icon: TurnIcon,
    color: Gray4,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let stroke = PrimitiveStyle::with_stroke(color, (size / 8).max(3) as u32);
    let fill = PrimitiveStyle::with_fill(color);
    let r = size / 2;
    let head = |tip: Point, dir: (f32, f32)| {
        let (dx, dy) = dir;
        let h = r as f32 * 0.5;
        let back = Point::new(tip.x - (dx * h) as i32, tip.y - (dy * h) as i32);
        let side = Point::new((-dy * h * 0.6) as i32, (dx * h * 0.6) as i32);
        Triangle::new(tip, back + side, back - side).into_styled(fill)
    };
    match icon {
        TurnIcon::Finish => {
            // Chequered flag: 3×3 squares.
            let s = size / 3;
            let tl = c - Point::new(size / 2, size / 2);
            for i in 0..3 {
                for j in 0..3 {
                    if (i + j) % 2 == 0 {
                        Rectangle::new(
                            tl + Point::new(i * s, j * s),
                            Size::new(s as u32, s as u32),
                        )
                        .into_styled(fill)
                        .draw(target)?;
                    }
                }
            }
            Rectangle::new(tl, Size::new((3 * s) as u32, (3 * s) as u32))
                .into_styled(PrimitiveStyle::with_stroke(color, 2))
                .draw(target)
        }
        TurnIcon::UTurn => {
            let l = c + Point::new(r / 3, r);
            let top_l = c + Point::new(r / 3, -r / 2);
            let top_r = c + Point::new(-r / 2, -r / 2);
            let tip = c + Point::new(-r / 2, r / 2);
            Line::new(l, top_l).into_styled(stroke).draw(target)?;
            Line::new(top_l, top_r).into_styled(stroke).draw(target)?;
            Line::new(top_r, tip).into_styled(stroke).draw(target)?;
            head(tip + Point::new(0, r / 4), (0.0, 1.0)).draw(target)
        }
        _ => {
            let a = icon.angle().unwrap_or(0.0).to_radians();
            let dir = (libm::sinf(a), -libm::cosf(a));
            let start = c + Point::new(0, r);
            Line::new(start, c).into_styled(stroke).draw(target)?;
            let tip = Point::new(
                c.x + (dir.0 * r as f32) as i32,
                c.y + (dir.1 * r as f32) as i32,
            );
            Line::new(c, tip).into_styled(stroke).draw(target)?;
            head(tip, dir).draw(target)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_formatting() {
        let f = |m| {
            let (v, u) = distance_parts(m);
            let mut s = crate::ui::StrBuf::<16>::default();
            core::fmt::Write::write_fmt(&mut s, format_args!("{} {u}", v.as_str())).unwrap();
            s
        };
        assert_eq!(f(0.0).as_str(), "0 m");
        assert_eq!(f(347.0).as_str(), "350 m");
        assert_eq!(f(996.0).as_str(), "1000 m");
        assert_eq!(f(1249.0).as_str(), "1.2 km");
        assert_eq!(f(9_960.0).as_str(), "10.0 km");
        assert_eq!(f(42_600.0).as_str(), "43 km");
        assert_eq!(f(f32::NAN).as_str(), "0 m");
    }
}
