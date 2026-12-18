//! Goodix GT911 capacitive touch controller.
//!
//! Registers have 16-bit addresses, sent high byte first. The ones used here:
//!
//! | Address | What |
//! |---|---|
//! | 0x8140–0x8143 | product ID, ASCII ("911") |
//! | 0x8048–0x804B | X and Y resolution, little-endian |
//! | 0x814E | status: bit 7 = new report ready, bits 0–3 = number of points |
//! | 0x814F | first point: track ID, X (LE), Y (LE), size (LE), reserved |
//!
//! After reading a report the host clears the status register, or the chip
//! does not write the next one. Polled here; the INT pin is not used.

use embedded_hal::i2c::I2c;

/// The address when INT is low at reset; 0x14 when high.
pub const ADDRESS: u8 = 0x5d;
pub const ADDRESS_ALT: u8 = 0x14;

const REG_PRODUCT_ID: u16 = 0x8140;
const REG_X_RESOLUTION: u16 = 0x8048;
const REG_STATUS: u16 = 0x814e;
const REG_POINT1: u16 = 0x814f;

const STATUS_READY: u8 = 0x80;
const STATUS_POINTS: u8 = 0x0f;

/// A touch, in the controller's own coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Touch {
    pub x: u16,
    pub y: u16,
}

pub struct Gt911<I2C> {
    i2c: I2C,
    address: u8,
    /// The last report, kept while the chip has no new one.
    touch: Option<Touch>,
}

impl<I2C: I2c> Gt911<I2C> {
    pub fn new(i2c: I2C, address: u8) -> Self {
        Self {
            i2c,
            address,
            touch: None,
        }
    }

    /// Talk to the chip at another address (see [`ADDRESS_ALT`]).
    pub fn set_address(&mut self, address: u8) {
        self.address = address;
    }

    fn read(&mut self, reg: u16, buf: &mut [u8]) -> Result<(), I2C::Error> {
        self.i2c.write_read(self.address, &reg.to_be_bytes(), buf)
    }

    fn write(&mut self, reg: u16, value: u8) -> Result<(), I2C::Error> {
        let [hi, lo] = reg.to_be_bytes();
        self.i2c.write(self.address, &[hi, lo, value])
    }

    /// The product ID, "911" on a GT911.
    pub fn product_id(&mut self) -> Result<[u8; 4], I2C::Error> {
        let mut id = [0; 4];
        self.read(REG_PRODUCT_ID, &mut id)?;
        Ok(id)
    }

    /// The configured resolution, (X, Y).
    pub fn resolution(&mut self) -> Result<(u16, u16), I2C::Error> {
        let mut b = [0; 4];
        self.read(REG_X_RESOLUTION, &mut b)?;
        Ok((
            u16::from_le_bytes([b[0], b[1]]),
            u16::from_le_bytes([b[2], b[3]]),
        ))
    }

    /// The first finger on the panel, if any. Reads the newest report, or
    /// returns the last one if the chip has nothing new.
    pub fn touch(&mut self) -> Result<Option<Touch>, I2C::Error> {
        let mut status = [0];
        self.read(REG_STATUS, &mut status)?;
        if status[0] & STATUS_READY == 0 {
            return Ok(self.touch);
        }
        self.touch = if status[0] & STATUS_POINTS == 0 {
            None
        } else {
            let mut p = [0; 5];
            self.read(REG_POINT1, &mut p)?;
            Some(Touch {
                x: u16::from_le_bytes([p[1], p[2]]),
                y: u16::from_le_bytes([p[3], p[4]]),
            })
        };
        self.write(REG_STATUS, 0)?;
        Ok(self.touch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_hal_mock::eh1::i2c::{Mock, Transaction as T};

    const A: u8 = ADDRESS;

    #[test]
    fn reads_a_touch_and_clears_the_status() {
        let mut i2c = Mock::new(&[
            // A finger at (300, 900).
            T::write_read(A, vec![0x81, 0x4e], vec![0x81]),
            T::write_read(A, vec![0x81, 0x4f], vec![0, 0x2c, 0x01, 0x84, 0x03]),
            T::write(A, vec![0x81, 0x4e, 0]),
            // Nothing new: still there.
            T::write_read(A, vec![0x81, 0x4e], vec![0x00]),
            // Lifted.
            T::write_read(A, vec![0x81, 0x4e], vec![0x80]),
            T::write(A, vec![0x81, 0x4e, 0]),
        ]);
        let mut t = Gt911::new(i2c.clone(), A);
        let at = Some(Touch { x: 300, y: 900 });
        assert_eq!(t.touch().unwrap(), at);
        assert_eq!(t.touch().unwrap(), at);
        assert_eq!(t.touch().unwrap(), None);
        i2c.done();
    }

    #[test]
    fn reads_id_and_resolution() {
        let mut i2c = Mock::new(&[
            T::write_read(A, vec![0x81, 0x40], b"911\0".to_vec()),
            T::write_read(A, vec![0x80, 0x48], vec![0x1c, 0x02, 0xc0, 0x03]),
        ]);
        let mut t = Gt911::new(i2c.clone(), A);
        assert_eq!(&t.product_id().unwrap(), b"911\0");
        assert_eq!(t.resolution().unwrap(), (540, 960));
        i2c.done();
    }
}
