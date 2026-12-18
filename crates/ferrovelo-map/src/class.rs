//! Feature classes: the map's whole vocabulary. The renderer's style table
//! and `mapgen`'s OSM tag mapping both key on these.

/// Geometry kind, implied by the class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Area,
    Line,
    Point,
}

macro_rules! classes {
    ($($(#[$m:meta])* $name:ident = $v:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(u8)]
        pub enum Class { $($(#[$m])* $name = $v,)* }

        impl Class {
            pub const ALL: &'static [Class] = &[$(Class::$name,)*];

            pub const fn from_u8(v: u8) -> Option<Class> {
                match v { $($v => Some(Class::$name),)* _ => None }
            }
        }
    };
}

classes! {
    // Areas, 1..=39, drawn first in this order.
    Farmland = 1,
    Grass = 2,
    Residential = 3,
    Industrial = 4,
    Wood = 5,
    Rock = 6,
    Glacier = 7,
    Water = 8,
    Building = 9,

    // Lines, 40..=79, drawn in this order so major roads end up on top.
    Stream = 40,
    River = 41,
    Rail = 42,
    Path = 43,
    Steps = 44,
    Track = 45,
    Cycleway = 46,
    Service = 47,
    Minor = 48,
    Tertiary = 49,
    Secondary = 50,
    Primary = 51,
    Trunk = 52,
    Motorway = 53,
    Ferry = 54,

    // Points, 80..=127.
    Peak = 80,
    DrinkingWater = 81,
    Toilets = 82,
    BicycleShop = 83,
    Food = 84,
    Shelter = 85,
    Shop = 86,
    Viewpoint = 87,
    City = 90,
    Town = 91,
    Village = 92,
    Hamlet = 93,
}

impl Class {
    pub const fn kind(self) -> Kind {
        match self as u8 {
            0..=39 => Kind::Area,
            40..=79 => Kind::Line,
            _ => Kind::Point,
        }
    }
}

/// Per-feature flags (one byte).
pub mod flags {
    /// A UTF-8 name follows.
    pub const NAME: u8 = 1 << 0;
    pub const BRIDGE: u8 = 1 << 1;
    pub const TUNNEL: u8 = 1 << 2;
    pub const ONEWAY: u8 = 1 << 3;
    /// Designated or signed for bicycles (cycle lane, cycle route, bicycle=designated).
    pub const BICYCLE: u8 = 1 << 4;
    /// Unpaved surface.
    pub const UNPAVED: u8 = 1 << 5;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_kinds() {
        for &c in Class::ALL {
            assert_eq!(Class::from_u8(c as u8), Some(c));
        }
        assert_eq!(Class::from_u8(0), None);
        assert_eq!(Class::Water.kind(), Kind::Area);
        assert_eq!(Class::Cycleway.kind(), Kind::Line);
        assert_eq!(Class::Peak.kind(), Kind::Point);
    }
}
