//! How each feature class looks on a 16-level grayscale e-paper panel.
//!
//! Land is white. Areas are light grays, darker for more distinctive ones.
//! Roads are white with a black casing so they read against any area.
//! Unpaved roads are dashed. Cycle infrastructure is drawn heavier, since
//! that is what a cyclist looks for.

use embedded_graphics::pixelcolor::Gray4;
use ferrovelo_map::class::{Class, flags};

pub const BACKGROUND: Gray4 = Gray4::new(15);
/// The route being followed: dark, wide, with a white halo.
pub const ROUTE: Gray4 = Gray4::new(4);
/// Route width in pixels at zoom 15.
pub const ROUTE_WIDTH: f32 = 9.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AreaStyle {
    pub fill: Gray4,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineStyle {
    pub color: Gray4,
    /// Width in pixels at zoom 15; scaled by zoom.
    pub width: f32,
    /// Casing drawn underneath, `(color, extra width on each side)`.
    pub casing: Option<(Gray4, f32)>,
    /// Dash pattern `(on, off)` in pixels.
    pub dash: Option<(f32, f32)>,
    /// Smallest width in pixels, so minor lines never vanish.
    pub min_width: f32,
}

const fn line(color: u8, width: f32) -> LineStyle {
    LineStyle {
        color: Gray4::new(color),
        width,
        casing: None,
        dash: None,
        min_width: 1.0,
    }
}

const fn road(width: f32) -> LineStyle {
    LineStyle {
        color: Gray4::new(15),
        width,
        casing: Some((Gray4::new(0), 1.5)),
        dash: None,
        min_width: 1.0,
    }
}

pub fn area(class: Class) -> Option<AreaStyle> {
    // The panel darkens fast: levels 9-14 are 6..1 pulses (see
    // `Waveform::DEFAULT`). Large areas stay light so that paths and labels
    // drawn over them keep their contrast; small buildings can be dark.
    let luma = match class {
        Class::Farmland | Class::Residential | Class::Glacier => 14,
        Class::Grass | Class::Industrial | Class::Rock => 13,
        Class::Wood => 12,
        Class::Water => 11,
        Class::Building => 10,
        _ => return None,
    };
    Some(AreaStyle {
        fill: Gray4::new(luma),
    })
}

pub fn line_style(class: Class, feature_flags: u8) -> Option<LineStyle> {
    let mut s = match class {
        Class::Motorway => LineStyle {
            color: Gray4::new(6),
            ..road(9.0)
        },
        Class::Trunk => LineStyle {
            color: Gray4::new(9),
            ..road(8.0)
        },
        Class::Primary => road(8.0),
        Class::Secondary => road(7.0),
        Class::Tertiary => road(6.0),
        Class::Minor => road(4.5),
        Class::Service => line(4, 1.5),
        Class::Track => LineStyle {
            dash: Some((6.0, 3.0)),
            ..line(2, 2.0)
        },
        Class::Path => LineStyle {
            dash: Some((3.0, 3.0)),
            ..line(2, 1.5)
        },
        Class::Steps => LineStyle {
            dash: Some((1.5, 1.5)),
            ..line(0, 3.0)
        },
        Class::Cycleway => LineStyle {
            min_width: 2.0,
            ..line(0, 3.0)
        },
        Class::River => LineStyle {
            min_width: 1.5,
            ..line(7, 6.0)
        },
        Class::Stream => line(7, 1.5),
        Class::Rail => LineStyle {
            dash: Some((8.0, 4.0)),
            ..line(3, 2.0)
        },
        Class::Ferry => LineStyle {
            dash: Some((6.0, 6.0)),
            ..line(6, 1.5)
        },
        _ => return None,
    };
    if feature_flags & flags::UNPAVED != 0 && s.casing.is_some() && s.dash.is_none() {
        // Unpaved road: keep the shape, break the casing.
        s.dash = Some((10.0, 4.0));
    }
    if feature_flags & flags::BICYCLE != 0 && s.casing.is_some() {
        s.casing = Some((Gray4::new(0), 2.5));
    }
    if feature_flags & flags::TUNNEL != 0 {
        s.color = Gray4::new(13);
        s.dash = Some((4.0, 4.0));
    }
    Some(s)
}

/// Line width multiplier for a fractional zoom (1.0 at zoom 15).
pub fn width_scale(zoom: f64) -> f32 {
    libm::exp2f(((zoom - 15.0) * 0.75) as f32).clamp(0.25, 4.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_class_has_exactly_one_kind_of_style() {
        use ferrovelo_map::class::Kind;
        for &c in Class::ALL {
            match c.kind() {
                Kind::Area => assert!(area(c).is_some(), "{c:?}"),
                Kind::Line => assert!(line_style(c, 0).is_some(), "{c:?}"),
                Kind::Point => assert!(area(c).is_none() && line_style(c, 0).is_none()),
            }
        }
    }

    #[test]
    fn unpaved_roads_are_dashed() {
        assert!(line_style(Class::Minor, 0).unwrap().dash.is_none());
        assert!(
            line_style(Class::Minor, flags::UNPAVED)
                .unwrap()
                .dash
                .is_some()
        );
    }
}
