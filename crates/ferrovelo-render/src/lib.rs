//! Map renderer: draws map tiles into any `DrawTarget<Color = Gray4>`,
//! rotated so the direction of travel points up.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod fill;
mod stroke;
pub mod style;
pub mod viewport;

use alloc::vec::Vec;
use embedded_graphics::pixelcolor::Gray4;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Circle, PrimitiveStyle, Rectangle};
use ferrovelo_map::TileId;
use ferrovelo_map::class::{Class, Kind};
use ferrovelo_map::feature::{Feature, TileReader};

use fill::Filler;
use viewport::{Affine, Viewport, World};

/// Zoom levels present in map files, coarsest first.
pub const DATA_ZOOMS: [u8; 4] = [8, 10, 12, 14];

/// Supplies raw tile blobs. Implemented over a file cache on the device and
/// over loaded region files in the simulator.
pub trait TileSource {
    /// Calls `f` with the tile's blob if the map has it.
    fn with_tile(&mut self, tile: TileId, f: &mut dyn FnMut(&[u8]));
}

/// The data zoom to use for a view zoom: the most detailed one that is not
/// much finer than the screen can show.
pub fn data_zoom(view_zoom: f64) -> u8 {
    DATA_ZOOMS
        .iter()
        .copied()
        .rev()
        .find(|&z| z as f64 <= view_zoom + 0.5)
        .unwrap_or(DATA_ZOOMS[0])
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderStats {
    pub tiles: u32,
    pub features: u32,
    pub decode_errors: u32,
    /// Time per pass (areas, casings, lines, points with the route) in the
    /// clock's units, if a clock was set with [`Renderer::set_clock`].
    pub pass_time: [u32; 4],
}

/// Reusable state for rendering (scratch buffers).
#[derive(Default)]
pub struct Renderer {
    filler: Filler,
    points: Vec<(f32, f32)>,
    clock: Option<fn() -> u32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    Areas,
    Casings,
    Lines,
    Points,
}

impl Renderer {
    pub fn new() -> Self {
        Self::default()
    }

    /// A clock for timing the passes ([`RenderStats::pass_time`]).
    pub fn set_clock(&mut self, clock: fn() -> u32) {
        self.clock = Some(clock);
    }

    /// Fill areas with vertical spans: much faster when the target's memory
    /// runs down the screen (a portrait view of the landscape panel).
    pub fn set_column_spans(&mut self, columns: bool) {
        self.filler.set_columns(columns);
    }

    /// Draws the map for `view`. Only pixels inside `view.area` are touched.
    pub fn render<D, S>(
        &mut self,
        target: &mut D,
        view: &Viewport,
        source: &mut S,
    ) -> Result<RenderStats, D::Error>
    where
        D: DrawTarget<Color = Gray4>,
        S: TileSource + ?Sized,
    {
        self.render_with_route(target, view, source, &[])
    }

    /// Like [`Self::render`], with a route drawn above roads and below POIs.
    pub fn render_with_route<D, S>(
        &mut self,
        target: &mut D,
        view: &Viewport,
        source: &mut S,
        route: &[World],
    ) -> Result<RenderStats, D::Error>
    where
        D: DrawTarget<Color = Gray4>,
        S: TileSource + ?Sized,
    {
        let mut stats = RenderStats::default();
        let mut clipped = target.clipped(&view.area);
        clipped.fill_solid(&view.area, style::BACKGROUND)?;

        let z = data_zoom(view.zoom);
        let tiles: Vec<TileId> = view.visible_tiles(z).collect();
        let width_scale = style::width_scale(view.zoom);

        // Draw pass by pass across all tiles, so a road in one tile is never
        // covered by an area from the next.
        let now = || self.clock.map_or(0, |c| c());
        let mut started = now();
        for (n, pass) in [Pass::Areas, Pass::Casings, Pass::Lines, Pass::Points]
            .into_iter()
            .enumerate()
        {
            if pass == Pass::Points && route.len() >= 2 {
                self.draw_route(&mut clipped, view, route, width_scale)?;
            }
            for &tile in &tiles {
                let transform = view.tile_transform(tile);
                let mut result = Ok(());
                source.with_tile(tile, &mut |blob| {
                    if pass == Pass::Areas {
                        stats.tiles += 1;
                    }
                    result = self.draw_tile(
                        &mut clipped,
                        &view.area,
                        blob,
                        &transform,
                        pass,
                        width_scale,
                        &mut stats,
                    );
                });
                result?;
            }
            let t = self.clock.map_or(0, |c| c());
            stats.pass_time[n] = t.wrapping_sub(started);
            started = t;
        }
        Ok(stats)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_tile<D>(
        &mut self,
        target: &mut D,
        clip: &Rectangle,
        blob: &[u8],
        t: &Affine,
        pass: Pass,
        width_scale: f32,
        stats: &mut RenderStats,
    ) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = Gray4>,
    {
        let Ok(reader) = TileReader::new(blob) else {
            stats.decode_errors += 1;
            return Ok(());
        };
        for feature in reader {
            let Ok(feature) = feature else {
                stats.decode_errors += 1;
                break;
            };
            let kind = feature.class.kind();
            match (pass, kind) {
                (Pass::Areas, Kind::Area) => self.draw_area(target, clip, &feature, t)?,
                (Pass::Casings | Pass::Lines, Kind::Line) => {
                    self.draw_line(target, clip, &feature, t, pass, width_scale)?
                }
                (Pass::Points, Kind::Point) => draw_point(target, &feature, t, width_scale)?,
                _ => continue,
            }
            if pass == Pass::Areas
                || (pass == Pass::Lines && kind == Kind::Line)
                || pass == Pass::Points
            {
                stats.features += 1;
            }
        }
        Ok(())
    }

    fn draw_route<D>(
        &mut self,
        target: &mut D,
        view: &Viewport,
        route: &[World],
        scale: f32,
    ) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = Gray4>,
    {
        // Only the part near the screen: skip points far outside it.
        let margin = (view.area.size.width + view.area.size.height) as f64;
        let tl = view.area.top_left;
        let (lo_x, lo_y) = (tl.x as f64 - margin, tl.y as f64 - margin);
        let (hi_x, hi_y) = (lo_x + 3.0 * margin, lo_y + 3.0 * margin);
        let width = libm::roundf((style::ROUTE_WIDTH * scale).max(4.0));
        self.points.clear();
        let mut runs: Vec<(usize, usize)> = Vec::new();
        let mut run_start = None;
        for w in route {
            let (x, y) = view.to_screen(*w);
            let inside = (lo_x..hi_x).contains(&x) && (lo_y..hi_y).contains(&y);
            if inside {
                if run_start.is_none() {
                    run_start = Some(self.points.len());
                }
                self.points.push((x as f32, y as f32));
            } else if let Some(s) = run_start.take() {
                runs.push((s, self.points.len()));
            }
        }
        if let Some(s) = run_start {
            runs.push((s, self.points.len()));
        }
        // White halo first, then the route, so it stands out over dark areas too.
        for (color, w) in [(Gray4::WHITE, width + 4.0), (style::ROUTE, width)] {
            for &(a, b) in &runs {
                stroke::polyline(
                    target,
                    &mut self.filler,
                    &view.area,
                    &self.points[a..b],
                    w,
                    color,
                )?;
            }
        }
        Ok(())
    }

    fn draw_area<D>(
        &mut self,
        target: &mut D,
        clip: &Rectangle,
        f: &Feature,
        t: &Affine,
    ) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = Gray4>,
    {
        let Some(s) = style::area(f.class) else {
            return Ok(());
        };
        self.filler.begin();
        let mut parts = f.parts();
        while let Some(Ok(points)) = parts.next_part() {
            self.points.clear();
            self.points.extend(
                points
                    .map_while(Result::ok)
                    .map(|(x, y)| t.apply(x as f32, y as f32)),
            );
            self.filler.add_ring(self.points.iter().copied());
        }
        self.filler.fill(target, clip, s.fill)
    }

    fn draw_line<D>(
        &mut self,
        target: &mut D,
        clip: &Rectangle,
        f: &Feature,
        t: &Affine,
        pass: Pass,
        scale: f32,
    ) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = Gray4>,
    {
        let Some(s) = style::line_style(f.class, f.flags) else {
            return Ok(());
        };
        let inner = (s.width * scale).max(s.min_width);
        let (color, width, dash) = match (pass, s.casing) {
            (Pass::Casings, Some((casing, extra))) => {
                (casing, inner + 2.0 * extra * scale.max(0.6), s.dash)
            }
            (Pass::Casings, None) => return Ok(()),
            _ => (
                s.color,
                inner,
                if s.casing.is_some() { None } else { s.dash },
            ),
        };
        // Narrow roads at low zoom: the casing alone reads better than a white sliver.
        if pass == Pass::Lines && s.casing.is_some() && inner < 2.0 {
            return Ok(());
        }
        let width = libm::roundf(width).max(1.0);
        let mut parts = f.parts();
        while let Some(Ok(points)) = parts.next_part() {
            self.points.clear();
            self.points.extend(
                points
                    .map_while(Result::ok)
                    .map(|(x, y)| t.apply(x as f32, y as f32)),
            );
            match dash {
                _ if width <= stroke::NARROW => {
                    stroke::narrow(target, clip, &self.points, width, color, dash)?
                }
                None => {
                    stroke::polyline(target, &mut self.filler, clip, &self.points, width, color)?
                }
                Some((on, off)) => dash_polyline(
                    target,
                    &mut self.filler,
                    clip,
                    &self.points,
                    (width, color),
                    on * scale.max(0.5),
                    off * scale.max(0.5),
                )?,
            }
        }
        Ok(())
    }
}

fn to_point(p: (f32, f32)) -> Point {
    Point::new(libm::roundf(p.0) as i32, libm::roundf(p.1) as i32)
}

fn dash_polyline<D>(
    target: &mut D,
    filler: &mut Filler,
    clip: &Rectangle,
    points: &[(f32, f32)],
    (width, color): (f32, Gray4),
    on: f32,
    off: f32,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let period = on + off;
    let mut phase = 0.0f32; // distance into the current period
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = libm::hypotf(b.0 - a.0, b.1 - a.1);
        if len == 0.0 {
            continue;
        }
        let mut d = 0.0;
        while d < len {
            let in_on = phase < on;
            let step = if in_on { on - phase } else { period - phase }.min(len - d);
            if in_on {
                let p = |t: f32| (a.0 + (b.0 - a.0) * t / len, a.1 + (b.1 - a.1) * t / len);
                stroke::segment(target, filler, clip, p(d), p(d + step), width, color)?;
            }
            d += step;
            phase = (phase + step) % period;
        }
    }
    Ok(())
}

fn draw_point<D>(target: &mut D, f: &Feature, t: &Affine, scale: f32) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Gray4>,
{
    let Ok((x, y)) = f.point() else { return Ok(()) };
    let c = to_point(t.apply(x as f32, y as f32));
    let size = (libm::roundf(7.0 * scale.max(0.7)) as u32).max(5);
    let marker = |filled: bool| {
        let style = if filled {
            PrimitiveStyle::with_fill(Gray4::BLACK)
        } else {
            PrimitiveStyle::with_stroke(Gray4::BLACK, 2)
        };
        Circle::with_center(c, size).into_styled(style)
    };
    match f.class {
        Class::Peak => {
            let h = size as i32;
            embedded_graphics::primitives::Triangle::new(
                c + Point::new(0, -h / 2),
                c + Point::new(-h / 2, h / 2),
                c + Point::new(h / 2, h / 2),
            )
            .into_styled(PrimitiveStyle::with_fill(Gray4::BLACK))
            .draw(target)
        }
        Class::DrinkingWater | Class::BicycleShop => marker(true).draw(target),
        Class::City | Class::Town | Class::Village | Class::Hamlet => Ok(()), // labels come later
        _ => marker(false).draw(target),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_zoom_picks_closest_coarser_level() {
        assert_eq!(data_zoom(7.0), 8);
        assert_eq!(data_zoom(11.2), 10);
        assert_eq!(data_zoom(11.6), 12);
        assert_eq!(data_zoom(13.0), 12);
        assert_eq!(data_zoom(13.6), 14);
        assert_eq!(data_zoom(17.0), 14);
    }
}
