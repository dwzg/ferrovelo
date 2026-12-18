//! Portable `embedded-hal` 1.0 drivers for the chips on the T5 E-Paper S3 Pro.
//!
//! Written from the vendors' datasheets. Each driver takes any
//! [`embedded_hal::i2c::I2c`], so they share the board's single I2C bus via
//! `embedded-hal-bus` and are unit-tested on the host against mocks.

#![cfg_attr(not(test), no_std)]

pub mod bq27220;
pub mod gt911;
pub mod pca9535;
pub mod sx1262;
pub mod tps65185;
