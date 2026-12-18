//! Hardware-independent core of the Ferrovelo bike computer.
//!
//! Everything in here is `no_std` and free of board specifics, so it runs
//! unchanged on the ESP32-S3 firmware and in the desktop simulator.

#![no_std]

pub mod epd;
pub mod fit;
pub mod flow;
pub mod framebuffer;
pub mod geo;
pub mod gnss;
pub mod record;
pub mod sensors;
pub mod time;
pub mod ui;
