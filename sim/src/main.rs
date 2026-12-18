//! Renders screens into the same `Framebuffer` the firmware uses and writes
//! them as PNG, so UI and map work does not need the board.

mod group;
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
use ferrovelo_core::ui::drawer::ClimbView;
use ferrovelo_core::ui::ride::{self, GpsFix, Page, RideData};
use ferrovelo_core::ui::screens::{self, Check, ReadyItem};
use ferrovelo_core::ui::{Name, sleep, test_pattern};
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
    /// Ride screen: simulate a group ride with this many other riders
    /// (up to 6), placed around the rider (along the route with `--gpx`).
    #[arg(long, default_value_t = 0)]
    group: usize,
    /// With `--group`: the n-th other rider (from 1) calls SOS.
    #[arg(long)]
    sos: Option<usize>,
    /// With `--group`: the n-th other rider (from 1) asks the group to wait.
    #[arg(long)]
    wait: Option<usize>,
    /// This rider's own call to the group, shown in the drawer.
    #[arg(long, value_enum)]
    calling: Option<CallArg>,
    /// Ride screen: which page.
    #[arg(long, value_enum, default_value_t = PageArg::Data)]
    page: PageArg,
    /// Ride screen: the rider is on a climb (shown in the drawer).
    #[arg(long)]
    climb: bool,
    /// Ride screen: the ride is paused.
    #[arg(long)]
    paused: bool,
    /// With `--paused`: IO48 held to save, this many steps of the bar.
    #[arg(long)]
    hold: Option<u8>,
    /// With `--gpx`: the street name of the next turn.
    #[arg(long)]
    street: Option<String>,
}

#[derive(Clone, Copy, ValueEnum)]
enum PageArg {
    Data,
    Map,
    Group,
}

#[derive(Clone, Copy, ValueEnum)]
enum CallArg {
    Wait,
    Sos,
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
    /// After waking: the checklist and how to start.
    Ready,
    /// After saving a ride.
    Summary,
    /// The route list, to choose one before the ride (second page).
    Routes,
    /// The countdown after holding IO48 for SOS.
    SosCountdown,
    /// The diagnostics ruler, with two touches marked.
    Ruler,
    /// Another rider called SOS.
    SosReceived,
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
    let mut route_for_group = None;
    let mut me = LatLon::from_degrees(args.lat, args.lon);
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
        let mut panel = status.panel();
        if let Some(street) = &args.street {
            panel.street = Name::new(street);
        }
        nav = Some(panel);
        me = pos;
        route_for_group = Some(tracker_route(&bytes)?);
        center = World::from_e7(pos.lat_e7, pos.lon_e7);
        bearing = heading as f64;
    }
    let zoom_mpp = Viewport::heading_up(center, args.zoom, bearing, fb.bounding_box())
        .metres_per_pixel() as f32;
    let group_view = (args.group > 0).then(|| {
        let others = place_riders(
            me,
            args.group.min(6),
            route_for_group.as_ref(),
            args.along,
            &args,
        );
        let mut riders = vec![group::Rider {
            name: "ME",
            position: me,
            flags: 0,
            silent_after_s: None,
        }];
        riders.extend(others);
        let out = group::simulate(&riders, 120, args.sos);
        eprintln!(
            "group: slot {:?}, {} riders heard, {} collisions",
            out.node.slot(),
            out.node.peers().count(),
            out.collisions
        );
        out.node.view(me, out.now_ms, zoom_mpp, bearing as f32)
    });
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
                ascent_m: 512,
                paused: args.paused,
                climb: args.climb.then_some(ClimbView {
                    index: 2,
                    count: 4,
                    to_top_m: 2_400,
                    ascent_left_m: 186,
                    grade_pct: 8,
                    ahead: [8, 9, 12, 6, 4],
                    into_block_m: 40,
                }),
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
                group: group_view,
                calling: args.calling.map(|c| match c {
                    CallArg::Wait => ferrovelo_group::Call::Wait,
                    CallArg::Sos => ferrovelo_group::Call::Sos,
                }),
            };
            let page = match args.page {
                PageArg::Data => Page::Data,
                PageArg::Map => Page::Map,
                PageArg::Group => Page::Group,
            };
            ride::draw(&mut fb, &data, page, render_map)?;
            match args.hold {
                Some(step) if args.paused => ride::draw_resume(&mut fb, Some(step)),
                _ => Ok(()),
            }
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
                since: Some((18, 42)),
                ride: Some(sleep::RideSummary {
                    distance_m: 42_195,
                    moving_time_s: 5_430,
                    ascent_m: 512,
                }),
            },
        ),
        Screen::Routes => {
            let status = ferrovelo_core::ui::kit::Status {
                clock: (8, 42),
                battery_pct: 97,
                gps_fix: true,
                ..Default::default()
            };
            let row = |name, detail, chosen| screens::RouteRow {
                name,
                detail,
                chosen,
            };
            screens::draw_routes(
                &mut fb,
                &status,
                &[
                    row("Sunday loop", "84 km, 1240 m up, 14 Dec", true),
                    row("Lake and back", "52 km, 310 m up, 2 Dec", false),
                    row(
                        "Gravel over the ridge, long version",
                        "118 km, 2140 m up, 30 Nov",
                        false,
                    ),
                    row("Coffee run", "23 km, 180 m up, 21 Nov", false),
                    row("COMMUTE.GPX", "14 km, 95 m up, 3 Nov", false),
                ],
                (1, 3),
            )
        }
        Screen::Ready => {
            let status = ferrovelo_core::ui::kit::Status {
                clock: (8, 41),
                battery_pct: 97,
                gps_fix: true,
                ..Default::default()
            };
            screens::draw_ready(
                &mut fb,
                &status,
                &[
                    ReadyItem {
                        name: "GPS",
                        check: Check::Ok,
                        detail: "3D fix, 11 satellites",
                        opens: false,
                    },
                    ReadyItem {
                        name: "SENSORS",
                        check: Check::Ok,
                        detail: "Heart rate, power",
                        opens: false,
                    },
                    ReadyItem {
                        name: "ROUTE",
                        check: Check::Ok,
                        detail: "Sunday loop, 84 km, 1240 m up",
                        opens: true,
                    },
                    ReadyItem {
                        name: "MAP",
                        check: Check::Ok,
                        detail: "Covers this area",
                        opens: false,
                    },
                    ReadyItem {
                        name: "GROUP",
                        check: Check::Waiting,
                        detail: "Listening, 3 riders heard",
                        opens: false,
                    },
                ],
            )
        }
        Screen::Summary => {
            let status = ferrovelo_core::ui::kit::Status {
                clock: (16, 12),
                battery_pct: 64,
                gps_fix: true,
                ..Default::default()
            };
            // A made-up profile: two climbs.
            let profile: Vec<i16> = (0..200)
                .map(|i| {
                    let x = i as f32 / 200.0;
                    (430.0
                        + 260.0 * (-(x - 0.3).powi(2) / 0.01).exp()
                        + 180.0 * (-(x - 0.72).powi(2) / 0.006).exp()
                        + 12.0 * (x * 40.0).sin()) as i16
                })
                .collect();
            screens::draw_summary(
                &mut fb,
                &status,
                &screens::Summary {
                    distance_m: 84_312,
                    moving_time_s: 3 * 3600 + 21 * 60,
                    ascent_m: 1_240,
                    max_speed_dkmh: 623,
                    profile: &profile,
                    resume_min: Some(10),
                },
            )
        }
        Screen::SosCountdown => screens::draw_sos_countdown(&mut fb, 4),
        Screen::Ruler => test_pattern::draw_ruler(&mut fb)
            .and_then(|()| test_pattern::draw_touch(&mut fb, Point::new(150, 860)))
            .and_then(|()| test_pattern::draw_touch(&mut fb, Point::new(420, 300))),
        Screen::SosReceived => screens::draw_sos_received(&mut fb, "ANN", 1_240.0, -35.0, 12),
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

fn tracker_route(gpx_bytes: &[u8]) -> anyhow::Result<Route> {
    let gpx = ferrovelo_nav::gpx::parse(gpx_bytes).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    Route::new(&gpx.points).context("route has fewer than two points")
}

/// The other riders of a simulated group: close by, a few hundred metres
/// off, one far ahead (off the map) and one that went quiet.
fn place_riders(
    me: LatLon,
    n: usize,
    route: Option<&Route>,
    along_km: f64,
    args: &Args,
) -> Vec<group::Rider> {
    const NAMES: [&str; 6] = ["ANN", "BEN", "CAT", "DAN", "EVA", "FIN"];
    // Metres along the route (or north), and to the right (east).
    const SPOTS: [(f64, f64); 6] = [
        (45.0, 6.0),
        (-120.0, -4.0),
        (260.0, 0.0),
        (-450.0, 3.0),
        (2_600.0, 0.0),
        (-5_200.0, 0.0),
    ];
    (0..n)
        .map(|i| {
            let (ahead, right) = SPOTS[i];
            let position = match route {
                Some(route) => {
                    let at = (along_km * 1000.0 + ahead).clamp(0.0, route.length_m() as f64);
                    let (p, heading) = route.at(at as f32);
                    shift_right(p, heading as f64, right)
                }
                None => LatLon::from_degrees(
                    me.lat() + ahead / 111_320.0,
                    me.lon() + right / (111_320.0 * me.lat().to_radians().cos()),
                ),
            };
            let mut flags = 0;
            if args.wait == Some(i + 1) {
                flags |= ferrovelo_group::Flags::WAIT;
            }
            group::Rider {
                name: NAMES[i],
                position,
                flags,
                // The last one went out of range a minute ago.
                silent_after_s: (i == 5).then_some(60),
            }
        })
        .collect()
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
