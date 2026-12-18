//! Renders screens into the same `Framebuffer` the firmware uses and writes
//! them as PNG, so UI and map work does not need the board.

mod maps;

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Context;
use clap::{Parser, ValueEnum};
use embedded_graphics::prelude::*;
use ferrovelo_core::framebuffer::{BUFFER_LEN, Framebuffer, Rotation};
use ferrovelo_core::geo::LatLon;
use ferrovelo_core::sensors::Readings;
use ferrovelo_core::ui::ride::{self, GpsFix, RideData};
use ferrovelo_core::ui::{sleep, test_pattern};
use ferrovelo_nav::{Route, Tracker};
use ferrovelo_render::Renderer;
use ferrovelo_render::viewport::{Viewport, World};

#[derive(Parser)]
#[command(about = "Render Ferrovelo screens to PNG")]
struct Args {
    /// Output PNG file.
    /// Show the sensor row (power, cadence, heart rate).
    #[arg(long)]
    sensors: bool,
    #[arg(short, long, default_value = "sim/out/ride.png")]
    output: PathBuf,
    /// Render in landscape instead of portrait.
    #[arg(long)]
    landscape: bool,
    /// Which screen to render.
    #[arg(long, value_enum, default_value_t = Screen::Ride)]
    screen: Screen,
    /// Map root directory (`mapgen build -o`). Without it the map area stays blank.
    #[arg(long)]
    maps: Option<PathBuf>,
    /// Rider position, latitude.
    #[arg(long, default_value_t = 47.1410, allow_negative_numbers = true)]
    lat: f64,
    /// Rider position, longitude.
    #[arg(long, default_value_t = 9.5209, allow_negative_numbers = true)]
    lon: f64,
    /// Map zoom (15 ≈ 1.6 m per pixel in central Europe).
    #[arg(long, default_value_t = 15.0)]
    zoom: f64,
    /// Direction of travel in degrees; the map turns so it points up.
    #[arg(long, default_value_t = 0.0)]
    bearing: f64,
    /// Route to follow (GPX). The rider is placed on it, see `--along`.
    #[arg(long)]
    gpx: Option<PathBuf>,
    /// With `--gpx`: kilometres along the route to place the rider
    /// (overrides --lat/--lon/--bearing).
    #[arg(long, default_value_t = 0.0)]
    along: f64,
    /// With `--gpx`: metres to shift the rider off the route, to the right.
    #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
    offset: f64,
}

#[derive(Clone, Copy, ValueEnum)]
enum Screen {
    /// The main ride screen (with map if `--maps` is given).
    Ride,
    /// Only the map, full screen.
    Map,
    /// Panel bring-up pattern, always in native landscape orientation.
    TestPattern,
    /// What the panel shows while the board sleeps.
    Sleep,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let rotation = match (args.screen, args.landscape) {
        (Screen::TestPattern, _) | (_, true) => Rotation::Landscape,
        _ => Rotation::Portrait,
    };

    let mut buf = vec![0u8; BUFFER_LEN];
    let mut fb = Framebuffer::new(&mut buf, rotation);
    let mut source = match &args.maps {
        Some(dir) => Some(maps::RegionFiles::open(dir)?),
        None => None,
    };
    let mut renderer = Renderer::new();
    // Portrait views run down the panel's memory: fill with vertical spans.
    renderer.set_column_spans(matches!(
        rotation,
        Rotation::Portrait | Rotation::PortraitFlipped
    ));
    let mut center = World::from_degrees(args.lat, args.lon);
    let mut bearing = args.bearing;
    let mut nav = None;
    let mut route_world = Vec::new();
    if let Some(path) = &args.gpx {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let gpx = ferrovelo_nav::gpx::parse(&bytes)
            .map_err(|e| anyhow::anyhow!("{}: {e:?}", path.display()))?;
        let route = Route::new(&gpx.points).context("route has fewer than two points")?;
        eprintln!(
            "route {:?}: {:.2} km, {:.0} m ascent, {} turn cues",
            gpx.name.as_deref().unwrap_or("?"),
            route.length_m() / 1000.0,
            route.ascent_m,
            route.cues.len()
        );
        route_world = route
            .points
            .iter()
            .map(|p| World::from_e7(p.pos.lat_e7, p.pos.lon_e7))
            .collect();
        let (on_route, heading) = route.at((args.along * 1000.0) as f32);
        let pos = shift_right(on_route, heading as f64, args.offset);
        let mut tracker = Tracker::new(route);
        // Several fixes, so off-route detection (which needs a few) can trigger.
        let status = (0..3)
            .map(|_| tracker.update(pos))
            .last()
            .expect("three updates");
        eprintln!("status: {status:?}");
        nav = Some(status.panel());
        center = World::from_e7(pos.lat_e7, pos.lon_e7);
        bearing = heading as f64;
    }
    let started = Instant::now();
    let mut render_map = |fb: &mut Framebuffer, area| {
        let Some(source) = source.as_mut() else {
            return ride::placeholder_map(fb, area);
        };
        let view = Viewport::heading_up(center, args.zoom, bearing, area);
        let stats = renderer.render_with_route(fb, &view, source, &route_world)?;
        eprintln!(
            "map: {} tiles, {} features, {:.2} m/px{}",
            stats.tiles,
            stats.features,
            view.metres_per_pixel(),
            if stats.decode_errors > 0 {
                format!(", {} decode errors", stats.decode_errors)
            } else {
                String::new()
            }
        );
        Ok(())
    };

    match args.screen {
        Screen::Ride => {
            let data = RideData {
                speed_dkmh: 274,
                distance_m: 42_195,
                moving_time_s: 5_430,
                clock: (14, 7),
                battery_pct: 83,
                gps: GpsFix::Fix3d,
                recording: true,
                sensors: args.sensors.then_some(Readings {
                    heart_rate_bpm: Some(142),
                    power_w: Some(215),
                    cadence_rpm: Some(88),
                    speed_mps: None,
                }),
                nav,
            };
            ride::draw(&mut fb, &data, render_map)
        }
        Screen::Map => {
            let area = fb.bounding_box();
            render_map(&mut fb, area)
        }
        Screen::TestPattern => test_pattern::draw(&mut fb),
        Screen::Sleep => sleep::draw(
            &mut fb,
            &sleep::SleepScreen {
                battery_pct: 64,
                ride: Some(sleep::RideSummary {
                    distance_m: 42_195,
                    moving_time_s: 5_430,
                    ascent_m: 512,
                }),
            },
        ),
    }
    .expect("framebuffer drawing is infallible");
    eprintln!(
        "rendered in {:.1} ms",
        started.elapsed().as_secs_f64() * 1000.0
    );

    write_png(&fb, &args.output)?;
    println!("wrote {}", args.output.display());
    Ok(())
}

/// Moves `p` sideways by `metres`, to the right of `heading`.
fn shift_right(p: LatLon, heading: f64, metres: f64) -> LatLon {
    let right = (heading + 90.0).to_radians();
    let m_per_deg = 111_320.0;
    LatLon::from_degrees(
        p.lat() + metres * right.cos() / m_per_deg,
        p.lon() + metres * right.sin() / (m_per_deg * p.lat().to_radians().cos()),
    )
}

fn write_png(fb: &Framebuffer, path: &Path) -> anyhow::Result<()> {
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
