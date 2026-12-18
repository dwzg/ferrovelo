//! NXP PCA9535 16-bit I2C GPIO expander.
//!
//! Two 8-bit ports. Registers come in pairs (port 0, port 1): input, output,
//! polarity inversion, configuration (1 = input).

use embedded_hal::i2c::I2c;

/// Default address with A2..A0 low, as fitted on the T5 E-Paper S3 Pro.
pub const ADDRESS: u8 = 0x20;

const REG_INPUT0: u8 = 0x00;
const REG_OUTPUT0: u8 = 0x02;
const REG_CONFIG0: u8 = 0x06;

/// One of the 16 pins, `port` 0 or 1 and `bit` 0..=7.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pin {
    pub port: u8,
    pub bit: u8,
}

impl Pin {
    pub const fn new(port: u8, bit: u8) -> Self {
        assert!(port < 2 && bit < 8);
        Self { port, bit }
    }

    const fn mask(self) -> u8 {
        1 << self.bit
    }
}

pub struct Pca9535<I2C> {
    i2c: I2C,
    address: u8,
    /// Shadow of the output registers, so single-pin writes need no read.
    outputs: [u8; 2],
}

impl<I2C: I2c> Pca9535<I2C> {
    /// Creates the driver. Call [`Self::init`] before use.
    pub fn new(i2c: I2C, address: u8) -> Self {
        // Power-on default: all outputs high, all pins inputs.
        Self {
            i2c,
            address,
            outputs: [0xff, 0xff],
        }
    }

    /// Sets initial output levels, then pin directions (`1` bits are inputs).
    /// Outputs are written first so pins never glitch to the wrong level.
    pub fn init(&mut self, outputs: [u8; 2], inputs: [u8; 2]) -> Result<(), I2C::Error> {
        self.outputs = outputs;
        self.i2c
            .write(self.address, &[REG_OUTPUT0, outputs[0], outputs[1]])?;
        self.i2c
            .write(self.address, &[REG_CONFIG0, inputs[0], inputs[1]])
    }

    /// Drives an output pin.
    pub fn set(&mut self, pin: Pin, high: bool) -> Result<(), I2C::Error> {
        self.set_many(&[(pin, high)])
    }

    /// Drives several output pins with as few bus writes as possible.
    pub fn set_many(&mut self, pins: &[(Pin, bool)]) -> Result<(), I2C::Error> {
        let before = self.outputs;
        for &(pin, high) in pins {
            let port = &mut self.outputs[pin.port as usize];
            *port = if high {
                *port | pin.mask()
            } else {
                *port & !pin.mask()
            };
        }
        match (before[0] != self.outputs[0], before[1] != self.outputs[1]) {
            (false, false) => Ok(()),
            (true, false) => self
                .i2c
                .write(self.address, &[REG_OUTPUT0, self.outputs[0]]),
            (false, true) => self
                .i2c
                .write(self.address, &[REG_OUTPUT0 + 1, self.outputs[1]]),
            (true, true) => self.i2c.write(
                self.address,
                &[REG_OUTPUT0, self.outputs[0], self.outputs[1]],
            ),
        }
    }

    /// Reads both input ports.
    pub fn inputs(&mut self) -> Result<[u8; 2], I2C::Error> {
        let mut buf = [0u8; 2];
        self.i2c.write_read(self.address, &[REG_INPUT0], &mut buf)?;
        Ok(buf)
    }

    /// Reads one pin's input level.
    pub fn get(&mut self, pin: Pin) -> Result<bool, I2C::Error> {
        Ok(self.inputs()?[pin.port as usize] & pin.mask() != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_hal_mock::eh1::i2c::{Mock, Transaction as T};

    const A: u8 = ADDRESS;

    #[test]
    fn init_writes_outputs_before_directions() {
        let mut i2c = Mock::new(&[
            T::write(A, vec![0x02, 0x00, 0x10]),
            T::write(A, vec![0x06, 0xfe, 0xc4]),
        ]);
        let mut pca = Pca9535::new(i2c.clone(), A);
        pca.init([0x00, 0x10], [0xfe, 0xc4]).unwrap();
        i2c.done();
    }

    #[test]
    fn set_many_writes_only_changed_ports() {
        let mut i2c = Mock::new(&[
            T::write(A, vec![0x02, 0x00, 0x00]),
            T::write(A, vec![0x06, 0x00, 0x00]),
            T::write(A, vec![0x03, 0x09]),
            T::write(A, vec![0x02, 0x01, 0x01]),
        ]);
        let mut pca = Pca9535::new(i2c.clone(), A);
        pca.init([0, 0], [0, 0]).unwrap();
        pca.set_many(&[(Pin::new(1, 0), true), (Pin::new(1, 3), true)])
            .unwrap();
        pca.set(Pin::new(1, 0), true).unwrap(); // no change, no write
        pca.set_many(&[(Pin::new(0, 0), true), (Pin::new(1, 3), false)])
            .unwrap();
        i2c.done();
    }

    #[test]
    fn reads_single_pin() {
        let mut i2c = Mock::new(&[T::write_read(A, vec![0x00], vec![0x00, 0x40])]);
        let mut pca = Pca9535::new(i2c.clone(), A);
        assert!(pca.get(Pin::new(1, 6)).unwrap());
        i2c.done();
    }
}
