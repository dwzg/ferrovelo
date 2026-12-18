//! Tile blob encoding.
//!
//! ```text
//! tile     := count:varint feature*
//! feature  := class:u8 flags:u8 [name_len:varint name:utf8] geometry
//! geometry := Point:  x:zigzag y:zigzag
//!             Line, Area: parts:varint (n:varint (dx:zigzag dy:zigzag){n})*
//! ```
//!
//! Coordinates are tile-local on a [`EXTENT`]-unit grid, y down. Features may
//! reach [`BUFFER`] units past the edges so lines and outlines join cleanly
//! between tiles. Line/area coordinates are delta-coded with one cursor per
//! feature that carries across its parts. Area parts are rings, outer first,
//! with holes after.

use crate::Error;
use crate::class::{Class, Kind};
use crate::varint;

/// Tile-local grid size.
pub const EXTENT: i32 = 4096;
/// Overdraw margin around each tile, in grid units.
pub const BUFFER: i32 = 128;

/// A decoded feature header; geometry is read lazily with [`Feature::parts`].
#[derive(Clone, Copy, Debug)]
pub struct Feature<'a> {
    pub class: Class,
    pub flags: u8,
    pub name: Option<&'a str>,
    geometry: &'a [u8],
}

impl<'a> Feature<'a> {
    /// The point of a point feature.
    pub fn point(&self) -> Result<(i32, i32), Error> {
        let (x, rest) = varint::read_i32(self.geometry)?;
        let (y, _) = varint::read_i32(rest)?;
        Ok((x, y))
    }

    /// Parts (lines or rings) of a line or area feature.
    pub fn parts(&self) -> Parts<'a> {
        let (count, rest) = varint::read_u32(self.geometry).unwrap_or((0, &[]));
        Parts {
            remaining: count,
            data: rest,
            cursor: (0, 0),
        }
    }
}

/// Iterator over the parts of a feature.
pub struct Parts<'a> {
    remaining: u32,
    data: &'a [u8],
    cursor: (i32, i32),
}

impl<'a> Parts<'a> {
    /// The next part, as an iterator over its points. The returned iterator
    /// must be drained before calling `next_part` again.
    pub fn next_part(&mut self) -> Option<Result<Points<'_, 'a>, Error>> {
        if self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        match varint::read_u32(self.data) {
            Ok((n, rest)) => {
                self.data = rest;
                Some(Ok(Points {
                    parts: self,
                    remaining: n,
                }))
            }
            Err(e) => {
                self.remaining = 0;
                Some(Err(e))
            }
        }
    }
}

/// Points of one part.
pub struct Points<'p, 'a> {
    parts: &'p mut Parts<'a>,
    remaining: u32,
}

impl Points<'_, '_> {
    pub fn len(&self) -> usize {
        self.remaining as usize
    }

    pub fn is_empty(&self) -> bool {
        self.remaining == 0
    }
}

impl Iterator for Points<'_, '_> {
    type Item = Result<(i32, i32), Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        let p = &mut *self.parts;
        let step = varint::read_i32(p.data)
            .and_then(|(dx, rest)| varint::read_i32(rest).map(|(dy, rest)| (dx, dy, rest)));
        match step {
            Ok((dx, dy, rest)) => {
                p.data = rest;
                p.cursor = (p.cursor.0 + dx, p.cursor.1 + dy);
                Some(Ok(p.cursor))
            }
            Err(e) => {
                self.remaining = 0;
                p.remaining = 0;
                Some(Err(e))
            }
        }
    }
}

/// Iterates the features of a tile blob.
pub struct TileReader<'a> {
    remaining: u32,
    data: &'a [u8],
}

impl<'a> TileReader<'a> {
    pub fn new(blob: &'a [u8]) -> Result<Self, Error> {
        let (count, data) = varint::read_u32(blob)?;
        Ok(Self {
            remaining: count,
            data,
        })
    }

    pub fn len(&self) -> usize {
        self.remaining as usize
    }

    pub fn is_empty(&self) -> bool {
        self.remaining == 0
    }

    fn read_feature(&mut self) -> Result<Feature<'a>, Error> {
        let [class, flags, ref rest @ ..] = *self.data else {
            return Err(Error::Truncated);
        };
        let class = Class::from_u8(class).ok_or(Error::BadClass(class))?;
        let mut rest: &'a [u8] = rest;
        let name = if flags & crate::class::flags::NAME != 0 {
            let (len, r) = varint::read_u32(rest)?;
            let bytes = r.get(..len as usize).ok_or(Error::Truncated)?;
            rest = &r[len as usize..];
            Some(core::str::from_utf8(bytes).map_err(|_| Error::BadName)?)
        } else {
            None
        };
        let geometry = rest;
        let len = geometry_len(class.kind(), geometry)?;
        self.data = &geometry[len..];
        Ok(Feature {
            class,
            flags,
            name,
            geometry: &geometry[..len],
        })
    }
}

impl<'a> Iterator for TileReader<'a> {
    type Item = Result<Feature<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        let f = self.read_feature();
        if f.is_err() {
            self.remaining = 0;
        }
        Some(f)
    }
}

/// Byte length of an encoded geometry, so features can be skipped cheaply.
fn geometry_len(kind: Kind, data: &[u8]) -> Result<usize, Error> {
    let start = data.len();
    let mut rest = data;
    match kind {
        Kind::Point => rest = skip_varints(rest, 2)?,
        Kind::Line | Kind::Area => {
            let (parts, r) = varint::read_u32(rest)?;
            rest = r;
            for _ in 0..parts {
                let (n, r) = varint::read_u32(rest)?;
                rest = skip_varints(r, 2 * n)?;
            }
        }
    }
    Ok(start - rest.len())
}

fn skip_varints(mut data: &[u8], n: u32) -> Result<&[u8], Error> {
    for _ in 0..n {
        data = varint::read_u32(data)?.1;
    }
    Ok(data)
}

/// Building tile blobs (used by `mapgen`).
#[cfg(feature = "std")]
pub mod write {
    use super::*;
    use std::string::String;
    use std::vec::Vec;

    /// A feature ready to encode.
    #[derive(Clone, Debug, PartialEq)]
    pub struct OwnedFeature {
        pub class: Class,
        pub flags: u8,
        pub name: Option<String>,
        /// One point for points; parts for lines and areas.
        pub parts: Vec<Vec<(i32, i32)>>,
    }

    /// Encodes features in draw order: by class (areas, lines by importance,
    /// points), stable within a class.
    pub fn encode_tile(features: &mut [OwnedFeature]) -> Vec<u8> {
        features.sort_by_key(|f| f.class);
        let mut out = Vec::new();
        varint::write_u32(&mut out, features.len() as u32);
        for f in features.iter() {
            encode_feature(&mut out, f);
        }
        out
    }

    fn encode_feature(out: &mut Vec<u8>, f: &OwnedFeature) {
        let mut flags = f.flags & !crate::class::flags::NAME;
        if f.name.is_some() {
            flags |= crate::class::flags::NAME;
        }
        out.push(f.class as u8);
        out.push(flags);
        if let Some(name) = &f.name {
            varint::write_u32(out, name.len() as u32);
            out.extend_from_slice(name.as_bytes());
        }
        match f.class.kind() {
            Kind::Point => {
                let (x, y) = f
                    .parts
                    .first()
                    .and_then(|p| p.first())
                    .copied()
                    .unwrap_or((0, 0));
                varint::write_i32(out, x);
                varint::write_i32(out, y);
            }
            Kind::Line | Kind::Area => {
                varint::write_u32(out, f.parts.len() as u32);
                let mut cursor = (0, 0);
                for part in &f.parts {
                    varint::write_u32(out, part.len() as u32);
                    for &(x, y) in part {
                        varint::write_i32(out, x - cursor.0);
                        varint::write_i32(out, y - cursor.1);
                        cursor = (x, y);
                    }
                }
            }
        }
    }
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::write::*;
    use super::*;
    use std::vec;
    use std::vec::Vec;

    fn decode(blob: &[u8]) -> Vec<OwnedFeature> {
        TileReader::new(blob)
            .unwrap()
            .map(|f| {
                let f = f.unwrap();
                let parts = match f.class.kind() {
                    Kind::Point => vec![vec![f.point().unwrap()]],
                    _ => {
                        let mut parts = f.parts();
                        let mut out = Vec::new();
                        while let Some(part) = parts.next_part() {
                            out.push(part.unwrap().map(Result::unwrap).collect());
                        }
                        out
                    }
                };
                OwnedFeature {
                    class: f.class,
                    flags: f.flags,
                    name: f.name.map(Into::into),
                    parts,
                }
            })
            .collect()
    }

    #[test]
    fn round_trip_sorted_by_class() {
        let mut features = vec![
            OwnedFeature {
                class: Class::Primary,
                flags: crate::class::flags::BRIDGE,
                name: Some("Landstrasse".into()),
                parts: vec![vec![(0, 0), (100, -50), (4200, 4000)]],
            },
            OwnedFeature {
                class: Class::Peak,
                flags: 0,
                name: Some("Grauspitz".into()),
                parts: vec![vec![(1234, 3210)]],
            },
            OwnedFeature {
                class: Class::Water,
                flags: 0,
                name: None,
                parts: vec![
                    vec![(10, 10), (500, 10), (500, 500), (10, 10)],
                    vec![(100, 100), (200, 100), (100, 100)],
                ],
            },
        ];
        let blob = encode_tile(&mut features);
        let decoded = decode(&blob);
        assert_eq!(
            decoded.iter().map(|f| f.class).collect::<Vec<_>>(),
            [Class::Water, Class::Primary, Class::Peak]
        );
        let mut expected = features.clone();
        for f in &mut expected {
            if f.name.is_some() {
                f.flags |= crate::class::flags::NAME;
            }
        }
        assert_eq!(decoded, expected);
    }

    #[test]
    fn truncated_blob_errors_instead_of_panicking() {
        let mut features = vec![OwnedFeature {
            class: Class::Path,
            flags: 0,
            name: None,
            parts: vec![vec![(0, 0), (1, 1), (2, 2)]],
        }];
        let blob = encode_tile(&mut features);
        for cut in 1..blob.len() {
            let results: Vec<_> = TileReader::new(&blob[..cut])
                .map(|r| r.collect::<Vec<_>>())
                .unwrap_or_default();
            assert!(
                results.iter().any(Result::is_err) || results.is_empty(),
                "cut at {cut}"
            );
        }
    }
}
