//! Seven-segment numerals built from filled rectangles.
//!
//! Scales to any size, needs no font data and reads well on e-paper in
//! direct sunlight, which makes it a good fit for the big ride values.

use embedded_graphics::pixelcolor::Gray4;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};

/// Geometry of one digit cell.
#[derive(Clone, Copy, Debug)]
pub struct SegmentStyle {
    pub width: u32,
    pub height: u32,
    pub thickness: u32,
    /// Horizontal space between characters.
    pub spacing: u32,
    pub color: Gray4,
}

impl SegmentStyle {
    /// A style with proportions derived from the digit height.
    pub const fn with_height(height: u32, color: Gray4) -> Self {
        Self {
            width: height * 11 / 20,
            height,
            thickness: height / 9,
            spacing: height / 8,
            color,
        }
    }

    /// Width of `text` when drawn with this style.
    pub fn text_width(&self, text: &str) -> u32 {
        let mut w = 0;
        for (i, c) in text.chars().enumerate() {
            if i > 0 {
                w += self.spacing;
            }
            w += self.char_width(c);
        }
        w
    }

    fn char_width(&self, c: char) -> u32 {
        match c {
            '.' | ':' => self.thickness,
            _ => self.width,
        }
    }
}

/// Segment masks, bit 0 = a (top) … bit 6 = g (middle).
fn mask(c: char) -> u8 {
    match c {
        '0' => 0x3f,
        '1' => 0x06,
        '2' => 0x5b,
        '3' => 0x4f,
        '4' => 0x66,
        '5' => 0x6d,
        '6' => 0x7d,
        '7' => 0x07,
        '8' => 0x7f,
        '9' => 0x6f,
        '-' => 0x40,
        _ => 0x00,
    }
}

/// Draws `text` (digits, `-`, `.`, `:` and spaces) with its top-left at `origin`.
/// Returns the drawn width.
pub fn draw<D>(
    target: &mut D,
    text: &str,
    origin: Point,
    style: &SegmentStyle,
) -> Result<u32, D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let fill = PrimitiveStyle::with_fill(style.color);
    let (w, h, t) = (
        style.width as i32,
        style.height as i32,
        style.thickness as i32,
    );
    let half = h / 2;
    let gap = (t / 6).max(1);
    let mut x = origin.x;

    for (i, c) in text.chars().enumerate() {
        if i > 0 {
            x += style.spacing as i32;
        }
        let o = Point::new(x, origin.y);
        let rect = |dx: i32, dy: i32, rw: i32, rh: i32| {
            Rectangle::new(
                o + Point::new(dx, dy),
                Size::new(rw.max(0) as u32, rh.max(0) as u32),
            )
        };

        match c {
            '.' => rect(0, h - t, t, t).into_styled(fill).draw(target)?,
            ':' => {
                rect(0, h / 3 - t / 2, t, t)
                    .into_styled(fill)
                    .draw(target)?;
                rect(0, 2 * h / 3 - t / 2, t, t)
                    .into_styled(fill)
                    .draw(target)?;
            }
            _ => {
                let m = mask(c);
                let horiz = [(0, 0), (6, half - t / 2), (3, h - t)]; // a, g, d
                for (bit, y) in horiz {
                    if m & (1 << bit) != 0 {
                        rect(t + gap, y, w - 2 * (t + gap), t)
                            .into_styled(fill)
                            .draw(target)?;
                    }
                }
                let upper = (t + gap, half - t - 2 * gap);
                let lower = (half + gap, h - half - t - 2 * gap);
                let vert = [
                    (5, 0, upper),
                    (1, w - t, upper),
                    (4, 0, lower),
                    (2, w - t, lower),
                ];
                for (bit, vx, (vy, vh)) in vert {
                    if m & (1 << bit) != 0 {
                        rect(vx, vy, t, vh + t / 2).into_styled(fill).draw(target)?;
                    }
                }
            }
        }
        x += style.char_width(c) as i32;
    }
    Ok((x - origin.x) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_accounts_for_narrow_glyphs() {
        let s = SegmentStyle {
            width: 50,
            height: 90,
            thickness: 10,
            spacing: 5,
            color: Gray4::BLACK,
        };
        assert_eq!(s.text_width("12.3"), 50 + 5 + 50 + 5 + 10 + 5 + 50);
        assert_eq!(s.text_width(""), 0);
    }
}
