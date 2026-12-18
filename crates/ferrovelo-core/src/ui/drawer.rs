//! The drawer: the bottom band of every ride page, where context appears
//! by itself when it matters (the next turn, a climb, a call from the
//! group) and covers the lowest-priority row of fields. Nothing else on
//! the page moves, and only this band is refreshed.

use embedded_graphics::pixelcolor::Gray4;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle, Triangle};

use super::font::{self, Align, VAlign};
use super::group::Call;
use super::kit::{self, Button, MARGIN, RULE};
use super::nav::{self, NavPanel, TurnIcon};
use crate::flow::Target;
use crate::fmt_buf;

/// A climb in progress, as the drawer shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClimbView {
    /// This climb's number and the count on the route: "climb 2 of 4".
    pub index: u8,
    pub count: u8,
    pub to_top_m: u32,
    pub ascent_left_m: u32,
    /// Gradient here, percent.
    pub grade_pct: i8,
    /// Gradient of the next five 100 m blocks, percent.
    pub ahead: [i8; 5],
    /// How far into the first block the rider is, metres.
    pub into_block_m: u8,
}

/// What the drawer shows, most urgent first (see [`Drawer::pick`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drawer {
    /// This rider's own call to the group.
    OwnCall(Call),
    /// The ride is paused: how to resume or end it.
    Paused,
    /// Another rider calls SOS.
    RiderSos {
        name: [u8; 3],
        distance_m: f32,
        heard_s: u16,
    },
    /// Another rider asks the group to wait.
    RiderWaits {
        name: [u8; 3],
        /// Along the direction of travel: negative = behind.
        ahead_m: f32,
        heard_s: u16,
    },
    OffRoute(NavPanel),
    Turn(NavPanel),
    Climb(ClimbView),
}

/// Gradient in five bins: below 3 %, 3–6, 6–9, 9–12, 12 and up.
pub fn grade_level(pct: i8) -> u8 {
    match pct {
        i8::MIN..3 => 0,
        3..6 => 1,
        6..9 => 2,
        9..12 => 3,
        _ => 4,
    }
}

/// A turn is announced about 15 s ahead, and never later than 200 m out.
pub fn turn_due(nav: &NavPanel, speed_dkmh: u16) -> bool {
    let lead = (speed_dkmh as f32 / 36.0 * 15.0).max(200.0);
    nav.distance_m <= lead
}

impl Drawer {
    /// The drawer for a ride page, if anything is worth showing. With
    /// `always_nav` (the map page) the next turn shows at any distance.
    pub fn pick(data: &super::ride::RideData, always_nav: bool) -> Option<Drawer> {
        if let Some(call) = data.calling {
            return Some(Drawer::OwnCall(call));
        }
        if data.paused {
            return Some(Drawer::Paused);
        }
        if let Some(group) = &data.group
            && let Some(r) = group.call()
        {
            if r.sos {
                return Some(Drawer::RiderSos {
                    name: r.name,
                    distance_m: r.distance_m(),
                    heard_s: r.heard_s,
                });
            }
            return Some(Drawer::RiderWaits {
                name: r.name,
                ahead_m: group.ahead_m(r),
                heard_s: r.heard_s,
            });
        }
        if let Some(nav) = data.nav {
            if nav.off_route {
                return Some(Drawer::OffRoute(nav));
            }
            if always_nav || turn_due(&nav, data.speed_dkmh) {
                return Some(Drawer::Turn(nav));
            }
        }
        data.climb.map(Drawer::Climb)
    }
}

/// Draws the drawer into `area`, rule along its top included.
pub fn draw<D>(target: &mut D, area: Rectangle, drawer: &Drawer) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    kit::fill(target, area, Gray4::WHITE)?;
    match drawer {
        Drawer::OwnCall(call) => own_call(target, area, *call),
        Drawer::Paused => paused(target, area),
        Drawer::RiderSos {
            name,
            distance_m,
            heard_s,
        } => rider_sos(target, area, name, *distance_m, *heard_s),
        Drawer::RiderWaits {
            name,
            ahead_m,
            heard_s,
        } => rider_waits(target, area, name, *ahead_m, *heard_s),
        Drawer::OffRoute(nav) => off_route(target, area, nav),
        Drawer::Turn(nav) => turn(target, area, nav),
        Drawer::Climb(climb) => self::climb(target, area, climb),
    }
}

fn rule<D>(target: &mut D, area: Rectangle) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let top = Rectangle::new(area.top_left, Size::new(area.size.width, RULE * 2));
    kit::fill(target, top, Gray4::BLACK)
}

/// "350 m", "1.2 km", "12 km": value and unit.
pub fn distance(m: f32) -> (crate::ui::StrBuf<8>, &'static str) {
    nav::distance_parts(m)
}

fn turn<D>(target: &mut D, area: Rectangle, nav: &NavPanel) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (x, y) = (area.top_left.x, area.top_left.y);
    let (w, h) = (area.size.width as i32, area.size.height as i32);
    // The arrow, white on a black square: the most salient thing on the page.
    let square = Rectangle::new(area.top_left, Size::new(h as u32, h as u32));
    kit::fill(target, square, Gray4::BLACK)?;
    nav::draw_icon(target, square.center(), h * 5 / 8, nav.icon, Gray4::WHITE)?;
    rule(target, area)?;

    let tx = x + h + MARGIN;
    if nav.icon == TurnIcon::Finish {
        kit::label(
            target,
            "FINISH IN",
            Point::new(tx, y + MARGIN),
            Align::Left,
            Gray4::BLACK,
        )?;
    }
    let (value, unit) = distance(nav.distance_m);
    let r = font::MEDIUM.draw(
        target,
        value.as_str(),
        Point::new(tx, y + 96),
        Align::Left,
        VAlign::Baseline,
        Gray4::BLACK,
    )?;
    font::TEXT.draw(
        target,
        unit,
        Point::new(r.top_left.x + r.size.width as i32 + 8, y + 96),
        Align::Left,
        VAlign::Baseline,
        Gray4::BLACK,
    )?;
    if !nav.street.is_empty() {
        font::TEXT.draw(
            target,
            nav.street.as_str(),
            Point::new(tx, y + 150),
            Align::Left,
            VAlign::Baseline,
            Gray4::BLACK,
        )?;
    }

    // Countdown in four steps (200, 100, 50 m, now) rather than a ticking
    // number: each step is one quick update.
    let steps = [200.0, 100.0, 50.0, 20.0];
    let filled = steps.iter().filter(|&&s| nav.distance_m <= s).count();
    let (bx, by, bh) = (tx, y + h - 34, 16);
    let bw = (w - (tx - x) - MARGIN - 3 * 8) / 4;
    for (i, _) in steps.iter().enumerate() {
        let b = Rectangle::new(
            Point::new(bx + i as i32 * (bw + 8), by),
            Size::new(bw as u32, bh as u32),
        );
        if i < filled {
            kit::fill(target, b, Gray4::BLACK)?;
        } else {
            kit::frame(target, b, 3, Gray4::BLACK)?;
        }
    }
    Ok(())
}

fn off_route<D>(target: &mut D, area: Rectangle, nav: &NavPanel) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (x, y) = (area.top_left.x, area.top_left.y);
    let h = area.size.height as i32;
    kit::fill(target, area, Gray4::BLACK)?;
    let c = Point::new(x + 70, y + h / 2);
    nav::draw_warning(target, c, 96, Gray4::WHITE)?;
    let tx = x + 140;
    font::fit(
        &[&font::MEDIUM, &font::TEXT],
        "OFF ROUTE",
        area.size.width as i32 - 140 - MARGIN,
    )
    .draw(
        target,
        "OFF ROUTE",
        Point::new(tx, y + 96),
        Align::Left,
        VAlign::Baseline,
        Gray4::WHITE,
    )?;
    let (value, unit) = distance(nav.distance_m);
    let line = fmt_buf!(32, "Route {} {} away", value.as_str(), unit);
    font::TEXT.draw(
        target,
        line.as_str(),
        Point::new(tx, y + 150),
        Align::Left,
        VAlign::Baseline,
        Gray4::WHITE,
    )?;
    Ok(())
}

fn climb<D>(target: &mut D, area: Rectangle, c: &ClimbView) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (x, y) = (area.top_left.x, area.top_left.y);
    let (w, h) = (area.size.width as i32, area.size.height as i32);
    rule(target, area)?;
    let title = if c.count > 0 {
        fmt_buf!(24, "CLIMB {} OF {}", c.index, c.count)
    } else {
        fmt_buf!(24, "CLIMB")
    };
    kit::label(
        target,
        title.as_str(),
        Point::new(x + MARGIN, y + MARGIN),
        Align::Left,
        Gray4::BLACK,
    )?;

    // The gradient here, big, with its bin as a swatch.
    let grade = fmt_buf!(8, "{}%", c.grade_pct);
    font::MEDIUM.draw(
        target,
        grade.as_str(),
        Point::new(x + MARGIN, y + 118),
        Align::Left,
        VAlign::Baseline,
        Gray4::BLACK,
    )?;

    // The next 500 m in 100 m blocks, shaded by gradient bin, each block's
    // height by its gradient too: a profile you can read at a glance.
    let bx0 = x + 236;
    let gap = 6;
    let bw = (w - (bx0 - x) - MARGIN - 4 * gap) / 5;
    let floor = y + 128;
    let tallest = 60;
    for (i, &g) in c.ahead.iter().enumerate() {
        let bh = (16 + (g.max(0) as i32 * (tallest - 16)) / 15).min(tallest);
        let b = Rectangle::new(
            Point::new(bx0 + i as i32 * (bw + gap), floor - bh),
            Size::new(bw as u32, bh as u32),
        );
        kit::hatch(target, b, grade_level(g))?;
        kit::frame(target, b, 2, Gray4::BLACK)?;
        let g = fmt_buf!(6, "{}", g);
        font::LABEL.draw(
            target,
            g.as_str(),
            Point::new(b.center().x, floor - bh - 8),
            Align::Center,
            VAlign::Baseline,
            Gray4::BLACK,
        )?;
    }
    // Where the rider is within the first block.
    let tx = bx0 + (c.into_block_m.min(100) as i32 * bw) / 100;
    Triangle::new(
        Point::new(tx, floor + 4),
        Point::new(tx - 9, floor + 18),
        Point::new(tx + 9, floor + 18),
    )
    .into_styled(PrimitiveStyle::with_fill(Gray4::BLACK))
    .draw(target)?;

    let (top, unit) = distance(c.to_top_m as f32);
    let line = fmt_buf!(
        40,
        "{} {}  \u{2022}  {} m to the top",
        top.as_str(),
        unit,
        c.ascent_left_m
    );
    font::TEXT.draw(
        target,
        line.as_str(),
        Point::new(x + MARGIN, y + h - 22),
        Align::Left,
        VAlign::Baseline,
        Gray4::BLACK,
    )?;
    Ok(())
}

/// The touch buttons of the paused drawer, in the bottom band `area`.
pub fn paused_buttons(area: Rectangle) -> [(Rectangle, Target); 2] {
    let top = area.top_left.y + 78;
    let gap = 16;
    let w = (area.size.width as i32 - 2 * MARGIN - gap) / 2;
    let size = Size::new(w as u32, 122);
    [
        (
            Rectangle::new(Point::new(MARGIN, top), size),
            Target::Resume,
        ),
        (
            Rectangle::new(Point::new(MARGIN + w + gap, top), size),
            Target::SaveAndEnd,
        ),
    ]
}

fn paused<D>(target: &mut D, area: Rectangle) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (x, y) = (area.top_left.x, area.top_left.y);
    kit::hatch(
        target,
        Rectangle::new(area.top_left, Size::new(area.size.width, 16)),
        2,
    )?;
    rule(target, area)?;
    font::TEXT.draw(
        target,
        "PAUSED",
        Point::new(x + MARGIN, y + 62),
        Align::Left,
        VAlign::Baseline,
        Gray4::BLACK,
    )?;
    let [(resume, _), (end, _)] = paused_buttons(area);
    kit::touch_button(
        target,
        resume,
        "RESUME",
        Some((Button::Io48, "press")),
        true,
    )?;
    kit::touch_button(
        target,
        end,
        "SAVE & END",
        Some((Button::Io48, "hold 3 s")),
        false,
    )
}

fn own_call<D>(target: &mut D, area: Rectangle, call: Call) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (x, y) = (area.top_left.x, area.top_left.y);
    let w = area.size.width as i32;
    let (fg, title, line, hint) = match call {
        Call::Sos => {
            kit::fill(target, area, Gray4::BLACK)?;
            (
                Gray4::WHITE,
                "SOS SENT",
                "The group sees where you are",
                "hold here 3 s to end",
            )
        }
        Call::Wait => {
            kit::frame(target, area, 8, Gray4::BLACK)?;
            (
                Gray4::BLACK,
                "WAIT SENT",
                "The group is asked to wait",
                "here to take back",
            )
        }
    };
    font::MEDIUM.draw(
        target,
        title,
        Point::new(x + w / 2, y + 92),
        Align::Center,
        VAlign::Baseline,
        fg,
    )?;
    font::TEXT.draw(
        target,
        line,
        Point::new(x + w / 2, y + 142),
        Align::Center,
        VAlign::Baseline,
        fg,
    )?;
    kit::button_hint(
        target,
        Button::Touch,
        hint,
        Point::new(x + w / 2, y + 166),
        Align::Center,
        call == Call::Sos,
    )
}

/// "800 m behind", with when last heard if that was a while ago.
fn call_line(value: &str, unit: &str, what: &str, heard_s: u16) -> crate::ui::StrBuf<48> {
    if heard_s < 30 {
        fmt_buf!(48, "{} {} {}", value, unit, what)
    } else {
        fmt_buf!(
            48,
            "{} {} {}, {}:{:02} ago",
            value,
            unit,
            what,
            heard_s / 60,
            heard_s % 60
        )
    }
}

fn rider_sos<D>(
    target: &mut D,
    area: Rectangle,
    name: &[u8; 3],
    distance_m: f32,
    heard_s: u16,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (x, y) = (area.top_left.x, area.top_left.y);
    let c = x + area.size.width as i32 / 2;
    kit::fill(target, area, Gray4::BLACK)?;
    let name = core::str::from_utf8(name).unwrap_or("???");
    let title = fmt_buf!(24, "SOS {}", name);
    let white = Gray4::WHITE;
    font::MEDIUM.draw(
        target,
        title.as_str(),
        Point::new(c, y + 92),
        Align::Center,
        VAlign::Baseline,
        white,
    )?;
    let (d, unit) = distance(distance_m);
    let line = call_line(d.as_str(), unit, "away", heard_s);
    font::TEXT.draw(
        target,
        line.as_str(),
        Point::new(c, y + 150),
        Align::Center,
        VAlign::Baseline,
        white,
    )?;
    Ok(())
}

fn rider_waits<D>(
    target: &mut D,
    area: Rectangle,
    name: &[u8; 3],
    ahead_m: f32,
    heard_s: u16,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let (x, y) = (area.top_left.x, area.top_left.y);
    let w = area.size.width as i32;
    kit::frame(target, area, 8, Gray4::BLACK)?;
    let name = core::str::from_utf8(name).unwrap_or("???");
    let title = fmt_buf!(24, "{} WAITS", name);
    font::MEDIUM.draw(
        target,
        title.as_str(),
        Point::new(x + w / 2, y + 92),
        Align::Center,
        VAlign::Baseline,
        Gray4::BLACK,
    )?;
    let (gap, unit) = distance(libm::fabsf(ahead_m));
    let side = if ahead_m < 0.0 { "behind" } else { "ahead" };
    let line = call_line(gap.as_str(), unit, side, heard_s);
    font::TEXT.draw(
        target,
        line.as_str(),
        Point::new(x + w / 2, y + 150),
        Align::Center,
        VAlign::Baseline,
        Gray4::BLACK,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grade_bins() {
        assert_eq!(grade_level(-4), 0);
        assert_eq!(grade_level(2), 0);
        assert_eq!(grade_level(3), 1);
        assert_eq!(grade_level(8), 2);
        assert_eq!(grade_level(11), 3);
        assert_eq!(grade_level(18), 4);
    }

    #[test]
    fn turns_are_announced_15_s_ahead() {
        let nav = |d| NavPanel {
            icon: TurnIcon::Left,
            distance_m: d,
            remaining_m: 5000.0,
            off_route: false,
            street: Default::default(),
        };
        // 20 km/h: 83 m in 15 s, so the 200 m floor applies.
        assert!(turn_due(&nav(190.0), 200));
        assert!(!turn_due(&nav(210.0), 200));
        // 45 km/h: 187.5 m... still the floor; 60 km/h: 250 m.
        assert!(turn_due(&nav(240.0), 600));
        assert!(!turn_due(&nav(260.0), 600));
    }
}
