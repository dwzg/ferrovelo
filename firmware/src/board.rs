//! Pin and bus map of the LILYGO T5 E-Paper S3 Pro (hardware V1.0 24-12-24).
//!
//! Source: the board schematic and LILYGO's `docs/pinmap.md`.
//!
//! | Function | GPIO |
//! |---|---|
//! | I2C SDA / SCL (shared by every I2C chip) | 39 / 40 |
//! | EPD data D0..D7 | 5, 6, 7, 15, 16, 17, 18, 8 |
//! | EPD CKH (source clock, XCL) | 4 |
//! | EPD STH (source start pulse, XSTL) | 41 |
//! | EPD LE (source latch, XLE) | 42 |
//! | EPD CKV (gate clock) | 48 |
//! | EPD STV (gate start pulse, SPV) | 45 (strapping pin) |
//! | Front light enable / PWM (≤ 1 kHz) | 11 |
//! | GPS UART TX / RX (UART0) | 43 / 44 |
//! | SPI MISO / MOSI / SCK (SD + LoRa) | 21 / 13 / 14 |
//! | SD CS | 12 |
//! | LoRa CS / IRQ / RST / BUSY | 46 / 10 / 1 / 47 |
//! | Touch INT / RST | 3 / 9 |
//! | RTC INT | 2 |
//! | PCA9535 INT | 38 |
//! | BOOT button | 0 |
//!
//! GPIO27..=37 belong to the module's flash and octal PSRAM.

use ferrovelo_drivers::pca9535::Pin;

/// I2C addresses on the shared bus.
pub mod i2c_addr {
    pub const PCA9535: u8 = 0x20;
    pub const PCF8563: u8 = 0x51;
    pub const BQ27220: u8 = 0x55;
    pub const GT911: u8 = 0x5d;
    pub const TPS65185: u8 = 0x68;
    pub const BQ25896: u8 = 0x6b;
}

/// Pins on the PCA9535 expander.
pub mod expander {
    use super::Pin;

    /// Shared 3.3 V rail for the GPS and LoRa modules (output).
    pub const GNSS_LORA_EN: Pin = Pin::new(0, 0);
    /// Panel source driver output enable (output).
    pub const EPD_OE: Pin = Pin::new(1, 0);
    /// Panel gate driver output mode (output).
    pub const EPD_MODE: Pin = Pin::new(1, 1);
    /// The user button S3, labelled IO48 on the board (it is not on GPIO48,
    /// which drives the panel), active low (input).
    pub const BUTTON: Pin = Pin::new(1, 2);
    /// TPS65185 power-up, rising edge starts the rail sequence (output).
    pub const TPS_PWRUP: Pin = Pin::new(1, 3);
    /// TPS65185 VCOM amplifier enable (output).
    pub const TPS_VCOM_CTRL: Pin = Pin::new(1, 4);
    /// TPS65185 wake-up; I2C only works while high (output).
    pub const TPS_WAKEUP: Pin = Pin::new(1, 5);
    /// TPS65185 power good, high when all rails are up (input).
    pub const TPS_PWR_GOOD: Pin = Pin::new(1, 6);
    /// TPS65185 fault interrupt, active low (input).
    pub const TPS_INT: Pin = Pin::new(1, 7);

    /// Direction masks (1 = input). Unconnected port-0 pins stay inputs.
    pub const INPUTS: [u8; 2] = [0xfe, 0b1100_0100];
    /// Initial output levels: everything off.
    pub const OUTPUTS: [u8; 2] = [0x00, 0x00];
}
