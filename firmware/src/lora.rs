//! The LoRa radio (SX1262) on the shared SPI bus.

use esp_hal::delay::Delay;
use esp_hal::gpio::{Input, Output};
use esp_hal::time::Instant;
use ferrovelo_drivers::sx1262::{Bandwidth, Config, Error, Sx1262, TcxoVoltage, irq};
use log::{info, warn};

/// The chip allows 16 MHz, but on this board's shared bus its replies are
/// only reliable at 8 MHz (see `spi`).
pub fn spi_config() -> esp_hal::spi::master::Config {
    esp_hal::spi::master::Config::default()
        .with_frequency(esp_hal::time::Rate::from_mhz(8))
        .with_mode(esp_hal::spi::Mode::_0)
}

pub type Radio<SPI> = Sx1262<SPI, Input<'static>, Output<'static>, Delay>;

/// EU 868 MHz, sub-band g3 (869.40–869.65 MHz): 500 mW ERP, 10 % duty cycle.
pub const EU_869: Config = Config {
    frequency_hz: 869_525_000,
    spreading_factor: 9,
    bandwidth: Bandwidth::Khz125,
    coding_rate: 5,
    preamble: 8,
    tx_power_dbm: 0,
    tcxo: None,
    sync_word: 0x1424,
};

/// The group ride settings (see `ferrovelo_group::radio`); the module's
/// reference is a 1.8 V TCXO.
pub fn group_config() -> Config {
    use ferrovelo_group::radio;
    Config {
        frequency_hz: radio::FREQUENCY_HZ,
        spreading_factor: radio::SPREADING_FACTOR,
        bandwidth: match radio::BANDWIDTH_HZ {
            125_000 => Bandwidth::Khz125,
            250_000 => Bandwidth::Khz250,
            _ => Bandwidth::Khz500,
        },
        coding_rate: radio::CODING_RATE,
        preamble: 8,
        tx_power_dbm: radio::TX_POWER_DBM,
        tcxo: Some(TcxoVoltage::V1_8),
        sync_word: radio::SYNC_WORD,
    }
}

/// Resets the chip and puts it to sleep: out of reset it idles in standby,
/// which draws about 0.6 mA.
pub fn sleep<SPI: embedded_hal::spi::SpiDevice>(mut radio: Radio<SPI>) -> Radio<SPI> {
    if let Err(e) = radio.reset().and_then(|()| radio.sleep()) {
        warn!("LoRa: {e:?}");
    }
    radio
}

/// Bring-up check: talks to the chip, finds out whether the module needs
/// its TCXO powered, configures LoRa and sends one short packet at 0 dBm,
/// then listens briefly. Logs what it sees; leaves the radio asleep.
pub fn probe<SPI: embedded_hal::spi::SpiDevice>(mut radio: Radio<SPI>) -> Radio<SPI> {
    if let Err(e) = radio.reset() {
        warn!("LoRa: reset: {e:?}");
        return radio;
    }
    match radio.status() {
        Ok(s) => info!("LoRa: status {s:?}"),
        Err(e) => warn!("LoRa: status: {e:?}"),
    }
    let mut sync = [0; 2];
    match radio.read_register(0x0740, &mut sync) {
        Ok(()) => info!("LoRa: sync word register {sync:02x?} (0x14 0x24 after reset)"),
        Err(e) => warn!("LoRa: register read: {e:?}"),
    }

    // A crystal module calibrates without the TCXO setting; a TCXO module
    // reports oscillator errors until DIO3 powers it. Only the lowest
    // voltage is tried: a higher one could harm a 1.8 V TCXO.
    let mut config = None;
    for tcxo in [None, Some(TcxoVoltage::V1_8)] {
        let c = Config { tcxo, ..EU_869 };
        match radio.configure(&c) {
            Ok(()) => {
                info!("LoRa: configured, reference {tcxo:?}");
                config = Some(c);
                break;
            }
            Err(Error::Device(e)) => info!("LoRa: reference {tcxo:?}: device errors {e:#06x}"),
            Err(e) => {
                warn!("LoRa: configure: {e:?}");
                return radio;
            }
        }
        // A failed TCXO try leaves the oscillator state unknown: start over.
        let _ = radio.reset();
    }
    let Some(config) = config else {
        warn!("LoRa: no working reference");
        return radio;
    };

    let packet = b"ferrovelo test";
    let start = Instant::now();
    if let Err(e) = radio.transmit(packet) {
        warn!("LoRa: transmit: {e:?}");
        return radio;
    }
    let done = wait_irq(&mut radio, irq::TX_DONE | irq::TIMEOUT, 2000);
    info!(
        "LoRa: sent {} bytes: irq {done:?} after {} ms (time on air {} ms)",
        packet.len(),
        start.elapsed().as_millis(),
        config.time_on_air_us(packet.len()) / 1000
    );

    let start = Instant::now();
    if radio.receive(2000).is_ok() {
        let flags = wait_irq(&mut radio, irq::RX_DONE | irq::TIMEOUT, 3000);
        info!(
            "LoRa: listened: irq {flags:?} after {} ms",
            start.elapsed().as_millis()
        );
        if flags.is_some_and(|f| f & irq::RX_DONE != 0) {
            let mut buf = [0; 64];
            if let Ok((len, signal)) = radio.read_packet(&mut buf) {
                info!("LoRa: received {:?} {signal:?}", &buf[..len]);
            }
        }
    }
    if let Err(e) = radio.sleep() {
        warn!("LoRa: sleep: {e:?}");
    }
    radio
}

/// Polls the IRQ status until one of `flags` is set; `None` on timeout.
fn wait_irq<SPI: embedded_hal::spi::SpiDevice>(
    radio: &mut Radio<SPI>,
    flags: u16,
    timeout_ms: u64,
) -> Option<u16> {
    let start = Instant::now();
    let delay = Delay::new();
    while start.elapsed().as_millis() < timeout_ms {
        match radio.irq_status() {
            Ok(f) if f & flags != 0 => return Some(f),
            Ok(_) => {}
            Err(e) => {
                warn!("LoRa: irq status: {e:?}");
                return None;
            }
        }
        delay.delay_millis(2);
    }
    None
}
