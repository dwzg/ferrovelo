//! Other riders of the group, on the ride screen's map.
//!
//! Each rider is a box with their three letters, where they are on the
//! map. Riders beyond the map's edge sit at the edge, in their direction,
//! with their distance. A rider calling SOS turns their box black and puts
//! a banner across the bottom of the map; "wait for me" gets a white one.

use embedded_graphics::mono_font::{MonoTextStyle, ascii::FONT_10X20};
use embedded_graphics::pixelcolor::Gray4;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{
    Line, PrimitiveStyle, PrimitiveStyleBuilder, Rectangle, StrokeAlignment, Triangle,
};
use embedded_graphics::text::{Alignment, Baseline, Text, TextStyleBuilder};

use super::StrBuf;
use crate::fmt_buf;

/// Most riders drawn at once.
pub const MAX_SHOWN: usize = 12;
/// Height of the SOS / wait banner.
pub const BANNER_H: u32 = 44;

const BOX_W: i32 = 40;
const BOX_H: i32 = 26;
/// Extra height of an edge marker's distance line.
const DIST_H: i32 = 20;

/// A call this rider makes to the group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    /// "Wait for me".
    Wait,
    Sos,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RiderMark {
    pub name: [u8; 3],
    /// Position relative to this rider, metres.
    pub east_m: f32,
    pub north_m: f32,
    pub sos: bool,
    pub wait: bool,
    /// Not heard for a while: drawn gray.
    pub stale: bool,
}

impl RiderMark {
    fn distance_m(&self) -> f32 {
        libm::sqrtf(self.east_m * self.east_m + self.north_m * self.north_m)
    }
    fn name(&self) -> &str {
        core::str::from_utf8(&self.name).unwrap_or("???")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GroupView {
    pub riders: [Option<RiderMark>; MAX_SHOWN],
    /// The map's scale and heading (degrees clockwise from north at the
    /// top), to place the riders on it.
    pub metres_per_pixel: f32,
    pub bearing_deg: f32,
}

impl GroupView {
    pub fn new(metres_per_pixel: f32, bearing_deg: f32) -> Self {
        GroupView {
            riders: [None; MAX_SHOWN],
            metres_per_pixel,
            bearing_deg,
        }
    }

    /// Adds a rider; `false` if full. Calls for help are kept over others.
    pub fn push(&mut self, mark: RiderMark) -> bool {
        if let Some(free) = self.riders.iter_mut().find(|r| r.is_none()) {
            *free = Some(mark);
            return true;
        }
        if mark.sos
            && let Some(r) = self.riders.iter_mut().find(|r| r.is_some_and(|r| !r.sos))
        {
            *r = Some(mark);
            return true;
        }
        false
    }

    pub fn riders(&self) -> impl Iterator<Item = &RiderMark> {
        self.riders.iter().flatten()
    }

    /// The call to show in the banner: the nearest SOS, else the nearest
    /// "wait for me".
    fn call(&self) -> Option<&RiderMark> {
        let nearest = |want: fn(&RiderMark) -> bool| {
            self.riders()
                .filter(|r| want(r))
                .min_by(|a, b| a.distance_m().total_cmp(&b.distance_m()))
        };
        nearest(|r| r.sos).or_else(|| nearest(|r| r.wait))
    }
}

/// Draws the riders on `map`, where this rider is at `anchor`. `free` is
/// the part of the map not covered by other panels; edge markers stay
/// inside it.
pub fn draw<D>(
    target: &mut D,
    free: &Rectangle,
    anchor: Point,
    view: &GroupView,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let call = view.call().copied();
    let mut free = *free;
    if call.is_some() {
        free.size.height = free.size.height.saturating_sub(BANNER_H);
    }
    // Far riders first, so near ones end up on top.
    let mut order: [Option<&RiderMark>; MAX_SHOWN] = [None; MAX_SHOWN];
    for (o, r) in order.iter_mut().zip(view.riders()) {
        *o = Some(r);
    }
    order.sort_unstable_by(|a, b| {
        let d = |r: &Option<&RiderMark>| r.map_or(f32::MAX, |r| r.distance_m());
        d(b).total_cmp(&d(a))
    });
    let mut placed = [None; MAX_SHOWN];
    for r in order.iter().flatten() {
        draw_mark(target, &free, anchor, view, r, &mut placed)?;
    }
    if let Some(r) = call {
        draw_banner(target, &free, &r)?;
    }
    Ok(())
}

fn draw_mark<D>(
    target: &mut D,
    free: &Rectangle,
    anchor: Point,
    view: &GroupView,
    r: &RiderMark,
    placed: &mut [Option<Rectangle>; MAX_SHOWN],
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    // Heading up: rotate by the bearing, then to pixels (y down).
    let (s, c) = (
        libm::sinf(view.bearing_deg.to_radians()),
        libm::cosf(view.bearing_deg.to_radians()),
    );
    let mpp = view.metres_per_pixel.max(0.01);
    let dx = (r.east_m * c - r.north_m * s) / mpp;
    let dy = -(r.east_m * s + r.north_m * c) / mpp;

    // The box centre must keep the box inside `free`.
    let (hw, hh) = (BOX_W / 2 + 2, BOX_H / 2 + 2);
    let min = free.top_left + Point::new(hw, hh);
    let max = free.top_left + free.size - Point::new(hw, hh + DIST_H);
    let inside = |p: Point| p.x >= min.x && p.x <= max.x && p.y >= min.y && p.y <= max.y;
    let spot = anchor + Point::new(dx as i32, dy as i32);
    // The box sits above the spot, a stem leads down to it.
    let at = spot - Point::new(0, BOX_H / 2 + 8);

    let (fg, bg, border) = match (r.sos, r.stale) {
        (true, _) => (Gray4::WHITE, Gray4::BLACK, Gray4::BLACK),
        (false, true) => (Gray4::new(8), Gray4::WHITE, Gray4::new(8)),
        (false, false) => (Gray4::BLACK, Gray4::WHITE, Gray4::BLACK),
    };
    let label = MonoTextStyle::new(&FONT_10X20, fg);
    let centred = TextStyleBuilder::new()
        .alignment(Alignment::Center)
        .baseline(Baseline::Middle)
        .build();
    let boxed = PrimitiveStyleBuilder::new()
        .fill_color(bg)
        .stroke_color(border)
        .stroke_width(3)
        .stroke_alignment(StrokeAlignment::Inside)
        .build();

    if inside(at) {
        Line::new(at + Point::new(0, BOX_H / 2), spot)
            .into_styled(PrimitiveStyle::with_stroke(border, 3))
            .draw(target)?;
        Rectangle::with_center(at, Size::new(BOX_W as u32, BOX_H as u32))
            .into_styled(boxed)
            .draw(target)?;
        Text::with_text_style(r.name(), at, label, centred).draw(target)?;
        return Ok(());
    }

    // Off the map: along the line from the anchor, at the edge.
    let (fx, fy) = (dx, dy);
    let mut t = 1.0f32;
    let a = anchor;
    if fx > 0.0 {
        t = t.min((max.x - a.x) as f32 / fx);
    } else if fx < 0.0 {
        t = t.min((min.x - a.x) as f32 / fx);
    }
    if fy > 0.0 {
        t = t.min((max.y - a.y) as f32 / fy);
    } else if fy < 0.0 {
        t = t.min((min.y - a.y) as f32 / fy);
    }
    let t = t.max(0.0);
    let edge = a + Point::new((fx * t) as i32, (fy * t) as i32);

    // Boxes on the edge would hide each other: slide along the edge to the
    // first free spot.
    let on_top_or_bottom = (edge.y - min.y).abs() <= 1 || (edge.y - max.y).abs() <= 1;
    let (step, h) = (BOX_W + 20, BOX_H + DIST_H);
    let rect_at = |p: Point| {
        Rectangle::new(
            p - Point::new(BOX_W / 2 + 8, BOX_H / 2),
            Size::new(BOX_W as u32 + 16, h as u32),
        )
    };
    let overlaps = |rect: &Rectangle| {
        placed
            .iter()
            .flatten()
            .any(|p| !p.intersection(rect).is_zero_sized())
    };
    let edge = [0, 1, -1, 2, -2, 3, -3]
        .iter()
        .map(|k| {
            edge + if on_top_or_bottom {
                Point::new(k * step, 0)
            } else {
                Point::new(0, k * (h + 6))
            }
        })
        .filter(|p| p.x >= min.x && p.x <= max.x && p.y >= min.y && p.y <= max.y)
        .find(|p| !overlaps(&rect_at(*p)))
        .unwrap_or(edge);
    let rect = rect_at(edge);
    if let Some(slot) = placed.iter_mut().find(|p| p.is_none()) {
        *slot = Some(rect);
    }
    rect.into_styled(boxed).draw(target)?;

    // Name, with a small arrow pointing towards the rider; distance below.
    let name_at = edge - Point::new(7, 0);
    Text::with_text_style(r.name(), name_at, label, centred).draw(target)?;
    let len = libm::sqrtf(fx * fx + fy * fy).max(1.0);
    let (ux, uy) = (fx / len, fy / len);
    let c = edge + Point::new(17, 0);
    let p = |along: f32, across: f32| {
        c + Point::new(
            (ux * along - uy * across) as i32,
            (uy * along + ux * across) as i32,
        )
    };
    Triangle::new(p(7.0, 0.0), p(-5.0, 6.0), p(-5.0, -6.0))
        .into_styled(PrimitiveStyle::with_fill(fg))
        .draw(target)?;
    let small = MonoTextStyle::new(&embedded_graphics::mono_font::ascii::FONT_8X13, fg);
    Text::with_text_style(
        distance(r.distance_m()).as_str(),
        edge + Point::new(0, BOX_H / 2 + DIST_H / 2 - 3),
        small,
        centred,
    )
    .draw(target)?;
    Ok(())
}

fn draw_banner<D>(target: &mut D, free: &Rectangle, r: &RiderMark) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let top = free.top_left.y + free.size.height as i32;
    let bar = Rectangle::new(
        Point::new(free.top_left.x, top),
        Size::new(free.size.width, BANNER_H),
    );
    let (fg, bg) = if r.sos {
        (Gray4::WHITE, Gray4::BLACK)
    } else {
        (Gray4::BLACK, Gray4::WHITE)
    };
    bar.into_styled(
        PrimitiveStyleBuilder::new()
            .fill_color(bg)
            .stroke_color(Gray4::BLACK)
            .stroke_width(3)
            .stroke_alignment(StrokeAlignment::Inside)
            .build(),
    )
    .draw(target)?;
    let what = if r.sos { "needs help" } else { "asks to wait" };
    let text: StrBuf<48> = fmt_buf!(
        48,
        "{} {} {} {}",
        if r.sos { "SOS" } else { "WAIT" },
        r.name(),
        what,
        distance(r.distance_m()).as_str()
    );
    let centred = TextStyleBuilder::new()
        .alignment(Alignment::Center)
        .baseline(Baseline::Middle)
        .build();
    Text::with_text_style(
        text.as_str(),
        bar.center(),
        MonoTextStyle::new(&FONT_10X20, fg),
        centred,
    )
    .draw(target)?;
    Ok(())
}

/// "80m", "950m", "1.2km", "14km".
fn distance(m: f32) -> StrBuf<8> {
    if m < 995.0 {
        fmt_buf!(8, "{}m", ((m + 5.0) / 10.0) as u32 * 10)
    } else if m < 9_950.0 {
        fmt_buf!(8, "{:.1}km", m / 1000.0)
    } else {
        fmt_buf!(8, "{}km", ((m + 500.0) / 1000.0) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances() {
        assert_eq!(distance(83.0).as_str(), "80m");
        assert_eq!(distance(994.0).as_str(), "990m");
        assert_eq!(distance(1_234.0).as_str(), "1.2km");
        assert_eq!(distance(14_400.0).as_str(), "14km");
    }

    fn mark(name: &[u8; 3], east_m: f32, sos: bool, wait: bool) -> RiderMark {
        RiderMark {
            name: *name,
            east_m,
            north_m: 0.0,
            sos,
            wait,
            stale: false,
        }
    }

    #[test]
    fn banner_shows_the_nearest_sos_first() {
        let mut v = GroupView::new(2.0, 0.0);
        v.push(mark(b"AAA", 50.0, false, true));
        assert_eq!(v.call().unwrap().name, *b"AAA");
        v.push(mark(b"BBB", 900.0, true, false));
        v.push(mark(b"CCC", 300.0, true, false));
        assert_eq!(v.call().unwrap().name, *b"CCC");
    }

    #[test]
    fn a_full_view_still_takes_sos() {
        let mut v = GroupView::new(2.0, 0.0);
        for _ in 0..MAX_SHOWN {
            assert!(v.push(mark(b"AAA", 10.0, false, false)));
        }
        assert!(!v.push(mark(b"BBB", 10.0, false, false)));
        assert!(v.push(mark(b"SOS", 10.0, true, false)));
        assert!(v.riders().any(|r| r.sos));
    }
}
