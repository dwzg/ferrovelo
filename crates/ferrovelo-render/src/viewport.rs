//! Where the map is looked at from: centre, zoom, rotation and screen area.

use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;
use ferrovelo_map::TileId;
use ferrovelo_map::feature::EXTENT;

/// Pixels per tile edge at the tile's own zoom.
pub const TILE_PX: f64 = 512.0;
const MAX_LAT: f64 = 85.051_128_779_806_59;

/// Normalised Web Mercator coordinate: x and y in [0, 1), y down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct World {
    pub x: f64,
    pub y: f64,
}

impl World {
    pub fn from_degrees(lat: f64, lon: f64) -> Self {
        let lat = lat.clamp(-MAX_LAT, MAX_LAT).to_radians();
        World {
            x: (lon + 180.0) / 360.0,
            y: (1.0 - libm::asinh(libm::tan(lat)) / core::f64::consts::PI) / 2.0,
        }
    }

    pub fn from_e7(lat_e7: i32, lon_e7: i32) -> Self {
        Self::from_degrees(lat_e7 as f64 / 1e7, lon_e7 as f64 / 1e7)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Viewport {
    pub center: World,
    /// Fractional zoom: one tile of zoom `z` spans [`TILE_PX`] pixels at zoom `z`.
    pub zoom: f64,
    /// Map rotation in degrees clockwise: the direction that points up on screen.
    pub bearing_deg: f64,
    /// Screen area to draw into.
    pub area: Rectangle,
    /// Where `center` appears, relative to `area`'s top left.
    pub anchor: Point,
}

/// A 2×3 affine transform from one coordinate system to screen pixels.
#[derive(Clone, Copy, Debug)]
pub struct Affine {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Affine {
    #[inline]
    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.a * x + self.b * y + self.tx,
            self.c * x + self.d * y + self.ty,
        )
    }
}

impl Viewport {
    /// A heading-up view with the rider two thirds down the area.
    pub fn heading_up(center: World, zoom: f64, bearing_deg: f64, area: Rectangle) -> Self {
        let anchor = Point::new(area.size.width as i32 / 2, area.size.height as i32 * 2 / 3);
        Self {
            center,
            zoom,
            bearing_deg,
            area,
            anchor,
        }
    }

    fn scale(&self) -> f64 {
        TILE_PX * libm::exp2(self.zoom)
    }

    fn rotation(&self) -> (f64, f64) {
        let r = (-self.bearing_deg).to_radians();
        (libm::cos(r), libm::sin(r))
    }

    /// Screen position of a world point.
    pub fn to_screen(&self, w: World) -> (f64, f64) {
        let s = self.scale();
        let (dx, dy) = ((w.x - self.center.x) * s, (w.y - self.center.y) * s);
        let (cos, sin) = self.rotation();
        let origin = self.area.top_left + self.anchor;
        (
            origin.x as f64 + dx * cos - dy * sin,
            origin.y as f64 + dx * sin + dy * cos,
        )
    }

    /// World point under a screen position.
    pub fn to_world(&self, px: f64, py: f64) -> World {
        let origin = self.area.top_left + self.anchor;
        let (x, y) = (px - origin.x as f64, py - origin.y as f64);
        let (cos, sin) = self.rotation();
        // Inverse rotation.
        let (dx, dy) = (x * cos + y * sin, -x * sin + y * cos);
        let s = self.scale();
        World {
            x: self.center.x + dx / s,
            y: self.center.y + dy / s,
        }
    }

    /// Transform from a tile's local grid to screen pixels.
    pub fn tile_transform(&self, tile: TileId) -> Affine {
        let n = libm::exp2(tile.z as f64);
        let origin = World {
            x: tile.x as f64 / n,
            y: tile.y as f64 / n,
        };
        let (ox, oy) = self.to_screen(origin);
        let units_to_px = self.scale() / n / EXTENT as f64;
        let (cos, sin) = self.rotation();
        Affine {
            a: (units_to_px * cos) as f32,
            b: (-units_to_px * sin) as f32,
            c: (units_to_px * sin) as f32,
            d: (units_to_px * cos) as f32,
            tx: ox as f32,
            ty: oy as f32,
        }
    }

    /// Tiles at zoom `z` that intersect the screen area.
    pub fn visible_tiles(&self, z: u8) -> impl Iterator<Item = TileId> {
        let tl = self.area.top_left;
        let br = tl + Point::new(self.area.size.width as i32, self.area.size.height as i32);
        let corners = [(tl.x, tl.y), (br.x, tl.y), (tl.x, br.y), (br.x, br.y)]
            .map(|(x, y)| self.to_world(x as f64, y as f64));
        let n = libm::exp2(z as f64);
        let max = (1u32 << z) - 1;
        let idx = |v: f64| (libm::floor(v * n).max(0.0) as u32).min(max);
        let (mut x0, mut y0, mut x1, mut y1) = (max, max, 0, 0);
        for c in corners {
            x0 = x0.min(idx(c.x));
            x1 = x1.max(idx(c.x));
            y0 = y0.min(idx(c.y));
            y1 = y1.max(idx(c.y));
        }
        (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| TileId::new(z, x, y)))
    }

    /// Metres per pixel at the centre, for scale bars and line widths.
    pub fn metres_per_pixel(&self) -> f64 {
        let lat = libm::atan(libm::sinh(
            core::f64::consts::PI * (1.0 - 2.0 * self.center.y),
        ));
        40_075_016.686 * libm::cos(lat) / self.scale()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(bearing: f64) -> Viewport {
        Viewport::heading_up(
            World::from_degrees(47.14, 9.52),
            15.0,
            bearing,
            Rectangle::new(Point::new(0, 46), Size::new(540, 540)),
        )
    }

    #[test]
    fn centre_lands_on_anchor_and_round_trips() {
        for bearing in [0.0, 37.0, 180.0, 271.5] {
            let v = view(bearing);
            let (x, y) = v.to_screen(v.center);
            assert!((x - 270.0).abs() < 1e-6 && (y - 406.0).abs() < 1e-6);
            let w = v.to_world(123.0, 200.0);
            let (x, y) = v.to_screen(w);
            assert!(
                (x - 123.0).abs() < 1e-6 && (y - 200.0).abs() < 1e-6,
                "{bearing}"
            );
        }
    }

    #[test]
    fn heading_up_puts_direction_of_travel_on_top() {
        // Riding east (bearing 90): a point east of the centre must be above it on screen.
        let v = view(90.0);
        let east = World {
            x: v.center.x + 1e-5,
            y: v.center.y,
        };
        let (x, y) = v.to_screen(east);
        assert!(y < 406.0 - 10.0 && (x - 270.0).abs() < 1e-3, "({x}, {y})");
    }

    #[test]
    fn tile_transform_agrees_with_to_screen() {
        let v = view(33.0);
        let tile = TileId::new(14, 8625, 5758);
        let t = v.tile_transform(tile);
        let n = libm::exp2(14.0);
        let w = World {
            x: (tile.x as f64 + 0.25) / n,
            y: (tile.y as f64 + 0.75) / n,
        };
        let (ex, ey) = v.to_screen(w);
        let (x, y) = t.apply(EXTENT as f32 * 0.25, EXTENT as f32 * 0.75);
        assert!((x as f64 - ex).abs() < 0.05 && (y as f64 - ey).abs() < 0.05);
    }

    #[test]
    fn scale_at_zoom_15() {
        let v = view(0.0);
        // 512-px tiles at z15 and 47° N: about 1.62 m per pixel.
        assert!(
            (v.metres_per_pixel() - 1.62).abs() < 0.02,
            "{}",
            v.metres_per_pixel()
        );
    }
}
