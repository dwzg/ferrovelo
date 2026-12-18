//! One SPI bus, several devices, each at its own clock.
//!
//! The SD card and the LoRa chip share SPI2. The card reads reliably at
//! 20 MHz, but replies from the LoRa chip get corrupted at 16 MHz on this
//! board (a byte now and then reads 0xff), and are clean at 8 MHz. So each
//! device carries its bus settings, applied at the start of its
//! transactions.

use core::cell::RefCell;

use embedded_hal::delay::DelayNs;
use embedded_hal::spi::{ErrorType, Operation, SpiBus, SpiDevice};
use esp_hal::Blocking;
use esp_hal::delay::Delay;
use esp_hal::gpio::Output;
use esp_hal::spi::master::{Config, Spi};

pub type Bus = RefCell<Spi<'static, Blocking>>;

pub struct SharedDevice<'a> {
    bus: &'a Bus,
    cs: Output<'static>,
    config: Config,
}

impl<'a> SharedDevice<'a> {
    pub fn new(bus: &'a Bus, mut cs: Output<'static>, config: Config) -> Self {
        cs.set_high();
        Self { bus, cs, config }
    }

    /// Changes this device's settings, e.g. once a card is identified.
    pub fn set_config(&mut self, config: Config) {
        self.config = config;
    }
}

impl ErrorType for SharedDevice<'_> {
    type Error = esp_hal::spi::Error;
}

impl SpiDevice for SharedDevice<'_> {
    fn transaction(&mut self, operations: &mut [Operation<'_, u8>]) -> Result<(), Self::Error> {
        let mut bus = self.bus.borrow_mut();
        // Settings only change the clock divider and mode registers.
        bus.apply_config(&self.config)
            .map_err(|_| esp_hal::spi::Error::Unsupported)?;
        self.cs.set_low();
        let result = operations.iter_mut().try_for_each(|op| match op {
            Operation::Read(buf) => SpiBus::read(&mut *bus, buf),
            Operation::Write(buf) => SpiBus::write(&mut *bus, buf),
            Operation::Transfer(read, write) => SpiBus::transfer(&mut *bus, read, write),
            Operation::TransferInPlace(buf) => SpiBus::transfer_in_place(&mut *bus, buf),
            Operation::DelayNs(ns) => {
                SpiBus::flush(&mut *bus)?;
                Delay::new().delay_ns(*ns);
                Ok(())
            }
        });
        let flushed = SpiBus::flush(&mut *bus);
        self.cs.set_high();
        result.and(flushed)
    }
}
