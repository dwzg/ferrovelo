//! Full screens outside the ride pages: ready to ride, the end of a ride,
//! and the two SOS screens.

use embedded_graphics::pixelcolor::Gray4;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Circle, PrimitiveStyle, Rectangle, Triangle};

use super::font::{self, Align, VAlign};
use super::kit::{self, Button, MARGIN, STATUS_H, Status};
use crate::flow::Target;
use crate::fmt_buf;

/// One line of the ready screen's checklist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    /// Ready: a filled dot.
    Ok,
    /// Still coming (GPS searching): a ring.
    Waiting,
    /// Not there; riding works without it: a dash.
    Missing,
}

pub struct ReadyItem<'a> {
    pub name: &'a str,
    pub check: Check,
    pub detail: &'a str,
}

/// The first screen after waking: everything needed to ride at a glance,
/// and how to start. The rider can also just ride off: recording starts
/// when moving.
pub fn draw_ready<D>(target: &mut D, status: &Status, items: &[ReadyItem]) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let w = target.bounding_box().size.width as i32;
    let h = target.bounding_box().size.height as i32;
    target.clear(Gray4::WHITE)?;
    kit::status_row(target, w, status)?;
    let mut y = STATUS_H + 40;
    font::MEDIUM.draw(
        target,
        "Ready",
        Point::new(MARGIN, y + font::MEDIUM.cap),
        Align::Left,
        VAlign::Baseline,
        Gray4::BLACK,
    )?;
    y += font::MEDIUM.cap + 36;
    // Five rows end above the START button.
    let row_h = 92;
    for item in items {
        kit::hline(target, MARGIN, w - MARGIN, y, kit::RULE)?;
        let c = Point::new(MARGIN + 18, y + row_h / 2);
        match item.check {
            Check::Ok => Circle::with_center(c, 28)
                .into_styled(PrimitiveStyle::with_fill(Gray4::BLACK))
                .draw(target)?,
            Check::Waiting => Circle::with_center(c, 28)
                .into_styled(PrimitiveStyle::with_stroke(Gray4::BLACK, 4))
                .draw(target)?,
            Check::Missing => kit::fill(
                target,
                Rectangle::with_center(c, Size::new(26, 5)),
                Gray4::BLACK,
            )?,
        }
        let tx = MARGIN + 60;
        kit::label(
            target,
            item.name,
            Point::new(tx, y + 14),
            Align::Left,
            Gray4::BLACK,
        )?;
        let f = font::fit(&[&font::TEXT, &font::LABEL], item.detail, w - MARGIN - tx);
        f.draw(
            target,
            item.detail,
            Point::new(tx, y + row_h - 12),
            Align::Left,
            VAlign::Baseline,
            Gray4::BLACK,
        )?;
        y += row_h;
    }
    kit::hline(target, MARGIN, w - MARGIN, y, kit::RULE)?;
    kit::touch_button(
        target,
        READY_START,
        "START",
        Some((Button::Io48, "press")),
        true,
    )?;
    font::LABEL.draw(
        target,
        "or just ride off",
        Point::new(w / 2, h - 70),
        Align::Center,
        VAlign::Baseline,
        Gray4::BLACK,
    )?;
    Ok(())
}

/// The ready screen's touch button.
pub const READY_START: Rectangle = Rectangle::new(Point::new(MARGIN, 672), Size::new(500, 150));

/// The summary's touch buttons: RESUME while the ride can be resumed, and
/// DONE.
pub fn summary_buttons(resume: bool) -> [Option<(Rectangle, Target)>; 2] {
    let (top, h) = (842, 108);
    if resume {
        let gap = 16;
        let w = (540 - 2 * MARGIN - gap) / 2;
        [
            Some((
                Rectangle::new(Point::new(MARGIN, top), Size::new(w as u32, h)),
                Target::ResumeEnded,
            )),
            Some((
                Rectangle::new(Point::new(MARGIN + w + gap, top), Size::new(w as u32, h)),
                Target::Done,
            )),
        ]
    } else {
        let full = Rectangle::new(Point::new(MARGIN, top), Size::new(500, h));
        [Some((full, Target::Done)), None]
    }
}

/// What the end-of-ride screen shows.
pub struct Summary<'a> {
    pub distance_m: u32,
    pub moving_time_s: u32,
    pub ascent_m: u32,
    pub max_speed_dkmh: u16,
    /// Elevation along the ride, evenly spaced, metres. May be empty.
    pub profile: &'a [i16],
    /// Minutes left in which the ride can still be resumed.
    pub resume_min: Option<u8>,
}

/// After saving: the ride in four numbers and its profile. The same
/// numbers stay on the sleep card.
pub fn draw_summary<D>(target: &mut D, status: &Status, s: &Summary) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let w = target.bounding_box().size.width as i32;
    let h = target.bounding_box().size.height as i32;
    target.clear(Gray4::WHITE)?;
    kit::status_row(target, w, status)?;
    let y = STATUS_H + MARGIN;
    kit::label(
        target,
        "RIDE SAVED",
        Point::new(MARGIN, y),
        Align::Left,
        Gray4::BLACK,
    )?;

    // Distance as the hero.
    let km = fmt_buf!(12, "{}", s.distance_m / 1000);
    let tenth = fmt_buf!(6, ".{}", s.distance_m % 1000 / 100);
    let base = y + 60 + font::HERO.cap;
    let r = font::HERO.draw(
        target,
        km.as_str(),
        Point::new(MARGIN, base),
        Align::Left,
        VAlign::Baseline,
        Gray4::BLACK,
    )?;
    let r2 = font::BIG.draw(
        target,
        tenth.as_str(),
        Point::new(r.top_left.x + r.size.width as i32 + 6, base),
        Align::Left,
        VAlign::Baseline,
        Gray4::BLACK,
    )?;
    font::TEXT.draw(
        target,
        "km",
        Point::new(r2.top_left.x + r2.size.width as i32 + 10, base),
        Align::Left,
        VAlign::Baseline,
        Gray4::BLACK,
    )?;

    // Profile: a solid silhouette of the ride.
    let pt = base + 40;
    let ph = 150;
    if s.profile.len() >= 2 {
        let lo = *s.profile.iter().min().unwrap_or(&0) as i32;
        let hi = (*s.profile.iter().max().unwrap_or(&0) as i32).max(lo + 50);
        let pw = w - 2 * MARGIN;
        for x in 0..pw {
            let i = x as usize * (s.profile.len() - 1) / (pw as usize - 1).max(1);
            let e = s.profile[i] as i32;
            let top = pt + ph - (e - lo) * ph / (hi - lo);
            kit::fill(
                target,
                Rectangle::new(
                    Point::new(MARGIN + x, top),
                    Size::new(1, (pt + ph - top) as u32),
                ),
                Gray4::BLACK,
            )?;
        }
    }

    // Four numbers in a grid.
    let gt = pt + ph + 30;
    let mins = s.moving_time_s / 60;
    let time = fmt_buf!(12, "{}:{:02}", mins / 60, mins % 60);
    let avg = s.distance_m as u64 * 36 / s.moving_time_s.max(1) as u64;
    let avg = fmt_buf!(12, "{}.{}", avg / 10, avg % 10);
    let up = fmt_buf!(12, "{}", s.ascent_m);
    let max = fmt_buf!(12, "{}.{}", s.max_speed_dkmh / 10, s.max_speed_dkmh % 10);
    let cells = [
        ("RIDE TIME", "H:MM", time.as_str()),
        ("AVERAGE", "KM/H", avg.as_str()),
        ("ASCENT", "M", up.as_str()),
        ("TOP SPEED", "KM/H", max.as_str()),
    ];
    let cw = w / 2;
    let ch = 150;
    for (i, (name, unit, value)) in cells.iter().enumerate() {
        let cell = Rectangle::new(
            Point::new((i as i32 % 2) * cw, gt + (i as i32 / 2) * ch),
            Size::new(cw as u32, ch as u32),
        );
        if i % 2 == 0 {
            kit::grid_rules(
                target,
                Rectangle::new(cell.top_left, Size::new(w as u32, ch as u32)),
                2,
            )?;
        }
        kit::field(target, cell, name, unit, value, &[&font::MEDIUM], false)?;
    }

    let left = s.resume_min.map(|m| fmt_buf!(16, "{} min", m));
    for (area, t) in summary_buttons(s.resume_min.is_some())
        .into_iter()
        .flatten()
    {
        match t {
            Target::ResumeEnded => {
                let key = left.as_ref().map_or("", |l| l.as_str());
                kit::touch_button(target, area, "RESUME", Some((Button::Io48, key)), false)?
            }
            _ => kit::touch_button(target, area, "DONE", Some((Button::Boot, "press")), true)?,
        }
    }
    let _ = h;
    Ok(())
}

/// The countdown after touching the drawer for 3 s: time to cancel a
/// mistake.
pub fn draw_sos_countdown<D>(target: &mut D, seconds: u8) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let area = target.bounding_box();
    let (w, h) = (area.size.width as i32, area.size.height as i32);
    target.clear(Gray4::WHITE)?;
    kit::frame(target, area, 24, Gray4::BLACK)?;
    let ink = Gray4::BLACK;
    font::MEDIUM.draw(
        target,
        "SOS",
        Point::new(w / 2, 220),
        Align::Center,
        VAlign::Baseline,
        ink,
    )?;
    font::TEXT.draw(
        target,
        "goes to the group in",
        Point::new(w / 2, 300),
        Align::Center,
        VAlign::Baseline,
        ink,
    )?;
    let n = fmt_buf!(4, "{}", seconds);
    font::HERO.draw(
        target,
        n.as_str(),
        Point::new(w / 2, 560),
        Align::Center,
        VAlign::Baseline,
        ink,
    )?;
    font::TEXT.draw(
        target,
        "with where you are",
        Point::new(w / 2, 640),
        Align::Center,
        VAlign::Baseline,
        ink,
    )?;
    kit::fill(
        target,
        Rectangle::new(Point::new(24, h - 200), Size::new(w as u32 - 48, 176)),
        ink,
    )?;
    font::MEDIUM.draw(
        target,
        "TAP OR PRESS",
        Point::new(w / 2, h - 110),
        Align::Center,
        VAlign::Baseline,
        Gray4::WHITE,
    )?;
    kit::label(
        target,
        "CANCELS",
        Point::new(w / 2, h - 90),
        Align::Center,
        Gray4::WHITE,
    )?;
    Ok(())
}

/// A rider of the group calls SOS: the whole screen, inverted, until
/// BOOT acknowledges it. Then it stays in the drawer.
pub fn draw_sos_received<D>(
    target: &mut D,
    name: &str,
    distance_m: f32,
    bearing_deg: f32,
    heard_s: u16,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let area = target.bounding_box();
    let (w, h) = (area.size.width as i32, area.size.height as i32);
    target.clear(Gray4::BLACK)?;
    let white = Gray4::WHITE;
    kit::label(
        target,
        "SOS FROM",
        Point::new(w / 2, 90),
        Align::Center,
        white,
    )?;
    font::MEDIUM.draw(
        target,
        name,
        Point::new(w / 2, 200),
        Align::Center,
        VAlign::Baseline,
        white,
    )?;

    // An arrow pointing towards the rider, relative to the direction of travel.
    let c = Point::new(w / 2, 400);
    let a = bearing_deg.to_radians();
    let (s, co) = (libm::sinf(a), libm::cosf(a));
    let p = |fwd: f32, side: f32| {
        c + Point::new((s * fwd + co * side) as i32, (-co * fwd + s * side) as i32)
    };
    Triangle::new(p(130.0, 0.0), p(-70.0, -80.0), p(-70.0, 80.0))
        .into_styled(PrimitiveStyle::with_fill(white))
        .draw(target)?;
    Triangle::new(p(-30.0, 0.0), p(-90.0, -80.0), p(-90.0, 80.0))
        .into_styled(PrimitiveStyle::with_fill(Gray4::BLACK))
        .draw(target)?;

    let (v, u) = super::nav::distance_parts(distance_m);
    let r = font::BIG.draw(
        target,
        v.as_str(),
        Point::new(w / 2, 680),
        Align::Center,
        VAlign::Baseline,
        white,
    )?;
    font::TEXT.draw(
        target,
        u,
        Point::new(r.top_left.x + r.size.width as i32 + 10, 680),
        Align::Left,
        VAlign::Baseline,
        white,
    )?;
    let heard = fmt_buf!(32, "heard {}:{:02} ago", heard_s / 60, heard_s % 60);
    font::TEXT.draw(
        target,
        heard.as_str(),
        Point::new(w / 2, 750),
        Align::Center,
        VAlign::Baseline,
        white,
    )?;
    kit::button_hint(
        target,
        Button::Boot,
        "seen",
        Point::new(w / 2, h - 90),
        Align::Center,
        true,
    )
}
