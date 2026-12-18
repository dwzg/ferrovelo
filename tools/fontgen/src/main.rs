//! Rasterises a TrueType/OpenType font at one pixel size into a 1-bit bitmap
//! font file (`.fvf`) that `ferrovelo-core` draws from.
//!
//! The file layout (all little-endian) is documented in
//! `crates/ferrovelo-core/src/ui/font.rs`. Digits get one common advance
//! (tabular figures), so a changing value never shifts its neighbours.
//!
//! The fonts the firmware ships are rebuilt with
//! `crates/ferrovelo-core/fonts/build.sh`.

use std::path::PathBuf;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use anyhow::{Context, bail};
use clap::{Parser, ValueEnum};

#[derive(Clone, Copy, ValueEnum)]
enum Chars {
    /// Digits and the punctuation numbers need.
    Digits,
    /// Printable ASCII.
    Ascii,
    /// ASCII, Latin-1 and a few typographic marks (street and rider names).
    Latin,
}

impl Chars {
    fn list(self) -> Vec<char> {
        let digits = "0123456789.,:-+%/ \u{2212}";
        match self {
            Chars::Digits => digits.chars().collect(),
            Chars::Ascii => (0x20u8..0x7f).map(char::from).chain(['\u{2212}']).collect(),
            Chars::Latin => (0x20u32..0x7f)
                .chain(0xa0..0x100)
                .chain(0x152..0x154) // Œ œ
                .chain(0x160..0x162) // Š š
                .chain(0x17d..0x17f) // Ž ž
                .chain([
                    0x2013, 0x2014, 0x2019, 0x201c, 0x201d, 0x2022, 0x2026, 0x2212,
                ])
                .filter_map(char::from_u32)
                .collect(),
        }
    }
}

#[derive(Parser)]
struct Args {
    /// The TrueType or OpenType font.
    #[arg(long)]
    font: PathBuf,
    /// Size in pixels per em.
    #[arg(long)]
    size: f32,
    #[arg(long, value_enum)]
    chars: Chars,
    /// Coverage above which a pixel is black (0–1).
    #[arg(long, default_value_t = 0.5)]
    threshold: f32,
    #[arg(long)]
    out: PathBuf,
}

struct Glyph {
    code: u32,
    advance: u16,
    left: i16,
    top: i16,
    width: u16,
    height: u16,
    rows: Vec<u8>,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let data = std::fs::read(&args.font).with_context(|| format!("reading {:?}", args.font))?;
    let font = FontVec::try_from_vec(data).context("parsing the font")?;
    let scaled = font.as_scaled(PxScale::from(args.size));

    let digit_advance = ('0'..='9')
        .map(|c| scaled.h_advance(font.glyph_id(c)))
        .fold(0.0f32, f32::max)
        .round() as u16;

    let mut glyphs = Vec::new();
    for c in args.chars.list() {
        let id = font.glyph_id(c);
        if id.0 == 0 && c != ' ' {
            eprintln!("skipping {c:?}: not in the font");
            continue;
        }
        let mut advance = scaled.h_advance(id).round() as u16;
        let glyph = id.with_scale_and_position(PxScale::from(args.size), ab_glyph::point(0.0, 0.0));
        let Some(outline) = font.outline_glyph(glyph) else {
            glyphs.push(Glyph {
                code: c as u32,
                advance: if c.is_ascii_digit() {
                    digit_advance
                } else {
                    advance
                },
                left: 0,
                top: 0,
                width: 0,
                height: 0,
                rows: Vec::new(),
            });
            continue;
        };
        let bounds = outline.px_bounds();
        let (w, h) = (bounds.width() as usize, bounds.height() as usize);
        let stride = w.div_ceil(8);
        let mut rows = vec![0u8; stride * h];
        outline.draw(|x, y, coverage| {
            if coverage >= args.threshold {
                let (x, y) = (x as usize, y as usize);
                rows[y * stride + x / 8] |= 0x80 >> (x % 8);
            }
        });
        let mut left = bounds.min.x as i16;
        if c.is_ascii_digit() {
            // Tabular: centre every digit in a cell of the widest advance.
            advance = digit_advance;
            left = ((digit_advance as i32 - w as i32) / 2) as i16;
        }
        glyphs.push(Glyph {
            code: c as u32,
            advance,
            left,
            top: bounds.min.y as i16,
            width: w as u16,
            height: h as u16,
            rows,
        });
    }
    if glyphs.is_empty() {
        bail!("no glyphs");
    }
    glyphs.sort_by_key(|g| g.code);

    let cap = font
        .outline_glyph(font.glyph_id('H').with_scale(PxScale::from(args.size)))
        .map(|o| o.px_bounds().height().round() as u16)
        .unwrap_or(0);
    let mut out = Vec::new();
    out.extend_from_slice(b"FVF1");
    out.extend_from_slice(&(args.size.round() as u16).to_le_bytes());
    out.extend_from_slice(&(scaled.ascent().round() as i16).to_le_bytes());
    out.extend_from_slice(&((-scaled.descent()).round() as i16).to_le_bytes());
    out.extend_from_slice(&cap.to_le_bytes());
    out.extend_from_slice(&(glyphs.len() as u16).to_le_bytes());
    let mut offset = 0u32;
    for g in &glyphs {
        out.extend_from_slice(&g.code.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(&g.advance.to_le_bytes());
        out.extend_from_slice(&g.left.to_le_bytes());
        out.extend_from_slice(&g.top.to_le_bytes());
        out.extend_from_slice(&g.width.to_le_bytes());
        out.extend_from_slice(&g.height.to_le_bytes());
        offset += g.rows.len() as u32;
    }
    for g in &glyphs {
        out.extend_from_slice(&g.rows);
    }
    std::fs::write(&args.out, &out)?;
    eprintln!(
        "{:?}: {} glyphs, cap height {cap} px, {} bytes",
        args.out,
        glyphs.len(),
        out.len()
    );
    Ok(())
}
