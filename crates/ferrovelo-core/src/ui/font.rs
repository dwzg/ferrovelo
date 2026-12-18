//! 1-bit bitmap fonts rasterised from Roboto Condensed Bold by
//! `tools/fontgen` (rebuild with `fonts/build.sh`).
//!
//! Pure black on white with no anti-aliasing: fast partial updates move
//! pixels between those two levels cleanly. Digits share one advance, so
//! values never shift their neighbours as they change.
//!
//! File layout, little-endian: `"FVF1"`, then u16 pixel size, i16 ascent,
//! i16 descent, u16 cap height, u16 glyph count; then one 18-byte record per
//! glyph sorted by code point (u32 code point, u32 bitmap offset, u16
//! advance, i16 left, i16 top relative to the baseline, u16 width, u16
//! height); then the bitmaps, rows padded to whole bytes, MSB first.

use embedded_graphics::pixelcolor::Gray4;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;

/// The one big value of a page: digits and number punctuation only.
pub static HERO: Font = Font::new(include_bytes!("../../fonts/hero.fvf"));
/// Data field values: digits and number punctuation only.
pub static BIG: Font = Font::new(include_bytes!("../../fonts/big.fvf"));
/// Drawer numbers and short words, ASCII.
pub static MEDIUM: Font = Font::new(include_bytes!("../../fonts/medium.fvf"));
/// Street and rider names, Latin-1.
pub static TEXT: Font = Font::new(include_bytes!("../../fonts/text.fvf"));
/// Labels and units, Latin-1.
pub static LABEL: Font = Font::new(include_bytes!("../../fonts/label.fvf"));

const HEADER: usize = 14;
const RECORD: usize = 18;

pub struct Font {
    data: &'static [u8],
    /// Distance from the baseline to the top of capitals and digits.
    pub cap: i32,
    pub ascent: i32,
    pub descent: i32,
    count: usize,
}

#[derive(Clone, Copy, Debug)]
struct Glyph {
    offset: usize,
    advance: i32,
    left: i32,
    top: i32,
    width: u32,
    height: u32,
}

/// Horizontal placement of text relative to the given point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Vertical placement: which line of the text sits on the given point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VAlign {
    Baseline,
    /// The top of capitals and digits.
    CapTop,
    /// Halfway up the capitals: centres numbers and caps on a line.
    CapMiddle,
}

const fn u16_at(d: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([d[i], d[i + 1]])
}

const fn i16_at(d: &[u8], i: usize) -> i16 {
    i16::from_le_bytes([d[i], d[i + 1]])
}

const fn u32_at(d: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]])
}

impl Font {
    pub const fn new(data: &'static [u8]) -> Self {
        assert!(
            data.len() >= HEADER
                && data[0] == b'F'
                && data[1] == b'V'
                && data[2] == b'F'
                && data[3] == b'1'
        );
        Self {
            data,
            ascent: i16_at(data, 6) as i32,
            descent: i16_at(data, 8) as i32,
            cap: u16_at(data, 10) as i32,
            count: u16_at(data, 12) as usize,
        }
    }

    fn record(&self, i: usize) -> (u32, Glyph) {
        let r = HEADER + i * RECORD;
        let d = self.data;
        (
            u32_at(d, r),
            Glyph {
                offset: HEADER + self.count * RECORD + u32_at(d, r + 4) as usize,
                advance: u16_at(d, r + 8) as i32,
                left: i16_at(d, r + 10) as i32,
                top: i16_at(d, r + 12) as i32,
                width: u16_at(d, r + 14) as u32,
                height: u16_at(d, r + 16) as u32,
            },
        )
    }

    fn glyph(&self, c: char) -> Option<Glyph> {
        let (mut lo, mut hi) = (0, self.count);
        while lo < hi {
            let mid = (lo + hi) / 2;
            let (code, glyph) = self.record(mid);
            match code.cmp(&(c as u32)) {
                core::cmp::Ordering::Equal => return Some(glyph),
                core::cmp::Ordering::Less => lo = mid + 1,
                core::cmp::Ordering::Greater => hi = mid,
            }
        }
        None
    }

    /// Characters the font lacks are drawn as `?`, or skipped if that is
    /// missing too (the number fonts).
    fn glyph_or_fallback(&self, c: char) -> Option<Glyph> {
        self.glyph(c)
            .or_else(|| self.glyph(if c == '-' { '\u{2212}' } else { '?' }))
    }

    /// Width of `text` with `tracking` extra pixels between characters.
    pub fn width(&self, text: &str, tracking: i32) -> i32 {
        let mut w = 0;
        for (i, c) in text.chars().enumerate() {
            if i > 0 {
                w += tracking;
            }
            w += self.glyph_or_fallback(c).map_or(0, |g| g.advance);
        }
        w
    }

    /// Draws `text` and returns the area it covers (advance × cap height).
    pub fn draw<D>(
        &self,
        target: &mut D,
        text: &str,
        at: Point,
        align: Align,
        valign: VAlign,
        color: Gray4,
    ) -> Result<Rectangle, D::Error>
    where
        D: DrawTarget<Color = Gray4>,
    {
        self.draw_tracked(target, text, at, align, valign, color, 0)
    }

    /// Draws `text` left-aligned at `at`, cut short with "..." if it is
    /// wider than `max_width`.
    pub fn draw_clipped<D>(
        &self,
        target: &mut D,
        text: &str,
        at: Point,
        valign: VAlign,
        color: Gray4,
        max_width: i32,
    ) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = Gray4>,
    {
        let shown = clip(self, text, max_width);
        let end = self.draw(target, shown, at, Align::Left, valign, color)?;
        if shown.len() < text.len() {
            let x = at.x + end.size.width as i32;
            self.draw(
                target,
                "...",
                Point::new(x, at.y),
                Align::Left,
                valign,
                color,
            )?;
        }
        Ok(())
    }

    /// [`Font::draw`] with extra space between characters, for labels.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_tracked<D>(
        &self,
        target: &mut D,
        text: &str,
        at: Point,
        align: Align,
        valign: VAlign,
        color: Gray4,
        tracking: i32,
    ) -> Result<Rectangle, D::Error>
    where
        D: DrawTarget<Color = Gray4>,
    {
        let width = self.width(text, tracking);
        let mut x = match align {
            Align::Left => at.x,
            Align::Center => at.x - width / 2,
            Align::Right => at.x - width,
        };
        let baseline = match valign {
            VAlign::Baseline => at.y,
            VAlign::CapTop => at.y + self.cap,
            VAlign::CapMiddle => at.y + self.cap / 2,
        };
        let area = Rectangle::new(
            Point::new(x, baseline - self.cap),
            Size::new(width.max(0) as u32, self.cap as u32),
        );
        for (i, c) in text.chars().enumerate() {
            if i > 0 {
                x += tracking;
            }
            let Some(g) = self.glyph_or_fallback(c) else {
                continue;
            };
            self.draw_glyph(target, &g, Point::new(x + g.left, baseline + g.top), color)?;
            x += g.advance;
        }
        Ok(area)
    }

    fn draw_glyph<D>(
        &self,
        target: &mut D,
        g: &Glyph,
        origin: Point,
        color: Gray4,
    ) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = Gray4>,
    {
        let stride = g.width.div_ceil(8) as usize;
        for row in 0..g.height as usize {
            let bits = &self.data[g.offset + row * stride..][..stride];
            let set = |x: u32| bits[x as usize / 8] & (0x80 >> (x % 8)) != 0;
            // Fill runs of set pixels rather than single pixels.
            let mut x = 0;
            while x < g.width {
                if !set(x) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < g.width && set(x) {
                    x += 1;
                }
                target.fill_solid(
                    &Rectangle::new(
                        origin + Point::new(start as i32, row as i32),
                        Size::new(x - start, 1),
                    ),
                    color,
                )?;
            }
        }
        Ok(())
    }
}

/// The first of `fonts` in which `text` fits `max_width`, else the last.
pub fn fit<'a>(fonts: &[&'a Font], text: &str, max_width: i32) -> &'a Font {
    fonts
        .iter()
        .find(|f| f.width(text, 0) <= max_width)
        .or(fonts.last())
        .copied()
        .unwrap_or(&LABEL)
}

/// The longest start of `text` that fits `max_width`, with room left for
/// "..." if it is cut short.
pub fn clip<'a>(font: &Font, text: &'a str, max_width: i32) -> &'a str {
    if font.width(text, 0) <= max_width {
        return text;
    }
    let room = max_width - font.width("...", 0);
    let mut end = 0;
    for (i, c) in text.char_indices() {
        let next = i + c.len_utf8();
        if font.width(&text[..next], 0) > room {
            break;
        }
        end = next;
    }
    text[..end].trim_end_matches([' ', ','])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_to_fit_with_room_for_dots() {
        let text = "Gravel over the ridge, long version";
        assert_eq!(clip(&TEXT, text, 10_000), text);
        let cut = clip(&TEXT, text, 300);
        assert!(cut.len() < text.len() && text.starts_with(cut));
        assert!(TEXT.width(cut, 0) + TEXT.width("...", 0) <= 300);
    }

    #[test]
    fn digits_are_tabular() {
        for font in [&HERO, &BIG, &MEDIUM, &TEXT, &LABEL] {
            let w = font.width("0", 0);
            assert!(w > 0);
            for d in '1'..='9' {
                assert_eq!(font.width(d.encode_utf8(&mut [0; 4]), 0), w);
            }
        }
    }

    #[test]
    fn looks_up_every_glyph() {
        assert!(TEXT.glyph('ß').is_some());
        assert!(TEXT.glyph('é').is_some());
        assert!(LABEL.glyph('A').is_some());
        assert!(HERO.glyph('A').is_none());
        // Missing letters fall back to '?' where the font has one.
        assert_eq!(MEDIUM.width("\u{4e2d}", 0), MEDIUM.width("?", 0));
    }

    #[test]
    fn tracking_adds_between_characters_only() {
        assert_eq!(LABEL.width("ABC", 4), LABEL.width("ABC", 0) + 8);
    }
}
