//! One SPI bus, several devices, each at its own clock, used from tasks of
//! different priorities.
//!
//! The SD card and the LoRa chip share SPI2. The card reads reliably at
//! 20 MHz, but replies from the LoRa chip get corrupted at 16 MHz on this
//! board (a byte now and then reads 0xff), and are clean at 8 MHz. So each
//! device carries its bus settings, applied at the start of its
//! transactions.
//!
//! The SD card is used from the main task, the radio from a task that
//! preempts it (it must send on time while the main task draws). A
//! transaction takes the bus with a try-lock: one that finds the bus taken
//! has preempted a transaction in progress, which cannot finish until the
//! preempting task yields, so it fails with [`Error::Busy`] at once instead
//! of waiting. Only the radio task can see that; it retries a moment later.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

use embedded_hal::delay::DelayNs;
use embedded_hal::spi::{ErrorKind, ErrorType, Operation, SpiBus, SpiDevice};
use esp_hal::Blocking;
use esp_hal::delay::Delay;
use esp_hal::gpio::Output;
use esp_hal::spi::master::{Config, Spi};

pub struct Bus {
    spi: UnsafeCell<Spi<'static, Blocking>>,
    taken: AtomicBool,
}

// SAFETY: the bus is only reached through `try_lock`, which hands out one
// guard at a time.
unsafe impl Sync for Bus {}

impl Bus {
    pub const fn new(spi: Spi<'static, Blocking>) -> Self {
        Bus {
            spi: UnsafeCell::new(spi),
            taken: AtomicBool::new(false),
        }
    }

    fn try_lock(&self) -> Option<Guard<'_>> {
        self.taken
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| Guard(self))
    }
}

struct Guard<'a>(&'a Bus);

impl Guard<'_> {
    fn spi(&mut self) -> &mut Spi<'static, Blocking> {
        // SAFETY: the guard is the only way to the bus, and there is one.
        unsafe { &mut *self.0.spi.get() }
    }
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.taken.store(false, Ordering::Release);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Another task's transaction is in progress: retry later.
    Busy,
    Spi(esp_hal::spi::Error),
}

impl embedded_hal::spi::Error for Error {
    fn kind(&self) -> ErrorKind {
        ErrorKind::Other
    }
}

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
    type Error = Error;
}

impl SpiDevice for SharedDevice<'_> {
    fn transaction(&mut self, operations: &mut [Operation<'_, u8>]) -> Result<(), Self::Error> {
        let mut guard = self.bus.try_lock().ok_or(Error::Busy)?;
        let bus = guard.spi();
        // Settings only change the clock divider and mode registers.
        bus.apply_config(&self.config)
            .map_err(|_| Error::Spi(esp_hal::spi::Error::Unsupported))?;
        self.cs.set_low();
        let result = operations.iter_mut().try_for_each(|op| match op {
            Operation::Read(buf) => SpiBus::read(bus, buf),
            Operation::Write(buf) => SpiBus::write(bus, buf),
            Operation::Transfer(read, write) => SpiBus::transfer(bus, read, write),
            Operation::TransferInPlace(buf) => SpiBus::transfer_in_place(bus, buf),
            Operation::DelayNs(ns) => {
                SpiBus::flush(bus)?;
                Delay::new().delay_ns(*ns);
                Ok(())
            }
        });
        let flushed = SpiBus::flush(bus);
        self.cs.set_high();
        result.and(flushed).map_err(Error::Spi)
    }
}
