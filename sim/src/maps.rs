//! Region files loaded whole into memory: the simulator's tile source.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Context;
use ferrovelo_map::region::RegionIndex;
use ferrovelo_map::{Header, TileId};
use ferrovelo_render::TileSource;

pub struct RegionFiles {
    regions: HashMap<TileId, (Header, Vec<u8>)>,
}

impl RegionFiles {
    /// Loads every `6/<x>/<y>.fvm` under `root`.
    pub fn open(root: &Path) -> anyhow::Result<Self> {
        let mut regions = HashMap::new();
        let level = root.join("6");
        for x_dir in
            std::fs::read_dir(&level).with_context(|| format!("reading {}", level.display()))?
        {
            for file in std::fs::read_dir(x_dir?.path())? {
                let path = file?.path();
                if path.extension().is_none_or(|e| e != "fvm") {
                    continue;
                }
                let bytes =
                    std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
                let header =
                    Header::decode(&bytes).with_context(|| format!("{}", path.display()))?;
                regions.insert(header.region, (header, bytes));
            }
        }
        anyhow::ensure!(
            !regions.is_empty(),
            "no region files under {}",
            level.display()
        );
        Ok(Self { regions })
    }
}

impl TileSource for RegionFiles {
    fn with_tile(&mut self, tile: TileId, f: &mut dyn FnMut(&[u8])) {
        if tile.z < 6 {
            return;
        }
        let Some((header, bytes)) = self.regions.get(&tile.ancestor(6)) else {
            return;
        };
        let Ok(index) = RegionIndex::new(header, &bytes[header.index_offset as usize..]) else {
            return;
        };
        if let Some(loc) = index.find(tile) {
            let start = loc.offset as usize;
            if let Some(blob) = bytes.get(start..start + loc.len as usize) {
                f(blob);
            }
        }
    }
}
