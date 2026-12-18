//! OSM tags → map feature classes, flags and names.

use ferrovelo_map::class::{Class, flags};

/// Tags of one element, collected so they can be looked up by key.
#[derive(Default)]
pub struct Tags<'a> {
    pairs: Vec<(&'a str, &'a str)>,
}

impl<'a> Tags<'a> {
    pub fn new(iter: impl Iterator<Item = (&'a str, &'a str)>) -> Self {
        Self {
            pairs: iter.collect(),
        }
    }

    pub fn get(&self, key: &str) -> Option<&'a str> {
        self.pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }

    fn is(&self, key: &str, value: &str) -> bool {
        self.get(key) == Some(value)
    }

    fn yes(&self, key: &str) -> bool {
        matches!(self.get(key), Some("yes" | "true" | "1"))
    }
}

/// What a feature becomes in the map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapped {
    pub class: Class,
    pub flags: u8,
    pub name: Option<String>,
}

const UNPAVED: &[&str] = &[
    "unpaved",
    "gravel",
    "fine_gravel",
    "dirt",
    "ground",
    "grass",
    "compacted",
    "sand",
    "earth",
    "mud",
    "pebblestone",
    "woodchips",
    "rock",
];

/// A way drawn as a line (roads, paths, rivers, rail).
pub fn line(tags: &Tags) -> Option<Mapped> {
    let class = if let Some(h) = tags.get("highway") {
        match h {
            "motorway" | "motorway_link" => Class::Motorway,
            "trunk" | "trunk_link" => Class::Trunk,
            "primary" | "primary_link" => Class::Primary,
            "secondary" | "secondary_link" => Class::Secondary,
            "tertiary" | "tertiary_link" => Class::Tertiary,
            "unclassified" | "residential" | "living_street" | "road" | "pedestrian" => {
                Class::Minor
            }
            "service" => Class::Service,
            "track" => Class::Track,
            "cycleway" => Class::Cycleway,
            "path" | "footway" | "bridleway" => {
                if tags.is("bicycle", "designated") {
                    Class::Cycleway
                } else {
                    Class::Path
                }
            }
            "steps" => Class::Steps,
            _ => return None,
        }
    } else if let Some(w) = tags.get("waterway") {
        match w {
            "river" | "canal" => Class::River,
            "stream" | "brook" => Class::Stream,
            _ => return None,
        }
    } else if tags.is("railway", "rail")
        || tags.is("railway", "narrow_gauge")
        || tags.is("railway", "light_rail")
    {
        Class::Rail
    } else if tags.is("route", "ferry") {
        Class::Ferry
    } else {
        return None;
    };
    if tags.is("area", "yes")
        && class.kind() == ferrovelo_map::class::Kind::Line
        && tags.get("highway").is_some()
    {
        return None; // pedestrian squares etc.
    }

    let mut f = 0;
    if tags.get("bridge").is_some_and(|v| v != "no") {
        f |= flags::BRIDGE;
    }
    if tags.get("tunnel").is_some_and(|v| v != "no") {
        f |= flags::TUNNEL;
    }
    if tags.yes("oneway") {
        f |= flags::ONEWAY;
    }
    let cycle_infra = tags.is("bicycle", "designated")
        || [
            "cycleway",
            "cycleway:left",
            "cycleway:right",
            "cycleway:both",
        ]
        .iter()
        .any(|k| matches!(tags.get(k), Some("lane" | "track" | "share_busway")));
    if class == Class::Cycleway || cycle_infra {
        f |= flags::BICYCLE;
    }
    let unpaved_surface = tags.get("surface").is_some_and(|s| UNPAVED.contains(&s));
    let rough_track = matches!(
        tags.get("tracktype"),
        Some("grade2" | "grade3" | "grade4" | "grade5")
    );
    if unpaved_surface || rough_track {
        f |= flags::UNPAVED;
    }
    Some(Mapped {
        class,
        flags: f,
        name: name(tags),
    })
}

/// A closed way or multipolygon drawn as an area.
pub fn area(tags: &Tags) -> Option<Mapped> {
    let class = match (
        tags.get("natural"),
        tags.get("landuse"),
        tags.get("leisure"),
        tags.get("waterway"),
    ) {
        (Some("water"), ..)
        | (_, Some("reservoir" | "basin"), ..)
        | (.., Some("riverbank" | "dock")) => Class::Water,
        (Some("wood"), ..) | (_, Some("forest"), ..) => Class::Wood,
        (Some("glacier"), ..) => Class::Glacier,
        (Some("bare_rock" | "scree" | "shingle"), ..) => Class::Rock,
        (Some("grassland" | "heath" | "scrub"), ..)
        | (_, Some("grass" | "meadow" | "recreation_ground" | "village_green" | "cemetery"), ..)
        | (_, _, Some("park" | "garden" | "pitch" | "golf_course"), _) => Class::Grass,
        (_, Some("residential"), ..) => Class::Residential,
        (_, Some("industrial" | "commercial" | "retail" | "railway" | "military"), ..) => {
            Class::Industrial
        }
        (_, Some("farmland" | "orchard" | "vineyard" | "allotments" | "farmyard"), ..) => {
            Class::Farmland
        }
        _ if tags.get("building").is_some_and(|b| b != "no") => Class::Building,
        _ => return None,
    };
    Some(Mapped {
        class,
        flags: 0,
        name: name(tags),
    })
}

/// A node drawn as a point of interest or place label.
pub fn point(tags: &Tags) -> Option<Mapped> {
    let class = match (
        tags.get("natural"),
        tags.get("amenity"),
        tags.get("shop"),
        tags.get("tourism"),
        tags.get("place"),
    ) {
        (Some("peak" | "volcano"), ..) => Class::Peak,
        (_, Some("drinking_water"), ..) => Class::DrinkingWater,
        (_, Some("toilets"), ..) => Class::Toilets,
        (_, Some("cafe" | "restaurant" | "fast_food" | "biergarten" | "pub" | "ice_cream"), ..) => {
            Class::Food
        }
        (_, Some("shelter"), ..) => Class::Shelter,
        (_, _, Some("bicycle"), ..) => Class::BicycleShop,
        (_, _, Some("supermarket" | "convenience" | "bakery"), ..) => Class::Shop,
        (.., Some("viewpoint"), _) => Class::Viewpoint,
        (.., Some("city")) => Class::City,
        (.., Some("town")) => Class::Town,
        (.., Some("village")) => Class::Village,
        (.., Some("hamlet")) => Class::Hamlet,
        _ => return None,
    };
    let mut name = name(tags);
    if class == Class::Peak
        && let Some(ele) = tags
            .get("ele")
            .and_then(|e| e.trim_end_matches(" m").parse::<f32>().ok())
    {
        name = Some(match name {
            Some(n) => format!("{n} {}", ele.round() as i32),
            None => format!("{}", ele.round() as i32),
        });
    }
    Some(Mapped {
        class,
        flags: 0,
        name,
    })
}

fn name(tags: &Tags) -> Option<String> {
    tags.get("name")
        .filter(|n| !n.is_empty())
        .map(|n| n.chars().take(64).collect())
}

/// Lowest stored zoom at which a class appears.
pub fn min_zoom(class: Class) -> u8 {
    use Class::*;
    match class {
        Motorway | Trunk | Primary | River | Water | Wood | Glacier | City | Ferry => 8,
        Secondary | Tertiary | Rail | Town | Rock | Residential | Farmland | Industrial => 10,
        Minor | Cycleway | Track | Stream | Grass | Village | Peak => 12,
        Path | Steps | Service | Building | Hamlet | DrinkingWater | Toilets | BicycleShop
        | Food | Shelter | Shop | Viewpoint => 14,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags<'a>(pairs: &'a [(&'a str, &'a str)]) -> Tags<'a> {
        Tags::new(pairs.iter().copied())
    }

    #[test]
    fn roads_and_flags() {
        let m = line(&tags(&[
            ("highway", "secondary"),
            ("bridge", "yes"),
            ("cycleway:right", "lane"),
            ("name", "Hauptstrasse"),
        ]))
        .unwrap();
        assert_eq!(m.class, Class::Secondary);
        assert_eq!(m.flags, flags::BRIDGE | flags::BICYCLE);
        assert_eq!(m.name.as_deref(), Some("Hauptstrasse"));

        let m = line(&tags(&[("highway", "track"), ("tracktype", "grade3")])).unwrap();
        assert_eq!((m.class, m.flags), (Class::Track, flags::UNPAVED));

        let m = line(&tags(&[("highway", "path"), ("bicycle", "designated")])).unwrap();
        assert_eq!(m.class, Class::Cycleway);

        assert!(line(&tags(&[("highway", "construction")])).is_none());
        assert!(line(&tags(&[("highway", "pedestrian"), ("area", "yes")])).is_none());
    }

    #[test]
    fn areas() {
        assert_eq!(
            area(&tags(&[("landuse", "forest")])).unwrap().class,
            Class::Wood
        );
        assert_eq!(
            area(&tags(&[("natural", "water"), ("water", "lake")]))
                .unwrap()
                .class,
            Class::Water
        );
        assert_eq!(
            area(&tags(&[("building", "house")])).unwrap().class,
            Class::Building
        );
        assert!(area(&tags(&[("building", "no")])).is_none());
        assert!(area(&tags(&[("highway", "residential")])).is_none());
    }

    #[test]
    fn peaks_get_elevation_in_name() {
        let m = point(&tags(&[
            ("natural", "peak"),
            ("name", "Grauspitz"),
            ("ele", "2599.4"),
        ]))
        .unwrap();
        assert_eq!(m.name.as_deref(), Some("Grauspitz 2599"));
        assert_eq!(
            point(&tags(&[("shop", "bicycle")])).unwrap().class,
            Class::BicycleShop
        );
        assert!(point(&tags(&[("amenity", "bench")])).is_none());
    }

    #[test]
    fn every_class_has_a_min_zoom() {
        for &c in Class::ALL {
            assert!((8..=14).contains(&min_zoom(c)));
        }
    }
}
