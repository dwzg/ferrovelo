//! Thick lines as filled spans: each segment is a quad for the polygon
//! filler, each join a disk. Much faster than plotting the pixels one by
//! one, and the spans run along the framebuffer's rows when the filler
//! scans columns for a portrait view.

use embedded_graphics::pixelcolor::Gray4;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Line, PrimitiveStyle, Rectangle};

use crate::fill::Filler;

/// Lines this thin are plotted with Bresenham: one pixel per step.
const THIN: f32 = 1.5;
/// Lines up to this wide are stepped pixel by pixel ([`narrow`]).
pub const NARROW: f32 = 2.5;

/// A narrow line, solid or dashed (`(on, off)` in pixels), stepped pixel by
/// pixel along the whole polyline in one go. The dash phase runs on across
/// vertices. Each step plots `width` pixels (rounded) across the line.
pub fn narrow<D>(
    target: &mut D,
    clip: &Rectangle,
    points: &[(f32, f32)],
    width: f32,
    color: Gray4,
    dash: Option<(f32, f32)>,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    // 1.5 px (the thinnest styles) stays one pixel; 2 and 2.5 become two.
    let across = (libm::floorf(width + 0.25) as i32).max(1);
    let first_offset = -(across - 1) / 2;
    let (on, period) = dash.map_or((f32::INFINITY, f32::INFINITY), |(on, off)| (on, on + off));
    let mut batch = Batch::new(color);
    // Distance into the current dash period.
    let mut phase = 0.0f32;
    let plot = |batch: &mut Batch, x: f32, y: f32, x_major: bool| {
        let (px, py) = (round(x), round(y));
        for k in first_offset..first_offset + across {
            let p = if x_major {
                Point::new(px, py + k)
            } else {
                Point::new(px + k, py)
            };
            batch.push(p);
        }
    };
    let advance = |phase: &mut f32, by: f32| {
        *phase += by;
        if *phase >= period {
            *phase = libm::fmodf(*phase, period);
        }
    };
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        if !near(clip, a, b, width) {
            advance(&mut phase, libm::hypotf(dx, dy));
            continue;
        }
        let steps = libm::ceilf(dx.abs().max(dy.abs()));
        if steps < 1.0 {
            continue;
        }
        let (sx, sy) = (dx / steps, dy / steps);
        let step_len = libm::hypotf(sx, sy);
        let x_major = dx.abs() >= dy.abs();
        let (mut x, mut y) = a;
        for _ in 0..steps as u32 {
            if phase < on {
                plot(&mut batch, x, y, x_major);
            }
            x += sx;
            y += sy;
            advance(&mut phase, step_len);
            batch.flush_if_full(target)?;
        }
    }
    if let Some(&(x, y)) = points.last()
        && points.len() >= 2
        && phase < on
    {
        plot(&mut batch, x, y, true);
    }
    batch.flush(target)
}

/// Rounds to the nearest integer (halves up), without libm's slow path.
fn round(v: f32) -> i32 {
    // Truncation is a single instruction; the bias makes it round down
    // for any coordinate the map can produce.
    ((v + 0.5 + 65536.0) as i32) - 65536
}

/// Whether the segment from `a` to `b`, `width` wide, can touch `clip`.
fn near(clip: &Rectangle, a: (f32, f32), b: (f32, f32), width: f32) -> bool {
    let m = width + 1.0;
    let (x0, y0) = (clip.top_left.x as f32 - m, clip.top_left.y as f32 - m);
    let (x1, y1) = (
        x0 + clip.size.width as f32 + 2.0 * m,
        y0 + clip.size.height as f32 + 2.0 * m,
    );
    !(a.0.max(b.0) < x0 || a.0.min(b.0) > x1 || a.1.max(b.1) < y0 || a.1.min(b.1) > y1)
}

/// Pixels collected for one `draw_iter` call.
struct Batch {
    color: Gray4,
    points: [Point; 64],
    len: usize,
}

impl Batch {
    fn new(color: Gray4) -> Self {
        Self {
            color,
            points: [Point::zero(); 64],
            len: 0,
        }
    }

    fn push(&mut self, p: Point) {
        self.points[self.len] = p;
        self.len += 1;
    }

    /// Flushes once fewer than a step's worst case (width 3 plus the end
    /// point) is left.
    fn flush_if_full<D: DrawTarget<Color = Gray4>>(
        &mut self,
        target: &mut D,
    ) -> Result<(), D::Error> {
        if self.len + 8 > self.points.len() {
            self.flush(target)?;
        }
        Ok(())
    }

    fn flush<D: DrawTarget<Color = Gray4>>(&mut self, target: &mut D) -> Result<(), D::Error> {
        let color = self.color;
        target.draw_iter(self.points[..self.len].iter().map(|&p| Pixel(p, color)))?;
        self.len = 0;
        Ok(())
    }
}

/// Strokes a polyline `width` pixels wide with round joins and caps.
pub fn polyline<D>(
    target: &mut D,
    filler: &mut Filler,
    clip: &Rectangle,
    points: &[(f32, f32)],
    width: f32,
    color: Gray4,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    for w in points.windows(2) {
        if near(clip, w[0], w[1], width) {
            segment(target, filler, clip, w[0], w[1], width, color)?;
        }
    }
    if width > 2.0 {
        for &p in points {
            if near(clip, p, p, width) {
                disk(target, filler.columns(), p, width, color)?;
            }
        }
    }
    Ok(())
}

/// One straight piece, square ends exactly at `a` and `b`.
pub fn segment<D>(
    target: &mut D,
    filler: &mut Filler,
    clip: &Rectangle,
    a: (f32, f32),
    b: (f32, f32),
    width: f32,
    color: Gray4,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    if !near(clip, a, b, width) {
        return Ok(());
    }
    if width <= THIN {
        let p = |q: (f32, f32)| Point::new(libm::roundf(q.0) as i32, libm::roundf(q.1) as i32);
        return Line::new(p(a), p(b))
            .into_styled(PrimitiveStyle::with_stroke(color, 1))
            .draw(target);
    }
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = libm::hypotf(dx, dy);
    if len == 0.0 {
        return Ok(());
    }
    // Pixel centres sit at +0.5; the polygon is in pixel-edge coordinates.
    let (ax, ay, bx, by) = (a.0 + 0.5, a.1 + 0.5, b.0 + 0.5, b.1 + 0.5);
    let (nx, ny) = (-dy / len * width / 2.0, dx / len * width / 2.0);
    filler.begin();
    filler.add_ring([
        (ax + nx, ay + ny),
        (bx + nx, by + ny),
        (bx - nx, by - ny),
        (ax - nx, ay - ny),
    ]);
    filler.fill(target, clip, color)
}

/// A filled disk `diameter` pixels across, centred on pixel `c`, drawn as
/// vertical spans if `columns`, else horizontal ones.
pub fn disk<D>(
    target: &mut D,
    columns: bool,
    c: (f32, f32),
    diameter: f32,
    color: Gray4,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let r = diameter / 2.0;
    // Work in the span direction's coordinates: u across spans, v along.
    let (cu, cv) = if columns { (c.0, c.1) } else { (c.1, c.0) };
    let u0 = libm::ceilf(cu - r) as i32;
    let u1 = libm::floorf(cu + r) as i32;
    for u in u0..=u1 {
        let du = u as f32 - cu;
        let h2 = r * r - du * du;
        if h2 < 0.0 {
            continue;
        }
        let h = libm::sqrtf(h2);
        let v0 = libm::ceilf(cv - h) as i32;
        let v1 = libm::floorf(cv + h) as i32;
        if v1 < v0 {
            continue;
        }
        let len = (v1 - v0 + 1) as u32;
        let span = if columns {
            Rectangle::new(Point::new(u, v0), Size::new(1, len))
        } else {
            Rectangle::new(Point::new(v0, u), Size::new(len, 1))
        };
        target.fill_solid(&span, color)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_graphics::mock_display::MockDisplay;

    fn display() -> MockDisplay<Gray4> {
        let mut d = MockDisplay::new();
        d.set_allow_overdraw(true);
        d.set_allow_out_of_bounds_drawing(true);
        d
    }

    fn set(d: &MockDisplay<Gray4>) -> usize {
        (0..64)
            .flat_map(|y| (0..64).map(move |x| Point::new(x, y)))
            .filter(|&p| d.get_pixel(p).is_some())
            .count()
    }

    const CLIP: Rectangle = Rectangle::new(Point::zero(), Size::new(64, 64));

    #[test]
    fn narrow_solid_line_is_continuous() {
        let mut d = display();
        narrow(
            &mut d,
            &CLIP,
            &[(5.0, 5.0), (40.0, 20.0), (40.0, 50.0)],
            1.0,
            Gray4::BLACK,
            None,
        )
        .unwrap();
        // One pixel per step of the major axis: 35 + 30 + the end point.
        assert_eq!(set(&d), 35 + 30 + 1);
        assert!(d.get_pixel(Point::new(40, 50)).is_some());
    }

    #[test]
    fn narrow_dashes_keep_their_phase_across_vertices() {
        let mut d = display();
        // 3 on, 3 off along a horizontal then a vertical leg, 30 px each.
        narrow(
            &mut d,
            &CLIP,
            &[(2.0, 2.0), (32.0, 2.0), (32.0, 32.0)],
            1.0,
            Gray4::BLACK,
            Some((3.0, 3.0)),
        )
        .unwrap();
        assert_eq!(set(&d), 30 + 1);
        assert!(d.get_pixel(Point::new(2, 2)).is_some());
        assert!(d.get_pixel(Point::new(5, 2)).is_none());
    }

    #[test]
    fn narrow_width_two_doubles_the_pixels() {
        let mut one = display();
        let mut two = display();
        let line = [(5.0, 5.0), (45.0, 25.0)];
        narrow(&mut one, &CLIP, &line, 1.0, Gray4::BLACK, None).unwrap();
        narrow(&mut two, &CLIP, &line, 2.0, Gray4::BLACK, None).unwrap();
        assert_eq!(set(&two), 2 * set(&one));
    }

    #[test]
    fn rounding_matches_libm_for_halves_and_negatives() {
        for v in [-3.5f32, -3.4, -0.5, -0.2, 0.0, 0.49, 0.5, 2.5, 1000.7] {
            assert_eq!(round(v), libm::floorf(v + 0.5) as i32, "{v}");
        }
    }

    #[test]
    fn off_screen_segments_draw_nothing_but_keep_the_dash_phase() {
        let mut on_screen = display();
        let mut around = display();
        let dash = Some((3.0, 3.0));
        narrow(
            &mut on_screen,
            &CLIP,
            &[(2.0, 2.0), (32.0, 2.0)],
            1.0,
            Gray4::BLACK,
            dash,
        )
        .unwrap();
        // Same line, but reached after a 600 px detour (a whole number of
        // dash periods), mostly far outside the clip.
        narrow(
            &mut around,
            &CLIP,
            &[(2.0, -598.0), (2.0, -298.0), (2.0, 2.0), (32.0, 2.0)],
            1.0,
            Gray4::BLACK,
            dash,
        )
        .unwrap();
        for x in 3..32 {
            let p = Point::new(x, 2);
            assert_eq!(on_screen.get_pixel(p), around.get_pixel(p), "{p:?}");
        }
    }

    #[test]
    fn horizontal_segment_is_width_rows_tall() {
        let mut d = display();
        let mut f = Filler::new();
        segment(
            &mut d,
            &mut f,
            &CLIP,
            (10.0, 20.0),
            (30.0, 20.0),
            5.0,
            Gray4::BLACK,
        )
        .unwrap();
        // x 10..30 (pixel centres 10.5..29.5 inside [10.5, 30.5)), rows 18..=22.
        assert_eq!(set(&d), 20 * 5);
        assert!(d.get_pixel(Point::new(10, 18)).is_some());
        assert!(d.get_pixel(Point::new(10, 23)).is_none());
    }

    #[test]
    fn diagonal_segment_covers_the_pixel_centres_in_the_band() {
        let mut d = display();
        let mut f = Filler::new();
        let (a, b, w) = ((10.0f32, 10.0f32), (40.0f32, 37.0f32), 4.0f32);
        segment(&mut d, &mut f, &CLIP, a, b, w, Gray4::BLACK).unwrap();
        // Brute force: pixel centres inside the band (both in pixel-index
        // coordinates, so no 0.5 offsets).
        let len = libm::hypotf(b.0 - a.0, b.1 - a.1);
        let (ux, uy) = ((b.0 - a.0) / len, (b.1 - a.1) / len);
        let expected = (0..64)
            .flat_map(|y| (0..64).map(move |x| (x as f32 - a.0, y as f32 - a.1)))
            .filter(|&(px, py)| {
                let along = px * ux + py * uy;
                let across = py * ux - px * uy;
                (0.0..len).contains(&along) && (-w / 2.0..w / 2.0).contains(&across)
            })
            .count();
        assert!(set(&d).abs_diff(expected) <= 2, "{} vs {expected}", set(&d));
    }

    #[test]
    fn disks_are_round_and_the_same_both_ways() {
        let mut rows = display();
        let mut cols = display();
        disk(&mut rows, false, (20.0, 20.0), 9.0, Gray4::BLACK).unwrap();
        disk(&mut cols, true, (20.0, 20.0), 9.0, Gray4::BLACK).unwrap();
        let n = set(&rows);
        let area = core::f32::consts::PI * 4.5 * 4.5;
        assert!((n as f32 - area).abs() < area * 0.15, "{n}");
        assert_eq!(n, set(&cols));
        for y in 0..64 {
            for x in 0..64 {
                let p = Point::new(x, y);
                assert_eq!(rows.get_pixel(p), cols.get_pixel(p));
            }
        }
    }

    #[test]
    fn columns_and_rows_stroke_the_same_pixels() {
        let line = [(5.3, 7.1), (40.2, 12.9), (33.7, 50.4), (8.1, 30.6)];
        let mut by = [display(), display()];
        for (columns, d) in [false, true].into_iter().zip(&mut by) {
            let mut f = Filler::new();
            f.set_columns(columns);
            polyline(d, &mut f, &CLIP, &line, 6.0, Gray4::BLACK).unwrap();
        }
        assert!(set(&by[0]) > 300);
        for y in 0..64 {
            for x in 0..64 {
                let p = Point::new(x, y);
                assert_eq!(by[0].get_pixel(p), by[1].get_pixel(p), "{p:?}");
            }
        }
    }
}
