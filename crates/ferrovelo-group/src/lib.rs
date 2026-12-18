//! Group rides over LoRa: every rider's position, shared with the group.
//!
//! # Air interface
//!
//! - EU 868 MHz sub-band g3 (869.40–869.65 MHz): 500 mW ERP and a 10 %
//!   duty cycle allowed. LoRa SF9, 250 kHz (the whole sub-band), CR 4/5.
//! - Time is divided into [`FRAME_MS`] frames of [`SLOTS`] slots, from GNSS
//!   time, so every rider's board agrees on them without talking. Each
//!   rider sends one beacon per frame, in its own slot: no two riders send
//!   at once, and each sends for about 1.3 % of the time.
//! - A beacon carries position, speed, heading, flags (SOS, "wait for me"),
//!   battery, a three-letter name, and which slots its sender heard in the
//!   last frame. It is encrypted and authenticated (AES-128-CCM, 8-byte tag)
//!   with a key from the group's passphrase: other groups and strangers can
//!   neither read nor forge it.
//!
//! # Slots
//!
//! No coordinator hands out slots. A rider joining listens for a whole
//! frame, then takes a free slot (its preferred one, from its id, if free).
//! If two riders picked the same slot, their beacons collide and the others
//! stop reporting that slot as heard; a rider that sees its slot missing
//! from the reports of riders it hears gives the slot up and picks again.
//! See [`Node`].

#![cfg_attr(not(test), no_std)]

pub mod beacon;
pub mod calls;
pub mod crypto;
pub mod node;
pub mod settings;

pub use beacon::{Beacon, Flags};
pub use calls::{Call, Calls};
pub use crypto::GroupKey;
pub use node::{Node, Peer, Status};

/// Length of a frame: every rider sends once per frame.
pub const FRAME_MS: u64 = 10_000;
/// Slots per frame, so riders per group.
pub const SLOTS: usize = 20;
/// Length of a slot.
pub const SLOT_MS: u64 = FRAME_MS / SLOTS as u64;
/// Where in its slot a beacon starts: the margin before it absorbs the
/// boards' disagreement about time, the rest of the slot holds the beacon
/// (about 135 ms on air).
pub const TX_OFFSET_MS: u64 = 150;

/// Radio settings shared by every board in the group.
pub mod radio {
    pub const FREQUENCY_HZ: u32 = 869_525_000;
    pub const SPREADING_FACTOR: u8 = 9;
    pub const BANDWIDTH_HZ: u32 = 250_000;
    pub const CODING_RATE: u8 = 5;
    /// Below the band's 27 dBm ERP with the stock antenna.
    pub const TX_POWER_DBM: i8 = 22;
    /// Distinct from LoRaWAN's, so its gateways ignore us.
    pub const SYNC_WORD: u16 = 0x1424;
}
