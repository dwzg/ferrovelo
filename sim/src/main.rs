//! Renders screens into the same `Framebuffer` the firmware uses and writes
//! them as PNG, so UI work does not need the board.
//!
//! An interactive SDL window (touch via mouse) is planned on top of this.

use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;

use anyhow::Context;
use clap::Parser;
use embedded_graphics::prelude::*;
use ferrovelo_core::framebuffer::{BUFFER_LEN, Framebuffer, Rotation};
use ferrovelo_core::ui::ride::{self, GpsFix, RideData};
use ferrovelo_core::ui::test_pattern;

#[derive(Parser)]
#[command(about = "Render Ferrovelo screens to PNG")]
struct Args {
    /// Output PNG file.
    #[arg(short, long, default_value = "sim/out/ride.png")]
    output: PathBuf,
    /// Render in landscape instead of portrait.
    #[arg(long)]
    landscape: bool,
    /// Which screen to render.
    #[arg(long, value_enum, default_value_t = Screen::Ride)]
    screen: Screen,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Screen {
    Ride,
    /// Panel bring-up pattern, always in native landscape orientation.
    TestPattern,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let rotation = match (args.screen, args.landscape) {
        (Screen::TestPattern, _) | (_, true) => Rotation::Landscape,
        _ => Rotation::Portrait,
    };

    let mut buf = vec![0u8; BUFFER_LEN];
    let mut fb = Framebuffer::new(&mut buf, rotation);

    let data = RideData {
        speed_dkmh: 274,
        distance_m: 42_195,
        moving_time_s: 5_430,
        clock: (14, 7),
        battery_pct: 83,
        gps: GpsFix::Fix3d,
    };
    match args.screen {
        Screen::Ride => ride::draw(&mut fb, &data),
        Screen::TestPattern => test_pattern::draw(&mut fb),
    }
    .expect("framebuffer drawing is infallible");

    write_png(&fb, &args.output)?;
    println!("wrote {}", args.output.display());
    Ok(())
}

fn write_png(fb: &Framebuffer, path: &PathBuf) -> anyhow::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let size = fb.size();
    let mut pixels = Vec::with_capacity((size.width * size.height) as usize);
    for y in 0..size.height as i32 {
        for x in 0..size.width as i32 {
            let luma = fb.pixel(Point::new(x, y)).map_or(0, |c| c.luma());
            pixels.push(luma * 17); // 4-bit → 8-bit
        }
    }
    let file = File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), size.width, size.height);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&pixels)?;
    Ok(())
}
