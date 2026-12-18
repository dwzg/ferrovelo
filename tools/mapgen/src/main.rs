//! Map converter. Input must be an OSM PBF with node locations on ways
//! (`osmium add-locations-to-ways`), so Europe can be streamed in one pass
//! without a multi-gigabyte node table. See `docs/map-format.md`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use ferrovelo_map::TileId;
use osmpbf::{Element, ElementReader};

#[derive(Parser)]
#[command(about = "Build Ferrovelo map files from OpenStreetMap data")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Count highway ways per zoom-6 region: a quick check that the input is
    /// prepared correctly and a preview of how the output will be split.
    Stats {
        /// OSM PBF with locations on ways.
        input: PathBuf,
    },
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Stats { input } => stats(&input),
    }
}

fn stats(input: &PathBuf) -> anyhow::Result<()> {
    let reader =
        ElementReader::from_path(input).with_context(|| format!("opening {}", input.display()))?;

    #[derive(Default)]
    struct Acc {
        ways: u64,
        ways_without_locations: u64,
        regions: BTreeMap<TileId, u64>,
    }

    let acc = reader.par_map_reduce(
        |element| {
            let mut acc = Acc::default();
            if let Element::Way(way) = element
                && way.tags().any(|(k, _)| k == "highway")
            {
                acc.ways += 1;
                match way.node_locations().next() {
                    Some(loc) => {
                        let tile = TileId::containing(
                            (loc.lat() * 1e7).round() as i32,
                            (loc.lon() * 1e7).round() as i32,
                            6,
                        );
                        *acc.regions.entry(tile).or_default() += 1;
                    }
                    None => acc.ways_without_locations += 1,
                }
            }
            acc
        },
        Acc::default,
        |mut a, b| {
            a.ways += b.ways;
            a.ways_without_locations += b.ways_without_locations;
            for (tile, n) in b.regions {
                *a.regions.entry(tile).or_default() += n;
            }
            a
        },
    )?;

    if acc.ways > 0 && acc.ways_without_locations == acc.ways {
        bail!(
            "no node locations on ways; prepare the input with\n  \
             osmium add-locations-to-ways {} -o <with-locations>.osm.pbf",
            input.display()
        );
    }

    println!(
        "highway ways: {} ({} without locations)",
        acc.ways, acc.ways_without_locations
    );
    println!("zoom-6 regions: {}", acc.regions.len());
    for (tile, n) in &acc.regions {
        println!("  6/{}/{}: {n}", tile.x, tile.y);
    }
    Ok(())
}
