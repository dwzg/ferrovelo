//! 4-bit grayscale framebuffer for the 960×540 ED047TC1 panel.
//!
//! Pixels are stored in the panel's native landscape orientation, two pixels
//! per byte (even x in the low nibble). Values are luma: 0 = black, 15 = white.
//! Drawing goes through a [`Rotation`] so the UI can be laid out in portrait.

use embedded_graphics::pixelcolor::{Gray4, GrayColor};
use embedded_graphics::prelude::*;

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

    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        let luma = color.luma();
        self.buf.fill(luma | (luma << 4));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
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
