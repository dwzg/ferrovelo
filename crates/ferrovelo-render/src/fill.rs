//! Even-odd scanline polygon fill with an active edge list.
//!
//! Rings are given in screen space (f32). Pixel centres are sampled at
//! `y + 0.5` and `x + 0.5`, so adjacent polygons share edges without gaps or
//! double coverage.

use alloc::vec::Vec;
use embedded_graphics::pixelcolor::Gray4;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;

#[derive(Clone, Copy, Debug)]
struct Edge {
    /// Top and bottom scanlines covered (inclusive start, exclusive end).
    y0: i32,
    y1: i32,
    /// x at the first covered scanline's centre, and per-scanline step.
    x: f32,
    dxdy: f32,
}

/// Reusable buffers, so filling does not allocate per polygon.
#[derive(Default)]
pub struct Filler {
    edges: Vec<Edge>,
    active: Vec<Edge>,
    xs: Vec<f32>,
    /// Scan columns instead of rows: the spans are vertical.
    columns: bool,
}

impl Filler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes the spans vertical (from the next polygon on). Faster on a
    /// target whose memory runs down the screen, such as a portrait view
    /// of a landscape panel. The pixels covered are the same.
    pub fn set_columns(&mut self, columns: bool) {
        self.columns = columns;
    }

    pub fn columns(&self) -> bool {
        self.columns
    }

    /// Starts a new polygon.
    pub fn begin(&mut self) {
        self.edges.clear();
    }

    /// Adds one closed or open ring (it is closed implicitly).
    pub fn add_ring(&mut self, points: impl IntoIterator<Item = (f32, f32)>) {
        let mut iter = points.into_iter();
        let Some(first) = iter.next() else { return };
        let mut prev = first;
        for p in iter.chain(core::iter::once(first)) {
            self.add_edge(prev, p);
            prev = p;
        }
    }

    fn add_edge(&mut self, a: (f32, f32), b: (f32, f32)) {
        // In column mode everything below runs on transposed coordinates.
        let (a, b) = if self.columns {
            ((a.1, a.0), (b.1, b.0))
        } else {
            (a, b)
        };
        let (top, bottom) = if a.1 <= b.1 { (a, b) } else { (b, a) };
        // Scanlines whose centre lies in [top.y, bottom.y).
        let y0 = libm::ceilf(top.1 - 0.5) as i32;
        let y1 = libm::ceilf(bottom.1 - 0.5) as i32;
        if y0 >= y1 {
            return; // horizontal or between scanline centres
        }
        let dxdy = (bottom.0 - top.0) / (bottom.1 - top.1);
        let x = top.0 + (y0 as f32 + 0.5 - top.1) * dxdy;
        self.edges.push(Edge { y0, y1, x, dxdy });
    }

    /// Fills the polygon built since [`Self::begin`], clipped to `clip`.
    pub fn fill<D>(
        &mut self,
        target: &mut D,
        clip: &Rectangle,
        color: Gray4,
    ) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = Gray4>,
    {
        if self.edges.is_empty() {
            return Ok(());
        }
        let clip = &if self.columns {
            Rectangle::new(
                Point::new(clip.top_left.y, clip.top_left.x),
                Size::new(clip.size.height, clip.size.width),
            )
        } else {
            *clip
        };
        let clip_y0 = clip.top_left.y;
        let clip_y1 = clip_y0 + clip.size.height as i32;
        let clip_x0 = clip.top_left.x;
        let clip_x1 = clip_x0 + clip.size.width as i32;

        self.edges.sort_unstable_by_key(|e| e.y0);
        let y_start = self.edges[0].y0.max(clip_y0);
        let y_end = self
            .edges
            .iter()
            .map(|e| e.y1)
            .max()
            .unwrap_or(0)
            .min(clip_y1);
        self.active.clear();
        let mut next = 0;

        for y in y_start..y_end {
            // Add edges starting at or before this line (advancing those that
            // started above the clip window).
            while next < self.edges.len() && self.edges[next].y0 <= y {
                let mut e = self.edges[next];
                e.x += (y - e.y0) as f32 * e.dxdy;
                self.active.push(e);
                next += 1;
            }
            self.active.retain(|e| e.y1 > y);
            if self.active.is_empty() {
                continue;
            }

            self.xs.clear();
            self.xs.extend(self.active.iter().map(|e| e.x));
            self.xs
                .sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
            for &[left, right] in self.xs.as_chunks::<2>().0 {
                // Pixels whose centre x + 0.5 lies in [left, right).
                let x0 = (libm::ceilf(left - 0.5) as i32).max(clip_x0);
                let x1 = (libm::ceilf(right - 0.5) as i32).min(clip_x1);
                if x1 > x0 {
                    let len = (x1 - x0) as u32;
                    let span = if self.columns {
                        Rectangle::new(Point::new(y, x0), Size::new(1, len))
                    } else {
                        Rectangle::new(Point::new(x0, y), Size::new(len, 1))
                    };
                    target.fill_solid(&span, color)?;
                }
            }
            for e in &mut self.active {
                e.x += e.dxdy;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_graphics::mock_display::MockDisplay;

    fn count_set(display: &MockDisplay<Gray4>) -> usize {
        let mut n = 0;
        for y in 0..64 {
            for x in 0..64 {
                if display.get_pixel(Point::new(x, y)).is_some() {
                    n += 1;
                }
            }
        }
        n
    }

    fn display() -> MockDisplay<Gray4> {
        let mut d = MockDisplay::new();
        d.set_allow_overdraw(true);
        d.set_allow_out_of_bounds_drawing(true);
        d
    }

    const CLIP: Rectangle = Rectangle::new(Point::zero(), Size::new(64, 64));

    #[test]
    fn square_covers_exact_pixels() {
        let mut d = display();
        let mut f = Filler::new();
        f.begin();
        f.add_ring([(2.0, 3.0), (12.0, 3.0), (12.0, 8.0), (2.0, 8.0)]);
        f.fill(&mut d, &CLIP, Gray4::BLACK).unwrap();
        assert_eq!(count_set(&d), 10 * 5);
        assert!(d.get_pixel(Point::new(2, 3)).is_some());
        assert!(d.get_pixel(Point::new(12, 3)).is_none());
    }

    #[test]
    fn hole_is_left_empty() {
        let mut d = display();
        let mut f = Filler::new();
        f.begin();
        f.add_ring([(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)]);
        f.add_ring([(5.0, 5.0), (15.0, 5.0), (15.0, 15.0), (5.0, 15.0)]);
        f.fill(&mut d, &CLIP, Gray4::BLACK).unwrap();
        assert_eq!(count_set(&d), 400 - 100);
        assert!(d.get_pixel(Point::new(10, 10)).is_none());
    }

    #[test]
    fn triangle_area_and_clipping() {
        let mut d = display();
        let mut f = Filler::new();
        f.begin();
        f.add_ring([(0.0, 0.0), (40.0, 0.0), (0.0, 40.0)]);
        f.fill(&mut d, &CLIP, Gray4::BLACK).unwrap();
        let n = count_set(&d) as i32;
        assert!((n - 800).abs() <= 40, "{n}");

        let mut d = display();
        f.begin();
        f.add_ring([
            (-100.0, -100.0),
            (200.0, -100.0),
            (200.0, 200.0),
            (-100.0, 200.0),
        ]);
        f.fill(
            &mut d,
            &Rectangle::new(Point::new(10, 10), Size::new(5, 4)),
            Gray4::BLACK,
        )
        .unwrap();
        assert_eq!(count_set(&d), 20);
    }

    #[test]
    fn columns_cover_the_same_pixels_as_rows() {
        // Off-grid coordinates, so no pixel centre lies exactly on an edge.
        let rings: [&[(f32, f32)]; 3] = [
            &[(3.3, 2.1), (50.7, 9.4), (21.2, 61.9)],
            &[
                (-9.1, 4.2),
                (70.3, 30.7),
                (31.4, 40.2),
                (12.6, 70.9),
                (5.1, 33.3),
            ],
            &[
                (10.2, 10.3),
                (40.6, 12.7),
                (44.1, 50.2),
                (8.7, 47.3),
                (30.1, 30.9),
            ],
        ];
        let clip = Rectangle::new(Point::new(2, 5), Size::new(55, 50));
        for ring in rings {
            let mut by = [display(), display()];
            for (columns, d) in [false, true].into_iter().zip(&mut by) {
                let mut f = Filler::new();
                f.set_columns(columns);
                f.begin();
                f.add_ring(ring.iter().copied());
                f.add_ring([(20.3, 20.2), (25.7, 20.6), (24.9, 26.1)]);
                f.fill(d, &clip, Gray4::BLACK).unwrap();
            }
            assert!(count_set(&by[0]) > 100);
            for y in 0..64 {
                for x in 0..64 {
                    let p = Point::new(x, y);
                    assert_eq!(by[0].get_pixel(p), by[1].get_pixel(p), "{p:?} in {ring:?}");
                }
            }
        }
    }
}
