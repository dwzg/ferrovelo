# Ferrovelo map format (`.fvm`), draft v0

Goal: all of Europe offline on a microSD card, rendered on an ESP32-S3 with
8 MB of PSRAM, rotated to the rider's heading, at interactive speed.

## Constraints that shape the format

- **FAT32 only.** `embedded-sdmmc` reads FAT16/32, which caps files at 4 GiB.
  Europe does not fit in one file, so the map is split into **region files**.
- **Little RAM.** A single tile index for Europe would be tens of MB. Each
  region file carries its own small sorted index instead.
- **Slow random access.** SD reads are cheap per block but costly per seek.
  Tiles are stored in Z-order (Morton) so neighbouring tiles sit close together.
- **Grayscale output.** 16 gray levels, no colour: styling is a fixed table of
  gray, width and dash per feature class, built into the firmware.

## Layout on the card

```
/maps/europe/
  manifest.bin          list of regions, build date, source data timestamp
  6/34/22.fvm           one file per zoom-6 tile (≈ 400 km × 400 km in central Europe)
  6/34/21.fvm
  ...
```

Zoom-6 regions keep each file well under 4 GiB. They also let a user copy only
the regions they ride in, and update one region without the rest.

## Region file

```
+-------------------+  offset 0
| Header (32 bytes) |  magic "FVMAP\0", version, region tile, detail zoom,
+-------------------+  tile count, index offset (see ferrovelo-map::header)
| Tile blobs        |  ordered by (zoom, morton)
| ...               |
+-------------------+  index offset
| Tile index        |  tile_count × 12 bytes, little endian:
+-------------------+  z u8, dx u8, dy u8, flags u8, offset u32, length u32
```

`dx`/`dy` are the tile's position relative to the region's top-left tile at
that zoom (a zoom-6 region spans at most 256 tiles per axis at zoom 14, so a
byte is enough). Entries are sorted by (z, Morton code of dx/dy) and found by
binary search. The index for a dense region is a few tens of KB; the device
loads it into PSRAM when the region is first needed.

## Zoom levels

| Zoom | Tile size (central Europe) | Content |
|---|---|---|
| 14 | ≈ 1.6 km | everything: all roads, paths, tracks, buildings outline, POIs |
| 12 | ≈ 6.5 km | roads down to tertiary, cycleways, water, forest |
| 10 | ≈ 26 km | major roads, large water and forest areas |
| 8 | ≈ 105 km | motorways, trunk roads, coastline, big lakes |

Geometry is simplified per zoom level (Douglas–Peucker, tolerance ≈ one screen pixel).

## Tile blob

Coordinates are tile-local integers on a 4096×4096 grid (≈ 0.4 m at z14),
with a small buffer outside the tile so lines don't break at tile edges.

```
tile    := layer_count:varint layer*
layer   := kind:u8 feature_count:varint feature*
feature := class:u8 flags:u8 [name_ref:varint] geometry
geometry:= part_count:varint part*
part    := point_count:varint (dx:zigzag-varint dy:zigzag-varint)*   delta coded
```

Layers, drawn in this order: `area` (water, forest, park, urban), `line`
(waterways, rail, roads by class, cycleways, paths), `point` (drinking water,
toilets, shops, bike shops, shelters, peaks), `label`.

Blobs may be LZ4-compressed (flag in the index), using a `no_std` decoder.

## Elevation

The board has no barometer, so climbing and the elevation profile come from
a DEM (Copernicus GLO-30) stored alongside the map: an `elevation` layer at
zoom 11 holding a 64×64 grid of `i16` decimetres per tile, delta-coded per
row. Route profiles and total ascent are computed from it.

## Building Europe

The Europe extract is about 30 GB. To stream it in one pass without a node table
(≈ 4 billion nodes), `mapgen` expects locations already attached to ways:

```sh
osmium tags-filter europe-latest.osm.pbf \
  w/highway w/natural w/landuse w/waterway w/railway w/leisure \
  n/amenity n/shop n/natural=peak n/tourism \
  -o europe-filtered.osm.pbf
osmium add-locations-to-ways europe-filtered.osm.pbf \
  -o europe-locations.osm.pbf
mapgen stats europe-locations.osm.pbf
```

Multipolygon relations (lakes, forests) need their member ways' geometry. These
are assembled in a second pass over the filtered file, which is small enough
for an in-memory way index.

## Open questions

- Label placement: precompute anchors in `mapgen` or place on device?
- Routing graph for rerouting on device: separate section per region later.
- Icon set and line styles for the 16-level grayscale palette.
