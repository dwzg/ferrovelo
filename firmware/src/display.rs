//! ED047TC1 e-paper panel driver for the T5 E-Paper S3 Pro.
//!
//! Written from the ED047TC1 and TPS65185 datasheets.
//!
//! * The **source driver** shifts in one row: 240 bytes on an 8-bit bus, four
//!   pixels per byte, clocked by XCL. The ESP32-S3 LCD_CAM peripheral in
//!   i8080 mode does this by DMA. Its WR strobe is XCL, and its command/data
//!   line is the active-low start pulse XSTL: the first byte of each row
//!   goes out as a one-byte "command" with XSTL low, the rest as data.
//! * **XLE** latches the shifted row onto the source outputs.
//! * The **gate driver** selects the row being driven. SPV starts a scan at
//!   the first row, and every CKV pulse moves it to the next one.
//!   The row is driven while CKV is high.
//!
//! The next row is shifted in by DMA while the current one is being driven.
//! The row after that is encoded meanwhile.

use embedded_hal::i2c::I2c;
use esp_hal::Blocking;
use esp_hal::delay::Delay;
use esp_hal::dma::{DmaError, DmaTxBuf};
use esp_hal::gpio::Output;
use esp_hal::lcd_cam::lcd::i8080::{Command, Config as BusConfig, I8080};
use esp_hal::time::{Duration, Instant, Rate};
use ferrovelo_core::epd::{
    BUS_ROW_BYTES, FB_ROW_BYTES, FrameLut, PairLut, ROWS, UpdatePlan, encode_row_pairs,
};
use ferrovelo_core::framebuffer::BUFFER_LEN;
use ferrovelo_drivers::pca9535::Pca9535;
use ferrovelo_drivers::tps65185::{self, Tps65185, enable};
use log::{debug, info, warn};

use crate::board::expander;

/// Source clock (XCL). The panel allows a cycle time of at least 16.67 ns.
/// 20 MHz is the datasheet's typical 50 ns.
pub const BUS_CLOCK: Rate = Rate::from_mhz(20);
/// The panel's maximum refresh rate is 85 Hz.
const MIN_FRAME_TIME: Duration = Duration::from_micros(11_800);
/// CKV clocks between the start pulse's edge and row 0. The datasheet: the
/// first gate line turns on at the 5th CKV edge, counting the one that
/// samples SPV; the row loop supplies the 5th.
pub const DEFAULT_GATE_LEAD_CLOCKS: u32 = 3;
/// VCOM magnitude in mV. Each panel has its own value printed on the flex
/// cable; −1.6 V is typical for this panel batch.
pub const DEFAULT_VCOM_MV: u16 = 1600;
/// DMA carries the row minus its first byte, which is sent as the command.
const DMA_ROW_BYTES: usize = BUS_ROW_BYTES - 1;

#[derive(Debug)]
pub enum Error<E> {
    I2c(E),
    Pmic(tps65185::Error<E>),
    /// The TPS65185 did not report all rails up in time. Holds the PG register.
    PowerGood(u8),
    Dma(DmaError),
}

impl<E> From<tps65185::Error<E>> for Error<E> {
    fn from(e: tps65185::Error<E>) -> Self {
        Error::Pmic(e)
    }
}

/// Control lines driven directly by GPIO.
pub struct ControlPins<'d> {
    /// Source latch enable (XLE), idle low.
    pub le: Output<'d>,
    /// Gate clock (CKV), idle low.
    pub ckv: Output<'d>,
    /// Gate start pulse (SPV), active low, idle high.
    pub stv: Output<'d>,
}

/// I8080 configuration for the panel: STH follows the command/data line.
pub fn bus_config() -> BusConfig {
    BusConfig::default()
        .with_frequency(BUS_CLOCK)
        .with_cd_idle_edge(true)
        .with_cd_cmd_edge(false)
        .with_cd_dummy_edge(true)
        .with_cd_data_edge(true)
}

pub struct Panel<'d, I2C> {
    bus: Option<I8080<'d, Blocking>>,
    bufs: [Option<DmaTxBuf>; 2],
    pins: ControlPins<'d>,
    pca: Pca9535<I2C>,
    pmic: Tps65185<I2C>,
    delay: Delay,
    vcom_mv: u16,
    gate_lead: u32,
    powered: bool,
    /// Two-pixel action table for the current frame, and the LUT it was built from.
    pairs: &'d mut PairLut,
    pairs_for: Option<FrameLut>,
    /// Bring-up: capture the control lines during the next update's first frame.
    probe_next: bool,
}

impl<'d, I2C: I2c> Panel<'d, I2C> {
    /// `bufs` must each hold at least `BUS_ROW_BYTES - 1` bytes.
    /// `pca` must already be initialised with [`expander::OUTPUTS`]/[`expander::INPUTS`].
    pub fn new(
        bus: I8080<'d, Blocking>,
        bufs: [DmaTxBuf; 2],
        mut pins: ControlPins<'d>,
        pca: Pca9535<I2C>,
        pmic: Tps65185<I2C>,
        pairs: &'d mut PairLut,
    ) -> Self {
        pins.le.set_low();
        pins.ckv.set_low();
        pins.stv.set_high();
        let [a, b] = bufs;
        Self {
            bus: Some(bus),
            bufs: [Some(a), Some(b)],
            pins,
            pca,
            pmic,
            delay: Delay::new(),
            vcom_mv: DEFAULT_VCOM_MV,
            gate_lead: DEFAULT_GATE_LEAD_CLOCKS,
            powered: false,
            pairs,
            pairs_for: None,
            probe_next: false,
        }
    }

    /// Bring-up: log the control lines during the next update's first frame.
    pub fn probe_next_update(&mut self) {
        self.probe_next = true;
    }

    pub fn set_vcom_mv(&mut self, millivolts: u16) {
        self.vcom_mv = millivolts;
    }

    /// The I/O expander, which also switches the GNSS/LoRa rail and reads the button.
    pub fn expander(&mut self) -> &mut Pca9535<I2C> {
        &mut self.pca
    }

    /// Gate clocks between the start pulse and the first row (see
    /// [`DEFAULT_GATE_LEAD_CLOCKS`]).
    pub fn set_gate_lead(&mut self, clocks: u32) {
        self.gate_lead = clocks;
    }

    /// Brings up the panel rails in datasheet order: logic supply, then the
    /// TPS65185 power-up sequence, then VCOM, then the drivers' outputs.
    pub fn power_on(&mut self) -> Result<(), Error<I2C::Error>> {
        if self.powered {
            return Ok(());
        }
        self.pca
            .set(expander::TPS_WAKEUP, true)
            .map_err(Error::I2c)?;
        // I2C comes up a moment after WAKEUP. Registers are reset in sleep.
        self.delay.delay_millis(3);
        self.pmic.set_vcom_mv(self.vcom_mv)?;
        self.pmic.set_enable(enable::V3P3_EN)?;
        self.delay.delay_micros(500);
        self.pca
            .set(expander::TPS_PWRUP, true)
            .map_err(Error::I2c)?;

        let start = Instant::now();
        loop {
            if self.pca.get(expander::TPS_PWR_GOOD).map_err(Error::I2c)? {
                break;
            }
            if start.elapsed() > Duration::from_millis(100) {
                let pg = self.pmic.power_good()?;
                let faults = self.pmic.take_faults()?;
                warn!("EPD rails not up: PG={pg:#04x} INT={faults:02x?}");
                self.power_off()?;
                return Err(Error::PowerGood(pg));
            }
            self.delay.delay_micros(500);
        }

        self.pca
            .set_many(&[
                (expander::TPS_VCOM_CTRL, true),
                (expander::EPD_OE, true),
                (expander::EPD_MODE, true),
            ])
            .map_err(Error::I2c)?;
        self.powered = true;
        debug!(
            "EPD powered in {} µs: PG={:#04x} ENABLE={:#04x} VCOM={} mV INT={:02x?} PCA in={:02x?}",
            start.elapsed().as_micros(),
            self.pmic.power_good()?,
            self.pmic.enable()?,
            self.pmic.vcom_mv()?,
            self.pmic.take_faults()?,
            self.pca.inputs().map_err(Error::I2c)?,
        );
        Ok(())
    }

    /// Powers the panel down in reverse order and puts the PMIC to sleep.
    pub fn power_off(&mut self) -> Result<(), Error<I2C::Error>> {
        self.pca
            .set_many(&[
                (expander::EPD_OE, false),
                (expander::EPD_MODE, false),
                (expander::TPS_VCOM_CTRL, false),
                (expander::TPS_PWRUP, false),
            ])
            .map_err(Error::I2c)?;
        // The rails discharge through the PMIC's power-down sequence (tens of ms).
        self.delay.delay_millis(50);
        self.pmic.set_enable(0)?;
        self.pca
            .set(expander::TPS_WAKEUP, false)
            .map_err(Error::I2c)?;
        self.powered = false;
        Ok(())
    }

    /// Panel temperature in °C, for picking a waveform. Wakes the PMIC if needed.
    pub fn temperature(&mut self) -> Result<i8, Error<I2C::Error>> {
        if !self.powered {
            self.pca
                .set(expander::TPS_WAKEUP, true)
                .map_err(Error::I2c)?;
            self.delay.delay_millis(3);
        }
        let t = self.pmic.temperature()?;
        if !self.powered {
            self.pca
                .set(expander::TPS_WAKEUP, false)
                .map_err(Error::I2c)?;
        }
        Ok(t)
    }

    /// Moves the panel from the image `old` to `new`, both native-orientation
    /// framebuffers. Powers the panel up for the update and down afterwards.
    pub fn update(
        &mut self,
        old: &[u8],
        new: &[u8],
        plan: &UpdatePlan,
    ) -> Result<(), Error<I2C::Error>> {
        assert!(old.len() == BUFFER_LEN && new.len() == BUFFER_LEN);
        let start = Instant::now();
        self.power_on()?;
        let row_time = Duration::from_micros(plan.waveform.row_time_us as u64);
        let driven: Result<(), Error<I2C::Error>> = (0..plan.frame_count()).try_for_each(|frame| {
            let lut = plan.lut(frame);
            let frame_start = Instant::now();
            if self.pairs_for != Some(lut) {
                self.pairs.fill(&lut);
                self.pairs_for = Some(lut);
            }
            let probing = frame == 0 && self.probe_next;
            if probing {
                crate::probe::arm();
            }
            self.drive_frame(old, new, row_time)?;
            if probing {
                self.probe_next = false;
                let (cap, cycles) = crate::probe::wait();
                info!("first frame, pins STV CKV LE:");
                crate::probe::log_changes(cap, cycles, &[45, 48, 42], 40);
            }
            while frame_start.elapsed() < MIN_FRAME_TIME {}
            Ok(())
        });
        // Never leave the high-voltage rails up, even when a frame failed.
        let off = self.power_off();
        driven?;
        off?;
        info!(
            "EPD {:?} update: {} frames in {} ms",
            plan.mode,
            plan.frame_count(),
            start.elapsed().as_millis()
        );
        Ok(())
    }

    fn drive_frame(
        &mut self,
        old: &[u8],
        new: &[u8],
        row_time: Duration,
    ) -> Result<(), Error<I2C::Error>> {
        let mut scratch = [0u8; BUS_ROW_BYTES];
        let mut bus = self.bus.take().expect("bus present between frames");
        let mut free = self.bufs[0].take().expect("buffer present between frames");
        let mut spare = self.bufs[1].take().expect("buffer present between frames");

        self.start_gate_scan();

        // Shift in row 0 before the first latch.
        encode_row_pairs(row(old, 0), row(new, 0), self.pairs, &mut scratch);
        let cmd = load(&mut free, &scratch);
        let (bus_back, buf_back) = finish(bus.send(Command::One(cmd), 0, free))?;
        bus = bus_back;
        free = buf_back;

        // Encode row 1 ahead of time; afterwards each iteration prepares the next.
        let mut next_cmd = if ROWS > 1 {
            encode_row_pairs(row(old, 1), row(new, 1), self.pairs, &mut scratch);
            load(&mut spare, &scratch)
        } else {
            0
        };

        for r in 0..ROWS {
            // Latch row r onto the source outputs and drive it.
            self.pins.le.set_high();
            self.delay.delay_nanos(300);
            self.pins.le.set_low();
            self.delay.delay_nanos(200);
            self.pins.ckv.set_high();
            let row_start = Instant::now();

            // While row r is driven: shift in row r+1 (already in `spare`).
            // Row r+2 goes into `free`.
            // After the last row, shift a hold row so nothing stays latched.
            if r + 1 >= ROWS {
                scratch.fill(0);
                next_cmd = load(&mut spare, &scratch);
            }
            let transfer = bus
                .send(Command::One(next_cmd), 0, spare)
                .map_err(|(e, _, _)| Error::Dma(e))?;
            if r + 2 < ROWS {
                encode_row_pairs(row(old, r + 2), row(new, r + 2), self.pairs, &mut scratch);
                next_cmd = load(&mut free, &scratch);
            }
            while row_start.elapsed() < row_time {}
            let (bus_back, shifted) = finish(Ok(transfer))?;
            bus = bus_back;
            spare = free;
            free = shifted;

            self.pins.ckv.set_low();
            self.delay.delay_nanos(500);
        }

        self.bus = Some(bus);
        self.bufs = [Some(free), Some(spare)];
        Ok(())
    }

    /// Starts a gate scan: SPV low across one full CKV period, then lead-in clocks.
    fn start_gate_scan(&mut self) {
        // ED047TC1 "CKV & SPV timing": SPV falls while CKV is high, stays low
        // across one CKV low pulse, and rises again shortly after the next
        // rising edge, while CKV is still high. That rising edge is edge 1;
        // the first gate line turns on at edge 5.
        let p = &mut self.pins;
        p.ckv.set_high();
        self.delay.delay_micros(1);
        p.stv.set_low();
        self.delay.delay_micros(1);
        p.ckv.set_low();
        self.delay.delay_micros(1);
        p.ckv.set_high();
        self.delay.delay_micros(1);
        p.stv.set_high();
        self.delay.delay_micros(1);
        for _ in 0..self.gate_lead {
            p.ckv.set_low();
            self.delay.delay_micros(1);
            p.ckv.set_high();
            self.delay.delay_micros(1);
        }
        // The row loop starts with CKV low; its first rising edge drives row 0.
        p.ckv.set_low();
        self.delay.delay_micros(1);
    }
}

/// Copies a bus row into a DMA buffer, returning the first byte, which goes
/// out as the i8080 command so that XSTL is low exactly for it.
fn load(buf: &mut DmaTxBuf, row: &[u8; BUS_ROW_BYTES]) -> u8 {
    buf.set_length(DMA_ROW_BYTES);
    buf.as_mut_slice()[..DMA_ROW_BYTES].copy_from_slice(&row[1..]);
    row[0]
}

type Started<'d> = Result<
    esp_hal::lcd_cam::lcd::i8080::I8080Transfer<'d, DmaTxBuf, Blocking>,
    (DmaError, I8080<'d, Blocking>, DmaTxBuf),
>;

fn finish<E>(started: Started<'_>) -> Result<(I8080<'_, Blocking>, DmaTxBuf), Error<E>> {
    match started {
        Ok(transfer) => {
            let (result, bus, buf) = transfer.wait();
            result.map_err(Error::Dma)?;
            Ok((bus, buf))
        }
        Err((e, _, _)) => Err(Error::Dma(e)),
    }
}

/// Row `r` of a native-orientation framebuffer.
fn row(fb: &[u8], r: usize) -> &[u8] {
    &fb[r * FB_ROW_BYTES..(r + 1) * FB_ROW_BYTES]
}
