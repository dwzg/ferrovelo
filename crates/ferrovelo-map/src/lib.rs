//! The Ferrovelo offline map format (`.fvm`). See `docs/map-format.md`.
//!
//! This crate is `no_std` so the firmware can read map files straight from
//! the SD card. Writing support (used by `mapgen`) is behind the `std` feature.

#![cfg_attr(not(feature = "std"), no_std)]

pub mod header;
pub mod tile;
pub mod varint;

pub use header::{FORMAT_VERSION, Header, MAGIC};
pub use tile::TileId;

/// Errors from decoding map data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Input ended before the structure was complete.
    Truncated,
    /// The file does not start with [`MAGIC`].
    BadMagic,
    /// The file uses a format version this reader does not understand.
    UnsupportedVersion(u16),
    /// A varint was longer than its target type allows.
    Overflow,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::Truncated => f.write_str("map data is truncated"),
            Error::BadMagic => f.write_str("not a Ferrovelo map file"),
            Error::UnsupportedVersion(v) => write!(f, "unsupported map format version {v}"),
            Error::Overflow => f.write_str("varint overflow"),
        }
    }
}

impl core::error::Error for Error {}
