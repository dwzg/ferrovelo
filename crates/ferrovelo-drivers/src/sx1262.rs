//! Semtech SX1262 LoRa transceiver, written from the SX1261/2 datasheet.
//!
//! The chip takes commands over SPI: an opcode, then its parameters; read
//! commands return a status byte and their data. While it processes a
//! command it holds BUSY high, and the next command must wait for BUSY to
//! fall. This driver uses LoRa packets only, polls the IRQ status, and
//! leaves timing (when to send, how long to listen) to its caller.

use embedded_hal::delay::DelayNs;
use embedded_hal::digital::{InputPin, OutputPin};
use embedded_hal::spi::{Operation, SpiDevice};

mod op {
    pub const SET_SLEEP: u8 = 0x84;
    pub const SET_STANDBY: u8 = 0x80;
    pub const SET_TX: u8 = 0x83;
    pub const SET_RX: u8 = 0x82;
    pub const SET_REGULATOR_MODE: u8 = 0x96;
    pub const CALIBRATE: u8 = 0x89;
    pub const CALIBRATE_IMAGE: u8 = 0x98;
    pub const SET_PA_CONFIG: u8 = 0x95;
    pub const WRITE_REGISTER: u8 = 0x0d;
    pub const READ_REGISTER: u8 = 0x1d;
    pub const WRITE_BUFFER: u8 = 0x0e;
    pub const READ_BUFFER: u8 = 0x1e;
    pub const SET_DIO_IRQ_PARAMS: u8 = 0x08;
    pub const GET_PACKET_TYPE: u8 = 0x11;
    pub const GET_IRQ_STATUS: u8 = 0x12;
    pub const CLEAR_IRQ_STATUS: u8 = 0x02;
    pub const SET_DIO2_AS_RF_SWITCH: u8 = 0x9d;
    pub const SET_DIO3_AS_TCXO: u8 = 0x97;
    pub const SET_RF_FREQUENCY: u8 = 0x86;
    pub const SET_PACKET_TYPE: u8 = 0x8a;
    pub const SET_TX_PARAMS: u8 = 0x8e;
    pub const SET_MODULATION_PARAMS: u8 = 0x8b;
    pub const SET_PACKET_PARAMS: u8 = 0x8c;
    pub const SET_BUFFER_BASE_ADDRESS: u8 = 0x8f;
    pub const GET_STATUS: u8 = 0xc0;
    pub const GET_RX_BUFFER_STATUS: u8 = 0x13;
    pub const GET_PACKET_STATUS: u8 = 0x14;
    pub const GET_DEVICE_ERRORS: u8 = 0x17;
    pub const CLEAR_DEVICE_ERRORS: u8 = 0x07;
}

mod reg {
    /// LoRa sync word, two bytes.
    pub const LORA_SYNC_WORD: u16 = 0x0740;
    /// TX clamp configuration (datasheet errata: antenna mismatch).
    pub const TX_CLAMP: u16 = 0x08d8;
}

/// IRQ flags (GetIrqStatus).
pub mod irq {
    pub const TX_DONE: u16 = 1 << 0;
    pub const RX_DONE: u16 = 1 << 1;
    pub const HEADER_ERR: u16 = 1 << 5;
    pub const CRC_ERR: u16 = 1 << 6;
    pub const TIMEOUT: u16 = 1 << 9;
    pub const ALL: u16 = 0x03ff;
    /// Raised on DIO1: anything that ends a transmission or reception.
    pub const DIO1: u16 = TX_DONE | RX_DONE | HEADER_ERR | CRC_ERR | TIMEOUT;
}

/// Device error flags (GetDeviceErrors).
pub mod device_error {
    pub const XOSC_START: u16 = 1 << 5;
    pub const PLL_LOCK: u16 = 1 << 6;
    /// Calibration failures: RC64k, RC13M, PLL, ADC (3 bits), image.
    pub const CALIBRATION: u16 = 0x3f;
    pub const PA_RAMP: u16 = 1 << 8;
}

/// Chip mode from the status byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipMode {
    StandbyRc,
    StandbyXosc,
    Fs,
    Rx,
    Tx,
    Unknown(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub mode: ChipMode,
    /// Command status (bits 3:1 of the status byte).
    pub command: u8,
}

impl Status {
    fn from_byte(b: u8) -> Self {
        let mode = match (b >> 4) & 0x7 {
            2 => ChipMode::StandbyRc,
            3 => ChipMode::StandbyXosc,
            4 => ChipMode::Fs,
            5 => ChipMode::Rx,
            6 => ChipMode::Tx,
            m => ChipMode::Unknown(m),
        };
        Status {
            mode,
            command: (b >> 1) & 0x7,
        }
    }
}

/// LoRa bandwidth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bandwidth {
    Khz62,
    Khz125,
    Khz250,
    Khz500,
}

impl Bandwidth {
    fn code(self) -> u8 {
        match self {
            Bandwidth::Khz62 => 0x03,
            Bandwidth::Khz125 => 0x04,
            Bandwidth::Khz250 => 0x05,
            Bandwidth::Khz500 => 0x06,
        }
    }
    pub fn hz(self) -> u32 {
        match self {
            Bandwidth::Khz62 => 62_500,
            Bandwidth::Khz125 => 125_000,
            Bandwidth::Khz250 => 250_000,
            Bandwidth::Khz500 => 500_000,
        }
    }
}

/// Supply voltage the chip gives a TCXO on DIO3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TcxoVoltage {
    V1_8 = 0x02,
    V3_0 = 0x06,
    V3_3 = 0x07,
}

/// Radio settings for LoRa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub frequency_hz: u32,
    /// Spreading factor, 7–12.
    pub spreading_factor: u8,
    pub bandwidth: Bandwidth,
    /// Coding rate 4/5 … 4/8, given as 5 … 8.
    pub coding_rate: u8,
    pub preamble: u16,
    /// Output power in dBm, −9 … +22.
    pub tx_power_dbm: i8,
    /// `Some` if the module's reference is a TCXO powered from DIO3.
    pub tcxo: Option<TcxoVoltage>,
    /// 0x1424 for private networks (LoRaWAN uses 0x3444).
    pub sync_word: u16,
}

impl Config {
    /// Whether the symbol time is long enough to need the low data rate
    /// optimisation (more than 16 ms).
    fn low_data_rate(&self) -> bool {
        (1u64 << self.spreading_factor) * 1000 / self.bandwidth.hz() as u64 > 16
    }

    /// Time on air of a packet with `payload` bytes, explicit header and CRC,
    /// in microseconds (datasheet formula for SF7–12).
    pub fn time_on_air_us(&self, payload: usize) -> u32 {
        let sf = self.spreading_factor as i64;
        let cr = (self.coding_rate - 4) as i64;
        let de = self.low_data_rate() as i64;
        let bits = 8 * payload as i64 - 4 * sf + 28 + 16;
        let per_block = 4 * (sf - 2 * de);
        let blocks = ((bits + per_block - 1) / per_block).max(0);
        // In quarter symbols, to keep the preamble's 4.25 exact.
        let quarter_symbols = (self.preamble as i64 * 4 + 17) + 4 * (8 + blocks * (cr + 4));
        let symbol_us = (1i64 << sf) * 1_000_000 / self.bandwidth.hz() as i64;
        (quarter_symbols * symbol_us / 4) as u32
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error<S, P> {
    Spi(S),
    Pin(P),
    /// BUSY stayed high.
    Busy,
    /// The chip reported errors (see [`device_error`]) during set-up.
    Device(u16),
}

/// A received packet's signal quality.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacketStatus {
    pub rssi_dbm: i16,
    /// Signal-to-noise ratio in dB × 4.
    pub snr_quarter_db: i8,
}

pub struct Sx1262<SPI, BUSY, RST, D> {
    spi: SPI,
    busy: BUSY,
    reset: RST,
    delay: D,
    config: Option<Config>,
}

type Result<T, SPI, P> =
    core::result::Result<T, Error<<SPI as embedded_hal::spi::ErrorType>::Error, P>>;

impl<SPI, BUSY, RST, D, P> Sx1262<SPI, BUSY, RST, D>
where
    SPI: SpiDevice,
    BUSY: InputPin<Error = P>,
    RST: OutputPin<Error = P>,
    D: DelayNs,
{
    pub fn new(spi: SPI, busy: BUSY, reset: RST, delay: D) -> Self {
        Self {
            spi,
            busy,
            reset,
            delay,
            config: None,
        }
    }

    /// Pulls RESET low briefly; the chip comes up in standby (RC).
    pub fn reset(&mut self) -> Result<(), SPI, P> {
        self.reset.set_low().map_err(Error::Pin)?;
        self.delay.delay_us(200);
        self.reset.set_high().map_err(Error::Pin)?;
        self.delay.delay_ms(5);
        self.wait_busy()
    }

    fn wait_busy(&mut self) -> Result<(), SPI, P> {
        // BUSY rises up to 600 ns after the previous command's NSS edge:
        // looking at once can see it still low, and a command sent then is
        // lost (packet parameters right after SetStandby, for one).
        self.delay.delay_us(1);
        // Calibration takes the longest, a few ms; allow 20.
        for _ in 0..2000 {
            if self.busy.is_low().map_err(Error::Pin)? {
                return Ok(());
            }
            self.delay.delay_us(10);
        }
        Err(Error::Busy)
    }

    fn command(&mut self, opcode: u8, params: &[u8]) -> Result<(), SPI, P> {
        self.wait_busy()?;
        self.spi
            .transaction(&mut [Operation::Write(&[opcode]), Operation::Write(params)])
            .map_err(Error::Spi)
    }

    /// A read command: returns the status byte and fills `data` (≤ 4 bytes).
    /// One continuous transfer: opcode, status, data.
    fn read_command(&mut self, opcode: u8, data: &mut [u8]) -> Result<u8, SPI, P> {
        self.wait_busy()?;
        let mut buf = [0u8; 6];
        let n = 2 + data.len().min(4);
        buf[0] = opcode;
        self.spi
            .transfer_in_place(&mut buf[..n])
            .map_err(Error::Spi)?;
        let m = n - 2;
        data[..m].copy_from_slice(&buf[2..n]);
        Ok(buf[1])
    }

    pub fn status(&mut self) -> Result<Status, SPI, P> {
        let mut head = [op::GET_STATUS, 0];
        self.wait_busy()?;
        self.spi.transfer_in_place(&mut head).map_err(Error::Spi)?;
        Ok(Status::from_byte(head[1]))
    }

    pub fn read_register(&mut self, address: u16, data: &mut [u8]) -> Result<(), SPI, P> {
        self.wait_busy()?;
        let [hi, lo] = address.to_be_bytes();
        // Opcode, address, then one status byte before the data.
        self.spi
            .transaction(&mut [
                Operation::Write(&[op::READ_REGISTER, hi, lo, 0]),
                Operation::Read(data),
            ])
            .map_err(Error::Spi)
    }

    pub fn write_register(&mut self, address: u16, data: &[u8]) -> Result<(), SPI, P> {
        self.wait_busy()?;
        let [hi, lo] = address.to_be_bytes();
        self.spi
            .transaction(&mut [
                Operation::Write(&[op::WRITE_REGISTER, hi, lo]),
                Operation::Write(data),
            ])
            .map_err(Error::Spi)
    }

    pub fn device_errors(&mut self) -> Result<u16, SPI, P> {
        let mut e = [0; 2];
        self.read_command(op::GET_DEVICE_ERRORS, &mut e)?;
        Ok(u16::from_be_bytes(e))
    }

    fn clear_device_errors(&mut self) -> Result<(), SPI, P> {
        self.command(op::CLEAR_DEVICE_ERRORS, &[0, 0])
    }

    /// Configures the chip for LoRa with `config`, from any standby state.
    /// Fails with [`Error::Device`] if calibration reports errors (as it
    /// does with a wrong TCXO setting).
    pub fn configure(&mut self, config: &Config) -> Result<(), SPI, P> {
        self.command(op::SET_STANDBY, &[0])?; // RC oscillator
        self.clear_device_errors()?;
        if let Some(v) = config.tcxo {
            // Timeout in 15.625 µs steps: 5 ms for the TCXO to settle.
            let t = 320u32.to_be_bytes();
            self.command(op::SET_DIO3_AS_TCXO, &[v as u8, t[1], t[2], t[3]])?;
        }
        self.command(op::SET_REGULATOR_MODE, &[1])?; // DC-DC
        self.command(op::CALIBRATE, &[0x7f])?; // everything
        self.wait_busy()?;
        self.command(op::CALIBRATE_IMAGE, &image_band(config.frequency_hz))?;
        self.wait_busy()?;
        let errors = self.device_errors()?;
        if errors & (device_error::CALIBRATION | device_error::XOSC_START | device_error::PLL_LOCK)
            != 0
        {
            return Err(Error::Device(errors));
        }
        self.command(op::SET_DIO2_AS_RF_SWITCH, &[1])?;
        self.command(op::SET_PACKET_TYPE, &[1])?; // LoRa
        self.command(
            op::SET_RF_FREQUENCY,
            &frequency_word(config.frequency_hz).to_be_bytes(),
        )?;
        let (duty, hp_max) = pa_config(config.tx_power_dbm);
        self.command(op::SET_PA_CONFIG, &[duty, hp_max, 0, 1])?;
        // With the PA set for the target, the power parameter is +22 (see the
        // datasheet's table); below +14 the PA setting for +14 is kept and the
        // power reduced here.
        let power = if config.tx_power_dbm >= 14 {
            22
        } else {
            config.tx_power_dbm.max(-9) + 8
        };
        self.command(op::SET_TX_PARAMS, &[power as u8, 0x04])?; // 200 µs ramp
        // Errata 15.2: better resilience to antenna mismatch.
        let mut clamp = [0];
        self.read_register(reg::TX_CLAMP, &mut clamp)?;
        self.write_register(reg::TX_CLAMP, &[clamp[0] | 0x1e])?;
        self.command(
            op::SET_MODULATION_PARAMS,
            &[
                config.spreading_factor,
                config.bandwidth.code(),
                config.coding_rate - 4,
                config.low_data_rate() as u8,
            ],
        )?;
        self.command(op::SET_BUFFER_BASE_ADDRESS, &[0, 0])?;
        self.write_register(reg::LORA_SYNC_WORD, &config.sync_word.to_be_bytes())?;
        // All IRQs reach the status register; the ends of a transmission
        // or reception also raise DIO1, so a host can wait on that line.
        let all = irq::ALL.to_be_bytes();
        let dio1 = irq::DIO1.to_be_bytes();
        self.command(
            op::SET_DIO_IRQ_PARAMS,
            &[all[0], all[1], dio1[0], dio1[1], 0, 0, 0, 0],
        )?;
        self.config = Some(*config);
        Ok(())
    }

    fn packet_params(&mut self, payload: u8) -> Result<(), SPI, P> {
        let preamble = self.config.map_or(8, |c| c.preamble).to_be_bytes();
        // Explicit header, CRC on, standard IQ.
        self.command(
            op::SET_PACKET_PARAMS,
            &[preamble[0], preamble[1], 0, payload, 1, 0],
        )
    }

    /// Starts sending `data`; [`irq_status`](Self::irq_status) shows
    /// [`irq::TX_DONE`] when it is out.
    pub fn transmit(&mut self, data: &[u8]) -> Result<(), SPI, P> {
        let len = data.len().min(255);
        self.packet_params(len as u8)?;
        self.wait_busy()?;
        self.spi
            .transaction(&mut [
                Operation::Write(&[op::WRITE_BUFFER, 0]),
                Operation::Write(&data[..len]),
            ])
            .map_err(Error::Spi)?;
        self.clear_irq(irq::ALL)?;
        // No timeout: the packet ends the transmission.
        self.command(op::SET_TX, &[0, 0, 0])
    }

    /// Listens without end: each packet raises [`irq::RX_DONE`] and the
    /// chip goes on listening.
    pub fn receive_continuous(&mut self) -> Result<(), SPI, P> {
        self.packet_params(255)?;
        self.clear_irq(irq::ALL)?;
        self.command(op::SET_RX, &[0xff, 0xff, 0xff])
    }

    /// Listens for one packet, for at most `timeout_ms` (0: until one comes).
    pub fn receive(&mut self, timeout_ms: u32) -> Result<(), SPI, P> {
        self.packet_params(255)?;
        self.clear_irq(irq::ALL)?;
        // Timeout in 15.625 µs steps, 24 bits.
        let steps = (timeout_ms as u64 * 64).min(0xff_fffe) as u32;
        let t = steps.to_be_bytes();
        self.command(op::SET_RX, &[t[1], t[2], t[3]])
    }

    /// 0 for (G)FSK, 1 for LoRa: after a reset the chip is back in FSK.
    pub fn packet_type(&mut self) -> Result<u8, SPI, P> {
        let mut t = [0; 1];
        self.read_command(op::GET_PACKET_TYPE, &mut t)?;
        Ok(t[0])
    }

    pub fn irq_status(&mut self) -> Result<u16, SPI, P> {
        let mut flags = [0; 2];
        self.read_command(op::GET_IRQ_STATUS, &mut flags)?;
        Ok(u16::from_be_bytes(flags))
    }

    pub fn clear_irq(&mut self, flags: u16) -> Result<(), SPI, P> {
        self.command(op::CLEAR_IRQ_STATUS, &flags.to_be_bytes())
    }

    /// Copies the received packet into `buf`; returns its length and signal.
    pub fn read_packet(&mut self, buf: &mut [u8]) -> Result<(usize, PacketStatus), SPI, P> {
        let mut rx = [0; 2];
        self.read_command(op::GET_RX_BUFFER_STATUS, &mut rx)?;
        let (len, start) = (rx[0] as usize, rx[1]);
        let len = len.min(buf.len());
        self.wait_busy()?;
        self.spi
            .transaction(&mut [
                Operation::Write(&[op::READ_BUFFER, start, 0]),
                Operation::Read(&mut buf[..len]),
            ])
            .map_err(Error::Spi)?;
        let mut ps = [0; 3];
        self.read_command(op::GET_PACKET_STATUS, &mut ps)?;
        Ok((
            len,
            PacketStatus {
                rssi_dbm: -(ps[0] as i16) / 2,
                snr_quarter_db: ps[1] as i8,
            },
        ))
    }

    /// Back to standby (RC), stopping any transmission or reception.
    pub fn standby(&mut self) -> Result<(), SPI, P> {
        self.command(op::SET_STANDBY, &[0])
    }

    /// Sleep with the configuration kept (warm start); any command wakes it,
    /// after which [`configure`](Self::configure) is not needed again.
    pub fn sleep(&mut self) -> Result<(), SPI, P> {
        self.command(op::SET_SLEEP, &[0x04])
    }
}

/// The 32-bit frequency word: f × 2²⁵ / 32 MHz.
pub fn frequency_word(hz: u32) -> u32 {
    ((hz as u64) << 25).div_ceil(32_000_000) as u32
}

/// Image calibration band (datasheet table) for a frequency.
fn image_band(hz: u32) -> [u8; 2] {
    match hz / 1_000_000 {
        0..=446 => [0x6b, 0x6f],
        447..=733 => [0x75, 0x81],
        734..=799 => [0xc1, 0xc5],
        800..=899 => [0xd7, 0xdb],
        _ => [0xe1, 0xe9],
    }
}

/// PA duty cycle and maximum (datasheet "optimal settings") for a power.
fn pa_config(dbm: i8) -> (u8, u8) {
    match dbm {
        ..=14 => (0x02, 0x02),
        15..=17 => (0x02, 0x03),
        18..=20 => (0x03, 0x05),
        _ => (0x04, 0x07),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_hal_mock::eh1::delay::NoopDelay;
    use embedded_hal_mock::eh1::digital::{Mock as PinMock, State, Transaction as PinT};
    use embedded_hal_mock::eh1::spi::{Mock as SpiMock, Transaction as T};

    const EU: Config = Config {
        frequency_hz: 869_525_000,
        spreading_factor: 7,
        bandwidth: Bandwidth::Khz125,
        coding_rate: 5,
        preamble: 8,
        tx_power_dbm: 14,
        tcxo: None,
        sync_word: 0x1424,
    };

    #[test]
    fn frequency_words() {
        // 868 MHz and 915 MHz, from f × 2^25 / 32e6.
        assert_eq!(frequency_word(868_000_000), 0x3640_0000);
        assert_eq!(frequency_word(915_000_000), 0x3930_0000);
    }

    #[test]
    fn time_on_air_matches_the_datasheet_formula() {
        // SF7, 125 kHz, 4/5, 10 bytes: 40.25 symbols of 1.024 ms.
        assert_eq!(EU.time_on_air_us(10), 41_216);
        // SF12 uses the low data rate optimisation: 32.768 ms symbols.
        let slow = Config {
            spreading_factor: 12,
            ..EU
        };
        assert!(slow.low_data_rate());
        // 12.25 + 8 + ceil((80-48+44)/40)=2 blocks × 5 = 30.25 symbols.
        assert_eq!(slow.time_on_air_us(10), 991_232);
    }

    #[test]
    fn reads_status_and_registers() {
        let mut spi = SpiMock::new(&[
            T::transaction_start(),
            T::transfer_in_place(vec![0xc0, 0], vec![0xa2, 0x22]),
            T::transaction_end(),
            T::transaction_start(),
            T::write_vec(vec![0x1d, 0x07, 0x40, 0]),
            T::read_vec(vec![0x14, 0x24]),
            T::transaction_end(),
        ]);
        let mut busy = PinMock::new(&[PinT::get(State::Low), PinT::get(State::Low)]);
        let mut rst = PinMock::new(&[]);
        let mut radio = Sx1262::new(spi.clone(), busy.clone(), rst.clone(), NoopDelay);
        assert_eq!(radio.status().unwrap().mode, ChipMode::StandbyRc);
        let mut sync = [0; 2];
        radio.read_register(0x0740, &mut sync).unwrap();
        assert_eq!(sync, [0x14, 0x24]);
        spi.done();
        busy.done();
        rst.done();
    }

    #[test]
    fn waits_for_busy_before_a_command() {
        let mut spi = SpiMock::new(&[
            T::transaction_start(),
            T::write_vec(vec![0x80]),
            T::write_vec(vec![0]),
            T::transaction_end(),
        ]);
        let mut busy = PinMock::new(&[
            PinT::get(State::High),
            PinT::get(State::High),
            PinT::get(State::Low),
        ]);
        let mut rst = PinMock::new(&[]);
        let mut radio = Sx1262::new(spi.clone(), busy.clone(), rst.clone(), NoopDelay);
        radio.standby().unwrap();
        spi.done();
        busy.done();
        rst.done();
    }
}
