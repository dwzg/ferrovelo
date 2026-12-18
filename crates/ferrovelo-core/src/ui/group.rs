//! Other riders of the group: on the map, and on the group page as a
//! "peloton ladder" with a list.
//!
//! On the map each rider is a box with their three letters, where they
//! are. Riders beyond the map's edge sit at the edge, in their direction,
//! with their distance. A rider calling SOS turns their box black; the
//! call itself shows in the drawer.

use embedded_graphics::pixelcolor::Gray4;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{
    Line, PrimitiveStyle, PrimitiveStyleBuilder, Rectangle, StrokeAlignment, Triangle,
};

use super::StrBuf;
use super::font::{self, Align, VAlign};
use super::kit::{self, MARGIN};
use crate::fmt_buf;

/// Most riders drawn at once.
pub const MAX_SHOWN: usize = 12;
const BOX_W: i32 = 64;
const BOX_H: i32 = 36;
/// Extra height of an edge marker's distance line.
const DIST_H: i32 = 30;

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
    /// Seconds since last heard.
    pub heard_s: u16,
}

impl RiderMark {
    pub fn distance_m(&self) -> f32 {
        libm::sqrtf(self.east_m * self.east_m + self.north_m * self.north_m)
    }
    /// Direction to the rider, degrees clockwise from north.
    pub fn bearing_deg(&self) -> f32 {
        libm::atan2f(self.east_m, self.north_m).to_degrees()
    }

    pub fn name(&self) -> &str {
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

    /// How far `r` is ahead along the direction of travel (negative:
    /// behind). Without a route this is the best "gap" there is.
    pub fn ahead_m(&self, r: &RiderMark) -> f32 {
        let b = self.bearing_deg.to_radians();
        r.east_m * libm::sinf(b) + r.north_m * libm::cosf(b)
    }

    /// The nearest rider calling SOS.
    pub fn sos(&self) -> Option<&RiderMark> {
        self.riders()
            .filter(|r| r.sos)
            .min_by(|a, b| a.distance_m().total_cmp(&b.distance_m()))
    }

    /// The call to show in the banner: the nearest SOS, else the nearest
    /// "wait for me".
    pub fn call(&self) -> Option<&RiderMark> {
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
    let free = *free;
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
    let name_at = |target: &mut D, at: Point| {
        font::LABEL.draw(target, r.name(), at, Align::Center, VAlign::CapMiddle, fg)
    };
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
        name_at(target, at)?;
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
    name_at(target, edge - Point::new(10, 0))?;
    let len = libm::sqrtf(fx * fx + fy * fy).max(1.0);
    let (ux, uy) = (fx / len, fy / len);
    let c = edge + Point::new(26, 0);
    let p = |along: f32, across: f32| {
        c + Point::new(
            (ux * along - uy * across) as i32,
            (uy * along + ux * across) as i32,
        )
    };
    Triangle::new(p(7.0, 0.0), p(-5.0, 6.0), p(-5.0, -6.0))
        .into_styled(PrimitiveStyle::with_fill(fg))
        .draw(target)?;
    font::LABEL.draw(
        target,
        distance(r.distance_m()).as_str(),
        edge + Point::new(0, BOX_H / 2 + DIST_H / 2),
        Align::Center,
        VAlign::CapMiddle,
        fg,
    )?;
    Ok(())
}

/// The group page: a "peloton ladder" on the left, a vertical strip of
/// road with every rider at their gap ahead of or behind this rider (the
/// inverted ME in the middle), and the same riders as a list on the right,
/// front of the group first, with when each was last heard.
pub fn draw_ladder<D>(target: &mut D, area: Rectangle, view: &GroupView) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    kit::fill(target, area, Gray4::WHITE)?;
    let (x0, y0) = (area.top_left.x, area.top_left.y);
    let (w, h) = (area.size.width as i32, area.size.height as i32);
    let ladder_w = 230;
    let road_x = x0 + ladder_w / 2;
    let mid = y0 + h / 2;

    // Riders sorted front to back, this rider (None) among them at 0 m.
    type Entry<'a> = Option<(f32, Option<&'a RiderMark>)>;
    let mut order: [Entry; MAX_SHOWN + 1] = [None; MAX_SHOWN + 1];
    order[0] = Some((0.0, None));
    for (o, r) in order[1..].iter_mut().zip(view.riders()) {
        *o = Some((view.ahead_m(r), Some(r)));
    }
    order.sort_unstable_by(|a, b| {
        let k = |o: &Entry| o.map_or(f32::MIN, |o| o.0);
        k(b).total_cmp(&k(a))
    });

    // A round scale that fits the farthest rider.
    let far = view
        .riders()
        .map(|r| libm::fabsf(view.ahead_m(r)))
        .fold(0.0f32, f32::max);
    let half = [
        200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0, 20_000.0, 50_000.0,
    ]
    .into_iter()
    .find(|&s| s >= far)
    .unwrap_or(50_000.0);
    let reach = h / 2 - 48;
    // Square-root scale: room for the riders close by, the far ones still fit.
    let y_of = |ahead: f32| {
        let t = libm::sqrtf((libm::fabsf(ahead) / half).min(1.0));
        mid - (t * reach as f32 * ahead.signum()) as i32
    };

    // The road, with ticks at round distances and the scale at both ends.
    kit::vline(target, road_x, y_of(half), y_of(-half), 6)?;
    for d in [100.0, 1000.0, 10_000.0].into_iter().filter(|&d| d < half) {
        for sign in [1.0, -1.0] {
            let y = y_of(sign * d);
            kit::hline(target, road_x - 10, road_x + 11, y, 2)?;
        }
    }
    let scale = if half >= 1000.0 {
        fmt_buf!(12, "{} KM", half as u32 / 1000)
    } else {
        fmt_buf!(12, "{} M", half as u32)
    };
    let ends = [
        (
            fmt_buf!(16, "AHEAD {}", scale.as_str()),
            y_of(half) - 12 - font::LABEL.cap,
        ),
        (fmt_buf!(16, "BEHIND {}", scale.as_str()), y_of(-half) + 12),
    ];
    for (text, y) in ends {
        kit::label(
            target,
            text.as_str(),
            Point::new(road_x, y),
            Align::Center,
            Gray4::BLACK,
        )?;
    }
    for y in [y_of(half), y_of(-half)] {
        kit::hline(target, road_x - 14, road_x + 15, y, 4)?;
    }

    // This rider sits on the road itself.
    let me_box = Rectangle::with_center(
        Point::new(road_x, mid),
        Size::new(BOX_W as u32, BOX_H as u32),
    );
    kit::fill(target, me_box, Gray4::BLACK)?;
    font::LABEL.draw(
        target,
        "ME",
        me_box.center(),
        Align::Center,
        VAlign::CapMiddle,
        Gray4::WHITE,
    )?;

    // The others beside the road, left or right, whichever moves the box
    // less from its true spot; a leader joins it to the road. Ahead and
    // behind are placed outwards from ME, so pushed boxes move away.
    let step = BOX_H + 6;
    for dir in [1.0f32, -1.0] {
        let mut frontier = [mid; 2];
        let outward = order
            .iter()
            .flatten()
            .filter(|(a, r)| r.is_some() && (*a * dir > 0.0 || (*a == 0.0 && dir > 0.0)));
        // Ahead runs back to front, nearest first; behind runs front to back.
        let mut list: [Option<(f32, &RiderMark)>; MAX_SHOWN] = [None; MAX_SHOWN];
        for (slot, (a, r)) in list.iter_mut().zip(outward) {
            *slot = r.map(|r| (*a, r));
        }
        list.sort_unstable_by(|a, b| {
            let k = |o: &Option<(f32, &RiderMark)>| o.map_or(f32::MAX, |o| libm::fabsf(o.0));
            k(a).total_cmp(&k(b))
        });
        for (ahead, r) in list.iter().flatten() {
            let want = y_of(*ahead);
            let at = |side: usize| {
                if dir > 0.0 {
                    want.min(frontier[side] - step)
                } else {
                    want.max(frontier[side] + step)
                }
            };
            let side = if (at(0) - want).abs() <= (at(1) - want).abs() {
                0
            } else {
                1
            };
            let y = at(side);
            frontier[side] = y;
            let cx = if side == 0 {
                road_x - 40 - BOX_W / 2
            } else {
                road_x + 40 + BOX_W / 2
            };
            let b =
                Rectangle::with_center(Point::new(cx, y), Size::new(BOX_W as u32, BOX_H as u32));
            let edge = if side == 0 {
                cx + BOX_W / 2
            } else {
                cx - BOX_W / 2
            };
            kit::stroke(
                target,
                Point::new(edge, y),
                Point::new(road_x, want),
                3,
                Gray4::BLACK,
            )?;
            kit::hline(target, road_x - 8, road_x + 9, want, 4)?;
            let (fg, bg) = if r.sos {
                (Gray4::WHITE, Gray4::BLACK)
            } else {
                (Gray4::BLACK, Gray4::WHITE)
            };
            let style = PrimitiveStyleBuilder::new()
                .fill_color(bg)
                .stroke_color(Gray4::BLACK)
                .stroke_width(if r.stale { 2 } else { 4 })
                .stroke_alignment(StrokeAlignment::Inside)
                .build();
            b.into_styled(style).draw(target)?;
            font::LABEL.draw(
                target,
                r.name(),
                b.center(),
                Align::Center,
                VAlign::CapMiddle,
                fg,
            )?;
            if r.stale {
                kit::fade(target, b)?;
            }
        }
    }

    // The list.
    let lx = x0 + ladder_w + MARGIN;
    let lw = x0 + w - MARGIN - lx;
    kit::vline(target, x0 + ladder_w, y0, y0 + h, 2)?;
    let title = fmt_buf!(24, "{} RIDERS", view.riders().count());
    kit::label(
        target,
        title.as_str(),
        Point::new(lx, y0 + MARGIN),
        Align::Left,
        Gray4::BLACK,
    )?;
    let row_h = 60;
    let mut y = y0 + MARGIN + font::LABEL.cap + 16;
    for (ahead, r) in order.iter().flatten() {
        if y + row_h > y0 + h {
            break;
        }
        let row = Rectangle::new(
            Point::new(lx - 10, y),
            Size::new((lw + 20) as u32, row_h as u32 - 6),
        );
        let base = y + (row_h - 6) / 2 + font::TEXT.cap / 2;
        let inverted = r.is_none_or(|r| r.sos);
        let fg = if inverted {
            kit::fill(target, row, Gray4::BLACK)?;
            Gray4::WHITE
        } else {
            if r.is_some_and(|r| r.wait) {
                kit::frame(target, row, 4, Gray4::BLACK)?;
            }
            Gray4::BLACK
        };
        let name = r.map_or("ME", |r| r.name());
        font::TEXT.draw(
            target,
            name,
            Point::new(lx, base),
            Align::Left,
            VAlign::Baseline,
            fg,
        )?;
        let Some(r) = r else {
            y += row_h;
            continue;
        };
        let (v, u) = super::nav::distance_parts(libm::fabsf(*ahead));
        let sign = if *ahead < 0.0 { "\u{2212}" } else { "+" };
        let gap = fmt_buf!(16, "{}{}", sign, v.as_str());
        let unit_r = font::LABEL.draw(
            target,
            u,
            Point::new(lx + lw, base),
            Align::Right,
            VAlign::Baseline,
            fg,
        )?;
        let gap_r = font::TEXT.draw(
            target,
            gap.as_str(),
            Point::new(unit_r.top_left.x - 6, base),
            Align::Right,
            VAlign::Baseline,
            fg,
        )?;
        let tag = if r.sos {
            fmt_buf!(12, "SOS")
        } else if r.wait {
            fmt_buf!(12, "WAIT")
        } else if r.heard_s >= 30 {
            if r.heard_s < 600 {
                fmt_buf!(12, "{}:{:02}", r.heard_s / 60, r.heard_s % 60)
            } else {
                fmt_buf!(12, "{}M", r.heard_s / 60)
            }
        } else {
            fmt_buf!(12, "")
        };
        let tx = lx + 80;
        if tx + font::LABEL.width(tag.as_str(), kit::TRACKING) + 8 <= gap_r.top_left.x {
            font::LABEL.draw_tracked(
                target,
                tag.as_str(),
                Point::new(tx, base),
                Align::Left,
                VAlign::Baseline,
                fg,
                kit::TRACKING,
            )?;
        }
        if r.stale {
            kit::fade(target, row)?;
        }
        y += row_h;
    }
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
            heard_s: 3,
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
