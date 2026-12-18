//! TI TPS65185/TPS651851 e-paper power management IC.
//!
//! Generates the panel's ±15 V source, +22/−20 V gate and VCOM rails.
//! The I2C interface only responds while the WAKEUP pin is high.

use embedded_hal::i2c::I2c;

pub const ADDRESS: u8 = 0x68;

mod reg {
    pub const TMST_VALUE: u8 = 0x00;
    pub const ENABLE: u8 = 0x01;
    pub const VCOM1: u8 = 0x03;
    pub const VCOM2: u8 = 0x04;
    pub const INT1: u8 = 0x07;
    pub const INT2: u8 = 0x08;
    pub const TMST1: u8 = 0x0d;
    pub const PG: u8 = 0x0f;
    pub const REVID: u8 = 0x10;
}

/// Bits of the ENABLE register.
pub mod enable {
    pub const ACTIVE: u8 = 1 << 7;
    pub const STANDBY: u8 = 1 << 6;
    pub const V3P3_EN: u8 = 1 << 5;
    pub const VCOM_EN: u8 = 1 << 4;
}

/// Bits of the PG (power good) register.
pub mod pg {
    pub const VB: u8 = 1 << 7;
    pub const VDDH: u8 = 1 << 6;
    pub const VN: u8 = 1 << 5;
    pub const VPOS: u8 = 1 << 4;
    pub const VEE: u8 = 1 << 3;
    pub const VNEG: u8 = 1 << 1;
    /// All rails the panel needs.
    pub const ALL: u8 = VB | VDDH | VN | VPOS | VEE | VNEG;
}

const TMST1_READ_THERM: u8 = 1 << 7;
const INT2_EOC: u8 = 1 << 0;
/// Largest VCOM magnitude: 9 bits × 10 mV.
pub const VCOM_MAX_MV: u16 = 5110;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E> {
    I2c(E),
    /// VCOM magnitude above [`VCOM_MAX_MV`].
    VcomOutOfRange,
    /// The thermistor conversion did not finish.
    Timeout,
}

impl<E> From<E> for Error<E> {
    fn from(e: E) -> Self {
        Error::I2c(e)
    }
}

/// Known revisions from the REVID register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Revision {
    Tps65185V1p0,
    Tps65185V1p1,
    Tps65185V1p2,
    Tps651851V1p0,
    Unknown(u8),
}

pub struct Tps65185<I2C> {
    i2c: I2C,
}

impl<I2C: I2c> Tps65185<I2C> {
    pub fn new(i2c: I2C) -> Self {
        Self { i2c }
    }

    pub fn revision(&mut self) -> Result<Revision, Error<I2C::Error>> {
        Ok(match self.read(reg::REVID)? {
            0x45 => Revision::Tps65185V1p0,
            0x55 => Revision::Tps65185V1p1,
            0x65 => Revision::Tps65185V1p2,
            0x66 => Revision::Tps651851V1p0,
            other => Revision::Unknown(other),
        })
    }

    /// Sets VCOM to `-millivolts` (the panel's VCOM is negative), in 10 mV steps.
    pub fn set_vcom_mv(&mut self, millivolts: u16) -> Result<(), Error<I2C::Error>> {
        if millivolts > VCOM_MAX_MV {
            return Err(Error::VcomOutOfRange);
        }
        let code = (millivolts + 5) / 10; // round to nearest step
        let vcom2 = self.read(reg::VCOM2)?;
        self.write(reg::VCOM1, code as u8)?;
        // Keep the control bits clear (no ACQ/PROG/HiZ); only VCOM[8] changes.
        self.write(reg::VCOM2, (vcom2 & 0b0000_0110) | ((code >> 8) as u8 & 1))
    }

    /// Reads the VCOM magnitude in millivolts.
    pub fn vcom_mv(&mut self) -> Result<u16, Error<I2C::Error>> {
        let low = self.read(reg::VCOM1)? as u16;
        let high = (self.read(reg::VCOM2)? & 1) as u16;
        Ok(((high << 8) | low) * 10)
    }

    /// Writes the ENABLE register. See [`enable`].
    pub fn set_enable(&mut self, bits: u8) -> Result<(), Error<I2C::Error>> {
        self.write(reg::ENABLE, bits)
    }

    /// Reads the ENABLE register. See [`enable`].
    pub fn enable(&mut self) -> Result<u8, Error<I2C::Error>> {
        self.read(reg::ENABLE)
    }

    /// Reads the per-rail power-good bits. See [`pg`].
    pub fn power_good(&mut self) -> Result<u8, Error<I2C::Error>> {
        self.read(reg::PG)
    }

    /// Reads and clears the fault interrupt flags (INT1, INT2).
    pub fn take_faults(&mut self) -> Result<[u8; 2], Error<I2C::Error>> {
        let mut buf = [0u8; 2];
        self.i2c.write_read(ADDRESS, &[reg::INT1], &mut buf)?;
        Ok(buf)
    }

    /// Measures the panel temperature in °C with the thermistor ADC.
    /// Waveforms depend on temperature, so this runs before each update batch.
    pub fn temperature(&mut self) -> Result<i8, Error<I2C::Error>> {
        // CONV_END also reads 1 before a conversion has started, so it cannot
        // tell a fresh result from a stale one. EOC in INT2 is set once per
        // finished conversion and cleared by reading INT2: clear it, start
        // a conversion, wait for it.
        self.read(reg::INT2)?;
        self.write(reg::TMST1, TMST1_READ_THERM)?;
        // A conversion takes ~19 µs; each I2C transaction takes longer than that.
        for _ in 0..100 {
            if self.read(reg::INT2)? & INT2_EOC != 0 {
                return Ok(self.read(reg::TMST_VALUE)? as i8);
            }
        }
        Err(Error::Timeout)
    }

    fn read(&mut self, register: u8) -> Result<u8, Error<I2C::Error>> {
        let mut buf = [0u8];
        self.i2c.write_read(ADDRESS, &[register], &mut buf)?;
        Ok(buf[0])
    }

    fn write(&mut self, register: u8, value: u8) -> Result<(), Error<I2C::Error>> {
        Ok(self.i2c.write(ADDRESS, &[register, value])?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_hal_mock::eh1::i2c::{Mock, Transaction as T};

    const A: u8 = ADDRESS;

    #[test]
    fn vcom_1600_mv() {
        let mut i2c = Mock::new(&[
            T::write_read(A, vec![0x04], vec![0x04]),
            T::write(A, vec![0x03, 160]),
            T::write(A, vec![0x04, 0x04]),
        ]);
        Tps65185::new(i2c.clone()).set_vcom_mv(1600).unwrap();
        i2c.done();
    }

    #[test]
    fn vcom_uses_ninth_bit_and_clears_control_bits() {
        let mut i2c = Mock::new(&[
            T::write_read(A, vec![0x04], vec![0xe4]),
            T::write(A, vec![0x03, 0x2c]), // 300 = 0x12c
            T::write(A, vec![0x04, 0x05]),
            T::write_read(A, vec![0x03], vec![0x2c]),
            T::write_read(A, vec![0x04], vec![0x05]),
        ]);
        let mut tps = Tps65185::new(i2c.clone());
        tps.set_vcom_mv(3000).unwrap();
        assert_eq!(tps.vcom_mv().unwrap(), 3000);
        i2c.done();
    }

    #[test]
    fn vcom_range_checked() {
        let mut i2c = Mock::new(&[]);
        assert_eq!(
            Tps65185::new(i2c.clone()).set_vcom_mv(5200),
            Err(Error::VcomOutOfRange)
        );
        i2c.done();
    }

    #[test]
    fn revision_and_temperature() {
        let mut i2c = Mock::new(&[
            T::write_read(A, vec![0x10], vec![0x66]),
            T::write_read(A, vec![0x08], vec![0x01]),
            T::write(A, vec![0x0d, 0x80]),
            T::write_read(A, vec![0x08], vec![0x00]),
            T::write_read(A, vec![0x08], vec![0x01]),
            T::write_read(A, vec![0x00], vec![0xfb]),
        ]);
        let mut tps = Tps65185::new(i2c.clone());
        assert_eq!(tps.revision().unwrap(), Revision::Tps651851V1p0);
        assert_eq!(tps.temperature().unwrap(), -5);
        i2c.done();
    }
}
