//! OSM → region files.
//!
//! Two passes over the input: relations first (to learn which ways make up
//! multipolygons), then nodes and ways. Everything is kept in memory, which
//! is fine for country-sized extracts. Europe will need a per-region
//! streaming variant.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::BufWriter;
use std::path::Path;

use anyhow::{Context, bail};
use ferrovelo_map::TileId;
use ferrovelo_map::class::Kind;
use ferrovelo_map::feature::write::{OwnedFeature, encode_tile};
use ferrovelo_map::region::write::write_region;
use osmpbf::{Element, ElementReader, RelMemberType};

use crate::classify::{self, Mapped, Tags};
use crate::geom::{self, Bbox, World};

/// Zoom levels stored in every region file.
pub const ZOOMS: [u8; 4] = [8, 10, 12, 14];
pub const REGION_ZOOM: u8 = 6;
const DETAIL_ZOOM: u8 = 14;

enum Geometry {
    Point(World),
    Line(Vec<World>),
    /// Rings filled with the even-odd rule, so holes need no special order.
    Area(Vec<Vec<World>>),
}

struct Source {
    mapped: Mapped,
    geometry: Geometry,
}

struct Multipolygon {
    mapped: Mapped,
    ways: Vec<i64>,
}

#[derive(Default, Debug)]
pub struct Stats {
    pub features: usize,
    pub multipolygons: usize,
    pub tiles: BTreeMap<u8, usize>,
    pub regions: usize,
    pub bytes: u64,
}

pub fn build(input: &Path, out_dir: &Path) -> anyhow::Result<Stats> {
    let multipolygons = read_multipolygons(input)?;
    let member_ways: HashSet<i64> = multipolygons
        .iter()
        .flat_map(|m| m.ways.iter().copied())
        .collect();
    let (mut sources, member_geometry) = read_features(input, &member_ways)?;

    let mut stats = Stats::default();
    for mp in multipolygons {
        let ways: Vec<Vec<(i32, i32)>> = mp
            .ways
            .iter()
            .filter_map(|id| member_geometry.get(id).cloned())
            .collect();
        let rings = geom::assemble_rings(ways);
        if rings.is_empty() {
            continue;
        }
        stats.multipolygons += 1;
        let rings = rings
            .into_iter()
            .map(|r| {
                r.into_iter()
                    .map(|(lat, lon)| geom::project(lat, lon))
                    .collect()
            })
            .collect();
        sources.push(Source {
            mapped: mp.mapped,
            geometry: Geometry::Area(rings),
        });
    }
    stats.features = sources.len();

    let mut tiles: HashMap<TileId, Vec<OwnedFeature>> = HashMap::new();
    for source in &sources {
        add_to_tiles(source, &mut tiles);
    }
    if tiles.is_empty() {
        bail!("no map features found in {}", input.display());
    }

    let mut regions: BTreeMap<TileId, Vec<(TileId, Vec<u8>)>> = BTreeMap::new();
    for (tile, mut features) in tiles {
        *stats.tiles.entry(tile.z).or_default() += 1;
        regions
            .entry(tile.ancestor(REGION_ZOOM))
            .or_default()
            .push((tile, encode_tile(&mut features)));
    }
    for (region, mut blobs) in regions {
        let dir = out_dir.join(format!("{}/{}", region.z, region.x));
        fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let path = dir.join(format!("{}.fvm", region.y));
        let mut out = BufWriter::new(
            fs::File::create(&path).with_context(|| format!("creating {}", path.display()))?,
        );
        write_region(&mut out, region, DETAIL_ZOOM, &mut blobs)?;
        drop(out);
        stats.bytes += fs::metadata(&path)?.len();
        stats.regions += 1;
    }
    Ok(stats)
}

fn read_multipolygons(input: &Path) -> anyhow::Result<Vec<Multipolygon>> {
    let mut out = Vec::new();
    ElementReader::from_path(input)?.for_each(|element| {
        if let Element::Relation(rel) = element {
            let tags = Tags::new(rel.tags());
            if tags.get("type") != Some("multipolygon") {
                return;
            }
            if let Some(mapped) = classify::area(&tags) {
                let ways = rel
                    .members()
                    .filter(|m| m.member_type == RelMemberType::Way)
                    .map(|m| m.member_id)
                    .collect();
                out.push(Multipolygon { mapped, ways });
            }
        }
    })?;
    Ok(out)
}

type MemberGeometry = HashMap<i64, Vec<(i32, i32)>>;

fn read_features(
    input: &Path,
    member_ways: &HashSet<i64>,
) -> anyhow::Result<(Vec<Source>, MemberGeometry)> {
    let mut sources = Vec::new();
    let mut members = HashMap::new();
    let mut ways_without_locations = 0usize;
    ElementReader::from_path(input)?.for_each(|element| match element {
        Element::Node(node) => {
            if let Some(mapped) = classify::point(&Tags::new(node.tags())) {
                let p = geom::project(node.decimicro_lat(), node.decimicro_lon());
                sources.push(Source {
                    mapped,
                    geometry: Geometry::Point(p),
                });
            }
        }
        Element::DenseNode(node) => {
            if let Some(mapped) = classify::point(&Tags::new(node.tags())) {
                let p = geom::project(node.decimicro_lat(), node.decimicro_lon());
                sources.push(Source {
                    mapped,
                    geometry: Geometry::Point(p),
                });
            }
        }
        Element::Way(way) => {
            let coords: Vec<(i32, i32)> = way
                .node_locations()
                .map(|l| (l.decimicro_lat(), l.decimicro_lon()))
                .collect();
            if coords.is_empty() {
                ways_without_locations += 1;
                return;
            }
            if member_ways.contains(&way.id()) {
                members.insert(way.id(), coords.clone());
            }
            let tags = Tags::new(way.tags());
            let world = || {
                coords
                    .iter()
                    .map(|&(lat, lon)| geom::project(lat, lon))
                    .collect::<Vec<_>>()
            };
            if let Some(mapped) = classify::line(&tags) {
                sources.push(Source {
                    mapped,
                    geometry: Geometry::Line(world()),
                });
            } else if coords.len() >= 4
                && coords.first() == coords.last()
                && let Some(mapped) = classify::area(&tags)
            {
                sources.push(Source {
                    mapped,
                    geometry: Geometry::Area(vec![world()]),
                });
            }
        }
        Element::Relation(_) => {}
    })?;
    if ways_without_locations > 0
        && sources
            .iter()
            .all(|s| matches!(s.geometry, Geometry::Point(_)))
    {
        bail!(
            "ways carry no node locations; prepare the input with\n  osmium add-locations-to-ways {} -o <with-locations>.osm.pbf",
            input.display()
        );
    }
    Ok((sources, members))
}

/// Simplification tolerance in grid units. 4096 units span a 512 px tile at
/// the tile's own zoom; z14 data is also shown overzoomed, so it keeps more.
fn tolerance(z: u8) -> f64 {
    if z >= DETAIL_ZOOM { 1.5 } else { 4.0 }
}

/// Smallest feature, in grid units, worth keeping below the detail zoom.
fn min_size(kind: Kind, z: u8) -> f64 {
    match (kind, z >= DETAIL_ZOOM) {
        (_, true) => 0.0,
        (Kind::Area, false) => 48.0,
        (Kind::Line, false) => 24.0,
        (Kind::Point, false) => 0.0,
    }
}

fn add_to_tiles(source: &Source, tiles: &mut HashMap<TileId, Vec<OwnedFeature>>) {
    let m = &source.mapped;
    let min_zoom = classify::min_zoom(m.class);
    let feature = |parts| OwnedFeature {
        class: m.class,
        flags: m.flags,
        name: m.name.clone(),
        parts,
    };

    match &source.geometry {
        Geometry::Point(p) => {
            for &z in ZOOMS.iter().filter(|&&z| z >= min_zoom) {
                let n = (1u64 << z) as f64;
                let tile = TileId::new(z, (p.0 * n) as u32, (p.1 * n) as u32);
                let local = geom::to_tile(*p, tile);
                let pt = (local.0.round() as i32, local.1.round() as i32);
                tiles.entry(tile).or_default().push(feature(vec![vec![pt]]));
            }
        }
        Geometry::Line(points) => {
            let Some(bbox) = Bbox::of(points) else { return };
            for &z in ZOOMS.iter().filter(|&&z| z >= min_zoom) {
                if bbox.extent_units(z) < min_size(Kind::Line, z) {
                    continue;
                }
                for tile in bbox.tiles(z) {
                    let local: Vec<_> = points.iter().map(|&p| geom::to_tile(p, tile)).collect();
                    let parts: Vec<Vec<(i32, i32)>> = geom::clip_line(&local)
                        .iter()
                        .map(|part| geom::simplify(&geom::quantize(part), tolerance(z)))
                        .filter(|part| part.len() >= 2)
                        .collect();
                    if !parts.is_empty() {
                        tiles.entry(tile).or_default().push(feature(parts));
                    }
                }
            }
        }
        Geometry::Area(rings) => {
            let all: Vec<World> = rings.iter().flatten().copied().collect();
            let Some(bbox) = Bbox::of(&all) else { return };
            for &z in ZOOMS.iter().filter(|&&z| z >= min_zoom) {
                if bbox.extent_units(z) < min_size(Kind::Area, z) {
                    continue;
                }
                for tile in bbox.tiles(z) {
                    let parts: Vec<Vec<(i32, i32)>> = rings
                        .iter()
                        .map(|ring| {
                            let local: Vec<_> =
                                ring.iter().map(|&p| geom::to_tile(p, tile)).collect();
                            geom::simplify(&geom::quantize(&geom::clip_ring(&local)), tolerance(z))
                        })
                        .filter(|ring| ring.len() >= 4 && geom::ring_area(ring).abs() >= 1.0)
                        .collect();
                    if !parts.is_empty() {
                        tiles.entry(tile).or_default().push(feature(parts));
                    }
                }
            }
        }
    }
}
