//! 4-bit grayscale framebuffer for the 960×540 ED047TC1 panel.
//!
//! Pixels are stored in the panel's native landscape orientation, two pixels
//! per byte (even x in the low nibble). Values are luma: 0 = black, 15 = white.
//! Drawing goes through a [`Rotation`] so the UI can be laid out in portrait.

use embedded_graphics::pixelcolor::{Gray4, GrayColor};
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;

/// Native panel width in pixels.
pub const WIDTH: u32 = 960;
/// Native panel height in pixels.
pub const HEIGHT: u32 = 540;
/// Bytes needed for one full frame.
pub const BUFFER_LEN: usize = (WIDTH * HEIGHT / 2) as usize;

/// How the logical drawing surface maps onto the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Rotation {
    /// Native landscape, 960×540.
    #[default]
    Landscape,
    /// Portrait, 540×960, panel turned 90° clockwise.
    Portrait,
    /// Landscape turned 180°.
    LandscapeFlipped,
    /// Portrait turned 180°.
    PortraitFlipped,
}

impl Rotation {
    /// Logical size of the drawing surface.
    pub const fn size(self) -> Size {
        match self {
            Rotation::Landscape | Rotation::LandscapeFlipped => Size::new(WIDTH, HEIGHT),
            Rotation::Portrait | Rotation::PortraitFlipped => Size::new(HEIGHT, WIDTH),
        }
    }

    /// Maps a logical coordinate to the native panel coordinate.
    /// The caller guarantees the point is inside [`Rotation::size`].
    #[inline]
    const fn to_native(self, x: u32, y: u32) -> (u32, u32) {
        match self {
            Rotation::Landscape => (x, y),
            Rotation::Portrait => (y, HEIGHT - 1 - x),
            Rotation::LandscapeFlipped => (WIDTH - 1 - x, HEIGHT - 1 - y),
            Rotation::PortraitFlipped => (WIDTH - 1 - y, x),
        }
    }
}

/// A framebuffer that borrows its storage, so the firmware can place it in PSRAM.
pub struct Framebuffer<'a> {
    buf: &'a mut [u8],
    rotation: Rotation,
}

impl<'a> Framebuffer<'a> {
    /// Wraps `buf`, which must be exactly [`BUFFER_LEN`] bytes long.
    pub fn new(buf: &'a mut [u8], rotation: Rotation) -> Self {
        assert_eq!(
            buf.len(),
            BUFFER_LEN,
            "framebuffer must be {BUFFER_LEN} bytes"
        );
        Self { buf, rotation }
    }

    pub fn rotation(&self) -> Rotation {
        self.rotation
    }

    pub fn set_rotation(&mut self, rotation: Rotation) {
        self.rotation = rotation;
    }

    /// The packed native-orientation pixel data, ready for the panel driver.
    pub fn as_bytes(&self) -> &[u8] {
        self.buf
    }

    /// Reads a pixel in logical coordinates. Returns `None` outside the surface.
    pub fn pixel(&self, p: Point) -> Option<Gray4> {
        let (i, high) = self.index(p)?;
        let byte = self.buf[i];
        Some(Gray4::new(if high { byte >> 4 } else { byte & 0x0f }))
    }

    #[inline]
    fn index(&self, p: Point) -> Option<(usize, bool)> {
        let size = self.rotation.size();
        if p.x < 0 || p.y < 0 || p.x as u32 >= size.width || p.y as u32 >= size.height {
            return None;
        }
        let (nx, ny) = self.rotation.to_native(p.x as u32, p.y as u32);
        let pixel = (ny * WIDTH + nx) as usize;
        Some((pixel / 2, pixel % 2 == 1))
    }
}

impl OriginDimensions for Framebuffer<'_> {
    fn size(&self) -> Size {
        self.rotation.size()
    }
}

impl DrawTarget for Framebuffer<'_> {
    type Color = Gray4;
    type Error = core::convert::Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        for Pixel(p, color) in pixels {
            if let Some((i, high)) = self.index(p) {
                let luma = color.luma();
                let byte = &mut self.buf[i];
                *byte = if high {
                    (*byte & 0x0f) | (luma << 4)
                } else {
                    (*byte & 0xf0) | luma
                };
            }
        }
        Ok(())
    }

    fn fill_solid(&mut self, area: &Rectangle, color: Self::Color) -> Result<(), Self::Error> {
        let area = area.intersection(&self.bounding_box());
        let Some(bottom_right) = area.bottom_right() else {
            return Ok(());
        };
        // The rectangle in native coordinates: any rotation maps it to a
        // rectangle, whose rows are contiguous in the buffer.
        let a = self
            .rotation
            .to_native(area.top_left.x as u32, area.top_left.y as u32);
        let b = self
            .rotation
            .to_native(bottom_right.x as u32, bottom_right.y as u32);
        let (x0, x1) = (a.0.min(b.0) as usize, a.0.max(b.0) as usize + 1);
        let (y0, y1) = (a.1.min(b.1) as usize, a.1.max(b.1) as usize + 1);
        let luma = color.luma();
        let both = luma | (luma << 4);
        let row_bytes = WIDTH as usize / 2;
        for y in y0..y1 {
            let row = &mut self.buf[y * row_bytes..(y + 1) * row_bytes];
            let (mut x, end) = (x0, x1);
            if x % 2 == 1 {
                row[x / 2] = (row[x / 2] & 0x0f) | (luma << 4);
                x += 1;
            }
            let full_end = end & !1;
            if full_end > x {
                row[x / 2..full_end / 2].fill(both);
                x = full_end;
            }
            if x < end {
                row[x / 2] = (row[x / 2] & 0xf0) | luma;
            }
        }
        Ok(())
    }

    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        let luma = color.luma();
        self.buf.fill(luma | (luma << 4));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;

    fn with_fb(rotation: Rotation, f: impl FnOnce(&mut Framebuffer)) {
        // Tests run on the host, where a 259 KB stack array is fine.
        let mut buf = [0u8; BUFFER_LEN];
        let mut fb = Framebuffer::new(&mut buf, rotation);
        f(&mut fb);
    }

    #[test]
    fn rotations_cover_the_whole_panel_once() {
        for rotation in [
            Rotation::Landscape,
            Rotation::Portrait,
            Rotation::LandscapeFlipped,
            Rotation::PortraitFlipped,
        ] {
            let size = rotation.size();
            let mut corners = [
                rotation.to_native(0, 0),
                rotation.to_native(size.width - 1, 0),
                rotation.to_native(0, size.height - 1),
                rotation.to_native(size.width - 1, size.height - 1),
            ];
            corners.sort();
            assert_eq!(
                corners,
                [
                    (0, 0),
                    (0, HEIGHT - 1),
                    (WIDTH - 1, 0),
                    (WIDTH - 1, HEIGHT - 1)
                ],
                "{rotation:?}"
            );
        }
    }

    #[test]
    fn fill_solid_matches_pixel_by_pixel() {
        let rects = [
            Rectangle::new(Point::new(0, 0), Size::new(1, 1)),
            Rectangle::new(Point::new(3, 5), Size::new(17, 1)),
            Rectangle::new(Point::new(4, 5), Size::new(1, 17)),
            Rectangle::new(Point::new(7, 9), Size::new(30, 21)),
            Rectangle::new(Point::new(-10, -4), Size::new(31, 40)),
            Rectangle::new(Point::new(500, 900), Size::new(500, 500)),
            Rectangle::new(Point::new(2000, 2000), Size::new(5, 5)),
        ];
        for rotation in [
            Rotation::Landscape,
            Rotation::Portrait,
            Rotation::LandscapeFlipped,
            Rotation::PortraitFlipped,
        ] {
            for (n, rect) in rects.iter().enumerate() {
                let color = Gray4::new(3 + n as u8);
                let mut fast = std::vec![0x5au8; BUFFER_LEN];
                let mut slow = fast.clone();
                Framebuffer::new(&mut fast, rotation)
                    .fill_solid(rect, color)
                    .unwrap();
                Framebuffer::new(&mut slow, rotation)
                    .draw_iter(rect.points().map(|p| Pixel(p, color)))
                    .unwrap();
                assert!(fast == slow, "{rotation:?} {rect:?}");
            }
        }
    }

    #[test]
    fn set_and_read_back() {
        with_fb(Rotation::Portrait, |fb| {
            fb.clear(Gray4::WHITE).unwrap();
            Pixel(Point::new(3, 7), Gray4::new(5)).draw(fb).unwrap();
            Pixel(Point::new(4, 7), Gray4::BLACK).draw(fb).unwrap();
            assert_eq!(fb.pixel(Point::new(3, 7)), Some(Gray4::new(5)));
            assert_eq!(fb.pixel(Point::new(4, 7)), Some(Gray4::BLACK));
            assert_eq!(fb.pixel(Point::new(5, 7)), Some(Gray4::WHITE));
            assert_eq!(fb.pixel(Point::new(540, 0)), None);
        });
    }

    #[test]
    fn nibble_order_is_low_first() {
        with_fb(Rotation::Landscape, |fb| {
            fb.clear(Gray4::BLACK).unwrap();
            Pixel(Point::new(0, 0), Gray4::new(0xa)).draw(fb).unwrap();
            Pixel(Point::new(1, 0), Gray4::new(0x3)).draw(fb).unwrap();
            assert_eq!(fb.as_bytes()[0], 0x3a);
        });
    }
}
