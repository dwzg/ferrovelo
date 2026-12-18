//! TI BQ27220 single-cell fuel gauge.
//!
//! Reads the gauge's standard commands: each is a register address that
//! returns a little-endian 16-bit value. The gauge tracks charge by
//! coulomb counting on its own; nothing needs configuring to read it.

use embedded_hal::i2c::I2c;

pub const ADDRESS: u8 = 0x55;

mod cmd {
    pub const TEMPERATURE: u8 = 0x06;
    pub const VOLTAGE: u8 = 0x08;
    pub const BATTERY_STATUS: u8 = 0x0a;
    pub const CURRENT: u8 = 0x0c;
    pub const REMAINING_CAPACITY: u8 = 0x10;
    pub const FULL_CHARGE_CAPACITY: u8 = 0x12;
    pub const AVERAGE_CURRENT: u8 = 0x14;
    pub const TIME_TO_EMPTY: u8 = 0x16;
    pub const STATE_OF_CHARGE: u8 = 0x2c;
}

/// Bits of BatteryStatus.
pub mod status {
    /// Discharging (no charger current).
    pub const DSG: u16 = 1 << 0;
    /// Battery present.
    pub const BATTPRES: u16 = 1 << 3;
    /// Fully charged.
    pub const FC: u16 = 1 << 5;
}

/// What the ride screen and power management need, in one read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Battery {
    /// State of charge, 0–100 %.
    pub percent: u8,
    pub voltage_mv: u16,
    /// Average current; negative while discharging.
    pub average_ma: i16,
    /// Minutes until empty at the average current; `None` while charging.
    pub time_to_empty_min: Option<u16>,
    pub charging: bool,
    pub present: bool,
}

pub struct Bq27220<I2C> {
    i2c: I2C,
}

impl<I2C: I2c> Bq27220<I2C> {
    pub fn new(i2c: I2C) -> Self {
        Self { i2c }
    }

    fn read(&mut self, command: u8) -> Result<u16, I2C::Error> {
        let mut buf = [0u8; 2];
        self.i2c.write_read(ADDRESS, &[command], &mut buf)?;
        Ok(u16::from_le_bytes(buf))
    }

    pub fn state_of_charge(&mut self) -> Result<u8, I2C::Error> {
        Ok(self.read(cmd::STATE_OF_CHARGE)?.min(100) as u8)
    }

    pub fn voltage_mv(&mut self) -> Result<u16, I2C::Error> {
        self.read(cmd::VOLTAGE)
    }

    /// Instantaneous current in mA; negative while discharging.
    pub fn current_ma(&mut self) -> Result<i16, I2C::Error> {
        Ok(self.read(cmd::CURRENT)? as i16)
    }

    pub fn average_current_ma(&mut self) -> Result<i16, I2C::Error> {
        Ok(self.read(cmd::AVERAGE_CURRENT)? as i16)
    }

    pub fn remaining_capacity_mah(&mut self) -> Result<u16, I2C::Error> {
        self.read(cmd::REMAINING_CAPACITY)
    }

    pub fn full_charge_capacity_mah(&mut self) -> Result<u16, I2C::Error> {
        self.read(cmd::FULL_CHARGE_CAPACITY)
    }

    /// Cell temperature in tenths of °C.
    pub fn temperature_dc(&mut self) -> Result<i16, I2C::Error> {
        // Reported in 0.1 K.
        Ok((self.read(cmd::TEMPERATURE)? as i32 - 2732) as i16)
    }

    pub fn status(&mut self) -> Result<u16, I2C::Error> {
        self.read(cmd::BATTERY_STATUS)
    }

    pub fn battery(&mut self) -> Result<Battery, I2C::Error> {
        let status = self.status()?;
        let time_to_empty = self.read(cmd::TIME_TO_EMPTY)?;
        Ok(Battery {
            percent: self.state_of_charge()?,
            voltage_mv: self.voltage_mv()?,
            average_ma: self.average_current_ma()?,
            // 0xFFFF: not discharging.
            time_to_empty_min: (time_to_empty != u16::MAX).then_some(time_to_empty),
            charging: status & status::DSG == 0 && status & status::FC == 0,
            present: status & status::BATTPRES != 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_hal_mock::eh1::i2c::{Mock, Transaction as T};

    const A: u8 = ADDRESS;

    #[test]
    fn reads_little_endian_words() {
        let mut i2c = Mock::new(&[
            T::write_read(A, vec![0x08], vec![0x6c, 0x0f]), // 3948 mV
            T::write_read(A, vec![0x0c], vec![0x9c, 0xff]), // −100 mA
            T::write_read(A, vec![0x06], vec![0x9e, 0x0b]), // 2974 → 24.2 °C
        ]);
        let mut g = Bq27220::new(i2c.clone());
        assert_eq!(g.voltage_mv().unwrap(), 3948);
        assert_eq!(g.current_ma().unwrap(), -100);
        assert_eq!(g.temperature_dc().unwrap(), 242);
        i2c.done();
    }

    #[test]
    fn battery_summary_while_discharging() {
        let mut i2c = Mock::new(&[
            T::write_read(A, vec![0x0a], vec![0x09, 0x00]), // DSG | BATTPRES
            T::write_read(A, vec![0x16], vec![0xf0, 0x00]), // 240 min
            T::write_read(A, vec![0x2c], vec![0x4d, 0x00]), // 77 %
            T::write_read(A, vec![0x08], vec![0x6c, 0x0f]),
            T::write_read(A, vec![0x14], vec![0x88, 0xff]), // −120 mA
        ]);
        let b = Bq27220::new(i2c.clone()).battery().unwrap();
        assert_eq!(
            b,
            Battery {
                percent: 77,
                voltage_mv: 3948,
                average_ma: -120,
                time_to_empty_min: Some(240),
                charging: false,
                present: true,
            }
        );
        i2c.done();
    }

    #[test]
    fn charging_has_no_time_to_empty() {
        let mut i2c = Mock::new(&[
            T::write_read(A, vec![0x0a], vec![0x08, 0x00]), // BATTPRES, not DSG
            T::write_read(A, vec![0x16], vec![0xff, 0xff]),
            T::write_read(A, vec![0x2c], vec![0x32, 0x00]),
            T::write_read(A, vec![0x08], vec![0x10, 0x10]),
            T::write_read(A, vec![0x14], vec![0xf4, 0x01]), // +500 mA
        ]);
        let b = Bq27220::new(i2c.clone()).battery().unwrap();
        assert!(b.charging);
        assert_eq!(b.time_to_empty_min, None);
        assert_eq!(b.average_ma, 500);
        i2c.done();
    }
}
